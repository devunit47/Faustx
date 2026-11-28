pub mod workflow;

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Weak, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::settings::{ActiveLeagues, Settings};
use faustx_core::{
    BookmarkPatch, ConvertCurrencyRequest, CoreService, CustomRateEntry, CustomRateStore,
    GameVersion, HistoryFilter, ImportSummary, MarketCurrency, MarketScope, ParsedItem,
    PriceCheckRequest, ReferenceError, ReferencePriceResult, ReferenceTarget, SavedTradeBookmark,
    SavedTradeError, SavedTradeStore, SearchHistoryEntry, SyncExchangeRequest, TradeQuery,
    exchange::{CurrencyConversion, ExchangeSnapshot, base_metadata},
    http::UreqTransport,
    service::LookupHit,
    trade_client::{
        LISTINGS_PER_FETCH, OfficialTradeData, PriceCheckResult, PriceListing, TradeClient,
        TradeClientError,
    },
};
use faustx_data::{
    Catalog, CrossLocaleIndex, ImportReport, Locale, LookupKind, LookupRequest, normalize,
};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use workflow::{WorkflowJob, WorkflowUpdate, WorkflowWorker};

pub type Dictionary = (Arc<Catalog>, Arc<CrossLocaleIndex>);
pub type Jobs = Arc<mpsc::Sender<Job>>;
type CatalogFetch =
    Box<dyn FnMut(&TradeClient, GameVersion) -> Result<OfficialTradeData, TradeClientError> + Send>;

pub const SAVED_FILE: &str = "saved-trades.json";
pub const HISTORY_FILE: &str = "search-history.json";
pub const RATES_FILE: &str = "custom-rates.json";
pub const TREND_HOURS: u8 = 24;

#[derive(Clone)]
pub struct Search {
    pub query: TradeQuery,
    pub league: String,
    pub title: String,
}

pub enum Job {
    Leagues(GameVersion),
    Prices(Search, Locale),
    FetchMorePrices {
        game: GameVersion,
        search_id: String,
        ids: Vec<String>,
        locale: Locale,
    },
    ReferencePrice(MarketScope, Box<ParsedItem>),
    Catalog(GameVersion),
    CatalogFetched(GameVersion, Result<OfficialTradeData, TradeClientError>),
    Exchange(MarketScope),
    Convert(ConvertCurrencyRequest),
    LookupSearch(LookupHit, String, Locale),
    LookupSave(LookupHit, String, Locale, Option<String>),
    Saved(SavedAction),
    History(HistoryAction),
    Rates(RateAction),
    Workflow(WorkflowJob),
    ActiveLeagues(ActiveLeagues),
}

pub enum SavedAction {
    CreateFolder(String),
    DeleteFolder(String),
    Add(Search, Option<String>),
    Edit(String, BookmarkPatch),
    Delete(String),
    Export(Option<String>),
    Import(String),
    ImportOfficial(Search, Option<String>),
}

pub enum HistoryAction {
    Pin(String),
    Delete(String),
    ClearUnpinned,
}

pub enum RateAction {
    Set(CustomRateEntry),
    Remove(MarketCurrency),
}

#[derive(Default)]
pub struct LocalData {
    pub saved: SavedTradeStore,
    pub history: Vec<SearchHistoryEntry>,
    pub rates: CustomRateStore,
}

pub enum Event {
    Ready {
        dictionary: Dictionary,
        catalog_syncing: Vec<GameVersion>,
        local: LocalData,
        warnings: Vec<String>,
    },
    Complete(Result<Output, JobError>),
    LeaguesSynced(GameVersion, Vec<String>),
    CatalogSynced(GameVersion, Dictionary, ImportReport, Option<String>),
    CatalogSyncFailed(GameVersion, JobError),
    Workflow(WorkflowUpdate),
}

pub struct PricesOutput {
    pub search: Search,
    pub prices: PriceCheckResult,
    pub history: Vec<SearchHistoryEntry>,
    pub history_warning: Option<String>,
}

pub enum Output {
    Leagues(GameVersion, Vec<String>),
    Prices(Box<PricesOutput>),
    MorePrices {
        search_id: String,
        listings: Vec<PriceListing>,
        consumed: usize,
    },
    ReferencePrice(Result<ReferencePriceResult, ReferenceError>),
    Exchange(MarketScope, ExchangeSnapshot),
    Convert(CurrencyConversion),
    Saved {
        store: SavedTradeStore,
        imported: Option<ImportSummary>,
        edited_id: Option<String>,
    },
    Export(Result<(), String>),
    History(Vec<SearchHistoryEntry>),
    Rates(MarketScope, CustomRateStore),
    Workflow(WorkflowUpdate),
}

#[derive(Debug)]
pub enum JobError {
    RateLimit(u64),
    Detail(String),
}

impl From<TradeClientError> for JobError {
    fn from(error: TradeClientError) -> Self {
        match error {
            TradeClientError::RateLimited { retry_after } => {
                Self::RateLimit(retry_after.as_secs() + u64::from(retry_after.subsec_nanos() != 0))
            }
            error => detail(&error),
        }
    }
}

fn detail(error: &impl std::fmt::Display) -> JobError {
    JobError::Detail(error.to_string())
}

pub fn start(
    directory: Option<PathBuf>,
    initial_game: GameVersion,
) -> io::Result<(Jobs, UnboundedReceiver<Event>)> {
    start_with_fetchers(
        directory,
        initial_game,
        fetch_leagues,
        Box::new(TradeClient::fetch_official_trade_data),
    )
}

fn start_with_fetchers(
    directory: Option<PathBuf>,
    initial_game: GameVersion,
    fetch: impl FnMut(&TradeClient, GameVersion) -> Result<Vec<String>, TradeClientError>
    + Send
    + 'static,
    fetch_catalog: CatalogFetch,
) -> io::Result<(Jobs, UnboundedReceiver<Event>)> {
    let (sender, jobs) = mpsc::channel();
    let sender = Arc::new(sender);
    let replies = Arc::downgrade(&sender);
    let (receiver_events, events) = unbounded();
    std::thread::Builder::new()
        .name("faustx-core".into())
        .spawn(move || {
            run(
                directory.as_deref(),
                initial_game,
                &jobs,
                &receiver_events,
                fetch,
                (replies, fetch_catalog),
            );
        })?;
    Ok((sender, events))
}

fn run(
    directory: Option<&Path>,
    initial_game: GameVersion,
    jobs: &mpsc::Receiver<Job>,
    events: &UnboundedSender<Event>,
    fetch: impl FnMut(&TradeClient, GameVersion) -> Result<Vec<String>, TradeClientError>
    + Send
    + 'static,
    (replies, fetch_catalog): (Weak<mpsc::Sender<Job>>, CatalogFetch),
) {
    let mut warnings = Vec::new();
    let catalog = directory
        .and_then(|directory| load_catalog(directory, &mut warnings))
        .unwrap_or_else(Catalog::builtin_seed);
    let mut service = CoreService::with_transport(
        catalog,
        Arc::new(UreqTransport::default()),
        directory.map(|path| path.join("exchange-cache")),
    );
    if let Some(directory) = directory {
        load_local_stores(&mut service, directory, &mut warnings);
    }
    let catalog_jobs = directory.and_then(|_| {
        start_catalog_fetcher(&service, initial_game, replies, fetch_catalog)
            .map_err(|error| warnings.push(format!("catalog.json · {error}")))
            .ok()
    });
    let (catalog_jobs, mut catalog_syncing) = catalog_jobs
        .map(|(sender, syncing)| (Some(sender), syncing))
        .unwrap_or_default();
    if events
        .unbounded_send(Event::Ready {
            dictionary: service.dictionary(),
            catalog_syncing: catalog_syncing.clone(),
            local: LocalData {
                saved: service.saved_trades().clone(),
                history: history(&service),
                rates: service.custom_rates().clone(),
            },
            warnings,
        })
        .is_err()
    {
        return;
    }
    if directory.is_some() {
        start_league_fetcher(service.dictionary().0, events.clone(), fetch);
    }
    let mut workflow = WorkflowWorker::new(Settings::load(directory).0.active_leagues());
    loop {
        let job = match workflow.next_timeout() {
            Some(timeout) => jobs.recv_timeout(timeout),
            None => jobs
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        let delivered = match job {
            Ok(Job::Catalog(game)) => {
                if catalog_syncing.contains(&game) {
                    continue;
                }
                if catalog_jobs
                    .as_ref()
                    .is_some_and(|jobs| jobs.send(game).is_ok())
                {
                    catalog_syncing.push(game);
                    continue;
                }
                events
                    .unbounded_send(Event::CatalogSyncFailed(
                        game,
                        JobError::Detail("Catalog worker unavailable".into()),
                    ))
                    .is_ok()
            }
            Ok(Job::CatalogFetched(game, fetched)) => {
                catalog_syncing.retain(|pending| *pending != game);
                events
                    .unbounded_send(finish_catalog_sync(&mut service, directory, game, fetched))
                    .is_ok()
            }
            Ok(Job::ActiveLeagues(leagues)) => {
                workflow.active_leagues = leagues;
                continue;
            }
            Ok(job) => {
                let result = execute(job, directory, &mut service, &mut workflow);
                if let Err(JobError::RateLimit(seconds)) = &result
                    && let Some(update) = workflow.stop_for_rate_limit(*seconds)
                    && events.unbounded_send(Event::Workflow(update)).is_err()
                {
                    break;
                }
                events.unbounded_send(Event::Complete(result)).is_ok()
            }
            Err(mpsc::RecvTimeoutError::Timeout) => workflow
                .tick(&mut service)
                .is_none_or(|update| events.unbounded_send(Event::Workflow(update)).is_ok()),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if !delivered {
            break;
        }
    }
}

fn load_local_stores(service: &mut CoreService, directory: &Path, warnings: &mut Vec<String>) {
    load_local(directory, SAVED_FILE, warnings, |path| {
        service.load_saved_trades(path).map(|_| ())
    });
    load_local(directory, HISTORY_FILE, warnings, |path| {
        service.load_search_history(path)
    });
    load_local(directory, RATES_FILE, warnings, |path| {
        service.load_custom_rates(path)
    });
}

pub fn catalog_needs_sync(catalog: &Catalog, game: GameVersion) -> bool {
    // Both official tables contain hundreds of entries per game. The offline seed
    // has only a few dozen, including in legacy catalog files.
    const MIN_OFFICIAL_ENTRIES: usize = 100;
    catalog
        .items
        .iter()
        .filter(|item| item.game == game)
        .take(MIN_OFFICIAL_ENTRIES)
        .count()
        < MIN_OFFICIAL_ENTRIES
        || catalog
            .stats
            .iter()
            .filter(|stat| stat.game == game)
            .take(MIN_OFFICIAL_ENTRIES)
            .count()
            < MIN_OFFICIAL_ENTRIES
}

fn start_catalog_fetcher(
    service: &CoreService,
    initial_game: GameVersion,
    replies: Weak<mpsc::Sender<Job>>,
    mut fetch: CatalogFetch,
) -> io::Result<(mpsc::Sender<GameVersion>, Vec<GameVersion>)> {
    let (sender, requests) = mpsc::channel();
    let client = TradeClient::new(Arc::new(UreqTransport::default()), service.dictionary().0);
    std::thread::Builder::new()
        .name("faustx-catalog".into())
        .spawn(move || {
            for game in requests {
                if replies.strong_count() == 0 {
                    break;
                }
                let result = fetch(&client, game);
                let Some(sender) = replies.upgrade() else {
                    break;
                };
                if sender.send(Job::CatalogFetched(game, result)).is_err() {
                    break;
                }
            }
        })?;
    let other = match initial_game {
        GameVersion::Poe1 => GameVersion::Poe2,
        GameVersion::Poe2 => GameVersion::Poe1,
    };
    let syncing = [initial_game, other]
        .into_iter()
        .filter(|&game| catalog_needs_sync(service.catalog(), game) && sender.send(game).is_ok())
        .collect();
    Ok((sender, syncing))
}

fn finish_catalog_sync(
    service: &mut CoreService,
    directory: Option<&Path>,
    game: GameVersion,
    fetched: Result<OfficialTradeData, TradeClientError>,
) -> Event {
    match fetched.and_then(|data| service.merge_official_trade_data(data)) {
        Ok(report) => {
            let warning = directory.and_then(|path| {
                fs::create_dir_all(path)
                    .and_then(|()| service.save_catalog(&path.join("catalog.json")))
                    .err()
                    .map(|error| error.to_string())
            });
            Event::CatalogSynced(game, service.dictionary(), report, warning)
        }
        Err(error) => Event::CatalogSyncFailed(game, error.into()),
    }
}

fn start_league_fetcher(
    catalog: Arc<Catalog>,
    events: UnboundedSender<Event>,
    mut fetch: impl FnMut(&TradeClient, GameVersion) -> Result<Vec<String>, TradeClientError>
    + Send
    + 'static,
) {
    drop(
        std::thread::Builder::new()
            .name("faustx-leagues".into())
            .spawn(move || {
                // Startup discovery uses a separate rate-limited client so it
                // cannot hold the foreground client's request lock.
                let client = TradeClient::new(Arc::new(UreqTransport::default()), catalog);
                for game in [GameVersion::Poe1, GameVersion::Poe2] {
                    if events.is_closed() {
                        break;
                    }
                    if let Ok(leagues) = fetch(&client, game)
                        && !leagues.is_empty()
                        && events
                            .unbounded_send(Event::LeaguesSynced(game, leagues))
                            .is_err()
                    {
                        break;
                    }
                }
            }),
    );
}

fn fetch_leagues(client: &TradeClient, game: GameVersion) -> Result<Vec<String>, TradeClientError> {
    Ok(client
        .fetch_leagues(game)?
        .into_iter()
        .map(|league| league.id)
        .collect())
}

fn load_local<E: std::fmt::Display>(
    directory: &Path,
    file: &str,
    warnings: &mut Vec<String>,
    load: impl FnOnce(PathBuf) -> Result<(), E>,
) {
    let path = directory.join(file);
    let error = match path.try_exists() {
        Ok(false) => None,
        Ok(true) => load(path).err().map(|error| error.to_string()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(error) = error {
        warnings.push(format!("{file} · {error}"));
    }
}

fn load_catalog(directory: &Path, warnings: &mut Vec<String>) -> Option<Catalog> {
    let result = match File::open(directory.join("catalog.json")) {
        Ok(file) => Catalog::read_json(io::BufReader::new(file)).map_err(io::Error::from),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => Err(error),
    };
    result
        .map(|mut catalog| {
            catalog.refresh_builtin_pseudos();
            catalog
        })
        .map_err(|error| warnings.push(format!("catalog.json · {error}")))
        .ok()
}

fn execute(
    job: Job,
    directory: Option<&Path>,
    service: &mut CoreService,
    workflow: &mut WorkflowWorker,
) -> Result<Output, JobError> {
    match job {
        Job::Leagues(game) => Ok(Output::Leagues(
            game,
            service
                .fetch_leagues(game)?
                .into_iter()
                .map(|league| league.id)
                .collect(),
        )),
        Job::Prices(search, locale) => prices(service, directory, search, locale),
        Job::FetchMorePrices {
            game,
            search_id,
            ids,
            locale,
        } => {
            let listings = service.fetch_more_prices(game, &search_id, &ids, locale)?;
            Ok(Output::MorePrices {
                search_id,
                listings,
                consumed: ids.len().min(LISTINGS_PER_FETCH),
            })
        }
        Job::ReferencePrice(market, item) => {
            if service.exchange_snapshot(&market).is_none()
                && let Ok(now_unix_secs) = now()
            {
                drop(service.load_cached_exchange(&SyncExchangeRequest {
                    market: market.clone(),
                    now_unix_secs,
                    hours: TREND_HOURS,
                }));
            }
            let price = if item.rarity == faustx_core::ItemRarity::Currency {
                service.resolve_currency_appraisal(&market, &item)
            } else {
                service.resolve_reference_price(&market, ReferenceTarget::Item(&item), false)
            };
            Ok(Output::ReferencePrice(price))
        }
        Job::LookupSearch(hit, league, locale) => {
            let search = lookup_search(service, &hit, league, locale)?;
            prices(service, directory, search, locale)
        }
        Job::LookupSave(hit, league, locale, folder) => {
            let search = lookup_search(service, &hit, league, locale)?;
            saved(service, directory, SavedAction::Add(search, folder))
        }
        Job::Catalog(_) | Job::CatalogFetched(..) | Job::ActiveLeagues(_) => {
            Err(JobError::Detail("Unexpected background job".into()))
        }
        Job::Exchange(market) => {
            let snapshot = service
                .sync_exchange(&SyncExchangeRequest {
                    market: market.clone(),
                    now_unix_secs: now()?,
                    hours: TREND_HOURS,
                })
                .map_err(|error| detail(&error))?;
            Ok(Output::Exchange(market, snapshot.clone()))
        }
        Job::Convert(request) => service
            .convert_currency(&request)
            .map(Output::Convert)
            .map_err(|error| detail(&error)),
        Job::Saved(action) => {
            let output = saved(service, directory, action)?;
            if let Output::Saved {
                store, edited_id, ..
            } = &output
            {
                workflow.reconcile(store, edited_id.as_deref());
            }
            Ok(output)
        }
        Job::History(action) => edit_history(service, directory, action),
        Job::Rates(action) => edit_rates(service, directory, action),
        Job::Workflow(job) => workflow.execute(job, service).map(Output::Workflow),
    }
}

fn now() -> Result<u64, JobError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .map_err(|error| detail(&error))
}

fn lookup_search(
    service: &CoreService,
    hit: &LookupHit,
    league: String,
    locale: Locale,
) -> Result<Search, JobError> {
    let query = service
        .query_from_lookup_hit(hit)
        .ok_or_else(|| JobError::Detail("Lookup entry has no Trade selector".into()))?;
    let title = hit.text.get(locale);
    let title = if title.trim().is_empty() {
        &hit.text.en
    } else {
        title
    };
    Ok(Search {
        query,
        league,
        title: title.to_owned(),
    })
}

fn prices(
    service: &mut CoreService,
    directory: Option<&Path>,
    search: Search,
    locale: Locale,
) -> Result<Output, JobError> {
    let prices = service.search_prices(&PriceCheckRequest {
        query: search.query.clone(),
        league: search.league.clone(),
        result_locale: locale,
        max_fetch: 10,
        bypass_cache: false,
    })?;
    let history_warning =
        directory.and_then(|directory| record_search(service, directory, &search, &prices).err());
    Ok(Output::Prices(Box::new(PricesOutput {
        search,
        prices,
        history: history(service),
        history_warning,
    })))
}

fn record_search(
    service: &mut CoreService,
    directory: &Path,
    search: &Search,
    prices: &PriceCheckResult,
) -> Result<(), String> {
    fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let path = directory.join(HISTORY_FILE);
    let searched_at_unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let currencies = prices
        .summary
        .by_currency
        .iter()
        .map(|(currency, stats)| {
            format!(
                "{currency} × {} (min {} / med {})",
                stats.count, stats.minimum, stats.median
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let entry = SearchHistoryEntry {
        id: String::new(),
        title: search.title.clone(),
        game: search.query.game,
        league: search.league.clone(),
        query: search.query.clone(),
        pinned: false,
        searched_at_unix_secs,
        total_matches: prices
            .total
            .or_else(|| u64::try_from(prices.summary.count).ok()),
        summary_label: Some(if currencies.is_empty() {
            "0".to_owned()
        } else {
            format!("{} · {currencies}", prices.summary.count)
        }),
        official_trade_url: Some(prices.official_trade_url.clone()),
    };
    service
        .edit_search_history(path, |service| service.record_search(entry).map(|_| ()))
        .map_err(|error| error.to_string())
}

fn history(service: &CoreService) -> Vec<SearchHistoryEntry> {
    service
        .list_history(&HistoryFilter::default())
        .into_iter()
        .cloned()
        .collect()
}

fn edit_history(
    service: &mut CoreService,
    directory: Option<&Path>,
    action: HistoryAction,
) -> Result<Output, JobError> {
    let path = data_path(directory, HISTORY_FILE)?;
    service
        .edit_search_history(path, |service| match action {
            HistoryAction::Pin(id) => service.toggle_history_pin(&id).map(|_| ()),
            HistoryAction::Delete(id) => service.remove_history_entry(&id).map(|_| ()),
            HistoryAction::ClearUnpinned => {
                service.clear_unpinned_history();
                Ok(())
            }
        })
        .map_err(|error| detail(&error))?;
    Ok(Output::History(history(service)))
}

fn data_path(directory: Option<&Path>, file: &str) -> Result<PathBuf, JobError> {
    let directory = directory.ok_or_else(|| JobError::Detail("No data directory".into()))?;
    fs::create_dir_all(directory).map_err(|error| detail(&error))?;
    Ok(directory.join(file))
}

fn saved(
    service: &mut CoreService,
    directory: Option<&Path>,
    action: SavedAction,
) -> Result<Output, JobError> {
    if let SavedAction::Export(folder) = action {
        if let Some(directory) = directory {
            service
                .reload_saved_trades(directory.join(SAVED_FILE))
                .map_err(|error| detail(&error))?;
        }
        let json = match folder {
            Some(folder) => service.export_folder_json(&folder),
            None => service.export_all_json(),
        };
        let json = json.map_err(|error| detail(&error))?;
        return Ok(Output::Export(
            faustx_win32::write_clipboard_text(&json).map_err(|error| error.to_string()),
        ));
    }
    let path = data_path(directory, SAVED_FILE)?;
    let (imported, edited_id) = service
        .edit_saved_trades(&path, |store| edit_saved(store, action))
        .map_err(|error| detail(&error))?;
    Ok(Output::Saved {
        store: service.saved_trades().clone(),
        imported,
        edited_id,
    })
}

fn edit_saved(
    store: &mut SavedTradeStore,
    action: SavedAction,
) -> Result<(Option<ImportSummary>, Option<String>), SavedTradeError> {
    match action {
        SavedAction::CreateFolder(title) => {
            drop(store.create_folder(title)?);
        }
        SavedAction::DeleteFolder(id) => {
            drop(store.delete_folder(&id)?);
        }
        SavedAction::Add(search, folder) => {
            let folder = match folder {
                Some(folder) => folder,
                None => default_folder(store)?,
            };
            drop(store.add_bookmark(&folder, new_bookmark(search))?);
        }
        SavedAction::ImportOfficial(search, folder) => {
            drop(store.add_to_folder(
                folder.as_deref(),
                faustx_core::trade_import::IMPORTED_FOLDER_TITLE,
                new_bookmark(search),
            )?);
        }
        SavedAction::Edit(id, patch) => {
            store.update_bookmark(&id, patch)?;
            return Ok((None, Some(id)));
        }
        SavedAction::Delete(id) => {
            drop(store.delete_bookmark(&id)?);
        }
        SavedAction::Import(json) => return Ok((Some(store.import_json_merge(&json)?), None)),
        SavedAction::Export(_) => {}
    }
    Ok((None, None))
}

fn new_bookmark(search: Search) -> SavedTradeBookmark {
    SavedTradeBookmark {
        id: String::new(),
        title: search.title,
        game: search.query.game,
        league: search.league,
        query: search.query,
        tags: Vec::new(),
        note: String::new(),
        target_price_note: String::new(),
        follow_active_league: false,
        target_price: None,
        alert_only_under_target: false,
    }
}

fn default_folder(store: &mut SavedTradeStore) -> Result<String, SavedTradeError> {
    const TITLE: &str = "Faustx Price Check";
    if let Some(folder) = store
        .folders
        .iter()
        .find(|folder| folder.id == "faustx-price-check" || folder.title == TITLE)
    {
        Ok(folder.id.clone())
    } else {
        store.create_folder(TITLE)
    }
}

fn edit_rates(
    service: &mut CoreService,
    directory: Option<&Path>,
    action: RateAction,
) -> Result<Output, JobError> {
    let path = data_path(directory, RATES_FILE)?;
    let market = match action {
        RateAction::Set(mut entry) => {
            let market = MarketScope {
                game: entry.game,
                league: entry.league.clone(),
            };
            entry.currency_id = resolve_rate_currency(service, &market, &entry.currency_id)?;
            if entry.currency_id == base_metadata(entry.game) {
                return Err(JobError::Detail(
                    "The base currency always has a rate of 1".into(),
                ));
            }
            service
                .edit_custom_rates(path, |service| service.set_custom_rate(entry))
                .map_err(|error| detail(&error))?;
            market
        }
        RateAction::Remove(request) => {
            service
                .edit_custom_rates(path, |service| {
                    drop(service.remove_custom_rate(&request));
                    Ok(())
                })
                .map_err(|error| detail(&error))?;
            request.market
        }
    };
    Ok(Output::Rates(market, service.custom_rates().clone()))
}

fn resolve_rate_currency(
    service: &CoreService,
    market: &MarketScope,
    input: &str,
) -> Result<String, JobError> {
    let normalized = normalize(input);
    let currencies = service
        .catalog()
        .currencies
        .iter()
        .filter(|entry| entry.game == market.game);
    let direct = currencies.clone().find(|entry| {
        normalize(&entry.id) == normalized
            || (!entry.metadata_id.is_empty() && normalize(&entry.metadata_id) == normalized)
    });
    if let Some(entry) = direct {
        return Ok(if entry.metadata_id.is_empty() {
            &entry.id
        } else {
            &entry.metadata_id
        }
        .clone());
    }
    if let Some(id) = service.exchange_snapshot(market).and_then(|snapshot| {
        snapshot
            .quotes
            .keys()
            .find(|id| normalize(id) == normalized)
    }) {
        return Ok(id.clone());
    }
    let hits = service.lookup_cross_locale(&LookupRequest {
        query: input.to_owned(),
        game: Some(market.game),
        kind: Some(LookupKind::Currency),
        limit: Some(usize::MAX),
    });
    let mut exact = hits.iter().filter(|hit| hit.score == 100);
    if let Some(hit) = exact.next()
        && exact.all(|other| other.id == hit.id)
        && let Some(entry) = currencies.into_iter().find(|entry| entry.id == hit.id)
    {
        return Ok(if entry.metadata_id.is_empty() {
            &entry.id
        } else {
            &entry.metadata_id
        }
        .clone());
    }
    Err(JobError::Detail(
        "Enter an exact currency name or ID".into(),
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use super::*;
    use faustx_core::{
        http::{HttpError, HttpResponse, HttpTransport},
        trade_client::PriceSummary,
    };
    use futures::{StreamExt, executor::block_on};

    struct CatalogFixture;

    impl HttpTransport for CatalogFixture {
        fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
            let body = if url.ends_with("/items") {
                if url.contains("/trade2/") {
                    r#"{"result":[{"id":"armour","entries":[{"type":"Poe2 Test Garb"}]}]}"#
                } else {
                    r#"{"result":[{"id":"armour","entries":[{"type":"Poe1 Test Garb"}]}]}"#
                }
            } else {
                r#"{"result":[]}"#
            };
            Ok(HttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body: body.into(),
            })
        }

        fn post_json(&self, _: &str, _: &serde_json::Value) -> Result<HttpResponse, HttpError> {
            Err(HttpError::Transport("Unexpected POST".into()))
        }
    }

    #[test]
    fn reference_job_uses_an_exchange_snapshot_cached_on_disk() -> Result<(), JobError> {
        use faustx_core::exchange::{DIVINE_METADATA, latest_completed_hour};

        let directory =
            crate::settings::tests::TestDirectory::new().map_err(|error| detail(&error))?;
        let market = MarketScope {
            game: GameVersion::Poe1,
            league: "Standard".into(),
        };
        let base = base_metadata(market.game);
        let payload = serde_json::json!({"markets": [{
            "league": market.league,
            "market_pair": [DIVINE_METADATA, base],
            "volume_traded": { (DIVINE_METADATA): 2, (base): 300 },
            "lowest_ratio": { (DIVINE_METADATA): 1, (base): 150 },
            "highest_ratio": { (DIVINE_METADATA): 1, (base): 150 },
            "lowest_stock": { (DIVINE_METADATA): 5, (base): 5 },
            "highest_stock": { (DIVINE_METADATA): 5, (base): 5 }
        }]});
        let hour = latest_completed_hour(now()?);
        fs::write(
            directory.0.join(format!("poe1-{hour}.json")),
            payload.to_string(),
        )
        .map_err(|error| detail(&error))?;
        let catalog = Catalog::builtin_seed();
        let item = faustx_core::parse_item_text(
            "Rarity: Currency\nChaos Orb",
            &catalog,
            Some(market.game),
        )
        .map_err(|error| detail(&error))?;
        let mut service = CoreService::with_transport(
            catalog,
            Arc::new(CatalogFixture),
            Some(directory.0.clone()),
        );
        assert!(service.exchange_snapshot(&market).is_none());
        let output = execute(
            Job::ReferencePrice(market, Box::new(item)),
            None,
            &mut service,
            &mut WorkflowWorker::new(Settings::default().active_leagues()),
        )?;
        assert!(
            matches!(output, Output::ReferencePrice(Ok(ReferencePriceResult::Quote(price)))
            if price.source == faustx_core::ReferenceSource::OfficialExchange
                && (price.base_amount - 1.0).abs() < 1e-9
                && price.divine_amount.is_some_and(|amount| (amount - 1.0 / 150.0).abs() < 1e-9))
        );
        Ok(())
    }

    #[test]
    fn self_test_worker_never_fetches_catalog_or_leagues() -> io::Result<()> {
        let (calls, observed) = mpsc::channel();
        let catalogs = calls.clone();
        let (jobs, mut events) = start_with_fetchers(
            None,
            GameVersion::Poe1,
            move |_, game| {
                calls
                    .send(game)
                    .map_err(|_| TradeClientError::StateUnavailable)?;
                Ok(Vec::new())
            },
            Box::new(move |_, game| {
                catalogs
                    .send(game)
                    .map_err(|_| TradeClientError::StateUnavailable)?;
                Err(TradeClientError::StateUnavailable)
            }),
        )?;
        jobs.send(Job::Catalog(GameVersion::Poe1))
            .map_err(io::Error::other)?;
        assert!(matches!(
            block_on(events.next()),
            Some(Event::Ready { catalog_syncing, .. }) if catalog_syncing.is_empty()
        ));
        assert!(matches!(
            block_on(events.next()),
            Some(Event::CatalogSyncFailed(GameVersion::Poe1, _))
        ));
        drop(jobs);
        assert!(block_on(events.next()).is_none());
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        Ok(())
    }

    #[test]
    fn startup_catalog_merges_both_games_without_blocking_foreground_jobs() -> io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let (started, fetching) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let (release_leagues, wait_leagues) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        let fixture = TradeClient::new(Arc::new(CatalogFixture), Arc::new(Catalog::builtin_seed()));
        let (jobs, mut events) = start_with_fetchers(
            Some(directory.0.clone()),
            GameVersion::Poe2,
            move |_, game| {
                if game == GameVersion::Poe1 {
                    wait_leagues
                        .recv()
                        .map_err(|_| TradeClientError::StateUnavailable)?;
                    return Ok(Vec::new());
                }
                Ok(vec!["Dawn".into()])
            },
            Box::new(move |_, game| {
                started
                    .send(game)
                    .map_err(|_| TradeClientError::StateUnavailable)?;
                if game == GameVersion::Poe2 {
                    wait.recv()
                        .map_err(|_| TradeClientError::StateUnavailable)?;
                }
                fixture.fetch_official_trade_data(game)
            }),
        )?;
        let (relay, updates) = mpsc::channel();
        let _relay_thread = std::thread::spawn(move || {
            block_on(async {
                while let Some(event) = events.next().await {
                    if relay.send(event).is_err() {
                        break;
                    }
                }
            });
        });
        assert!(matches!(
            updates.recv_timeout(timeout),
            Ok(Event::Ready { catalog_syncing, .. }) if catalog_syncing == [GameVersion::Poe2, GameVersion::Poe1]
        ));
        assert_eq!(
            fetching.recv_timeout(timeout).map_err(io::Error::other)?,
            GameVersion::Poe2
        );
        jobs.send(Job::Catalog(GameVersion::Poe2))
            .map_err(io::Error::other)?;
        jobs.send(Job::Saved(SavedAction::CreateFolder("Independent".into())))
            .map_err(io::Error::other)?;
        assert!(matches!(
            updates.recv_timeout(timeout),
            Ok(Event::Complete(Ok(Output::Saved { .. })))
        ));
        release.send(()).map_err(io::Error::other)?;
        assert!(matches!(
            updates.recv_timeout(timeout),
            Ok(Event::CatalogSynced(GameVersion::Poe2, _, _, None))
        ));
        assert_eq!(
            fetching.recv_timeout(timeout).map_err(io::Error::other)?,
            GameVersion::Poe1
        );
        let Ok(Event::CatalogSynced(GameVersion::Poe1, (catalog, _), _, None)) =
            updates.recv_timeout(timeout)
        else {
            return Err(io::Error::other("Missing PoE1 catalog result"));
        };
        for (game, name) in [
            (GameVersion::Poe1, "Poe1 Test Garb"),
            (GameVersion::Poe2, "Poe2 Test Garb"),
        ] {
            assert!(
                catalog
                    .items
                    .iter()
                    .any(|item| item.game == game && item.name.en == name)
            );
        }
        assert_eq!(
            *catalog,
            Catalog::read_json(io::BufReader::new(File::open(
                directory.0.join("catalog.json")
            )?))?
        );
        release_leagues.send(()).map_err(io::Error::other)?;
        assert!(matches!(
            updates.recv_timeout(timeout),
            Ok(Event::LeaguesSynced(GameVersion::Poe2, leagues)) if leagues == ["Dawn"]
        ));
        drop(jobs);
        assert_eq!(
            fetching.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        Ok(())
    }

    #[test]
    fn records_searches_and_rolls_back_failed_pin_and_rate_writes() {
        let directory = std::env::temp_dir().join(format!(
            "faustx-worker-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut service = CoreService::default();
        let hit = service
            .lookup_cross_locale(&LookupRequest {
                query: "神のオーブ".into(),
                game: Some(GameVersion::Poe1),
                kind: Some(LookupKind::Currency),
                limit: Some(1),
            })
            .remove(0);
        let search = lookup_search(&service, &hit, "Standard".into(), Locale::Ja).unwrap();
        let prices = PriceCheckResult {
            search_id: "test".into(),
            remaining_ids: Vec::new(),
            total: Some(12),
            listings: Vec::new(),
            summary: PriceSummary {
                count: 0,
                by_currency: BTreeMap::new(),
            },
            official_trade_url: "https://www.pathofexile.com/trade/search/Standard/test".into(),
        };
        record_search(&mut service, &directory, &search, &prices).unwrap();
        let history_path = directory.join(HISTORY_FILE);
        let mut reopened = CoreService::default();
        reopened.load_search_history(&history_path).unwrap();
        let entries = history(&reopened);
        assert_eq!(entries[0].title, "神のオーブ");
        assert_eq!(entries[0].total_matches, Some(12));
        assert_eq!(
            entries[0].official_trade_url.as_deref(),
            Some(prices.official_trade_url.as_str())
        );

        let id = entries[0].id.clone();
        fs::remove_file(&history_path).unwrap();
        fs::create_dir(&history_path).unwrap();
        assert!(edit_history(&mut service, Some(&directory), HistoryAction::Pin(id)).is_err());
        assert!(!history(&service)[0].pinned);

        let rates_path = directory.join(RATES_FILE);
        fs::create_dir(&rates_path).unwrap();
        let market = MarketScope {
            game: GameVersion::Poe1,
            league: "Standard".into(),
        };
        let rate = CustomRateEntry {
            game: market.game,
            league: market.league.clone(),
            currency_id: "Divine Orb".into(),
            base_amount: 130.0,
            note: "test".into(),
        };
        assert!(
            edit_rates(
                &mut service,
                Some(&directory),
                RateAction::Set(rate.clone())
            )
            .is_err()
        );
        assert!(service.list_custom_rates(&market).is_empty());
        fs::remove_dir(&rates_path).unwrap();
        edit_rates(&mut service, Some(&directory), RateAction::Set(rate)).unwrap();
        reopened.load_custom_rates(&rates_path).unwrap();
        assert_eq!(
            reopened.list_custom_rates(&market)[0].currency_id,
            faustx_core::exchange::DIVINE_METADATA
        );

        fs::remove_file(rates_path).unwrap();
        fs::remove_dir(history_path).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
