use std::collections::HashMap;
use std::time::{Duration, Instant};

use faustx_core::{CoreService, GameVersion, Locale};
use faustx_data::Catalog;

use super::{ITEM, ready_model};
use crate::{
    model::{ClipboardLoad, Message, ModBounds, ModRow, Model, unknown_base_type},
    settings::game_key,
    worker::{Event, Job, JobError, Output, TradeWaitReason},
};

#[test]
fn catalog_sync_reparses_open_item_and_preserves_checked_filters() {
    use faustx_data::TradeData;

    let game = GameVersion::Poe1;
    let (mut model, _) = ready_model();
    let text = "アイテムクラス: 鎧\nレアリティ: マジック\n逃亡する シンジケートの服\n--------\n{ プレフィックスモッド「逃亡する」 (ティア: 1) — 防御, 回避力 }\n回避力 +462(401-500)\n最大ライフ +80";
    model.catalog_syncing.insert(game);
    assert_eq!(
        model.parse_clipboard(text.into(), Some(game), false),
        ClipboardLoad::New
    );
    let selection = model.item.as_mut().unwrap();
    assert!(unknown_base_type(&selection.item));
    assert!(selection.item.modifiers[0].stat_id.is_none());
    let life_row = ModRow::Modifier(1);
    let bounds = ModBounds {
        min: Some(75.0),
        max: None,
    };
    assert!(selection.set_bounds(life_row, bounds));
    selection.margin = 25;
    selection.show_hidden_mods = true;

    let mut catalog = Catalog::builtin_seed();
    let report = catalog.merge_trade_data(
            game,
            TradeData {
                items: r#"{"result":[{"id":"armour","entries":[{"type":"Syndicate's Garb"}]}]}"#,
                stats: r#"{"result":[{"id":"explicit","entries":[{"id":"explicit.stat_53045048","text":"+# to Evasion Rating (Local)"}]}]}"#,
                static_data: r#"{"result":[]}"#,
            },
            TradeData {
                items: r#"{"result":[{"id":"armour","entries":[{"type":"シンジケートの服"}]}]}"#,
                stats: r#"{"result":[{"id":"explicit","entries":[{"id":"explicit.stat_53045048","text":"回避力 +# (ローカル)"}]}]}"#,
                static_data: r#"{"result":[]}"#,
            },
        ).unwrap();
    model.receive(Event::CatalogSynced(
        game,
        CoreService::new(catalog).dictionary(),
        report,
        None,
    ));

    assert!(!model.catalog_syncing(game));
    let selection = model.item.as_mut().unwrap();
    assert_eq!(selection.item.base_type, "シンジケートの服");
    assert_eq!(
        selection.item.modifiers[0].stat_id.as_deref(),
        Some("explicit.stat_53045048")
    );
    assert_eq!(selection.mods, [false, true]);
    assert_eq!(selection.bounds(life_row), bounds);
    assert_eq!(selection.margin, 25);
    assert!(selection.show_hidden_mods);
    selection.set_all_filters(true);
    assert_eq!(selection.mods, [true, true]);
}

#[test]
fn clipboard_catalog_miss_limits_automatic_sync_to_one_attempt_per_game() -> std::io::Result<()> {
    let directory = crate::settings::tests::TestDirectory::new()?;
    let (mut model, jobs) = ready_model();
    let unknown = "アイテムクラス: 指輪\nレアリティ: ノーマル\n未知の指輪";
    let first = GameVersion::Poe1;
    let second = GameVersion::Poe2;
    assert_eq!(
        model.parse_clipboard(unknown.into(), Some(first), false),
        ClipboardLoad::New
    );
    assert!(!jobs.try_iter().any(|job| matches!(job, Job::Catalog(_))));
    model.data_dir = Some(directory.0.clone());
    model.trade_retry = Some((
        Instant::now() + Duration::from_secs(600),
        TradeWaitReason::Site,
    ));
    model.parse_clipboard(unknown.into(), Some(first), false);
    assert!(!jobs.try_iter().any(|job| matches!(job, Job::Catalog(_))));

    model.trade_retry = None;
    for text in [
        ITEM,
        "アイテムクラス: 指輪\nレアリティ: ノーマル\n二つ石の指輪",
        "アイテムクラス: 臓器\nテンプラーの旗",
        "アイテムクラス: 臓器\nテンプラーの旗\n--------\n腕",
    ] {
        assert_eq!(
            model.parse_clipboard(text.into(), Some(first), false),
            ClipboardLoad::New
        );
        assert!(
            !jobs.try_iter().any(|job| matches!(job, Job::Catalog(_))),
            "{text}"
        );
    }

    for game in [first, second] {
        // Switch offline so the seed catalog's normal startup sync does not mask the miss.
        let data_dir = model.data_dir.take();
        model.switch_game(game);
        model.data_dir = data_dir;
        assert_eq!(
            model.parse_clipboard(unknown.into(), Some(game), false),
            ClipboardLoad::New
        );
        assert!(
            jobs.try_iter()
                .any(|job| matches!(job, Job::Catalog(g) if g == game))
        );
        model.receive(Event::CatalogSyncFailed(
            game,
            JobError::Detail("fixture".into()),
        ));
        model.parse_clipboard(unknown.replace("未知", "新種"), Some(game), false);
        assert!(!jobs.try_iter().any(|job| matches!(job, Job::Catalog(_))));
    }
    Ok(())
}

#[test]
fn leagues_preserve_order_and_selection() {
    let (mut model, _jobs) = ready_model();
    let game = model.market.game;
    assert_eq!(model.available_leagues(), ["Standard"]);
    model.update_leagues(
        game,
        ["Current", "Current", "", "HC SSF Current"].map(str::to_owned),
    );
    assert_eq!(model.available_leagues(), ["Current", "Standard"]);
    model.parse_clipboard(ITEM.into(), None, false);
    model.search_prices();
    let revision = model.in_flight_trade.as_ref().unwrap().results_revision;
    model.select_league("Standard".into());
    model.select_league("HC SSF Current".into());
    assert_eq!(model.market.league, "Standard");
    assert_eq!(model.price_results_revision, revision);
    model.select_league("Current".into());
    assert_eq!(model.market.league, "Current");
    assert_ne!(model.price_results_revision, revision);
}

#[test]
fn observed_exchange_leagues_are_public_fallback_candidates() {
    let (mut model, _) = ready_model();
    let market = model.market.clone();
    model.apply(Output::WatchedRates(Box::new(
        crate::worker::WatchedRatesOutput {
            market,
            major_rate: None,
            prices: HashMap::new(),
            trends: HashMap::new(),
            latest_hour: None,
            observed_leagues: [
                "Current",
                "Hardcore",
                "HC Solo Self-Found",
                "Other (PL88398)",
            ]
            .map(str::to_owned)
            .into(),
        },
    )));
    let leagues = model.available_leagues();
    assert!(leagues.iter().any(|league| league == "Current"));
    assert!(leagues.iter().any(|league| league == "Hardcore"));
    assert!(!leagues.iter().any(|league| league.contains("PL88398")));
    assert!(!leagues.iter().any(|league| league == "HC Solo Self-Found"));
}

#[test]
fn observed_exchange_leagues_do_not_extend_official_candidates() {
    let (mut model, _) = ready_model();
    let game = model.market.game;
    model.apply(Output::Leagues(
        game,
        ["Current", "Standard", "Official (PL12345)"]
            .map(str::to_owned)
            .to_vec(),
    ));
    model.apply(Output::WatchedRates(Box::new(
        crate::worker::WatchedRatesOutput {
            market: model.market.clone(),
            major_rate: None,
            prices: HashMap::new(),
            trends: HashMap::new(),
            latest_hour: None,
            observed_leagues: ["Event", "Other (PL88398)"].map(str::to_owned).into(),
        },
    )));
    assert_eq!(
        model.available_leagues(),
        ["Current", "Standard", "Official (PL12345)"]
    );
}

#[test]
fn startup_league_sync_persists_lists_without_interrupting_foreground_work() -> std::io::Result<()>
{
    let directory = crate::settings::tests::TestDirectory::new()?;
    let (mut model, jobs) = ready_model();
    model.data_dir = Some(directory.0.clone());
    model.select_league("Standard".into());
    let game = model.market.game;
    let message = Message::new("取得中", "Fetching");
    model.submit(Job::Leagues(game), message);
    assert!(matches!(jobs.try_recv(), Ok(Job::Leagues(_))));
    model.receive(Event::LeaguesSynced(
        game,
        ["Current", "Standard"].map(str::to_owned).to_vec(),
    ));
    assert!(model.busy);
    assert_eq!(model.status.text(Locale::En), "Fetching");
    assert_eq!(model.market.league, "Standard");
    model.receive(Event::Complete(Err(JobError::Detail("offline".into()))));
    model.receive(Event::LeaguesSynced(
        GameVersion::Poe2,
        ["Standard", "Hardcore", "Dawn"].map(str::to_owned).to_vec(),
    ));
    assert!(model.can_submit());
    assert_eq!(model.status.text(Locale::En), "Operation failed · offline");
    let restored = Model::new(None, Some(directory.0.clone()));
    assert_eq!(restored.market.league, "Standard");
    assert_eq!(restored.available_leagues(), ["Current", "Standard"]);
    assert_eq!(restored.settings.resolved_league(GameVersion::Poe2), "Dawn");
    assert!(
        restored
            .settings
            .leagues_synced_at
            .contains_key(game_key(game))
    );
    assert!(restored.settings.leagues_synced_at.contains_key("poe2"));
    Ok(())
}

#[test]
fn startup_league_sync_preserves_unreadable_settings() -> std::io::Result<()> {
    let directory = crate::settings::tests::TestDirectory::new()?;
    let path = directory.0.join("settings.json");
    for original in ["{", r#"{"schema_version":2,"theme_id":"tokyo-night"}"#] {
        std::fs::write(&path, original)?;
        let mut model = Model::new(None, Some(directory.0.clone()));
        let warning = model.settings_warning.clone().unwrap();
        model.receive(Event::LeaguesSynced(
            model.market.game,
            vec!["Current".into()],
        ));
        assert_eq!(model.available_leagues(), ["Current"]);
        assert_eq!(std::fs::read_to_string(&path)?, original);
        assert_eq!(model.settings_warning.as_deref(), Some(warning.as_str()));
    }
    Ok(())
}

#[test]
fn league_sync_replaces_expired_selection_and_keeps_newer_manual_list() {
    let (mut model, _) = ready_model();
    let game = model.market.game;
    model
        .settings
        .leagues
        .insert(game_key(game).into(), "Expired".into());
    model.market.league = "Expired".into();
    model.receive(Event::LeaguesSynced(game, vec!["Current".into()]));
    assert_eq!(model.market.league, "Current");
    model.receive(Event::Complete(Ok(Output::Leagues(
        game,
        vec!["New".into()],
    ))));
    model.receive(Event::LeaguesSynced(game, vec!["Current".into()]));
    assert_eq!(model.available_leagues(), ["New"]);
    assert_eq!(model.status.text(Locale::En), "Leagues updated");
}

#[test]
fn league_sync_prefers_a_public_challenge_and_preserves_explicit_private_selection() {
    let (mut model, _) = ready_model();
    let game = model.market.game;
    let leagues = [
        "Private Gauntlet (PL12345)",
        "Standard (PL999)",
        "Standard",
        "Current",
    ]
    .map(str::to_owned)
    .to_vec();
    model.receive(Event::LeaguesSynced(game, leagues.clone()));
    assert_eq!(model.market.league, "Current");
    assert_eq!(model.available_leagues(), leagues);
    model.select_league(leagues[0].clone());
    model.receive(Event::LeaguesSynced(game, leagues));
    assert_eq!(model.market.league, "Private Gauntlet (PL12345)");
}
