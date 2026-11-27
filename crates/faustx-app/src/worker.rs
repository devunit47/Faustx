pub mod workflow;

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

use faustx_core::{
    BookmarkPatch, ConvertCurrencyRequest, CoreService, CustomRateEntry, CustomRateStore,
    GameVersion, HistoryFilter, ImportSummary, MarketCurrency, MarketScope, ParsedItem,
    PriceCheckRequest, ReferenceError, ReferencePrice, ReferenceTarget, SavedTradeBookmark,
    SavedTradeError, SavedTradeStore, SearchHistoryEntry, SyncExchangeRequest, TradeQuery,
    exchange::{CurrencyConversion, ExchangeSnapshot, base_metadata},
    http::UreqTransport,
    service::LookupHit,
    trade_client::{PriceCheckResult, TradeClient, TradeClientError},
};
use faustx_data::{
    Catalog, CrossLocaleIndex, ImportReport, Locale, LookupKind, LookupRequest, normalize,
};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use workflow::{WorkflowJob, WorkflowUpdate, WorkflowWorker};

pub type Dictionary = (Arc<Catalog>, Arc<CrossLocaleIndex>);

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
    ReferencePrice(MarketScope, Box<ParsedItem>),
    Catalog(GameVersion),
    Exchange(MarketScope),
    Convert(ConvertCurrencyRequest),
    LookupSearch(LookupHit, String, Locale),
    LookupSave(LookupHit, String, Locale, Option<String>),
    Saved(SavedAction),
    History(HistoryAction),
    Rates(RateAction),
    Workflow(WorkflowJob),
}

pub enum SavedAction {
    CreateFolder(String),
    DeleteFolder(String),
    Add(Search, Option<String>),
    Edit(String, BookmarkPatch),
    Delete(String),
    Export(Option<String>),
    Import(String),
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
        local: LocalData,
        warnings: Vec<String>,
    },
    Complete(Result<Output, JobError>),
    LeaguesSynced(GameVersion, Vec<String>),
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
    ReferencePrice(Result<ReferencePrice, ReferenceError>),
    Catalog(Dictionary, ImportReport, Option<String>),
    Exchange(MarketScope, ExchangeSnapshot),
    Convert(CurrencyConversion),
    Saved {
        store: SavedTradeStore,
        imported: Option<ImportSummary>,
        edited_id: Option<String>,
    },
    Export(String),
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
) -> io::Result<(mpsc::Sender<Job>, UnboundedReceiver<Event>)> {
    start_with_league_fetch(directory, fetch_leagues)
}

fn start_with_league_fetch(
    directory: Option<PathBuf>,
    fetch: impl FnMut(&TradeClient, GameVersion) -> Result<Vec<String>, TradeClientError>
    + Send
    + 'static,
) -> io::Result<(mpsc::Sender<Job>, UnboundedReceiver<Event>)> {
    let (sender, jobs) = mpsc::channel();
    let (receiver_events, events) = unbounded();
    std::thread::Builder::new()
        .name("faustx-core".into())
        .spawn(move || run(directory.as_deref(), &jobs, &receiver_events, fetch))?;
    Ok((sender, events))
}

fn run(
    directory: Option<&Path>,
    jobs: &mpsc::Receiver<Job>,
    events: &UnboundedSender<Event>,
    mut fetch: impl FnMut(&TradeClient, GameVersion) -> Result<Vec<String>, TradeClientError>
    + Send
    + 'static,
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
        load_local(directory, SAVED_FILE, &mut warnings, |path| {
            service.load_saved_trades(path).map(|_| ())
        });
        load_local(directory, HISTORY_FILE, &mut warnings, |path| {
            service.load_search_history(path)
        });
        load_local(directory, RATES_FILE, &mut warnings, |path| {
            service.load_custom_rates(path)
        });
    }
    if events
        .unbounded_send(Event::Ready {
            dictionary: service.dictionary(),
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
        // TradeClient serializes requests. Keep startup league discovery on its own
        // rate-limited client so it cannot hold the foreground client's request lock.
        let client = TradeClient::new(Arc::new(UreqTransport::default()), service.dictionary().0);
        let events = events.clone();
        drop(
            std::thread::Builder::new()
                .name("faustx-leagues".into())
                .spawn(move || {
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
    let mut workflow = WorkflowWorker::default();
    loop {
        let job = match workflow.next_timeout() {
            Some(timeout) => jobs.recv_timeout(timeout),
            None => jobs
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        let delivery = match job {
            Ok(job) => {
                let result = execute(job, directory, &mut service, &mut workflow);
                if let Err(JobError::RateLimit(seconds)) = &result
                    && let Some(update) = workflow.stop_for_rate_limit(*seconds)
                    && events.unbounded_send(Event::Workflow(update)).is_err()
                {
                    break;
                }
                events.unbounded_send(Event::Complete(result))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let Some(update) = workflow.tick(&mut service) else {
                    continue;
                };
                events.unbounded_send(Event::Workflow(update))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if delivery.is_err() {
            break;
        }
    }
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
        Job::ReferencePrice(market, item) => Ok(Output::ReferencePrice(
            service.resolve_reference_price(&market, ReferenceTarget::Item(&item), false),
        )),
        Job::LookupSearch(hit, league, locale) => {
            let search = lookup_search(service, &hit, league, locale)?;
            prices(service, directory, search, locale)
        }
        Job::LookupSave(hit, league, locale, folder) => {
            let search = lookup_search(service, &hit, league, locale)?;
            saved(service, directory, SavedAction::Add(search, folder))
        }
        Job::Catalog(game) => {
            let report = service.sync_official_catalog(game)?;
            let warning = directory.and_then(|path| {
                fs::create_dir_all(path)
                    .and_then(|()| service.save_catalog(&path.join("catalog.json")))
                    .err()
                    .map(|error| error.to_string())
            });
            Ok(Output::Catalog(service.dictionary(), report, warning))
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
        return json.map(Output::Export).map_err(|error| detail(&error));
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
            drop(store.add_bookmark(
                &folder,
                SavedTradeBookmark {
                    id: String::new(),
                    title: search.title,
                    game: search.query.game,
                    league: search.league,
                    query: search.query,
                    tags: Vec::new(),
                    note: String::new(),
                    target_price_note: String::new(),
                },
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
    use faustx_core::trade_client::PriceSummary;
    use futures::{StreamExt, executor::block_on};

    #[test]
    fn stalled_startup_fetch_does_not_block_foreground_jobs() -> io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let (started, fetching) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        let (jobs, mut events) =
            start_with_league_fetch(Some(directory.0.clone()), move |_, game| {
                if game == GameVersion::Poe1 {
                    started
                        .send(())
                        .map_err(|_| TradeClientError::StateUnavailable)?;
                    wait.recv()
                        .map_err(|_| TradeClientError::StateUnavailable)?;
                    return Err(TradeClientError::StateUnavailable);
                }
                Ok(vec!["Dawn".into()])
            })?;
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
            Ok(Event::Ready { .. })
        ));
        fetching.recv_timeout(timeout).map_err(io::Error::other)?;
        jobs.send(Job::Saved(SavedAction::CreateFolder("Independent".into())))
            .map_err(io::Error::other)?;
        assert!(matches!(
            updates.recv_timeout(timeout),
            Ok(Event::Complete(Ok(Output::Saved { .. })))
        ));
        release.send(()).map_err(io::Error::other)?;
        assert!(matches!(
            updates.recv_timeout(timeout),
            Ok(Event::LeaguesSynced(GameVersion::Poe2, leagues)) if leagues == ["Dawn"]
        ));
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
