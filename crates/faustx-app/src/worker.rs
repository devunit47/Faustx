pub mod workflow;

use std::{
    collections::{BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Weak, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    diagnostics,
    settings::{ActiveLeagues, Settings},
};
use faustx_core::{
    BookmarkPatch, CoreService, GameSavedTrades, GameVersion, HistoryFilter, ImportSummary,
    LEGACY_SAVED_TRADES_FILE, MarketCurrency, MarketScope, ParsedItem, PriceCheckRequest,
    ReferenceError, ReferencePrice, ReferencePriceResult, ReferenceTarget, SavedAppraisal,
    SavedTradeBookmark, SavedTradeError, SavedTradeStore, SearchHistoryEntry, SyncExchangeRequest,
    TradeQuery,
    exchange::PriceTrend,
    http::UreqTransport,
    live_search::BookmarkKey,
    service::LookupHit,
    trade_client::{
        GggRateLimits, LISTINGS_PER_FETCH, OfficialTradeData, PriceCheckResult, PriceListing,
        TradeClient, TradeClientError,
    },
};
use faustx_data::{CatalogSource, CatalogView, CompiledCatalog, ImportReport, Locale};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use workflow::{LiveResponse, LiveUpdate, WorkflowJob, WorkflowUpdate, WorkflowWorker};

pub type Dictionary = Arc<CompiledCatalog>;
pub type Jobs = Arc<mpsc::Sender<Job>>;
type CatalogFetch =
    Box<dyn FnMut(&TradeClient, GameVersion) -> Result<OfficialTradeData, TradeClientError> + Send>;

pub const HISTORY_FILE: &str = "search-history.json";
pub const TREND_HOURS: u8 = 24;

#[derive(Clone)]
pub struct Search {
    pub query: TradeQuery,
    pub league: String,
    pub title: String,
    pub appraisal: Option<SavedAppraisal>,
}

impl Search {
    pub fn is_saved(&self, store: &SavedTradeStore, catalog: &dyn CatalogView) -> bool {
        let payload = self.query.to_official_payload(catalog);
        store
            .folders
            .iter()
            .flat_map(|folder| &folder.bookmarks)
            .any(|bookmark| {
                bookmark.game == self.query.game
                    && bookmark.query.raw_official_payload.as_ref().map_or_else(
                        || bookmark.query.to_official_payload(catalog)["query"] == payload["query"],
                        |saved| saved["query"] == payload["query"],
                    )
            })
    }
}

pub enum Job {
    Leagues(GameVersion),
    Prices(Search, Locale, u64),
    FetchMorePrices {
        request_id: u64,
        game: GameVersion,
        search_id: String,
        ids: Vec<String>,
        locale: Locale,
    },
    ReferencePrice {
        market: MarketScope,
        item: Box<ParsedItem>,
        force_refresh: bool,
    },
    Catalog(GameVersion),
    CatalogFetched(GameVersion, Result<OfficialTradeData, TradeClientError>),
    TradeRateLimited(u64),
    TradeResponse(Option<u64>, Result<Output, JobError>),
    LiveResponse(LiveResponse),
    WatchedRates {
        market: MarketScope,
        currency_ids: BTreeSet<String>,
        force_sync: bool,
    },
    LookupSave(LookupHit, String, Locale, Option<String>),
    Saved(SavedAction),
    History(HistoryAction),
    Workflow(WorkflowJob),
    ActiveLeagues(ActiveLeagues),
}

impl Job {
    pub fn trade_request_id(&self) -> Option<u64> {
        match self {
            Self::Prices(_, _, id) | Self::FetchMorePrices { request_id: id, .. } => Some(*id),
            _ => None,
        }
    }
}

pub enum SavedAction {
    CreateFolder(GameVersion, String),
    DeleteFolder(GameVersion, String),
    Add(Search, Option<String>),
    Edit(GameVersion, String, BookmarkPatch),
    Delete(GameVersion, String),
    Export(GameVersion, Option<String>),
    Import(GameVersion, String),
    ImportOfficial(Search, OfficialImport),
}

#[derive(Clone, Copy, Default)]
pub struct SavedImportSummary {
    pub poe1: ImportSummary,
    pub poe2: ImportSummary,
}

impl SavedImportSummary {
    fn for_game(game: GameVersion, summary: ImportSummary) -> Self {
        match game {
            GameVersion::Poe1 => Self {
                poe1: summary,
                ..Self::default()
            },
            GameVersion::Poe2 => Self {
                poe2: summary,
                ..Self::default()
            },
        }
    }
}

pub enum OfficialImport {
    Manual(Option<String>),
    Clipboard,
}

pub enum HistoryAction {
    Pin(String),
    Delete(String),
    ClearUnpinned,
}

#[derive(Default)]
pub struct LocalData {
    pub saved: GameSavedTrades,
    pub history: Vec<SearchHistoryEntry>,
}

pub enum Event {
    Ready {
        dictionary: Dictionary,
        catalog_file_modified_at: Option<u64>,
        catalog_syncing: Vec<GameVersion>,
        local: LocalData,
        warnings: Vec<String>,
    },
    Complete(Result<Output, JobError>),
    TradeComplete(u64, Result<Output, JobError>),
    LeaguesSynced(GameVersion, Vec<String>),
    CatalogSynced(GameVersion, Dictionary, ImportReport, Option<String>),
    CatalogSyncFailed(GameVersion, JobError),
    Workflow(WorkflowUpdate),
    LiveWorkflow(LiveUpdate),
}

impl Event {
    fn complete(trade_request_id: Option<u64>, result: Result<Output, JobError>) -> Self {
        match trade_request_id {
            Some(id) => Self::TradeComplete(id, result),
            None => Self::Complete(result),
        }
    }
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
    WatchedRates(WatchedRatesOutput),
    Saved {
        saved: GameSavedTrades,
        imported: Option<SavedImportSummary>,
        edited: Option<BookmarkKey>,
        saved_game: Option<GameVersion>,
    },
    Export(Result<(), String>),
    History(Vec<SearchHistoryEntry>),
    Workflow(WorkflowUpdate),
}

pub struct WatchedRatesOutput {
    pub market: MarketScope,
    pub prices: HashMap<String, ReferencePrice>,
    pub trends: HashMap<String, PriceTrend>,
    pub latest_hour: Option<u64>,
    pub observed_leagues: BTreeSet<String>,
}

#[derive(Debug)]
pub enum JobError {
    RateLimit(u64),
    Detail(String),
}

impl From<TradeClientError> for JobError {
    fn from(error: TradeClientError) -> Self {
        match error {
            TradeClientError::RateLimited { retry_after } => Self::RateLimit(
                retry_after
                    .as_secs()
                    .saturating_add(u64::from(retry_after.subsec_nanos() != 0)),
            ),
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

fn create_service(directory: Option<&Path>, warnings: &mut Vec<String>) -> CoreService {
    let catalog = directory.and_then(|directory| {
        CompiledCatalog::load_or_build_with_source(directory)
            .map_err(|error| {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!("catalog cache load failed: {}", error.kind());
                }
                warnings.push(format!("catalog.bin · {error}"));
            })
            .ok()
    });
    if matches!(catalog, Some((_, CatalogSource::Cache))) {
        diagnostics::catalog_loaded("cache", directory.and_then(catalog_file_modified_at));
    } else {
        diagnostics::catalog_loaded("bundled", None);
    }
    let transport = Arc::new(UreqTransport::default());
    let exchange_cache = directory.map(|path| path.join("exchange-cache"));
    let mut service = match catalog {
        Some((catalog, _)) => {
            CoreService::with_compiled_catalog(catalog, transport, exchange_cache)
        }
        None => CoreService::with_transport(
            faustx_data::Catalog::builtin_seed(),
            transport,
            exchange_cache,
        ),
    }
    .with_ggg_rate_limits(GggRateLimits::process())
    .with_poe_ninja_cache_directory(directory.map(|path| path.join("poe-ninja-cache")));
    if let Some(directory) = directory {
        load_local_stores(&mut service, directory, warnings);
    }
    service
}

fn catalog_file_modified_at(directory: &Path) -> Option<u64> {
    ["catalog.json", "catalog.bin"]
        .into_iter()
        .find_map(|file| {
            let modified = fs::metadata(directory.join(file)).ok()?.modified().ok()?;
            Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs())
        })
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
    let mut service = create_service(directory, &mut warnings);
    let catalog_jobs = directory.and_then(|_| {
        start_catalog_fetcher(&service, initial_game, replies.clone(), fetch_catalog)
            .map_err(|error| warnings.push(format!("catalog.json · {error}")))
            .ok()
    });
    let (catalog_jobs, catalog_syncing) = catalog_jobs
        .map(|(sender, syncing)| (Some(sender), syncing))
        .unwrap_or_default();
    if events
        .unbounded_send(Event::Ready {
            dictionary: service.dictionary(),
            catalog_file_modified_at: directory.and_then(catalog_file_modified_at),
            catalog_syncing: catalog_syncing.clone(),
            local: LocalData {
                saved: service.game_saved_trades().clone(),
                history: history(&service),
            },
            warnings,
        })
        .is_err()
    {
        return;
    }
    let settings = Settings::load(directory).0;
    if directory.is_some() {
        start_league_fetcher(events.clone(), &settings, fetch, replies.clone());
    }
    let workflow = WorkflowWorker::new(settings.active_leagues());
    set_selected_exchange_leagues(&mut service, &workflow.active_leagues);
    run_jobs(
        directory,
        (jobs, events, replies),
        service,
        workflow,
        (catalog_jobs, catalog_syncing),
    );
}

fn run_jobs(
    directory: Option<&Path>,
    (jobs, events, replies): (
        &mpsc::Receiver<Job>,
        &UnboundedSender<Event>,
        Weak<mpsc::Sender<Job>>,
    ),
    mut service: CoreService,
    mut workflow: WorkflowWorker,
    (catalog_jobs, mut catalog_syncing): (Option<mpsc::Sender<GameVersion>>, Vec<GameVersion>),
) {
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
                let event = finish_catalog_sync(&mut service, directory, game, fetched);
                if let Event::CatalogSyncFailed(_, error) = &event
                    && !forward_trade_rate_limit(events, &mut workflow, error)
                {
                    break;
                }
                events.unbounded_send(event).is_ok()
            }
            Ok(Job::TradeRateLimited(seconds)) => events
                .unbounded_send(Event::Workflow(workflow.stop_for_rate_limit(seconds)))
                .is_ok(),
            Ok(Job::ActiveLeagues(leagues)) => {
                set_selected_exchange_leagues(&mut service, &leagues);
                workflow.active_leagues = leagues;
                continue;
            }
            Ok(Job::Workflow(job)) if job.is_live_stop() => {
                drop(workflow.execute(job, &mut service));
                events
                    .unbounded_send(Event::Workflow(workflow.live_stopped()))
                    .is_ok()
            }
            Ok(Job::LiveResponse(response)) => workflow
                .finish_live(&mut service, response)
                .is_none_or(|update| events.unbounded_send(Event::LiveWorkflow(update)).is_ok()),
            Ok(job @ (Job::Prices(..) | Job::FetchMorePrices { .. } | Job::Leagues(_))) => {
                spawn_trade(job, service.trade_client(), replies.clone(), events)
            }
            Ok(Job::TradeResponse(id, mut result)) => {
                if let Ok(Output::Prices(output)) = &mut result {
                    output.history_warning = directory.and_then(|directory| {
                        record_search(&mut service, directory, &output.search, &output.prices).err()
                    });
                    output.history = history(&service);
                }
                deliver_result(events, &mut workflow, id, result)
            }
            Ok(job) => {
                let result = execute(job, directory, &mut service, &mut workflow);
                deliver_result(events, &mut workflow, None, result)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                workflow
                    .poll_log()
                    .is_none_or(|update| events.unbounded_send(Event::Workflow(update)).is_ok())
                    && workflow
                        .start_live(&service, &replies)
                        .is_none_or(|update| {
                            events.unbounded_send(Event::LiveWorkflow(update)).is_ok()
                        })
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if !delivered {
            break;
        }
    }
}

fn spawn_trade(
    job: Job,
    trade: TradeClient,
    replies: Weak<mpsc::Sender<Job>>,
    events: &UnboundedSender<Event>,
) -> bool {
    let id = job.trade_request_id();
    let spawned = std::thread::Builder::new()
        .name("faustx-trade".into())
        .spawn(move || {
            let result = request_trade(&trade, job);
            if let Some(replies) = replies.upgrade() {
                drop(replies.send(Job::TradeResponse(id, result)));
            }
        });
    spawned.is_ok()
        || events
            .unbounded_send(Event::complete(
                id,
                Err(JobError::Detail("Trade worker unavailable".into())),
            ))
            .is_ok()
}

fn deliver_result(
    events: &UnboundedSender<Event>,
    workflow: &mut WorkflowWorker,
    id: Option<u64>,
    result: Result<Output, JobError>,
) -> bool {
    result
        .as_ref()
        .err()
        .is_none_or(|error| forward_trade_rate_limit(events, workflow, error))
        && events.unbounded_send(Event::complete(id, result)).is_ok()
}

fn forward_trade_rate_limit(
    events: &UnboundedSender<Event>,
    workflow: &mut WorkflowWorker,
    error: &JobError,
) -> bool {
    match error {
        JobError::RateLimit(seconds) => events
            .unbounded_send(Event::Workflow(workflow.stop_for_rate_limit(*seconds)))
            .is_ok(),
        JobError::Detail(_) => true,
    }
}

fn load_local_stores(service: &mut CoreService, directory: &Path, warnings: &mut Vec<String>) {
    if let Err(error) = service.load_game_saved_trades(directory) {
        log::warn!("saved trade store load failed");
        warnings.push(format!("{LEGACY_SAVED_TRADES_FILE} · {error}"));
    }
    load_local(directory, HISTORY_FILE, warnings, |path| {
        service.load_search_history(path)
    });
}

fn set_selected_exchange_leagues(service: &mut CoreService, leagues: &ActiveLeagues) {
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        service.set_selected_exchange_league(game, leagues.get(game));
    }
}

pub fn catalog_needs_sync(catalog: &dyn CatalogView, game: GameVersion) -> bool {
    // Both official tables contain hundreds of entries per game. The offline seed
    // has only a few dozen, including in legacy catalog files.
    const MIN_OFFICIAL_ENTRIES: usize = 100;
    catalog
        .items()
        .filter(|item| item.game == game)
        .take(MIN_OFFICIAL_ENTRIES)
        .count()
        < MIN_OFFICIAL_ENTRIES
        || catalog
            .stats()
            .filter(|stat| stat.game == game)
            .take(MIN_OFFICIAL_ENTRIES)
            .count()
            < MIN_OFFICIAL_ENTRIES
        || !catalog
            .currencies()
            .any(|entry| entry.game == game && entry.category.is_some())
}

fn start_catalog_fetcher(
    service: &CoreService,
    initial_game: GameVersion,
    replies: Weak<mpsc::Sender<Job>>,
    mut fetch: CatalogFetch,
) -> io::Result<(mpsc::Sender<GameVersion>, Vec<GameVersion>)> {
    let (sender, requests) = mpsc::channel();
    let client = discovery_client();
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
    let imported = fetched.and_then(|data| {
        let path =
            directory.map(|path| fs::create_dir_all(path).map(|()| path.join("catalog.json")));
        let (json, directory_error) = match path {
            Some(Ok(path)) => (Some(path), None),
            Some(Err(error)) => (None, Some(error)),
            None => (None, None),
        };
        let (report, warning) =
            service.merge_and_save_official_trade_data(data, json.as_deref())?;
        Ok((report, warning.or(directory_error)))
    });
    match imported {
        Ok((report, warning)) => {
            diagnostics::catalog_loaded(
                "synchronized",
                directory.and_then(catalog_file_modified_at),
            );
            if let Some(error) = &warning {
                log::warn!("dictionary cache save failed: {}", error.kind());
            }
            Event::CatalogSynced(
                game,
                service.dictionary(),
                report,
                warning.map(|error| error.to_string()),
            )
        }
        Err(error) => {
            log::warn!("dictionary sync failed game={game:?}");
            Event::CatalogSyncFailed(game, error.into())
        }
    }
}

fn discovery_client() -> TradeClient {
    // Discovery calls never consult the dictionary. Avoid keeping a stale
    // mapping alive through the fetch worker's lifetime.
    TradeClient::new(
        Arc::new(UreqTransport::default()),
        Arc::new(faustx_data::Catalog::default()),
    )
    .with_rate_limits(GggRateLimits::process())
}

fn start_league_fetcher(
    events: UnboundedSender<Event>,
    settings: &Settings,
    mut fetch: impl FnMut(&TradeClient, GameVersion) -> Result<Vec<String>, TradeClientError>
    + Send
    + 'static,
    replies: Weak<mpsc::Sender<Job>>,
) {
    let now = now().ok();
    let games = [GameVersion::Poe1, GameVersion::Poe2]
        .into_iter()
        .filter(|&game| now.is_none_or(|now| settings.leagues_need_startup_sync(game, now)))
        .collect::<Vec<_>>();
    if games.is_empty() {
        return;
    }
    drop(
        std::thread::Builder::new()
            .name("faustx-leagues".into())
            .spawn(move || {
                // Discovery has its own response cache and shares the API limits.
                let client = discovery_client();
                for game in games {
                    if events.is_closed() {
                        break;
                    }
                    match fetch(&client, game) {
                        Ok(leagues) if !leagues.is_empty() => {
                            if events
                                .unbounded_send(Event::LeaguesSynced(game, leagues))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(error) => {
                            if let JobError::RateLimit(seconds) = error.into() {
                                if let Some(sender) = replies.upgrade() {
                                    drop(sender.send(Job::TradeRateLimited(seconds)));
                                }
                                break;
                            }
                        }
                        Ok(_) => {}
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
        log::warn!("local store load failed file={file}");
        warnings.push(format!("{file} · {error}"));
    }
}

fn request_trade(client: &TradeClient, job: Job) -> Result<Output, JobError> {
    match job {
        Job::Leagues(game) => Ok(Output::Leagues(
            game,
            client
                .fetch_leagues(game)?
                .into_iter()
                .map(|league| league.id)
                .collect(),
        )),
        Job::Prices(search, locale, _) => {
            let prices = client.search_request(
                &PriceCheckRequest {
                    query: search.query.clone(),
                    league: search.league.clone(),
                    result_locale: locale,
                    max_fetch: 10,
                    bypass_cache: false,
                },
                None,
            )?;
            Ok(Output::Prices(Box::new(PricesOutput {
                search,
                prices,
                history: Vec::new(),
                history_warning: None,
            })))
        }
        Job::FetchMorePrices {
            game,
            search_id,
            ids,
            locale,
            ..
        } => {
            let listings = client.fetch_more_listings(game, &search_id, &ids, locale)?;
            Ok(Output::MorePrices {
                search_id,
                listings,
                consumed: ids.len().min(LISTINGS_PER_FETCH),
            })
        }
        _ => Err(JobError::Detail("Unexpected Trade job".into())),
    }
}

fn execute(
    job: Job,
    directory: Option<&Path>,
    service: &mut CoreService,
    workflow: &mut WorkflowWorker,
) -> Result<Output, JobError> {
    match job {
        Job::ReferencePrice {
            market,
            item,
            force_refresh,
        } => {
            let currency = item.rarity == faustx_core::ItemRarity::Currency;
            let sync_exchange = currency && force_refresh;
            if (sync_exchange || service.exchange_snapshot(&market).is_none())
                && let Ok(now_unix_secs) = now()
            {
                let request = SyncExchangeRequest {
                    market: market.clone(),
                    now_unix_secs,
                    hours: TREND_HOURS,
                };
                if (!sync_exchange || service.sync_exchange(&request).is_err())
                    && service.exchange_snapshot(&market).is_none()
                {
                    drop(service.load_cached_exchange(&request));
                }
            }
            let target = ReferenceTarget::Item(&item);
            let price = match (currency, force_refresh) {
                (true, true) => service.refresh_currency_appraisal(&market, &item),
                (true, false) => service.resolve_currency_appraisal(&market, &item),
                (false, true) => service.refresh_reference_price(&market, target),
                (false, false) => service.resolve_reference_price(&market, target, false),
            };
            Ok(Output::ReferencePrice(price))
        }
        Job::LookupSave(hit, league, locale, folder) => {
            let search = lookup_search(service, &hit, league, locale)?;
            saved(service, directory, SavedAction::Add(search, folder))
        }
        Job::Catalog(_)
        | Job::CatalogFetched(..)
        | Job::TradeRateLimited(_)
        | Job::Prices(..)
        | Job::FetchMorePrices { .. }
        | Job::Leagues(_)
        | Job::TradeResponse(..)
        | Job::LiveResponse(_)
        | Job::ActiveLeagues(_) => Err(JobError::Detail("Unexpected background job".into())),
        Job::WatchedRates {
            market,
            currency_ids,
            force_sync,
        } => watched_rates(service, market, currency_ids, force_sync).map(Output::WatchedRates),
        Job::Saved(action) => {
            let output = saved(service, directory, action)?;
            if let Output::Saved { saved, edited, .. } = &output {
                workflow.reconcile(saved, edited.as_ref());
            }
            Ok(output)
        }
        Job::History(action) => edit_history(service, directory, action),
        Job::Workflow(job) => workflow.execute(job, service).map(Output::Workflow),
    }
}

pub(crate) fn now() -> Result<u64, JobError> {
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
        title: crate::model::bilingual_name(Some(&hit.text), title, locale),
        appraisal: None,
    })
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
        appraisal: search.appraisal.clone(),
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
    if let SavedAction::Export(game, folder) = action {
        if let Some(directory) = directory {
            service
                .reload_game_saved_trades(directory)
                .map_err(|error| detail(&error))?;
        }
        let store = service.saved_trades_for(game);
        let json = match folder {
            Some(folder) => store.export_folder_json(&folder),
            None => store.export_all_json(),
        }
        .map_err(|error| detail(&error))?;
        return Ok(Output::Export(
            faustx_win32::write_clipboard_text(&json).map_err(|error| error.to_string()),
        ));
    }
    let directory = directory.ok_or_else(|| JobError::Detail("No data directory".into()))?;
    let result = match action {
        SavedAction::Import(game, json) => {
            let (poe1, poe2) = SavedTradeStore::import_json(&json)
                .map_err(|error| detail(&error))?
                .split_for_import(game);
            service.edit_all_game_saved_trades(directory, |stores| {
                Ok(SavedEdit {
                    imported: Some(SavedImportSummary {
                        poe1: stores.poe1.merge_store(poe1)?,
                        poe2: stores.poe2.merge_store(poe2)?,
                    }),
                    ..SavedEdit::default()
                })
            })
        }
        action => {
            let game = match &action {
                SavedAction::CreateFolder(game, _)
                | SavedAction::DeleteFolder(game, _)
                | SavedAction::Edit(game, ..)
                | SavedAction::Delete(game, _) => *game,
                SavedAction::Add(search, _) | SavedAction::ImportOfficial(search, _) => {
                    search.query.game
                }
                SavedAction::Import(..) | SavedAction::Export(..) => unreachable!(),
            };
            let catalog = service.dictionary();
            service.edit_game_saved_trades(directory, game, |store| {
                edit_saved(store, action, catalog.as_ref())
            })
        }
    }
    .map_err(|error| detail(&error))?;
    Ok(Output::Saved {
        saved: service.game_saved_trades().clone(),
        imported: result.imported,
        edited: result.edited,
        saved_game: result.saved_game,
    })
}

#[derive(Default)]
struct SavedEdit {
    imported: Option<SavedImportSummary>,
    edited: Option<BookmarkKey>,
    saved_game: Option<GameVersion>,
}

fn edit_saved(
    store: &mut SavedTradeStore,
    action: SavedAction,
    catalog: &dyn CatalogView,
) -> Result<SavedEdit, SavedTradeError> {
    let mut result = SavedEdit::default();
    match action {
        SavedAction::CreateFolder(_, title) => {
            drop(store.create_folder(title)?);
        }
        SavedAction::DeleteFolder(_, id) => {
            drop(store.delete_folder(&id)?);
        }
        SavedAction::Add(search, folder) => {
            let folder = match folder {
                Some(folder) => folder,
                None => default_folder(store)?,
            };
            result.saved_game = Some(search.query.game);
            drop(store.add_bookmark(&folder, new_bookmark(search))?);
        }
        SavedAction::ImportOfficial(search, source) => {
            let game = search.query.game;
            let folder = match &source {
                OfficialImport::Manual(folder) => folder.as_deref(),
                OfficialImport::Clipboard if search.is_saved(store, catalog) => {
                    result.imported = Some(SavedImportSummary::default());
                    return Ok(result);
                }
                OfficialImport::Clipboard => None,
            };
            let folders_before = store.folders.len();
            drop(store.add_to_folder(
                folder,
                faustx_core::trade_import::IMPORTED_FOLDER_TITLE,
                new_bookmark(search),
            )?);
            result.saved_game = Some(game);
            if matches!(source, OfficialImport::Clipboard) {
                result.imported = Some(SavedImportSummary::for_game(
                    game,
                    ImportSummary {
                        added_folders: store.folders.len() - folders_before,
                        added_bookmarks: 1,
                    },
                ));
            }
        }
        SavedAction::Edit(game, id, patch) => {
            store.update_bookmark(&id, patch)?;
            result.edited = Some((game, id));
        }
        SavedAction::Delete(_, id) => {
            drop(store.delete_bookmark(&id)?);
        }
        SavedAction::Import(..) | SavedAction::Export(..) => unreachable!(),
    }
    Ok(result)
}

fn new_bookmark(search: Search) -> SavedTradeBookmark {
    SavedTradeBookmark {
        id: String::new(),
        title: search.title,
        game: search.query.game,
        league: search.league,
        query: search.query,
        appraisal: search.appraisal,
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

fn watched_rates(
    service: &mut CoreService,
    market: MarketScope,
    currency_ids: BTreeSet<String>,
    force_sync: bool,
) -> Result<WatchedRatesOutput, JobError> {
    let request = SyncExchangeRequest {
        market: market.clone(),
        now_unix_secs: now()?,
        hours: TREND_HOURS,
    };
    if (force_sync || service.exchange_snapshot(&market).is_none())
        && service.sync_exchange(&request).is_err()
        && service.exchange_snapshot(&market).is_none()
    {
        drop(service.load_cached_exchange(&request));
    }
    let snapshot = service.exchange_snapshot(&market);
    let observed_leagues = snapshot.map_or_else(BTreeSet::new, |s| s.observed_leagues.clone());
    let latest_hour = snapshot.map(|s| s.latest_hour);
    let mut trend_ids = currency_ids.clone();
    trend_ids.insert(
        crate::settings::MajorCurrency::Divine
            .id(market.game)
            .into(),
    );
    let trends = trend_ids
        .into_iter()
        .filter_map(|id| {
            let trend = service.price_trend(&MarketCurrency {
                market: market.clone(),
                currency_id: id.clone(),
            })?;
            Some((id, trend))
        })
        .collect();
    let prices = service.resolve_watched_currency_references(&market, currency_ids, force_sync);
    Ok(WatchedRatesOutput {
        market,
        prices,
        trends,
        latest_hour,
        observed_leagues,
    })
}

#[cfg(test)]
mod tests {
    use faustx_data::Catalog;
    use std::collections::BTreeMap;
    use std::time::Duration;

    use super::*;
    use crate::model::{AppraisalPreset, ItemSelection, MinimumFilter, ModRow, Model};
    use faustx_core::{
        CorruptedFilter, FracturedFilter, ListedWithin, SearchHistoryStore, TradeStatus,
        http::{HttpError, HttpResponse, HttpTransport},
        trade_client::PriceSummary,
    };
    use faustx_data::{LookupKind, LookupRequest};
    use futures::{StreamExt, executor::block_on};

    #[test]
    fn copied_official_search_saves_once_and_notifies_after_persistence() {
        use crate::model::ClipboardTradeNotice;
        use faustx_core::trade_import::IMPORTED_FOLDER_TITLE;

        const URL: &str = "https://www.pathofexile.com/trade/search/Standard?q=%7B%22type%22%3A%22Divine%20Orb%22%7D";
        let directory = crate::settings::tests::TestDirectory::new().unwrap();
        let (sender, jobs) = mpsc::channel();
        let mut service = CoreService::default();
        let mut model = Model::new(Some(Arc::new(sender)), Some(directory.0.clone()));
        let manual_folder = model.local.saved.poe1.create_folder("Other").unwrap();
        model.set_saved_folder(GameVersion::Poe1, Some(manual_folder.clone()));
        let path = directory
            .0
            .join(faustx_core::saved_trades_file_name(GameVersion::Poe1));
        model.local.saved.poe1.save_to_path(&path).unwrap();
        let local = std::mem::take(&mut model.local);
        model.receive(Event::Ready {
            dictionary: service.dictionary(),
            catalog_file_modified_at: None,
            catalog_syncing: Vec::new(),
            local,
            warnings: Vec::new(),
        });
        assert!(!model.notice_copied_trade_url(1, URL));
        model.set_offer_copied_trade_urls(true);
        assert!(!model.notice_copied_trade_url(2, "Rarity: Rare\nStorm Coil"));
        assert!(model.notice_copied_trade_url(3, URL));
        assert!(!model.notice_copied_trade_url(4, "unrelated text"));
        assert!(!model.notice_copied_trade_url(5, URL));
        let Some((3, ClipboardTradeNotice::Offer(search))) = &model.clipboard_trade.notice else {
            unreachable!("expected the original save offer");
        };
        assert_eq!(search.title, "神のオーブ");
        model.save_copied_trade(5);
        assert!(jobs.try_recv().is_err());
        model.save_copied_trade(3);
        let Job::Saved(SavedAction::ImportOfficial(search, OfficialImport::Clipboard)) =
            jobs.try_recv().unwrap()
        else {
            unreachable!("expected the official import job");
        };
        assert!(model.clipboard_trade.feedback().is_none());
        model.save_copied_trade(3);
        assert!(jobs.try_recv().is_err());
        let action = SavedAction::ImportOfficial(search.clone(), OfficialImport::Clipboard);
        model.receive(Event::Complete(saved(
            &mut service,
            Some(&directory.0),
            action,
        )));
        assert_eq!(
            model.clipboard_trade.feedback().unwrap().text(Locale::En),
            "Official search saved"
        );
        assert!(model.clipboard_trade.notice.is_none());

        // The worker re-checks the on-disk store, even for a URL from another league.
        let other_league = Search {
            league: "Covens".into(),
            ..search
        };
        assert!(other_league.is_saved(
            service.saved_trades_for(GameVersion::Poe1),
            service.catalog()
        ));
        saved(
            &mut service,
            Some(&directory.0),
            SavedAction::ImportOfficial(other_league, OfficialImport::Clipboard),
        )
        .unwrap();
        let persisted = SavedTradeStore::load_from_path(&path).unwrap();
        assert_eq!(persisted.folders.len(), 2);
        assert!(persisted.folders[0].bookmarks.is_empty());
        assert_eq!(persisted.folders[1].title, IMPORTED_FOLDER_TITLE);
        assert_eq!(persisted.folders[1].bookmarks.len(), 1);
        let other_host = URL
            .replace("www.pathofexile.com", "jp.pathofexile.com")
            .replace("/Standard?", "/Covens?");
        assert!(model.notice_copied_trade_url(6, &other_host));
        assert!(matches!(
            model.clipboard_trade.notice,
            Some((6, ClipboardTradeNotice::AlreadySaved(_)))
        ));
        model.save_copied_trade(6);
        assert!(jobs.try_recv().is_err());
        model.import_official_clipboard(Ok(Some(URL.into())));
        let Job::Saved(action @ SavedAction::ImportOfficial(_, OfficialImport::Manual(_))) =
            jobs.try_recv().unwrap()
        else {
            unreachable!("expected the manual import job");
        };
        model.receive(Event::Complete(saved(
            &mut service,
            Some(&directory.0),
            action,
        )));
        let persisted = SavedTradeStore::load_from_path(path).unwrap();
        assert_eq!(persisted.folders[0].id, manual_folder);
        assert_eq!(persisted.folders[0].bookmarks.len(), 1);
    }

    #[test]
    fn official_import_uses_the_urls_game_and_preserves_both_destinations() {
        use faustx_core::saved_trades_file_name;
        let first = GameVersion::Poe1;
        let second = GameVersion::Poe2;
        let directory = crate::settings::tests::TestDirectory::new().unwrap();
        let (sender, jobs) = mpsc::channel();
        let mut service = CoreService::default();
        let mut model = Model::new(Some(Arc::new(sender)), None);
        for game in [first, second] {
            let id = service
                .edit_game_saved_trades(&directory.0, game, |store| {
                    store.create_folder("Destination")
                })
                .unwrap();
            model.set_saved_folder(game, Some(id));
        }
        model.receive(Event::Ready {
            dictionary: service.dictionary(),
            catalog_file_modified_at: None,
            catalog_syncing: vec![first, second],
            local: LocalData {
                saved: service.game_saved_trades().clone(),
                ..LocalData::default()
            },
            warnings: Vec::new(),
        });
        let first_id = model.saved_folder(first).unwrap().to_owned();
        let second_id = model.saved_folder(second).unwrap().to_owned();
        model.editing_bookmark = Some((first, "editing".into()));
        model.switch_game(second);
        assert!(model.editing_bookmark.is_none());
        model.switch_game(first);
        assert_eq!(model.market.game, first);
        model.import_official_clipboard(Ok(Some(
            "https://www.pathofexile.com/trade2/search/poe2/Standard?q=%7B%22type%22%3A%22Divine%20Orb%22%7D".into()
        )));
        let Job::Saved(action @ SavedAction::ImportOfficial(_, OfficialImport::Manual(_))) =
            jobs.try_recv().unwrap()
        else {
            unreachable!("expected an official import job");
        };
        model.receive(Event::Complete(saved(
            &mut service,
            Some(&directory.0),
            action,
        )));
        assert!(model.status.text(Locale::En).contains("PoE 2 saved trades"));
        for (game, id, count) in [(first, first_id, 0), (second, second_id, 1)] {
            assert_eq!(model.saved_folder(game), Some(id.as_str()));
            let store =
                SavedTradeStore::load_from_path(directory.0.join(saved_trades_file_name(game)))
                    .unwrap();
            assert_eq!(store.folders[0].id, id);
            assert_eq!(store.folders[0].bookmarks.len(), count);
        }
    }

    #[test]
    fn portable_import_reports_counts_and_assigns_empty_folders_to_the_active_game() {
        use serde_json::json;
        let directory = crate::settings::tests::TestDirectory::new().unwrap();
        let (sender, jobs) = mpsc::channel();
        let mut service = CoreService::default();
        let mut model = Model::new(Some(Arc::new(sender)), None);
        model.receive(Event::Ready {
            dictionary: service.dictionary(),
            catalog_file_modified_at: None,
            catalog_syncing: Vec::new(),
            local: LocalData::default(),
            warnings: Vec::new(),
        });
        let bookmark = |game, id| {
            json!({
                "id": id, "title": id, "game": game, "league": "Standard",
                "query": {"game": game, "status": "available", "stats": []}
            })
        };
        let import = json!({"schema_version":1,"folders":[
            {"id":"mixed","title":"Mixed","bookmarks":[bookmark("poe1", "first"), bookmark("poe2", "second")]},
            {"id":"empty","title":"Empty","bookmarks":[]}
        ]});
        assert_eq!(model.market.game, GameVersion::Poe1);
        model.import_clipboard(Ok(Some(import.to_string())));
        let Job::Saved(action @ SavedAction::Import(GameVersion::Poe1, _)) =
            jobs.try_recv().unwrap()
        else {
            unreachable!("expected an import for the active game");
        };
        model.receive(Event::Complete(saved(
            &mut service,
            Some(&directory.0),
            action,
        )));
        assert_eq!(
            model.status.text(Locale::En),
            "PoE 1 (folders +2, saved +1) · PoE 2 (folders +1, saved +1)"
        );
        let stores = service.load_game_saved_trades(&directory.0).unwrap();
        assert_eq!(stores.poe1.folders[1].id, "empty");
        assert_eq!(stores.poe2.folders.len(), 1);
        assert!(stores.find_bookmark(GameVersion::Poe1, "first").is_some());
        assert!(stores.find_bookmark(GameVersion::Poe2, "second").is_some());
    }

    #[test]
    fn copied_search_id_has_no_save_action() {
        use crate::model::ClipboardTradeNotice;

        let (sender, jobs) = mpsc::channel();
        let mut model = Model::new(Some(Arc::new(sender)), None);
        model.receive(Event::Ready {
            dictionary: CoreService::default().dictionary(),
            catalog_file_modified_at: None,
            catalog_syncing: Vec::new(),
            local: LocalData::default(),
            warnings: Vec::new(),
        });
        model.set_offer_copied_trade_urls(true);
        let url = "https://jp.pathofexile.com/trade2/search/poe2/Standard/Example";
        assert!(model.notice_copied_trade_url(1, url));
        assert!(matches!(
            model.clipboard_trade.notice,
            Some((1, ClipboardTradeNotice::MissingQuery))
        ));
        model.save_copied_trade(1);
        assert!(jobs.try_recv().is_err());
        model.set_toast_notifications(false);
        assert!(model.clipboard_trade.notice.is_none());
        assert!(!model.notice_copied_trade_url(2, url));
    }

    struct CatalogFixture;

    fn edit_appraisal_fixture(item: &mut ItemSelection) {
        assert!(item.edit_bounds(ModRow::Modifier(0), "55", "90"));
        assert!(item.edit_bounds(ModRow::Equipment(0), "250", "350"));
        assert!(item.edit_minimum(MinimumFilter::ItemLevel, "82"));
        assert!(item.edit_minimum(MinimumFilter::Quality, "018"));
        item.set_minimum_enabled(MinimumFilter::Quality, false);
        assert!(item.edit_minimum(MinimumFilter::EmptyPrefixes, "2"));
        item.options.status = TradeStatus::Online;
        item.options.listed_within = ListedWithin::ThreeDays;
        item.options.corrupted = CorruptedFilter::No;
        item.options.fractured = FracturedFilter::Yes;
        item.price_currency = Some("divine".into());
        assert!(item.edit_price_range(" 1.50 ", "20"));
        item.scope_base = false;
        item.preset = AppraisalPreset::BaseItem;
        item.show_hidden_mods = true;
        item.influences.fill(true);
    }

    #[test]
    fn bookmark_and_history_replay_restore_the_edited_appraisal() {
        let directory = crate::settings::tests::TestDirectory::new().unwrap();
        let (sender, jobs) = mpsc::channel();
        let mut service = CoreService::default();
        let mut model = Model::new(Some(Arc::new(sender)), None);
        model.receive(Event::Ready {
            dictionary: service.dictionary(),
            catalog_file_modified_at: None,
            catalog_syncing: Vec::new(),
            local: LocalData::default(),
            warnings: Vec::new(),
        });
        model.load_manual_clipboard(Ok(Some(
            "Item Class: Bows\nRarity: Rare\nStorm Volley\nBow\n--------\nQuality: +20%\nPhysical Damage: 100-200\nAttacks per Second: 2\n--------\nItem Level: 84\n--------\n+80 to maximum Life\n--------\nShaper Item".into(),
        )));
        model.update_trade_filters(edit_appraisal_fixture);
        model.save_prices();
        let Job::Saved(action @ SavedAction::Add(..)) = jobs.try_recv().unwrap() else {
            unreachable!("expected a bookmark job");
        };
        model.receive(Event::Complete(saved(
            &mut service,
            Some(&directory.0),
            action,
        )));
        let store = SavedTradeStore::load_from_path(
            directory
                .0
                .join(faustx_core::saved_trades_file_name(GameVersion::Poe1)),
        )
        .unwrap();
        let bookmark = &store.folders[0].bookmarks[0];
        model.search_prices();
        let Job::Prices(expected, _, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected a search job");
        };
        let prices = PriceCheckResult {
            search_id: "mock".into(),
            remaining_ids: Vec::new(),
            total: Some(0),
            listings: Vec::new(),
            summary: PriceSummary {
                count: 0,
                by_currency: BTreeMap::new(),
            },
            official_trade_url: String::new(),
        };
        record_search(&mut service, &directory.0, &expected, &prices).unwrap();
        let history = SearchHistoryStore::load_from_path(directory.0.join(HISTORY_FILE)).unwrap();
        let entry = history.list(None, false, "")[0];
        assert!(expected.appraisal.is_some());
        assert_eq!(bookmark.appraisal, expected.appraisal);
        assert_eq!(entry.appraisal, expected.appraisal);
        for replay in [
            Search {
                query: bookmark.query.clone(),
                league: bookmark.league.clone(),
                title: bookmark.title.clone(),
                appraisal: bookmark.appraisal.clone(),
            },
            Search {
                query: entry.query.clone(),
                league: entry.league.clone(),
                title: entry.title.clone(),
                appraisal: entry.appraisal.clone(),
            },
        ] {
            model.receive(Event::Complete(Err(JobError::Detail("fixture".into()))));
            model.switch_game(GameVersion::Poe2);
            model.settings.remember_trade_filters = true;
            model.settings.saved_trade_status = TradeStatus::Any;
            model.settings.saved_mod_margin = 99;
            model.settings.auto_select_key_mods = true;
            let revision = model.item_revision;
            model.replay_search(replay);
            let Job::Prices(restored, _, _) = jobs.try_recv().unwrap() else {
                unreachable!("expected a replay job");
            };
            assert_ne!(model.item_revision, revision);
            assert!(model.external_search.is_none());
            assert_eq!(restored.query, expected.query);
            assert_eq!(restored.appraisal, expected.appraisal);
            assert_eq!(model.item.as_ref().unwrap().query(), expected.query);
            model.receive(Event::Complete(Err(JobError::Detail("fixture".into()))));
            model.update_trade_filters(|item| item.preset = AppraisalPreset::Finished);
            model.search_prices();
            let Job::Prices(edited, _, _) = jobs.try_recv().unwrap() else {
                unreachable!("expected an edited search job");
            };
            assert_eq!(edited.query.stats[0].min, Some(55.));
            assert_eq!(edited.query.stats[0].max, Some(90.));
            assert_eq!(edited.query.equipment.dps.min, Some(250.));
            assert_eq!(edited.query.price_range.min, Some(1.5));
            model.receive(Event::Complete(Err(JobError::Detail("fixture".into()))));
            model.save_prices();
            let Job::Saved(SavedAction::Add(resaved, _)) = jobs.try_recv().unwrap() else {
                unreachable!("expected a new bookmark job");
            };
            assert_eq!(resaved.query, edited.query);
            assert_eq!(resaved.appraisal, edited.appraisal);
        }
    }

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
    fn reference_and_watched_rates_reuse_the_exchange_snapshot_cached_on_disk()
    -> Result<(), JobError> {
        use faustx_core::exchange::{DIVINE_METADATA, base_metadata, latest_completed_hour};

        let directory =
            crate::settings::tests::TestDirectory::new().map_err(|error| detail(&error))?;
        let market = MarketScope {
            game: GameVersion::Poe1,
            league: "Standard".into(),
        };
        let base = base_metadata(market.game);
        let regal = "Metadata/Items/Currency/CurrencyUpgradeMagicToRare";
        let markets = [(DIVINE_METADATA, 150), (regal, 2)].map(|(id, price)| {
            serde_json::json!({
                "league": market.league,
                "market_pair": [id, base],
                "volume_traded": { (id): 2, (base): price * 2 },
                "lowest_ratio": { (id): 1, (base): price },
                "highest_ratio": { (id): 1, (base): price },
                "lowest_stock": { (id): 5, (base): 5 },
                "highest_stock": { (id): 5, (base): 5 }
            })
        });
        let payload = serde_json::json!({ "markets": markets });
        let hour = latest_completed_hour(now()?);
        fs::write(
            directory.0.join(format!("poe1-{hour}.json")),
            payload.to_string(),
        )
        .map_err(|error| detail(&error))?;
        fs::write(
            directory.0.join(format!("poe1-{}.json", hour - 3600)),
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
            Job::ReferencePrice {
                market: market.clone(),
                item: Box::new(item),
                force_refresh: false,
            },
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
        let rates = watched_rates(&mut service, market, ["regal".into()].into(), false)?;
        assert_eq!(rates.latest_hour, Some(hour));
        assert!(rates.prices.contains_key("regal"));
        assert!(!rates.prices.contains_key("divine"));
        assert_eq!(rates.trends["regal"].points.len(), 2);
        assert!((rates.trends["regal"].latest_price - 2.0).abs() < 1e-9);
        let divine = &rates.trends["divine"];
        assert_eq!(
            divine
                .points
                .iter()
                .map(|point| point.hour_unix_secs)
                .collect::<Vec<_>>(),
            [hour - 3600, hour]
        );
        assert!((divine.latest_price - 150.0).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn watched_rates_ignore_legacy_rates_and_fall_back_for_currencies_missing_from_exchange()
    -> Result<(), JobError> {
        use faustx_core::ReferenceSource;
        use faustx_core::exchange::latest_completed_hour;
        use faustx_data::{CurrencyEntry, LocalizedText};

        struct FallbackFixture;
        impl HttpTransport for FallbackFixture {
            fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
                let body = if url.contains("/api/currency-exchange/") {
                    return Err(HttpError::Transport("Official exchange offline".into()));
                } else if url.ends_with("&type=Currency") {
                    r#"{"lines":[{"currencyTypeName":"Divine Orb","chaosEquivalent":150.0}]}"#
                } else if url.ends_with("&type=Essence") {
                    r#"{"core":{"primary":"chaos","rates":{},"items":[]},"items":[{"id":"seed-essence","name":"Screaming Essence of Greed"}],"lines":[{"id":"seed-essence","primaryValue":3.0,"maxVolumeCurrency":"chaos","sparkline":{"data":[0.0,5.0],"totalChange":5.0}}]}"#
                } else {
                    r#"{"lines":[]}"#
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

        let directory =
            crate::settings::tests::TestDirectory::new().map_err(|error| detail(&error))?;
        let market = MarketScope {
            game: GameVersion::Poe1,
            league: "Standard".into(),
        };
        let mut catalog = Catalog::builtin_seed();
        catalog.currencies.push(CurrencyEntry {
            game: market.game,
            id: "seed-essence".into(),
            category: None,
            metadata_id: String::new(),
            exchange_icon_stem: None,
            icon_path: None,
            name: LocalizedText::new("強欲のエッセンス", "Screaming Essence of Greed"),
            aliases: Vec::new(),
        });
        let legacy = directory.0.join("custom-rates.json");
        let contents = b"{ invalid JSON";
        fs::write(&legacy, contents).map_err(|error| detail(&error))?;
        let cache = directory.0.join("exchange-cache");
        // A cached, empty digest also verifies that an unlisted currency still falls back.
        fs::create_dir(&cache).map_err(|error| detail(&error))?;
        let hour = latest_completed_hour(now()?);
        fs::write(cache.join(format!("poe1-{hour}.json")), r#"{"markets":[]}"#)
            .map_err(|error| detail(&error))?;
        let mut service =
            CoreService::with_transport(catalog, Arc::new(FallbackFixture), Some(cache));
        let mut warnings = Vec::new();
        load_local_stores(&mut service, &directory.0, &mut warnings);
        assert!(warnings.is_empty());
        let rates = watched_rates(
            &mut service,
            market,
            ["divine", "seed-essence"].map(str::to_owned).into(),
            true,
        )?;
        let divine = &rates.prices["divine"];
        assert_eq!(divine.source, ReferenceSource::PoeNinja);
        assert!((divine.base_amount - 150.0).abs() < 1e-9);
        let essence = &rates.prices["seed-essence"];
        assert_eq!(essence.source, ReferenceSource::PoeNinja);
        assert!((essence.base_amount - 3.0).abs() < 1e-9);
        assert!(
            essence
                .divine_amount
                .is_some_and(|rate| (rate - 0.02).abs() < 1e-9)
        );
        assert!(
            essence
                .change_7d_percent
                .is_some_and(|change| (change - 5.0).abs() < 1e-9)
        );
        assert_eq!(fs::read(legacy).map_err(|error| detail(&error))?, contents);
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
    fn startup_leagues_fetch_only_missing_or_expired_games() -> io::Result<()> {
        use crate::settings::{SECONDS_PER_DAY, game_key};

        let current = now().map_err(|error| io::Error::other(format!("{error:?}")))?;
        for (cached_poe2, expected) in [
            (None, vec![GameVersion::Poe2]),
            (Some(current - SECONDS_PER_DAY), vec![GameVersion::Poe2]),
            (Some(current), Vec::new()),
        ] {
            let directory = crate::settings::tests::TestDirectory::new()?;
            let mut settings = Settings::default();
            settings
                .league_lists
                .insert("poe1".into(), vec!["Standard".into()]);
            settings.leagues_synced_at.insert("poe1".into(), current);
            if let Some(synced_at) = cached_poe2 {
                let key = game_key(GameVersion::Poe2);
                settings
                    .league_lists
                    .insert(key.into(), vec!["Standard".into()]);
                settings.leagues_synced_at.insert(key.into(), synced_at);
            }
            settings.save(&directory.0)?;
            let (calls, observed) = mpsc::channel();
            let (jobs, mut events) = start_with_fetchers(
                Some(directory.0.clone()),
                GameVersion::Poe1,
                move |_, game| {
                    calls
                        .send(game)
                        .map_err(|_| TradeClientError::StateUnavailable)?;
                    Ok(Vec::new())
                },
                Box::new(|_, _| Err(TradeClientError::StateUnavailable)),
            )?;
            assert!(matches!(block_on(events.next()), Some(Event::Ready { .. })));
            drop(jobs);
            for game in expected {
                assert_eq!(observed.recv_timeout(Duration::from_secs(5)), Ok(game));
            }
            assert_eq!(
                observed.recv_timeout(Duration::from_secs(5)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
        }
        Ok(())
    }

    #[test]
    fn legacy_catalog_needs_sync_until_currency_categories_are_imported() {
        let mut catalog = Catalog::builtin_seed();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            let item = catalog
                .items
                .iter()
                .find(|entry| entry.game == game)
                .unwrap()
                .clone();
            let stat = catalog
                .stats
                .iter()
                .find(|entry| entry.game == game)
                .unwrap()
                .clone();
            catalog.items.extend(vec![item; 100]);
            catalog.stats.extend(vec![stat; 100]);
        }
        assert!(catalog_needs_sync(&catalog, GameVersion::Poe1));
        assert!(catalog_needs_sync(&catalog, GameVersion::Poe2));
        let data = faustx_data::TradeData {
            items: r#"{"result":[]}"#,
            stats: r#"{"result":[]}"#,
            static_data: r#"{"result":[{"id":"Currency","entries":[{"id":"divine","text":"Divine Orb"}]}]}"#,
        };
        catalog
            .merge_trade_data(GameVersion::Poe1, data, data)
            .unwrap();
        assert!(!catalog_needs_sync(&catalog, GameVersion::Poe1));
        assert!(catalog_needs_sync(&catalog, GameVersion::Poe2));
        catalog
            .merge_trade_data(GameVersion::Poe2, data, data)
            .unwrap();
        assert!(!catalog_needs_sync(&catalog, GameVersion::Poe2));
    }

    #[test]
    fn startup_catalog_merges_both_games_without_blocking_foreground_jobs() -> io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let json = directory.0.join("catalog.json");
        fs::write(json, r#"{"schema_version":1}"#)?;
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
            Ok(Event::Ready { dictionary, catalog_syncing, .. })
                if catalog_syncing == [GameVersion::Poe2, GameVersion::Poe1]
                    && dictionary.to_catalog() == Catalog::builtin_seed()
        ));
        assert_eq!(
            fetching.recv_timeout(timeout).map_err(io::Error::other)?,
            GameVersion::Poe2
        );
        jobs.send(Job::Catalog(GameVersion::Poe2))
            .map_err(io::Error::other)?;
        jobs.send(Job::Saved(SavedAction::CreateFolder(
            GameVersion::Poe1,
            "Independent".into(),
        )))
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
        let Ok(Event::CatalogSynced(GameVersion::Poe1, catalog, _, None)) =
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
                    .items()
                    .any(|item| item.game == game && item.name.en == name)
            );
        }
        let reloaded = CompiledCatalog::load_or_build(&directory.0)?;
        assert_eq!(catalog.to_catalog(), reloaded.to_catalog());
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
    fn records_searches_and_rolls_back_failed_pin_writes() {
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
        assert_eq!(search.title, format!("{} / {}", hit.text.ja, hit.text.en));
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
        assert_eq!(entries[0].title, "神のオーブ / Divine Orb");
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

        fs::remove_dir(history_path).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
