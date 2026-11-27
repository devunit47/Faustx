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
    log: Option<(ClientLogTailer, Instant)>,
    live: LiveSearchTracker,
    watched: VecDeque<String>,
    periodic: Option<(Locale, Instant)>,
}

impl WorkflowWorker {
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
        service: &CoreService,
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
        service: &CoreService,
        locale: Locale,
        id: &str,
    ) -> Result<Option<LiveSearchNotification>, JobError> {
        let bookmark = bookmark(service.saved_trades(), id)?;
        let result = service
            .search_prices(&PriceCheckRequest {
                query: bookmark.query.clone(),
                league: bookmark.league.clone(),
                result_locale: locale,
                max_fetch: 10,
            })
            .map_err(|error| match JobError::from(error) {
                JobError::Detail(error) => {
                    JobError::Detail(format!("{} · {error}", bookmark.title))
                }
                error @ JobError::RateLimit(_) => error,
            })?;
        let entry = LiveSearchEntry {
            bookmark_id: id.to_owned(),
            title: bookmark.title.clone(),
            game: bookmark.game,
            league: bookmark.league.clone(),
            query: bookmark.query.clone(),
            enabled: true,
        };
        Ok(self.live.apply_result(&entry, &result, now()?))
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
        .assess_bulk(&BulkAssessRequest { market, items })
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
