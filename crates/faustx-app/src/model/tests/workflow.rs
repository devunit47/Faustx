use std::time::Instant;

use faustx_core::{
    BookmarkPatch, GameSavedTrades, GameVersion, Locale, SavedTradeBookmark, SavedTradeStore,
    live_search::LiveSearchNotification, whisper::parse_client_log_line,
};

use super::{ITEM, empty_result, ready_model, receive_poe1_saved};
use crate::{
    model::{Model, price::searching},
    worker::{
        Event, Job, JobError, Output, TradeWait, TradeWaitReason,
        workflow::{LiveRun, WorkflowJob, WorkflowUpdate},
    },
};

#[test]
fn japanese_app_and_incoming_whisper_use_english_reply_commands() {
    use faustx_core::whisper::{WhisperAction, WhisperDirection};

    let mut model = Model::new(None, None);
    assert_eq!(model.settings.locale, Locale::Ja);
    assert_eq!(model.locale, Locale::Ja);
    let incoming = parse_client_log_line(
        "@From Buyer: こんにちは、Standardで3カオスで出品しているあなたの指輪を購入したいです",
    )
    .unwrap();
    model.receive(Event::Workflow(WorkflowUpdate::LogEvents(vec![incoming])));
    let row = model.workflow.whispers.front().unwrap();
    assert_eq!(row.trade.locale, Locale::Ja);
    assert_eq!(row.trade.direction, WhisperDirection::Incoming);
    for (action, expected) in [
        (WhisperAction::Thanks, "@Buyer Thanks!"),
        (WhisperAction::Wait, "@Buyer One moment, please."),
        (WhisperAction::Sold, "@Buyer Sorry, already sold."),
        (WhisperAction::Invite, "/invite Buyer"),
        (WhisperAction::Trade, "/tradewith Buyer"),
        (WhisperAction::Kick, "/kick Buyer"),
    ] {
        assert_eq!(
            model.whisper_command(row.id, action).as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn log_events_preserve_pending_jobs_and_track_area_by_player() {
    let (mut model, jobs) = ready_model();
    assert!(!model.workflow.monitoring_log);
    model.monitor_log(r#" "C:\fixture\Client.txt" "#);
    let Job::Workflow(WorkflowJob::MonitorLog(Some(path))) = jobs.try_recv().unwrap() else {
        unreachable!("expected a log path");
    };
    assert_eq!(path, std::path::Path::new(r"C:\fixture\Client.txt"));
    model.receive(Event::Complete(Ok(Output::Workflow(
        WorkflowUpdate::MonitoringLog(true),
    ))));
    model.submit(Job::Leagues(model.market.game), searching());
    let joined = parse_client_log_line("Buyer has joined the area.").unwrap();
    let whisper = parse_client_log_line(
        "@From Buyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
    )
    .unwrap();
    model.receive(Event::Workflow(WorkflowUpdate::LogEvents(
        std::iter::once(joined)
            .chain(std::iter::repeat_n(whisper, 31))
            .collect(),
    )));
    assert!(model.busy);
    assert!(model.workflow.player_in_area("buyer"));
    assert_eq!(model.workflow.whispers.len(), 30);
    assert_eq!(model.workflow.whispers.front().unwrap().id, 30);
    assert_eq!(model.workflow.whispers.back().unwrap().id, 1);
    model.workflow.dismiss_whisper(30);
    assert_eq!(model.workflow.whispers.front().unwrap().id, 29);
    let left = parse_client_log_line("Buyer has left the area.").unwrap();
    model.receive(Event::Workflow(WorkflowUpdate::LogEvents(vec![left])));
    assert!(!model.workflow.player_in_area("Buyer"));
    model.receive(Event::Workflow(WorkflowUpdate::LogStopped(
        "read failed".into(),
    )));
    assert!(!model.workflow.monitoring_log);
    assert!(model.workflow.log_error.is_some());
    assert!(model.busy);
}

#[test]
fn only_incoming_whispers_received_with_monitoring_and_toasts_enabled_are_shown() {
    let mut model = Model::new(None, None);
    let incoming = parse_client_log_line(
        "@From Buyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
    )
    .unwrap();
    let outgoing = parse_client_log_line(
        "@To Seller: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
    )
    .unwrap();
    let event = |entries| Event::Workflow(WorkflowUpdate::LogEvents(entries));

    model.receive(event(vec![incoming.clone()]));
    assert_eq!(model.workflow.toast_whispers().count(), 0);
    model.receive(Event::Workflow(WorkflowUpdate::MonitoringLog(true)));
    model.set_toast_notifications(false);
    model.receive(event(vec![incoming.clone()]));
    model.set_toast_notifications(true);
    assert_eq!(model.workflow.toast_whispers().count(), 0);
    model.receive(event(vec![outgoing, incoming.clone()]));

    let row = model.workflow.toast_whispers().next().unwrap();
    assert_eq!(row.trade.player, "Buyer");
    let id = row.id;
    assert!(!model.workflow.player_in_area("Buyer"));
    model.receive(event(vec![
        parse_client_log_line("Buyer has joined the area.").unwrap(),
    ]));
    assert!(model.workflow.player_in_area("Buyer"));
    model.workflow.dismiss_whisper(id);
    assert_eq!(model.workflow.toast_whispers().count(), 0);
    assert_eq!(model.workflow.whispers.len(), 2);
    assert_eq!(model.workflow.purchases.len(), 1);

    model.receive(event(vec![incoming]));
    model.set_toast_notifications(false);
    model.set_toast_notifications(true);
    assert_eq!(model.workflow.toast_whispers().count(), 0);
    assert_eq!(model.workflow.whispers.len(), 3);
}

#[test]
fn live_toasts_require_periodic_monitoring_and_can_be_dismissed_by_id() {
    let mut model = Model::new(None, None);
    let notice = LiveSearchNotification {
        game: GameVersion::Poe1,
        bookmark_id: "watch".into(),
        title: "Watch".into(),
        league: "Standard".into(),
        official_trade_url: empty_result().official_trade_url,
        matched_target_count: 0,
        matched_target_listings: Vec::new(),
        new_listings: vec![faustx_core::trade_client::PriceListing {
            id: "new".into(),
            amount: 2.,
            currency: "chaos".into(),
            account_name: None,
            seller_status: faustx_core::trade_client::SellerStatus::Unknown,
            tab_wide_price: false,
            instant_buyout: false,
            whisper: None,
            item_details: None,
            indexed_at: None,
            item_name: "Ring".into(),
            item_level: None,
        }],
        checked_at_unix_secs: 0,
    };
    let check = |periodic| WorkflowUpdate::LiveChecked {
        notifications: vec![notice.clone()],
        periodic,
        checking: false,
        error: None,
    };
    model.receive(Event::Complete(Ok(Output::Workflow(check(false)))));
    assert_eq!(model.workflow.toast_live_notices().count(), 0);

    model.receive(Event::Workflow(WorkflowUpdate::Periodic(true)));
    model.receive(Event::Workflow(check(true)));
    model.receive(Event::Workflow(check(true)));
    let id = model.workflow.toast_live_notices().next().unwrap().id;
    model.workflow.dismiss_live_notice(id);
    assert_eq!(model.workflow.toast_live_notices().count(), 1);
    model.workflow.dismiss_toasts();
    assert_eq!(model.workflow.toast_live_notices().count(), 0);
    assert_eq!(model.workflow.notifications.len(), 1);
}

#[test]
fn removing_last_watch_cancels_a_start_still_waiting_for_acknowledgement() {
    let (mut model, jobs) = ready_model();
    let key = (GameVersion::Poe1, "watch".into());
    model.workflow.watched.insert(key.clone());
    model.toggle_periodic_live();
    let Job::Workflow(WorkflowJob::Periodic(Some((_, run)))) = jobs.try_recv().unwrap() else {
        unreachable!("expected periodic check");
    };
    model.watch_bookmark(key);
    assert!(run.cancelled());
    model.receive(Event::Complete(Ok(Output::Workflow(
        WorkflowUpdate::Periodic(true),
    ))));
    assert!(!model.workflow.periodic);
    assert!(model.workflow.watched.is_empty());
}

proptest::proptest! {
#[test]
fn prop_stopped_manual_check_ignores_a_queued_result_after_restart(retry_after in 0_u64..3600, title in "[a-z]{1,20}") {
    use crate::worker::workflow::LiveUpdate;

    let (mut model, jobs) = ready_model();
    let key = (GameVersion::Poe1, "watch".into());
    model.workflow.watched.insert(key.clone());
    model.check_live();
    let Job::Workflow(WorkflowJob::CheckLive(_, old_run)) = jobs.try_recv().unwrap() else {
        unreachable!("expected manual check");
    };
    model.receive(Event::Complete(Ok(Output::Workflow(
        WorkflowUpdate::ManualChecking(true),
    ))));
    model.check_live();
    assert!(!model.workflow.checking_live);
    assert!(old_run.cancelled());
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Workflow(WorkflowJob::CancelLiveCheck))
    ));
    model.check_live();
    let Job::Workflow(WorkflowJob::CheckLive(_, new_run)) = jobs.try_recv().unwrap() else {
        unreachable!("expected restarted check");
    };
    model.receive(Event::Complete(Ok(Output::Workflow(
        WorkflowUpdate::ManualChecking(true),
    ))));

    model.receive(Event::LiveWorkflow(LiveUpdate {
        run: old_run,
        bookmark: Some(key.clone()),
        update: WorkflowUpdate::LiveChecked {
            notifications: vec![LiveSearchNotification {
                game: key.0,
                bookmark_id: key.1.clone(),
                title,
                league: "Standard".into(),
                official_trade_url: empty_result().official_trade_url,
                new_listings: Vec::new(),
                matched_target_count: 0,
                matched_target_listings: Vec::new(),
                checked_at_unix_secs: 0,
            }],
            periodic: false,
            checking: false,
            error: Some(JobError::RateLimit(TradeWait::site(retry_after))),
        },
    }));
    assert!(model.workflow.checking_live);
    assert!(model.trade_retry_wait().is_none());
    assert!(model.workflow.notifications.is_empty());
    model.receive(Event::LiveWorkflow(LiveUpdate {
        run: new_run,
        bookmark: Some(key),
        update: WorkflowUpdate::LiveChecked {
            notifications: Vec::new(),
            periodic: false,
            checking: false,
            error: None,
        },
    }));
    assert!(!model.workflow.checking_live);
}
}

#[test]
fn rate_limit_stops_periodic_checks_and_keeps_delivered_notifications() {
    let (mut model, jobs) = ready_model();
    assert!(!model.workflow.periodic);
    model.watch_bookmark((GameVersion::Poe1, "watch".into()));
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Workflow(WorkflowJob::WatchBookmark(_, Some(_))))
    ));
    model.receive(Event::Complete(Ok(Output::Workflow(
        WorkflowUpdate::WatchingBookmark(
            (GameVersion::Poe1, "watch".into()),
            Some(LiveRun::default()),
        ),
    ))));
    model.toggle_periodic_live();
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Workflow(WorkflowJob::Periodic(Some(_))))
    ));
    model.receive(Event::Complete(Ok(Output::Workflow(
        WorkflowUpdate::Periodic(true),
    ))));
    model.receive(Event::Workflow(WorkflowUpdate::LiveChecked {
        notifications: vec![LiveSearchNotification {
            game: GameVersion::Poe1,
            bookmark_id: "watch".into(),
            title: "Watch".into(),
            league: "Standard".into(),
            official_trade_url: empty_result().official_trade_url,
            matched_target_count: 0,
            matched_target_listings: Vec::new(),
            new_listings: Vec::new(),
            checked_at_unix_secs: 0,
        }],
        periodic: false,
        checking: false,
        error: Some(JobError::RateLimit(TradeWait::site(19))),
    }));
    assert!(!model.workflow.periodic);
    assert!(
        model
            .workflow
            .watched
            .contains(&(GameVersion::Poe1, "watch".into()))
    );
    assert_eq!(model.workflow.notifications.len(), 1);
    assert!(
        model
            .workflow
            .live_status
            .as_ref()
            .unwrap()
            .text(Locale::En)
            .contains("rate limit")
    );
    assert!(model.trade_retry_wait().is_some());
    assert!(!model.can_start_live());
    model.check_live();
    model.toggle_periodic_live();
    assert!(jobs.try_recv().is_err());
    model.workflow.periodic = true;
    model.workflow.checking_live = true;
    model.busy = true;
    model.toggle_periodic_live();
    model.check_live();
    assert!(!model.workflow.periodic);
    assert!(!model.workflow.checking_live);
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Workflow(WorkflowJob::Periodic(None)))
    ));
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Workflow(WorkflowJob::CancelLiveCheck))
    ));
    model.busy = false;
    model.workflow.periodic = false;
    model.workflow.checking_live = false;
    model.trade_retry = Some((Instant::now(), TradeWaitReason::Site));
    assert!(model.can_start_live());
    model.receive(Event::Complete(Ok(Output::Saved {
        saved: GameSavedTrades::default(),
        imported: None,
        edited: None,
        saved_game: None,
    })));
    assert!(model.workflow.watched.is_empty());
    assert!(model.workflow.notifications.is_empty());
}

#[test]
fn restored_settings_keep_both_leagues_and_start_monitors_off() -> std::io::Result<()> {
    let directory = crate::settings::tests::TestDirectory::new()?;
    let mut model = Model::new(None, Some(directory.0.clone()));
    model.update_leagues(GameVersion::Poe1, ["League One".into()]);
    model.select_league("League One".into());
    model.persist_settings();
    model.switch_game(GameVersion::Poe2);
    model.update_leagues(GameVersion::Poe2, ["League Two".into()]);
    model.select_league("League Two".into());
    model.locale = Locale::En;
    model.set_client_log_path("fixtures/Client.txt");
    model.workflow.monitoring_log = true;
    model.workflow.periodic = true;
    model.select_theme("tokyo-night");
    model.persist_settings();

    let mut restored = Model::new(None, Some(directory.0.clone()));
    assert_eq!(restored.locale, Locale::En);
    assert_eq!(restored.selected_theme_id(), "tokyo-night");
    assert_eq!(restored.market.game, GameVersion::Poe2);
    assert_eq!(restored.market.league, "League Two");
    assert_eq!(restored.workflow.log_path, "fixtures/Client.txt");
    assert!(!restored.workflow.monitoring_log);
    assert!(!restored.workflow.periodic);
    restored.switch_game(GameVersion::Poe1);
    assert_eq!(restored.market.league, "League One");
    restored.update_leagues(GameVersion::Poe1, ["New League".into()]);
    assert_eq!(
        restored.available_leagues(),
        ["League One", "New League", "Standard"]
    );
    Ok(())
}

#[test]
fn monitor_keeps_its_path_across_game_switch_and_restores_the_selected_game_on_stop() {
    let (mut model, jobs) = ready_model();
    let first = r"C:\Games\Path of Exile\logs\Client.txt";
    let second = r"C:\Games\Path of Exile 2\logs\Client.txt";
    model.set_client_log_path(first);
    model.set_client_log_path(second);
    assert_eq!(
        model.settings.client_log_path(GameVersion::Poe1),
        Some(first)
    );
    assert_eq!(
        model.settings.client_log_path(GameVersion::Poe2),
        Some(second)
    );
    model.switch_game(GameVersion::Poe2);
    assert_eq!(model.workflow.log_path, second);
    model.switch_game(GameVersion::Poe1);
    assert_eq!(model.workflow.log_path, first);

    model.monitor_log(second);
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Workflow(WorkflowJob::MonitorLog(Some(path))))
            if path == std::path::Path::new(second)
    ));
    model.switch_game(GameVersion::Poe2);
    model.switch_game(GameVersion::Poe1);
    assert!(model.workflow.log_path_locked());
    assert_eq!(model.workflow.log_path, second);
    model.receive(Event::Complete(Ok(Output::Workflow(
        WorkflowUpdate::MonitoringLog(true),
    ))));
    model.switch_game(GameVersion::Poe2);
    model.switch_game(GameVersion::Poe1);
    model.set_client_log_path("other/Client.txt");
    assert_eq!(model.workflow.log_path, second);
    assert_eq!(model.workflow.log_game, Some(GameVersion::Poe2));

    model.monitor_log("");
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Workflow(WorkflowJob::MonitorLog(None)))
    ));
    model.receive(Event::Complete(Ok(Output::Workflow(
        WorkflowUpdate::MonitoringLog(false),
    ))));
    assert!(!model.workflow.log_path_locked());
    assert_eq!(model.workflow.log_path, first);
}

#[test]
fn saved_trade_filter_preserves_watch_after_moving_the_bookmark()
-> Result<(), faustx_core::SavedTradeError> {
    let (mut model, jobs) = ready_model();
    model.parse_clipboard(ITEM.to_owned(), None, false);
    let search = model.current_search().unwrap();
    let mut store = SavedTradeStore::default();
    let source = store.create_folder("Source")?;
    let target = store.create_folder("Target")?;
    let id = store.add_bookmark(
        &source,
        SavedTradeBookmark {
            id: String::new(),
            title: search.title,
            game: search.query.game,
            league: search.league,
            query: search.query,
            tags: vec!["fixture".into()],
            appraisal: search.appraisal,
            note: String::new(),
            target_price_note: "3 chaos".into(),
            follow_active_league: false,
            target_price: None,
            alert_only_under_target: false,
        },
    )?;
    model.local.saved.poe1 = store.clone();
    model.set_saved_folder(GameVersion::Poe1, Some(source));
    let bookmark = model.saved_bookmarks("fixture").next().unwrap().1;
    model.watch_bookmark((bookmark.game, bookmark.id.clone()));
    assert!(
        matches!(jobs.try_recv(), Ok(Job::Workflow(WorkflowJob::WatchBookmark(watched, Some(_)))) if watched == (GameVersion::Poe1, id.clone()))
    );
    model.receive(Event::Complete(Ok(Output::Workflow(
        WorkflowUpdate::WatchingBookmark((GameVersion::Poe1, id.clone()), Some(LiveRun::default())),
    ))));
    store.update_bookmark(
        &id,
        BookmarkPatch {
            folder_id: Some(target.clone()),
            ..Default::default()
        },
    )?;
    receive_poe1_saved(&mut model, store, Some((GameVersion::Poe1, id.clone())));
    assert_eq!(model.saved_bookmarks("fixture").count(), 0);
    model.set_saved_folder(GameVersion::Poe1, Some(target));
    let bookmark = model.saved_bookmarks("fixture").next().unwrap().1;
    assert_eq!(bookmark.id, id);
    assert_eq!(bookmark.target_price_note, "3 chaos");
    assert!(
        model
            .workflow
            .watched
            .contains(&(bookmark.game, bookmark.id.clone()))
    );
    Ok(())
}
