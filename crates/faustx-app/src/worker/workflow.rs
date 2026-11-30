use std::{
    collections::VecDeque,
    path::PathBuf,
    time::{Duration, Instant},
};

use faustx_core::{
    CoreService, GameSavedTrades, Locale, MarketScope, PriceCheckRequest, SyncExchangeRequest,
    exchange::latest_completed_hour,
    live_search::{BookmarkKey, LiveSearchEntry, LiveSearchNotification, LiveSearchTracker},
    trade_client::TradeClientError,
    whisper::{ClientLogEvent, ClientLogTailer},
};

use crate::settings::ActiveLeagues;

use super::{JobError, TREND_HOURS, now};

const LOG_INTERVAL: Duration = Duration::from_secs(1);
const LIVE_INTERVAL: Duration = Duration::from_secs(60);

pub enum WorkflowJob {
    MonitorLog(Option<PathBuf>),
    WatchBookmark(BookmarkKey, bool),
    Periodic(Option<Locale>),
    CheckLive(Locale),
    CancelLiveCheck,
}

impl WorkflowJob {
    pub(super) fn is_live_stop(&self) -> bool {
        matches!(
            self,
            Self::WatchBookmark(_, false) | Self::Periodic(None) | Self::CancelLiveCheck
        )
    }
}

pub enum WorkflowUpdate {
    MonitoringLog(bool),
    LogEvents(Vec<ClientLogEvent>),
    LogStopped(String),
    WatchingBookmark(BookmarkKey, bool),
    Periodic(bool),
    ManualChecking(bool),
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

#[derive(Default)]
pub(super) struct WorkflowWorker {
    pub(super) active_leagues: ActiveLeagues,
    log: Option<(ClientLogTailer, Instant)>,
    live: LiveSearchTracker,
    watched: VecDeque<BookmarkKey>,
    periodic: Option<(Locale, Instant)>,
    manual: Option<(Locale, VecDeque<BookmarkKey>)>,
}

enum LiveCheckError {
    Permanent(String),
    Job(JobError),
}

impl WorkflowWorker {
    pub(super) fn new(active_leagues: ActiveLeagues) -> Self {
        Self {
            active_leagues,
            ..Self::default()
        }
    }

    pub(super) fn next_timeout(&self) -> Option<Duration> {
        self.log
            .as_ref()
            .map(|(_, deadline)| *deadline)
            .into_iter()
            .chain(self.periodic.map(|(_, deadline)| deadline))
            .chain(self.manual.as_ref().map(|_| Instant::now()))
            .min()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    pub(super) fn tick(&mut self, service: &mut CoreService) -> Option<WorkflowUpdate> {
        let time = Instant::now();
        if let Some((tailer, deadline)) = &mut self.log
            && *deadline <= time
        {
            *deadline = time + LOG_INTERVAL;
            match tailer.poll_events() {
                Ok(events) if !events.is_empty() => return Some(WorkflowUpdate::LogEvents(events)),
                Ok(_) => {}
                Err(error) => {
                    self.log = None;
                    return Some(WorkflowUpdate::LogStopped(error.to_string()));
                }
            }
        }
        if let Some((locale, pending)) = &mut self.manual {
            let locale = *locale;
            let id = pending
                .iter()
                .position(|id| self.watched.contains(id))
                .and_then(|index| {
                    drop(pending.drain(..index));
                    pending.pop_front()
                });
            if pending.is_empty() || id.is_none() {
                self.manual = None;
            }
            return Some(id.map_or_else(
                || WorkflowUpdate::ManualChecking(false),
                |id| self.check_live(service, locale, id),
            ));
        }
        if let Some((locale, deadline)) = self.periodic
            && deadline <= time
        {
            let id = self.watched.front()?.clone();
            self.watched.rotate_left(1);
            return Some(self.check_live(service, locale, id));
        }
        None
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
                                JobError::Detail(format!("{} · {error}", path.display()))
                            })
                    })
                    .transpose()?;
                Ok(WorkflowUpdate::MonitoringLog(self.log.is_some()))
            }
            WorkflowJob::WatchBookmark(id, enabled) => {
                if enabled && !self.watched.contains(&id) {
                    bookmark(service.game_saved_trades(), &id)?;
                    self.watched.push_back(id.clone());
                }
                if !enabled {
                    self.watched.retain(|watched| watched != &id);
                    self.live.reset(&id);
                    self.stop_if_empty();
                }
                Ok(WorkflowUpdate::WatchingBookmark(id, enabled))
            }
            WorkflowJob::Periodic(locale) => {
                self.periodic = locale
                    .filter(|_| !self.watched.is_empty())
                    .map(|locale| (locale, Instant::now()));
                Ok(WorkflowUpdate::Periodic(self.periodic.is_some()))
            }
            WorkflowJob::CheckLive(locale) => {
                if self.manual.is_none() && !self.watched.is_empty() {
                    self.manual = Some((locale, self.watched.clone()));
                }
                Ok(WorkflowUpdate::ManualChecking(self.manual.is_some()))
            }
            WorkflowJob::CancelLiveCheck => {
                self.manual = None;
                Ok(WorkflowUpdate::ManualChecking(false))
            }
        }
    }

    pub(super) fn reconcile(&mut self, store: &GameSavedTrades, edited: Option<&BookmarkKey>) {
        if let Some(id) = edited {
            self.live.reset(id);
        }
        self.watched.retain(|id| {
            let found = bookmark(store, id).is_ok();
            if !found {
                self.live.reset(id);
            }
            found
        });
        self.stop_if_empty();
    }

    fn stop_if_empty(&mut self) {
        if self.watched.is_empty() {
            self.periodic = None;
            self.manual = None;
        }
    }

    pub(super) fn stop_for_rate_limit(&mut self, seconds: u64) -> WorkflowUpdate {
        self.periodic = None;
        self.manual = None;
        WorkflowUpdate::LiveChecked {
            notifications: Vec::new(),
            periodic: false,
            checking: false,
            error: Some(JobError::RateLimit(seconds)),
        }
    }

    fn check_live(
        &mut self,
        service: &mut CoreService,
        locale: Locale,
        id: BookmarkKey,
    ) -> WorkflowUpdate {
        let result = self.check_bookmark(service, locale, &id);
        if let Some((_, deadline)) = &mut self.periodic {
            *deadline = Instant::now() + LIVE_INTERVAL;
        }
        let (notification, error) = match result {
            Ok(notification) => (notification, None),
            Err(LiveCheckError::Job(JobError::RateLimit(seconds))) => {
                return self.stop_for_rate_limit(seconds);
            }
            Err(LiveCheckError::Job(error)) => (None, Some(error)),
            Err(LiveCheckError::Permanent(reason)) => {
                self.watched.retain(|watched| watched != &id);
                self.live.reset(&id);
                self.stop_if_empty();
                return WorkflowUpdate::BookmarkStopped {
                    id,
                    reason,
                    periodic: self.periodic.is_some(),
                    checking: self.manual.is_some(),
                };
            }
        };
        WorkflowUpdate::LiveChecked {
            notifications: notification.into_iter().collect(),
            periodic: self.periodic.is_some(),
            checking: self.manual.is_some(),
            error,
        }
    }

    fn check_bookmark(
        &mut self,
        service: &mut CoreService,
        locale: Locale,
        id: &BookmarkKey,
    ) -> Result<Option<LiveSearchNotification>, LiveCheckError> {
        let bookmark = bookmark(service.game_saved_trades(), id).map_err(LiveCheckError::Job)?;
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
        let result = service
            .search_prices(&PriceCheckRequest {
                query: entry.query.clone(),
                league: market.league.clone(),
                result_locale: locale,
                max_fetch: 10,
                bypass_cache: true,
            })
            .map_err(|error| {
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
                    JobError::Detail(error) => {
                        JobError::Detail(format!("{} · {error}", bookmark.title))
                    }
                    error @ JobError::RateLimit(_) => error,
                })
            })?;
        let checked_at = now().map_err(LiveCheckError::Job)?;
        if entry.target_price.is_some()
            && service
                .exchange_snapshot(&market)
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
            .apply_result_with_rates(&entry, &result, checked_at, |amount, from, to| {
                service.convert_live_price_at(&market, amount, from, to, checked_at)
            }))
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
                .execute(WorkflowJob::WatchBookmark(key.clone(), true), service)
                .is_ok()
        );
        key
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
        assert!(worker.tick(&mut core).is_none());
        assert!(worker.next_timeout().is_some());
        fs::write(&path, "ReplacementBuyer has joined the area.\n").unwrap();
        worker.log.as_mut().unwrap().1 = Instant::now();
        assert!(worker.tick(&mut core).is_none());
        writeln!(
            OpenOptions::new().append(true).open(&path).unwrap(),
            "NewBuyer has joined the area."
        )
        .unwrap();
        worker.log.as_mut().unwrap().1 = Instant::now();
        let WorkflowUpdate::LogEvents(events) = worker.tick(&mut core).unwrap() else {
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
            worker.execute(WorkflowJob::CheckLive(Locale::En), &mut service),
            Ok(WorkflowUpdate::ManualChecking(true))
        ));
        assert!(requests.urls.lock().unwrap().is_empty());
        for checking in [true, false] {
            assert!(matches!(
                worker.tick(&mut service),
                Some(WorkflowUpdate::LiveChecked { error: None, checking: active, .. }) if active == checking
            ));
        }
        worker.active_leagues.set(game, "Second League");
        assert!(
            worker
                .execute(WorkflowJob::Periodic(Some(Locale::En)), &mut service)
                .is_ok()
        );
        assert!(matches!(
            worker.tick(&mut service),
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
            worker.execute(WorkflowJob::CheckLive(Locale::En), &mut service),
            Ok(WorkflowUpdate::ManualChecking(true))
        ));
        assert!(matches!(
            worker.tick(&mut service),
            Some(WorkflowUpdate::BookmarkStopped { id, reason, checking: true, .. })
                if id == invalid && reason.contains("400")
        ));
        assert_eq!(requests.urls.lock().unwrap().len(), 1);
        assert!(matches!(
            worker.execute(WorkflowJob::CancelLiveCheck, &mut service),
            Ok(WorkflowUpdate::ManualChecking(false))
        ));
        assert!(worker.tick(&mut service).is_none());
        assert_eq!(worker.watched.len(), 1);
        assert_eq!(worker.watched.front(), Some(&valid));
        assert!(matches!(
            worker.execute(WorkflowJob::Periodic(Some(Locale::En)), &mut service),
            Ok(WorkflowUpdate::Periodic(true))
        ));
        assert!(matches!(
            worker.tick(&mut service),
            Some(WorkflowUpdate::LiveChecked {
                error: None,
                periodic: true,
                ..
            })
        ));
        assert_eq!(requests.urls.lock().unwrap().len(), 2);
        worker.periodic.as_mut().unwrap().1 = Instant::now();
        assert!(matches!(
            worker.tick(&mut service),
            Some(WorkflowUpdate::BookmarkStopped { id, reason, periodic: false, .. })
                if id == valid && reason.contains("404")
        ));
        assert!(worker.tick(&mut service).is_none());
        assert_eq!(requests.urls.lock().unwrap().len(), 3);
    }

    #[test]
    fn automatic_checks_wait_only_while_enabled_and_stop_on_rate_limit() {
        let mut worker = WorkflowWorker::default();
        let mut core = CoreService::default();
        assert!(matches!(
            worker.execute(WorkflowJob::Periodic(Some(Locale::Ja)), &mut core),
            Ok(WorkflowUpdate::Periodic(false))
        ));
        worker
            .watched
            .push_back((GameVersion::Poe1, "bookmark".into()));
        assert!(worker.next_timeout().is_none());
        assert!(matches!(
            worker.execute(WorkflowJob::Periodic(Some(Locale::Ja)), &mut core),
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
}
