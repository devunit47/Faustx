mod catalog;
mod storage;
#[cfg(test)]
mod tests;
mod trade;
pub mod workflow;

pub use catalog::catalog_needs_sync;
pub use storage::HISTORY_FILE;

use std::{
    collections::{BTreeSet, HashMap},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Weak, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

use faustx_core::{
    BookmarkPatch, CoreService, GameSavedTrades, GameVersion, ImportSummary, MarketScope,
    ParsedItem, ReferenceError, ReferencePrice, ReferencePriceResult, ReferenceTarget,
    SavedAppraisal, SearchHistoryEntry, SyncExchangeRequest, TradeQuery, VisceraGrade,
    exchange::PriceTrend,
    live_search::BookmarkKey,
    service::LookupHit,
    trade_client::{
        ExtraMajorSearchStatus, ListingPriceRates, OfficialTradeData, PriceCheckResult,
        PriceListing, TradeClient, TradeClientError,
    },
};
use faustx_data::{CompiledCatalog, ImportReport, Locale};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

use crate::settings::{ActiveLeagues, Settings};
use catalog::{
    CatalogFetch, catalog_file_modified_at, create_service, fetch_leagues, finish_catalog_sync,
    start_catalog_fetcher, start_league_fetcher,
};
use storage::{
    edit_history, history, lookup_search, major_rate, record_search, saved, watched_rates,
};
use trade::spawn_trade;
use workflow::{LiveResponse, LiveUpdate, WorkflowJob, WorkflowUpdate, WorkflowWorker};

pub type Dictionary = Arc<CompiledCatalog>;
pub type Jobs = Arc<mpsc::Sender<Job>>;

pub const TREND_HOURS: u8 = 24;

#[derive(Clone)]
pub struct Search {
    pub query: TradeQuery,
    pub league: String,
    pub title: String,
    pub appraisal: Option<SavedAppraisal>,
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
        viscera_grade: Option<VisceraGrade>,
    },
    ReferencePrice {
        market: MarketScope,
        item: Box<ParsedItem>,
        force_refresh: bool,
    },
    Catalog(GameVersion),
    CatalogFetched(GameVersion, Result<OfficialTradeData, TradeClientError>),
    TradeRateLimited(TradeWait),
    TradeResponse(Option<u64>, Result<Output, JobError>),
    LiveResponse(LiveResponse),
    MajorRate(MarketScope, u64),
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
    RenameFolder(GameVersion, String, String),
    DeleteFolder(GameVersion, String),
    Add(Search, Option<String>),
    Edit(GameVersion, String, BookmarkPatch),
    Delete(GameVersion, String),
    Export(GameVersion, Option<String>),
    Import(GameVersion, String),
    ImportOfficial(Search, Option<String>),
}

#[derive(Clone, Copy)]
pub struct SavedImportSummary {
    pub poe1: ImportSummary,
    pub poe2: ImportSummary,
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
    MajorRate {
        market: MarketScope,
        request_id: u64,
        price: Option<ReferencePrice>,
        observed_leagues: BTreeSet<String>,
    },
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
    pub listing_market: ListingMarket,
    pub history: Vec<SearchHistoryEntry>,
    pub history_warning: Option<String>,
}

#[derive(Default)]
pub struct ListingMarket {
    pub rates: ListingPriceRates,
    pub extra_search: ExtraMajorSearchStatus,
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
    WatchedRates(Box<WatchedRatesOutput>),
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
    pub major_rate: Option<ReferencePrice>,
    pub prices: HashMap<String, ReferencePrice>,
    pub trends: HashMap<String, PriceTrend>,
    pub latest_hour: Option<u64>,
    pub observed_leagues: BTreeSet<String>,
}

#[derive(Debug)]
pub enum JobError {
    RateLimit(TradeWait),
    Detail(String),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum TradeWaitReason {
    LocalPace,
    Site,
}

#[derive(Clone, Copy, Debug)]
pub struct TradeWait {
    pub seconds: u64,
    pub reason: TradeWaitReason,
}

#[cfg(test)]
impl TradeWait {
    pub(crate) const fn site(seconds: u64) -> Self {
        Self {
            seconds,
            reason: TradeWaitReason::Site,
        }
    }
}

impl From<TradeClientError> for JobError {
    fn from(error: TradeClientError) -> Self {
        let (retry_after, reason) = match error {
            TradeClientError::RateLimited { retry_after } => (retry_after, TradeWaitReason::Site),
            TradeClientError::LocalPace { retry_after } => {
                (retry_after, TradeWaitReason::LocalPace)
            }
            error => return detail(&error),
        };
        let seconds = retry_after
            .as_secs()
            .saturating_add(u64::from(retry_after.subsec_nanos() != 0));
        Self::RateLimit(TradeWait { seconds, reason })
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
    let mut service = create_service(directory, &mut warnings);
    let catalog_jobs = directory.and_then(|_| {
        start_catalog_fetcher(&service, initial_game, replies.clone(), fetch_catalog)
            .map_err(|error| warnings.push(format!("catalog.json · {error}")))
            .ok()
    });
    let (catalog_jobs, catalog_syncing) =
        catalog_jobs.map_or_default(|(sender, syncing)| (Some(sender), syncing));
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
            Ok(Job::TradeRateLimited(wait)) => events
                .unbounded_send(Event::Workflow(workflow.stop_for_rate_limit(wait)))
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
                spawn_trade(job, &service, replies.clone(), events)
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
            Ok(Job::MajorRate(market, request_id)) => {
                let (price, observed_leagues) = directory
                    .and_then(|_| major_rate(&mut service, &market).ok())
                    .unwrap_or_default();
                events
                    .unbounded_send(Event::MajorRate {
                        market,
                        request_id,
                        price,
                        observed_leagues,
                    })
                    .is_ok()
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
        JobError::RateLimit(wait) => events
            .unbounded_send(Event::Workflow(workflow.stop_for_rate_limit(*wait)))
            .is_ok(),
        JobError::Detail(_) => true,
    }
}

fn set_selected_exchange_leagues(service: &mut CoreService, leagues: &ActiveLeagues) {
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        service.set_selected_exchange_league(game, leagues.get(game));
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
        | Job::MajorRate(..)
        | Job::ActiveLeagues(_) => Err(JobError::Detail("Unexpected background job".into())),
        Job::WatchedRates {
            market,
            currency_ids,
            force_sync,
        } => watched_rates(service, market, currency_ids, force_sync)
            .map(Box::new)
            .map(Output::WatchedRates),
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
