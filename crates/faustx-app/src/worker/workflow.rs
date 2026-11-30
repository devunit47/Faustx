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
mod tests {
    use std::{
        fs::{self, OpenOptions},
        io::Write as _,
        sync::{Arc, Mutex},
        time::{SystemTime, UNIX_EPOCH},
    };

    use faustx_core::{
        GameVersion, SavedTradeBookmark,
        http::{HttpError, HttpResponse, HttpTransport},
    };
    use serde_json::{Value, json};

    use super::*;

    #[derive(Default)]
    struct SearchRequests {
        urls: Mutex<Vec<String>>,
        statuses: Mutex<VecDeque<u16>>,
    }

    impl HttpTransport for SearchRequests {
        fn get(&self, _: &str) -> Result<HttpResponse, HttpError> {
            Err(HttpError::Timeout)
        }

        fn post_json(&self, url: &str, _: &Value) -> Result<HttpResponse, HttpError> {
            self.urls.lock().unwrap().push(url.to_owned());
            Ok(HttpResponse {
                status: self.statuses.lock().unwrap().pop_front().unwrap_or(200),
                headers: std::collections::BTreeMap::new(),
                body: json!({"id":"search","result":[]}).to_string(),
            })
        }
    }

    fn watch_fixture(
        worker: &mut WorkflowWorker,
        service: &mut CoreService,
        directory: &std::path::Path,
        game: GameVersion,
        follow_active_league: bool,
    ) -> BookmarkKey {
        let query = faustx_core::trade_import::parse_trade_import(
            r#"{"type":"Divine Orb"}"#,
            game,
            Locale::En,
            service.catalog(),
        )
        .unwrap()
        .query;
        let (_, id) = service
            .edit_game_saved_trades(directory, game, |store| {
                store.add_to_folder(
                    None,
                    "Test",
                    SavedTradeBookmark {
                        id: String::new(),
                        title: "Fixture".into(),
                        game,
                        league: "Covens".into(),
                        query,
                        appraisal: None,
                        tags: vec![],
                        note: String::new(),
                        target_price_note: String::new(),
                        follow_active_league,
                        target_price: None,
                        alert_only_under_target: false,
                    },
                )
            })
            .unwrap();
        let key = (game, id);
        assert!(
            worker
                .execute(
                    WorkflowJob::WatchBookmark(key.clone(), Some(LiveRun::default())),
                    service
                )
                .is_ok()
        );
        key
    }

    fn check_once(
        worker: &mut WorkflowWorker,
        service: &mut CoreService,
    ) -> Option<WorkflowUpdate> {
        let (sender, replies) = mpsc::channel();
        let sender = Arc::new(sender);
        if let Some(result) = worker.start_live(service, &Arc::downgrade(&sender)) {
            return Some(result.update);
        }
        worker.flight.as_ref()?;
        let Job::LiveResponse(response) = replies.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            unreachable!("expected live response");
        };
        worker
            .finish_live(service, response)
            .map(|result| result.update)
    }

    #[test]
    fn monitor_starts_at_eof_and_stopping_removes_its_deadline() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("faustx-log-{}-{nonce}.txt", std::process::id()));
        let mut worker = WorkflowWorker::default();
        let mut core = CoreService::default();
        assert!(worker.next_timeout().is_none());
        assert!(
            worker
                .execute(WorkflowJob::MonitorLog(Some(path.clone())), &mut core)
                .is_err()
        );
        assert!(worker.next_timeout().is_none());
        fs::write(&path, "OldBuyer has joined the area.\n").unwrap();
        assert!(matches!(
            worker.execute(WorkflowJob::MonitorLog(Some(path.clone())), &mut core),
            Ok(WorkflowUpdate::MonitoringLog(true))
        ));
        assert!(worker.next_timeout().is_some());
        fs::remove_file(&path).unwrap();
        worker.log.as_mut().unwrap().1 = Instant::now();
        assert!(worker.poll_log().is_none());
        assert!(worker.next_timeout().is_some());
        fs::write(&path, "ReplacementBuyer has joined the area.\n").unwrap();
        worker.log.as_mut().unwrap().1 = Instant::now();
        assert!(worker.poll_log().is_none());
        writeln!(
            OpenOptions::new().append(true).open(&path).unwrap(),
            "NewBuyer has joined the area."
        )
        .unwrap();
        worker.log.as_mut().unwrap().1 = Instant::now();
        let WorkflowUpdate::LogEvents(events) = worker.poll_log().unwrap() else {
            unreachable!("expected new log entries");
        };
        assert!(matches!(&events[..], [ClientLogEvent::Area(area)] if area.player == "NewBuyer"));
        assert!(matches!(
            worker.execute(WorkflowJob::MonitorLog(None), &mut core),
            Ok(WorkflowUpdate::MonitoringLog(false))
        ));
        assert!(worker.next_timeout().is_none());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn manual_and_periodic_checks_follow_each_bookmarks_game_league() {
        let requests = Arc::new(SearchRequests::default());
        let mut service = CoreService::with_transport(
            faustx_data::Catalog::builtin_seed(),
            requests.clone(),
            None,
        );
        let game = GameVersion::Poe2;
        let directory = crate::settings::tests::TestDirectory::new().unwrap();
        let mut active = ActiveLeagues::default();
        active.set(GameVersion::Poe1, "Other Game");
        active.set(game, "First League");
        let mut worker = WorkflowWorker::new(active);
        for follow_active_league in [false, true] {
            drop(watch_fixture(
                &mut worker,
                &mut service,
                &directory.0,
                game,
                follow_active_league,
            ));
        }
        assert!(matches!(
            worker.execute(
                WorkflowJob::CheckLive(Locale::En, LiveRun::default()),
                &mut service
            ),
            Ok(WorkflowUpdate::ManualChecking(true))
        ));
        assert!(requests.urls.lock().unwrap().is_empty());
        for checking in [true, false] {
            assert!(matches!(
                check_once(&mut worker, &mut service),
                Some(WorkflowUpdate::LiveChecked { error: None, checking: active, .. }) if active == checking
            ));
        }
        worker.active_leagues.set(game, "Second League");
        assert!(
            worker
                .execute(
                    WorkflowJob::Periodic(Some((Locale::En, LiveRun::default()))),
                    &mut service
                )
                .is_ok()
        );
        assert!(matches!(
            check_once(&mut worker, &mut service),
            Some(WorkflowUpdate::LiveChecked { error: None, .. })
        ));
        assert_eq!(
            *requests.urls.lock().unwrap(),
            [
                "https://www.pathofexile.com/api/trade2/search/poe2/First%20League",
                "https://www.pathofexile.com/api/trade2/search/poe2/First%20League",
                "https://www.pathofexile.com/api/trade2/search/poe2/Second%20League",
            ]
        );
    }

    #[test]
    fn permanent_error_removes_only_that_bookmark_and_manual_check_can_stop_between_targets() {
        let requests = Arc::new(SearchRequests {
            statuses: Mutex::new(VecDeque::from([400, 200, 404])),
            ..SearchRequests::default()
        });
        let mut service = CoreService::with_transport(
            faustx_data::Catalog::builtin_seed(),
            requests.clone(),
            None,
        );
        let mut worker = WorkflowWorker::default();
        let directory = crate::settings::tests::TestDirectory::new().unwrap();
        let game = GameVersion::Poe1;
        let invalid = watch_fixture(&mut worker, &mut service, &directory.0, game, false);
        let valid = watch_fixture(&mut worker, &mut service, &directory.0, game, false);
        assert!(matches!(
            worker.execute(
                WorkflowJob::CheckLive(Locale::En, LiveRun::default()),
                &mut service
            ),
            Ok(WorkflowUpdate::ManualChecking(true))
        ));
        assert!(matches!(
            check_once(&mut worker, &mut service),
            Some(WorkflowUpdate::BookmarkStopped { id, reason, checking: true, .. })
                if id == invalid && reason.contains("400")
        ));
        assert_eq!(requests.urls.lock().unwrap().len(), 1);
        assert!(matches!(
            worker.execute(WorkflowJob::CancelLiveCheck, &mut service),
            Ok(WorkflowUpdate::ManualChecking(false))
        ));
        assert!(check_once(&mut worker, &mut service).is_none());
        assert_eq!(worker.watched.len(), 1);
        assert_eq!(worker.watched.front(), Some(&valid));
        assert!(matches!(
            worker.execute(
                WorkflowJob::Periodic(Some((Locale::En, LiveRun::default()))),
                &mut service
            ),
            Ok(WorkflowUpdate::Periodic(true))
        ));
        assert!(matches!(
            check_once(&mut worker, &mut service),
            Some(WorkflowUpdate::LiveChecked {
                error: None,
                periodic: true,
                ..
            })
        ));
        assert_eq!(requests.urls.lock().unwrap().len(), 2);
        worker.periodic.as_mut().unwrap().1 = Instant::now();
        assert!(matches!(
            check_once(&mut worker, &mut service),
            Some(WorkflowUpdate::BookmarkStopped { id, reason, periodic: false, .. })
                if id == valid && reason.contains("404")
        ));
        assert!(check_once(&mut worker, &mut service).is_none());
        assert_eq!(requests.urls.lock().unwrap().len(), 3);
    }

    #[test]
    fn automatic_checks_wait_only_while_enabled_and_stop_on_rate_limit() {
        let mut worker = WorkflowWorker::default();
        let mut core = CoreService::default();
        assert!(matches!(
            worker.execute(
                WorkflowJob::Periodic(Some((Locale::Ja, LiveRun::default()))),
                &mut core
            ),
            Ok(WorkflowUpdate::Periodic(false))
        ));
        worker
            .watched
            .push_back((GameVersion::Poe1, "bookmark".into()));
        assert!(worker.next_timeout().is_none());
        assert!(matches!(
            worker.execute(
                WorkflowJob::Periodic(Some((Locale::Ja, LiveRun::default()))),
                &mut core
            ),
            Ok(WorkflowUpdate::Periodic(true))
        ));
        assert!(worker.next_timeout().is_some());
        assert!(matches!(
            worker.stop_for_rate_limit(17),
            WorkflowUpdate::LiveChecked {
                periodic: false,
                error: Some(JobError::RateLimit(17)),
                ..
            }
        ));
        assert!(worker.next_timeout().is_none());
        assert_eq!(worker.watched.len(), 1);
        worker.reconcile(&GameSavedTrades::default(), None);
        assert!(worker.watched.is_empty());
    }

    struct PausedSearch {
        started: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<u16>>,
    }

    impl HttpTransport for PausedSearch {
        fn get(&self, _: &str) -> Result<HttpResponse, HttpError> {
            unreachable!("a cancelled search must not fetch listings");
        }

        fn post_json(&self, _: &str, _: &Value) -> Result<HttpResponse, HttpError> {
            self.started.send(()).unwrap();
            let status = self
                .release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            Ok(HttpResponse {
                status,
                headers: [("retry-after".into(), "17".into())].into(),
                body: json!({"id":"search","result":["listing"]}).to_string(),
            })
        }
    }

    #[test]
    fn cancelled_http_response_is_discarded_but_its_retry_after_is_shared() {
        for status in [200, 429] {
            let (started, request) = mpsc::channel();
            let (release, response) = mpsc::channel();
            let mut service = CoreService::with_transport(
                faustx_data::Catalog::builtin_seed(),
                Arc::new(PausedSearch {
                    started,
                    release: Mutex::new(response),
                }),
                None,
            );
            let directory = crate::settings::tests::TestDirectory::new().unwrap();
            let log = directory.0.join("Client.txt");
            fs::write(&log, "").unwrap();
            let mut worker = WorkflowWorker::default();
            let id = watch_fixture(
                &mut worker,
                &mut service,
                &directory.0,
                GameVersion::Poe1,
                false,
            );
            let query = bookmark(service.game_saved_trades(), &id)
                .unwrap()
                .query
                .clone();
            let run = LiveRun::default();
            worker
                .execute(
                    WorkflowJob::CheckLive(Locale::En, run.clone()),
                    &mut service,
                )
                .unwrap();
            let (sender, replies) = mpsc::channel();
            let sender = Arc::new(sender);
            let reply = Arc::downgrade(&sender);
            assert!(worker.start_live(&service, &reply).is_none());
            request.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(worker.next_timeout().is_none());

            run.cancel();
            assert!(matches!(
                worker.execute(WorkflowJob::CancelLiveCheck, &mut service),
                Ok(WorkflowUpdate::ManualChecking(false))
            ));
            worker
                .execute(WorkflowJob::MonitorLog(Some(log.clone())), &mut service)
                .unwrap();
            fs::write(log, "NewBuyer has joined the area.\n").unwrap();
            worker.log.as_mut().unwrap().1 = Instant::now();
            assert!(
                matches!(worker.poll_log(), Some(WorkflowUpdate::LogEvents(events)) if events.len() == 1)
            );
            let restarted = LiveRun::default();
            worker
                .execute(
                    WorkflowJob::CheckLive(Locale::En, restarted.clone()),
                    &mut service,
                )
                .unwrap();
            assert!(worker.start_live(&service, &reply).is_none());
            release.send(status).unwrap();
            let Job::LiveResponse(response) = replies.recv_timeout(Duration::from_secs(5)).unwrap()
            else {
                unreachable!("expected live response");
            };
            assert!(worker.finish_live(&mut service, response).is_none());
            assert!(worker.manual.is_some());
            assert!(!restarted.cancelled());

            assert!(matches!(
                service.search_prices(&PriceCheckRequest {
                    query,
                    league: "Standard".into(),
                    result_locale: Locale::En,
                    max_fetch: 10,
                    bypass_cache: true,
                }),
                Err(TradeClientError::RateLimited { retry_after }) if retry_after > Duration::from_secs(10)
            ));
            assert!(request.try_recv().is_err());
        }
    }
}
