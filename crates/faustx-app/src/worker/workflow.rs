use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use faustx_core::{
    CoreService, GameSavedTrades, Locale, MarketScope, PriceCheckRequest, SyncExchangeRequest,
    exchange::latest_completed_hour,
    live_search::{BookmarkKey, LiveSearchEntry, LiveSearchNotification, LiveSearchTracker},
    trade_client::{PriceCheckResult, TradeClientError},
    whisper::{ClientLogEvent, ClientLogTailer},
};

use crate::settings::ActiveLeagues;

use super::{Job, JobError, TREND_HOURS, now};

const LOG_INTERVAL: Duration = Duration::from_secs(1);
const LIVE_INTERVAL: Duration = Duration::from_secs(60);

pub enum WorkflowJob {
    MonitorLog(Option<PathBuf>),
    WatchBookmark(BookmarkKey, Option<LiveRun>),
    Periodic(Option<(Locale, LiveRun)>),
    CheckLive(Locale, LiveRun),
    CancelLiveCheck,
}

/// Each start operation owns a fresh token shared by the model and worker.
#[derive(Clone, Debug, Default)]
pub struct LiveRun(Arc<AtomicBool>);

impl LiveRun {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl WorkflowJob {
    pub(super) fn is_live_stop(&self) -> bool {
        matches!(
            self,
            Self::WatchBookmark(_, None) | Self::Periodic(None) | Self::CancelLiveCheck
        )
    }
}

pub enum WorkflowUpdate {
    MonitoringLog(bool),
    LogEvents(Vec<ClientLogEvent>),
    LogStopped(String),
    WatchingBookmark(BookmarkKey, Option<LiveRun>),
    Periodic(bool),
    ManualChecking(bool),
    LiveStopped {
        watched: Vec<BookmarkKey>,
        periodic: bool,
        checking: bool,
    },
    BookmarkStopped {
        id: BookmarkKey,
        reason: String,
        periodic: bool,
        checking: bool,
    },
    LiveChecked {
        notifications: Vec<LiveSearchNotification>,
        periodic: bool,
        checking: bool,
        error: Option<JobError>,
    },
}

pub struct LiveUpdate {
    pub run: LiveRun,
    pub bookmark: Option<BookmarkKey>,
    pub update: WorkflowUpdate,
}

pub struct LiveResponse(Result<PriceCheckResult, TradeClientError>);

struct LiveFlight {
    id: BookmarkKey,
    entry: LiveSearchEntry,
    market: MarketScope,
    run: LiveRun,
    cancelled: LiveRun,
    manual: bool,
}

#[derive(Default)]
pub(super) struct WorkflowWorker {
    pub(super) active_leagues: ActiveLeagues,
    log: Option<(ClientLogTailer, Instant)>,
    live: LiveSearchTracker,
    watched: VecDeque<BookmarkKey>,
    watch_runs: HashMap<BookmarkKey, LiveRun>,
    periodic: Option<(Locale, Instant, LiveRun)>,
    manual: Option<(Locale, VecDeque<BookmarkKey>, LiveRun)>,
    flight: Option<LiveFlight>,
}

enum LiveCheckError {
    Permanent(String),
    Job(JobError),
}

impl WorkflowWorker {
    pub(super) fn new(active_leagues: ActiveLeagues) -> Self {
        let mut worker = Self::default();
        worker.active_leagues = active_leagues;
        worker
    }

    pub(super) fn next_timeout(&self) -> Option<Duration> {
        let live_deadline = if self.flight.is_some() {
            None
        } else if self.manual.is_some() {
            Some(Instant::now())
        } else {
            self.periodic.as_ref().map(|(_, deadline, _)| *deadline)
        };
        self.log
            .as_ref()
            .map(|(_, deadline)| *deadline)
            .into_iter()
            .chain(live_deadline)
            .min()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    pub(super) fn poll_log(&mut self) -> Option<WorkflowUpdate> {
        let time = Instant::now();
        if let Some((tailer, deadline)) = &mut self.log
            && *deadline <= time
        {
            *deadline = time + LOG_INTERVAL;
            match tailer.poll_events() {
                Ok(events) if !events.is_empty() => return Some(WorkflowUpdate::LogEvents(events)),
                Ok(_) => {}
                Err(error) => {
                    log::warn!(
                        "Client.txt monitor stopped after read error: {}",
                        error.kind()
                    );
                    self.log = None;
                    return Some(WorkflowUpdate::LogStopped(error.to_string()));
                }
            }
        }
        None
    }

    pub(super) fn start_live(
        &mut self,
        service: &CoreService,
        replies: &Weak<mpsc::Sender<Job>>,
    ) -> Option<LiveUpdate> {
        if self.flight.is_some() {
            return None;
        }
        drop(self.manual.take_if(|(_, _, run)| run.cancelled()));
        drop(self.periodic.take_if(|(_, _, run)| run.cancelled()));
        let (locale, id, run, manual) = if let Some((locale, pending, run)) = &mut self.manual {
            let locale = *locale;
            pending.retain(|id| self.watched.contains(id));
            let run = run.clone();
            let Some(id) = pending.pop_front() else {
                self.manual = None;
                return Some(LiveUpdate {
                    run,
                    bookmark: None,
                    update: WorkflowUpdate::ManualChecking(false),
                });
            };
            (locale, id, run, true)
        } else {
            let (locale, deadline, run) = self.periodic.as_ref()?;
            if *deadline > Instant::now() {
                return None;
            }
            let id = self.watched.front()?.clone();
            self.watched.rotate_left(1);
            (*locale, id, run.clone(), false)
        };
        self.defer_periodic();
        if run.cancelled() {
            return None;
        }
        let bookmark = match bookmark(service.game_saved_trades(), &id) {
            Ok(bookmark) => bookmark,
            Err(error) => {
                return Some(self.live_update(id, run, manual, Err(LiveCheckError::Job(error))));
            }
        };
        let market = MarketScope {
            game: bookmark.game,
            league: self.active_leagues.get(bookmark.game).to_owned(),
        };
        let entry = LiveSearchEntry {
            bookmark_id: id.1.clone(),
            title: bookmark.title.clone(),
            game: bookmark.game,
            league: market.league.clone(),
            query: bookmark.query.clone(),
            enabled: true,
            target_price: bookmark.target_price.clone(),
            alert_only_under_target: bookmark.alert_only_under_target,
        };
        let request = PriceCheckRequest {
            query: entry.query.clone(),
            league: market.league.clone(),
            result_locale: locale,
            max_fetch: 10,
            bypass_cache: true,
        };
        let flight = LiveFlight {
            id,
            entry,
            market,
            run,
            cancelled: LiveRun::default(),
            manual,
        };
        let trade = service.live_trade_client();
        let replies = replies.clone();
        let run = flight.run.clone();
        let cancelled = flight.cancelled.clone();
        let watch = self.watch_runs.get(&flight.id).cloned();
        let spawned = std::thread::Builder::new()
            .name("faustx-live-search".into())
            .spawn(move || {
                let result = trade.search_request(
                    &request,
                    Some(&|| {
                        run.cancelled()
                            || cancelled.cancelled()
                            || watch.as_ref().is_some_and(LiveRun::cancelled)
                    }),
                );
                if let Some(replies) = replies.upgrade() {
                    drop(replies.send(Job::LiveResponse(LiveResponse(result))));
                }
            });
        match spawned {
            Ok(_) => {
                self.flight = Some(flight);
                None
            }
            Err(error) => Some(self.live_update(
                flight.id,
                flight.run,
                manual,
                Err(LiveCheckError::Job(JobError::Detail(error.to_string()))),
            )),
        }
    }

    pub(super) fn execute(
        &mut self,
        job: WorkflowJob,
        service: &mut CoreService,
    ) -> Result<WorkflowUpdate, JobError> {
        match job {
            WorkflowJob::MonitorLog(path) => {
                self.log = path
                    .map(|path| {
                        ClientLogTailer::new(&path)
                            .map(|tailer| (tailer, Instant::now() + LOG_INTERVAL))
                            .map_err(|error| {
                                log::warn!("Client.txt monitor could not start: {}", error.kind());
                                JobError::Detail(format!("{} · {error}", path.display()))
                            })
                    })
                    .transpose()?;
                if self.log.is_some() {
                    log::info!("Client.txt monitor started");
                } else {
                    log::info!("Client.txt monitor stopped");
                }
                Ok(WorkflowUpdate::MonitoringLog(self.log.is_some()))
            }
            WorkflowJob::WatchBookmark(id, run) => {
                if let Some(run) = &run {
                    if !self.watched.contains(&id) {
                        bookmark(service.game_saved_trades(), &id)?;
                        self.watched.push_back(id.clone());
                    }
                    self.watch_runs.insert(id.clone(), run.clone());
                } else {
                    self.watched.retain(|watched| watched != &id);
                    self.watch_runs.remove(&id);
                    if let Some((_, pending, _)) = &mut self.manual {
                        pending.retain(|watched| watched != &id);
                    }
                    self.live.reset(&id);
                    self.invalidate_bookmark(&id);
                    self.stop_if_empty();
                }
                Ok(WorkflowUpdate::WatchingBookmark(id, run))
            }
            WorkflowJob::Periodic(locale) => {
                if let Some((_, _, run)) = self.periodic.take() {
                    run.cancel();
                }
                self.periodic = locale
                    .filter(|_| !self.watched.is_empty())
                    .map(|(locale, run)| (locale, Instant::now(), run));
                Ok(WorkflowUpdate::Periodic(self.periodic.is_some()))
            }
            WorkflowJob::CheckLive(locale, run) => {
                if self.manual.is_none() && !self.watched.is_empty() {
                    self.manual = Some((locale, self.watched.clone(), run));
                }
                Ok(WorkflowUpdate::ManualChecking(self.manual.is_some()))
            }
            WorkflowJob::CancelLiveCheck => {
                if let Some((_, _, run)) = self.manual.take() {
                    run.cancel();
                }
                Ok(WorkflowUpdate::ManualChecking(false))
            }
        }
    }

    pub(super) fn live_stopped(&self) -> WorkflowUpdate {
        WorkflowUpdate::LiveStopped {
            watched: self.watched.iter().cloned().collect(),
            periodic: self.periodic.is_some(),
            checking: self.manual.is_some(),
        }
    }

    pub(super) fn reconcile(&mut self, store: &GameSavedTrades, edited: Option<&BookmarkKey>) {
        if let Some(id) = edited {
            self.live.reset(id);
            self.invalidate_bookmark(id);
        }
        self.watched.retain(|id| {
            let found = bookmark(store, id).is_ok();
            if !found {
                self.live.reset(id);
            }
            found
        });
        self.watch_runs.retain(|id, _| self.watched.contains(id));
        if let Some(flight) = &self.flight
            && !self.watched.contains(&flight.id)
        {
            flight.cancelled.cancel();
        }
        self.stop_if_empty();
    }

    fn invalidate_bookmark(&self, id: &BookmarkKey) {
        if let Some(flight) = &self.flight
            && flight.id == *id
        {
            flight.cancelled.cancel();
        }
    }

    fn stop_if_empty(&mut self) {
        if self.watched.is_empty() {
            self.cancel_flight();
            self.periodic = None;
            self.manual = None;
        }
    }

    pub(super) fn stop_for_rate_limit(&mut self, seconds: u64) -> WorkflowUpdate {
        self.cancel_flight();
        self.periodic = None;
        self.manual = None;
        WorkflowUpdate::LiveChecked {
            notifications: Vec::new(),
            periodic: false,
            checking: false,
            error: Some(JobError::RateLimit(seconds)),
        }
    }

    fn cancel_flight(&self) {
        if let Some(flight) = &self.flight {
            flight.cancelled.cancel();
        }
    }

    fn defer_periodic(&mut self) {
        if let Some((_, deadline, _)) = &mut self.periodic {
            *deadline = Instant::now() + LIVE_INTERVAL;
        }
    }

    pub(super) fn finish_live(
        &mut self,
        service: &mut CoreService,
        response: LiveResponse,
    ) -> Option<LiveUpdate> {
        let flight = self.flight.take()?;
        if flight.run.cancelled()
            || flight.cancelled.cancelled()
            || self
                .watch_runs
                .get(&flight.id)
                .is_some_and(LiveRun::cancelled)
        {
            return None;
        }
        self.defer_periodic();
        let result = self.check_result(service, &flight, response.0);
        Some(self.live_update(flight.id, flight.run, flight.manual, result))
    }

    fn live_update(
        &mut self,
        id: BookmarkKey,
        run: LiveRun,
        manual: bool,
        result: Result<Option<LiveSearchNotification>, LiveCheckError>,
    ) -> LiveUpdate {
        if manual
            && self
                .manual
                .as_ref()
                .is_some_and(|(_, pending, _)| pending.is_empty())
        {
            self.manual = None;
        }
        let update = match result {
            Err(LiveCheckError::Job(JobError::RateLimit(seconds))) => {
                self.stop_for_rate_limit(seconds)
            }
            Err(LiveCheckError::Permanent(reason)) => {
                self.watched.retain(|watched| watched != &id);
                self.watch_runs.remove(&id);
                self.live.reset(&id);
                self.stop_if_empty();
                WorkflowUpdate::BookmarkStopped {
                    id: id.clone(),
                    reason,
                    periodic: self.periodic.is_some(),
                    checking: self.manual.is_some(),
                }
            }
            Err(LiveCheckError::Job(error)) => self.live_checked(None, Some(error)),
            Ok(notification) => self.live_checked(notification, None),
        };
        LiveUpdate {
            run,
            bookmark: Some(id),
            update,
        }
    }

    fn live_checked(
        &self,
        notification: Option<LiveSearchNotification>,
        error: Option<JobError>,
    ) -> WorkflowUpdate {
        WorkflowUpdate::LiveChecked {
            notifications: notification.into_iter().collect(),
            periodic: self.periodic.is_some(),
            checking: self.manual.is_some(),
            error,
        }
    }

    fn check_result(
        &mut self,
        service: &mut CoreService,
        flight: &LiveFlight,
        result: Result<PriceCheckResult, TradeClientError>,
    ) -> Result<Option<LiveSearchNotification>, LiveCheckError> {
        let LiveFlight { entry, market, .. } = flight;
        let result = result.map_err(|error| {
            let permanent = match &error {
                TradeClientError::InvalidQuery => true,
                TradeClientError::Api { status, .. } => {
                    (400..500).contains(status) && !matches!(status, 408 | 425 | 429)
                }
                _ => false,
            };
            if permanent {
                return LiveCheckError::Permanent(error.to_string());
            }
            LiveCheckError::Job(match JobError::from(error) {
                JobError::Detail(error) => JobError::Detail(format!("{} · {error}", entry.title)),
                error @ JobError::RateLimit(_) => error,
            })
        })?;
        let checked_at = now().map_err(LiveCheckError::Job)?;
        if entry.target_price.is_some()
            && service
                .exchange_snapshot(market)
                .is_none_or(|snapshot| snapshot.latest_hour < latest_completed_hour(checked_at))
        {
            drop(service.load_cached_exchange(&SyncExchangeRequest {
                market: market.clone(),
                now_unix_secs: checked_at,
                hours: TREND_HOURS,
            }));
        }
        Ok(self
            .live
            .apply_result_with_rates(entry, &result, checked_at, |amount, from, to| {
                service.convert_live_price_at(market, amount, from, to, checked_at)
            }))
    }
}

impl Drop for WorkflowWorker {
    fn drop(&mut self) {
        self.cancel_flight();
    }
}

fn bookmark<'a>(
    store: &'a GameSavedTrades,
    id: &BookmarkKey,
) -> Result<&'a faustx_core::SavedTradeBookmark, JobError> {
    store
        .find_bookmark(id.0, &id.1)
        .ok_or_else(|| JobError::Detail(format!("Bookmark unavailable · {}", id.1)))
}

#[cfg(test)]
mod tests;
