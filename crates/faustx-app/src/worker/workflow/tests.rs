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

fn check_once(worker: &mut WorkflowWorker, service: &mut CoreService) -> Option<WorkflowUpdate> {
    let (sender, replies) = mpsc::channel();
    let sender = Arc::new(sender);
    if let Some(result) = worker.start_live(service, &Arc::downgrade(&sender)) {
        return Some(result.update);
    }
    worker.flight.as_ref()?;
    let Job::LiveResponse(response) = replies.recv_timeout(Duration::from_secs(5)).unwrap() else {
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
    let path = std::env::temp_dir().join(format!("faustx-log-{}-{nonce}.txt", std::process::id()));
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
    let mut service =
        CoreService::with_transport(faustx_data::Catalog::builtin_seed(), requests.clone(), None);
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
    let mut service =
        CoreService::with_transport(faustx_data::Catalog::builtin_seed(), requests.clone(), None);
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
        worker.stop_for_rate_limit(TradeWait::site(17)),
        WorkflowUpdate::LiveChecked {
            periodic: false,
            error: Some(JobError::RateLimit(TradeWait { seconds: 17, .. })),
            ..
        }
    ));
    assert!(worker.next_timeout().is_none());
    assert_eq!(worker.watched.len(), 1);
    worker.reconcile(&GameSavedTrades::default(), None);
    assert!(worker.watched.is_empty());
}

#[test]
fn appraisal_overwrite_resets_a_watched_bookmarks_baseline() {
    use crate::{
        model::Model,
        worker::{Event, Output, Search, execute},
    };
    use faustx_core::trade_client::PriceSummary;

    let directory = crate::settings::tests::TestDirectory::new().unwrap();
    let mut service = CoreService::default();
    let mut worker = WorkflowWorker::default();
    let (sender, jobs) = mpsc::channel();
    let mut model = Model::new(Some(Arc::new(sender)), None);
    model.dictionary = Some(service.dictionary());
    model.load_manual_clipboard(Ok(Some(
        "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\nItem Level: 84"
            .into(),
    )));
    model.save_prices();
    model.receive(Event::Complete(execute(
        jobs.try_recv().unwrap(),
        Some(&directory.0),
        &mut service,
        &mut worker,
    )));
    let bookmark = model.local.saved.poe1.folders[0].bookmarks[0].clone();
    let key = (bookmark.game, bookmark.id.clone());
    worker
        .execute(
            WorkflowJob::WatchBookmark(key.clone(), Some(LiveRun::default())),
            &mut service,
        )
        .unwrap();
    model.replay_bookmark(
        Search {
            query: bookmark.query.clone(),
            appraisal: bookmark.appraisal,
            title: bookmark.title.clone(),
            league: bookmark.league.clone(),
        },
        key.1.clone(),
    );
    assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
    model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
    let entry = LiveSearchEntry {
        bookmark_id: key.1.clone(),
        title: bookmark.title,
        game: key.0,
        league: bookmark.league,
        query: bookmark.query,
        enabled: true,
        target_price: None,
        alert_only_under_target: false,
    };
    let mut result = PriceCheckResult {
        search_id: String::new(),
        remaining_ids: Vec::new(),
        total: None,
        listings: Vec::new(),
        summary: PriceSummary {
            count: 0,
            by_currency: std::collections::BTreeMap::new(),
        },
        official_trade_url: String::new(),
    };
    assert!(worker.live.apply_result(&entry, &result, 1).is_none());
    let listing = |id| {
        serde_json::from_value(json!({
            "id": id, "amount": 1, "currency": "chaos", "item_name": "Two-Stone Ring"
        }))
        .unwrap()
    };
    result.listings.push(listing("before"));
    assert!(worker.live.apply_result(&entry, &result, 2).is_some());

    // Change the snapshot without changing the query, so only reconciliation can reset the baseline.
    model.update_trade_filters(|item| item.show_hidden_mods = !item.show_hidden_mods);
    model.overwrite_prices();
    let output = execute(
        jobs.try_recv().unwrap(),
        Some(&directory.0),
        &mut service,
        &mut worker,
    )
    .unwrap();
    let Output::Saved { saved, edited, .. } = output else {
        unreachable!("expected an edited bookmark");
    };
    assert_eq!(edited.as_ref(), Some(&key));
    assert_eq!(
        saved.find_bookmark(key.0, &key.1).unwrap().query,
        entry.query
    );
    assert!(worker.watched.contains(&key));
    result.listings.push(listing("new-baseline"));
    assert!(worker.live.apply_result(&entry, &result, 3).is_none());
    result.listings.push(listing("after"));
    let notification = worker.live.apply_result(&entry, &result, 4).unwrap();
    assert_eq!(notification.new_listings.len(), 1);
    assert_eq!(notification.new_listings[0].id, "after");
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
