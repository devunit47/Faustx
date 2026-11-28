use std::{
    collections::VecDeque,
    path::PathBuf,
    time::{Duration, Instant},
};

use faustx_core::{
    BulkAssessRequest, BulkValuationReport, CoreService, Locale, MarketScope, PriceCheckRequest,
    SavedTradeStore, SyncExchangeRequest,
    live_search::{LiveSearchEntry, LiveSearchNotification, LiveSearchTracker},
    parse_bulk_text,
    whisper::{ClientLogEvent, ClientLogTailer},
};

use crate::settings::ActiveLeagues;

use super::{JobError, TREND_HOURS, detail, now};

const LOG_INTERVAL: Duration = Duration::from_secs(1);
const LIVE_INTERVAL: Duration = Duration::from_secs(60);

pub enum WorkflowJob {
    MonitorLog(Option<PathBuf>),
    WatchBookmark(String, bool),
    Periodic(Option<Locale>),
    CheckLive(Locale),
    AssessBulk(MarketScope, String),
}

pub enum WorkflowUpdate {
    MonitoringLog(bool),
    LogEvents(Vec<ClientLogEvent>),
    LogStopped(String),
    WatchingBookmark(String, bool),
    Periodic(bool),
    LiveChecked {
        notifications: Vec<LiveSearchNotification>,
        periodic: bool,
        error: Option<JobError>,
    },
    BulkAssessed(BulkValuationReport, Option<String>),
}

#[derive(Default)]
pub(super) struct WorkflowWorker {
    pub(super) active_leagues: ActiveLeagues,
    log: Option<(ClientLogTailer, Instant)>,
    live: LiveSearchTracker,
    watched: VecDeque<String>,
    periodic: Option<(Locale, Instant)>,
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
        if let Some((locale, deadline)) = self.periodic
            && deadline <= time
        {
            let id = self.watched.front()?.clone();
            self.watched.rotate_left(1);
            let update = self.check_live(service, locale, [id]);
            if self.periodic.is_some() {
                self.periodic = Some((locale, Instant::now() + LIVE_INTERVAL));
            }
            return Some(update);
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
                    bookmark(service.saved_trades(), &id)?;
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
                let update = self.check_live(service, locale, self.watched.clone());
                if self.periodic.is_some() {
                    self.periodic = Some((locale, Instant::now() + LIVE_INTERVAL));
                }
                Ok(update)
            }
            WorkflowJob::AssessBulk(market, text) => assess_bulk(service, market, &text),
        }
    }

    pub(super) fn reconcile(&mut self, store: &SavedTradeStore, edited: Option<&str>) {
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
        }
    }

    pub(super) fn stop_for_rate_limit(&mut self, seconds: u64) -> Option<WorkflowUpdate> {
        self.periodic.take().map(|_| WorkflowUpdate::LiveChecked {
            notifications: Vec::new(),
            periodic: false,
            error: Some(JobError::RateLimit(seconds)),
        })
    }

    fn check_live(
        &mut self,
        service: &mut CoreService,
        locale: Locale,
        ids: impl IntoIterator<Item = String>,
    ) -> WorkflowUpdate {
        let mut notifications = Vec::new();
        let mut first_error = None;
        for id in ids {
            match self.check_bookmark(service, locale, &id) {
                Ok(notification) => notifications.extend(notification),
                Err(error @ JobError::RateLimit(_)) => {
                    self.periodic = None;
                    first_error = Some(error);
                    break;
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        WorkflowUpdate::LiveChecked {
            notifications,
            periodic: self.periodic.is_some(),
            error: first_error,
        }
    }

    fn check_bookmark(
        &mut self,
        service: &mut CoreService,
        locale: Locale,
        id: &str,
    ) -> Result<Option<LiveSearchNotification>, JobError> {
        let bookmark = bookmark(service.saved_trades(), id)?;
        let market = MarketScope {
            game: bookmark.game,
            league: bookmark
                .effective_league(self.active_leagues.get(bookmark.game))
                .to_owned(),
        };
        let entry = LiveSearchEntry {
            bookmark_id: id.to_owned(),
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
            .map_err(|error| match JobError::from(error) {
                JobError::Detail(error) => {
                    JobError::Detail(format!("{} · {error}", bookmark.title))
                }
                error @ JobError::RateLimit(_) => error,
            })?;
        let checked_at = now()?;
        if entry.target_price.is_some() && service.exchange_snapshot(&market).is_none() {
            drop(service.load_cached_exchange(&SyncExchangeRequest {
                market: market.clone(),
                now_unix_secs: checked_at,
                hours: TREND_HOURS,
            }));
        }
        Ok(self
            .live
            .apply_result_with_rates(&entry, &result, checked_at, |amount, from, to| {
                service.convert_live_price(&market, amount, from, to)
            }))
    }
}

fn bookmark<'a>(
    store: &'a SavedTradeStore,
    id: &str,
) -> Result<&'a faustx_core::SavedTradeBookmark, JobError> {
    store
        .folders
        .iter()
        .flat_map(|folder| &folder.bookmarks)
        .find(|bookmark| bookmark.id == id)
        .ok_or_else(|| JobError::Detail(format!("Bookmark unavailable · {id}")))
}

fn assess_bulk(
    service: &mut CoreService,
    market: MarketScope,
    text: &str,
) -> Result<WorkflowUpdate, JobError> {
    let items = parse_bulk_text(text);
    let cache_warning = if service.exchange_snapshot(&market).is_none() {
        service
            .load_cached_exchange(&SyncExchangeRequest {
                market: market.clone(),
                now_unix_secs: now()?,
                hours: TREND_HOURS,
            })
            .err()
            .map(|error| error.to_string())
    } else {
        None
    };
    let report = service
        .assess_bulk_with_reference(&BulkAssessRequest { market, items }, false)
        .map_err(|error| detail(&error))?;
    Ok(WorkflowUpdate::BulkAssessed(report, cache_warning))
}

#[cfg(test)]
mod tests {
    use std::{
        fs::{self, OpenOptions},
        io::Write as _,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;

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
        use faustx_core::{
            GameVersion, SavedTradeBookmark,
            http::{HttpError, HttpResponse, HttpTransport},
        };
        use serde_json::{Value, json};
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct SearchRequests(Mutex<Vec<String>>);
        impl HttpTransport for SearchRequests {
            fn get(&self, _: &str) -> Result<HttpResponse, HttpError> {
                Err(HttpError::Timeout)
            }

            fn post_json(&self, url: &str, _: &Value) -> Result<HttpResponse, HttpError> {
                self.0.lock().unwrap().push(url.to_owned());
                Ok(HttpResponse {
                    status: 200,
                    headers: std::collections::BTreeMap::new(),
                    body: json!({"id":"search","result":[]}).to_string(),
                })
            }
        }

        let requests = Arc::new(SearchRequests::default());
        let mut service = CoreService::with_transport(
            faustx_data::Catalog::builtin_seed(),
            requests.clone(),
            None,
        );
        let game = GameVersion::Poe2;
        let query = faustx_core::trade_import::parse_trade_import(
            "{}",
            game,
            Locale::En,
            service.catalog(),
        )
        .unwrap()
        .query;
        let folder = service.create_folder("Test".into()).unwrap();
        let mut active = ActiveLeagues::default();
        active.set(GameVersion::Poe1, "Other Game");
        active.set(game, "First League");
        let mut worker = WorkflowWorker::new(active);
        for follow_active_league in [true, false] {
            let id = service
                .add_bookmark(
                    &folder,
                    SavedTradeBookmark {
                        id: String::new(),
                        title: "Fixture".into(),
                        game,
                        league: "Fixed".into(),
                        query: query.clone(),
                        tags: vec![],
                        note: String::new(),
                        target_price_note: String::new(),
                        follow_active_league,
                        target_price: None,
                        alert_only_under_target: false,
                    },
                )
                .unwrap();
            assert!(
                worker
                    .execute(WorkflowJob::WatchBookmark(id, true), &mut service)
                    .is_ok()
            );
        }
        assert!(matches!(
            worker.execute(WorkflowJob::CheckLive(Locale::En), &mut service),
            Ok(WorkflowUpdate::LiveChecked { error: None, .. })
        ));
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
            *requests.0.lock().unwrap(),
            [
                "https://www.pathofexile.com/api/trade2/search/poe2/First%20League",
                "https://www.pathofexile.com/api/trade2/search/poe2/Fixed",
                "https://www.pathofexile.com/api/trade2/search/poe2/Second%20League",
            ]
        );
    }

    #[test]
    fn automatic_checks_wait_only_while_enabled_and_stop_on_rate_limit() {
        let mut worker = WorkflowWorker::default();
        let mut core = CoreService::default();
        assert!(matches!(
            worker.execute(WorkflowJob::Periodic(Some(Locale::Ja)), &mut core),
            Ok(WorkflowUpdate::Periodic(false))
        ));
        worker.watched.push_back("bookmark".into());
        assert!(worker.next_timeout().is_none());
        assert!(matches!(
            worker.execute(WorkflowJob::Periodic(Some(Locale::Ja)), &mut core),
            Ok(WorkflowUpdate::Periodic(true))
        ));
        assert!(worker.next_timeout().is_some());
        assert!(matches!(
            worker.stop_for_rate_limit(17),
            Some(WorkflowUpdate::LiveChecked {
                periodic: false,
                error: Some(JobError::RateLimit(17)),
                ..
            })
        ));
        assert!(worker.next_timeout().is_none());
        assert_eq!(worker.watched.len(), 1);
        worker.reconcile(&SavedTradeStore::default(), None);
        assert!(worker.watched.is_empty());
    }
}
