use std::{
    collections::BTreeMap,
    fs,
    sync::{Arc, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

use faustx_core::{
    CoreService, CorruptedFilter, FracturedFilter, GameVersion, SavedTradeStore,
    SearchHistoryStore, TradeStatus,
    trade_client::{PriceCheckResult, PriceSummary},
};
use faustx_data::{Locale, LookupKind, LookupRequest};

use crate::{
    model::{ItemSelection, MinimumFilter, ModRow, Model},
    worker::{
        Event, HISTORY_FILE, HistoryAction, Job, JobError, LocalData, SavedAction, Search,
        storage::{edit_history, history, lookup_search, record_search, saved},
    },
};

#[test]
fn renaming_a_saved_folder_persists_its_title_and_keeps_its_bookmarks() {
    use faustx_core::saved_trades_file_name;

    let directory = crate::settings::tests::TestDirectory::new().unwrap();
    let mut service = CoreService::default();
    let (sender, jobs) = mpsc::channel();
    let mut model = Model::new(Some(Arc::new(sender)), None);
    model.receive(Event::Ready {
        dictionary: service.dictionary(),
        catalog_file_modified_at: None,
        catalog_syncing: Vec::new(),
        local: LocalData::default(),
        warnings: Vec::new(),
    });
    let game = GameVersion::Poe2;
    model.switch_game(game);
    model.import_official_clipboard(Ok(Some(r#"{"type":"Divine Orb"}"#.into())));
    let Job::Saved(import) = jobs.try_recv().unwrap() else {
        unreachable!("expected an import job");
    };
    model.receive(Event::Complete(saved(
        &mut service,
        Some(&directory.0),
        import,
    )));
    let before = service.saved_trades_for(game).folders[0].clone();
    assert_eq!(before.bookmarks.len(), 1);
    model.set_saved_folder(game, Some(before.id.clone()));
    model.save_action(SavedAction::RenameFolder(
        game,
        before.id.clone(),
        "相場監視".into(),
    ));
    let Job::Saved(rename @ SavedAction::RenameFolder(..)) = jobs.try_recv().unwrap() else {
        unreachable!("expected a rename job");
    };
    model.receive(Event::Complete(saved(
        &mut service,
        Some(&directory.0),
        rename,
    )));

    let persisted =
        SavedTradeStore::load_from_path(directory.0.join(saved_trades_file_name(game))).unwrap();
    let after = &persisted.folders[0];
    assert_eq!(after.id, before.id);
    assert_eq!(after.title, "相場監視");
    assert_eq!(after.bookmarks, before.bookmarks);
    assert_eq!(model.local.saved.get(game), &persisted);
    assert_eq!(model.saved_folder(game), Some(before.id.as_str()));
    assert!(model.local.saved.get(GameVersion::Poe1).folders.is_empty());
}

#[test]
fn official_import_saves_compressed_urls_and_json_in_the_imported_folder() {
    use faustx_core::{saved_trades_file_name, trade_import::IMPORTED_FOLDER_TITLE};

    let directory = crate::settings::tests::TestDirectory::new().unwrap();
    let (sender, jobs) = mpsc::channel();
    let game = GameVersion::Poe1;
    let mut service = CoreService::default();
    let mut model = Model::new(Some(Arc::new(sender)), None);
    model.receive(Event::Ready {
        dictionary: service.dictionary(),
        catalog_file_modified_at: None,
        catalog_syncing: Vec::new(),
        local: LocalData::default(),
        warnings: Vec::new(),
    });
    model.switch_game(game);
    let active_league = model.active_league(game).to_owned();
    for (input, expected_league) in [
        (
            "https://jp.pathofexile.com/trade/search/Covens/H4sIAAAAAAAC_6tWKqksSFWyUnLJLMvMS1XwL0pSqgUA3oIeOxUAAAA",
            "Covens",
        ),
        (r#"{"type":"Divine Orb"}"#, active_league.as_str()),
    ] {
        model.import_official_clipboard(Ok(Some(input.into())));
        let Job::Saved(action @ SavedAction::ImportOfficial(_, None)) = jobs.try_recv().unwrap()
        else {
            unreachable!("expected a manual import into the default folder");
        };
        model.receive(Event::Complete(saved(
            &mut service,
            Some(&directory.0),
            action,
        )));
        let store = SavedTradeStore::load_from_path(directory.0.join(saved_trades_file_name(game)))
            .unwrap();
        assert_eq!(store.folders.len(), 1);
        assert_eq!(store.folders[0].title, IMPORTED_FOLDER_TITLE);
        assert_eq!(
            store.folders[0].bookmarks.last().unwrap().league,
            expected_league
        );
    }
    assert_eq!(service.saved_trades_for(game).folders[0].bookmarks.len(), 2);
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
    let Job::Saved(action @ SavedAction::ImportOfficial(_, _)) = jobs.try_recv().unwrap() else {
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
        let store = SavedTradeStore::load_from_path(directory.0.join(saved_trades_file_name(game)))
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
    let Job::Saved(action @ SavedAction::Import(GameVersion::Poe1, _)) = jobs.try_recv().unwrap()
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

fn edit_appraisal_fixture(item: &mut ItemSelection) {
    assert!(item.edit_bounds(ModRow::Modifier(0), "55", "90"));
    assert!(item.edit_bounds(ModRow::Equipment(0), "250", "350"));
    assert!(item.edit_minimum(MinimumFilter::ItemLevel, "82"));
    assert!(item.edit_minimum(MinimumFilter::Quality, "018"));
    item.set_minimum_enabled(MinimumFilter::Quality, false);
    assert!(item.edit_minimum(MinimumFilter::EmptyPrefixes, "2"));
    item.options.status = TradeStatus::Online;
    item.options.corrupted = CorruptedFilter::No;
    item.options.fractured = FracturedFilter::Yes;
    item.price_currency = Some("divine".into());
    assert!(item.edit_price_range(" 1.50 ", "20"));
    item.set_scope_base(false);
    item.set_all_filters(false);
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
        model.update_trade_filters(|item| item.set_all_filters(true));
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
    fs::remove_file(directory.join("search-history.lock")).unwrap();
    fs::remove_dir(directory).unwrap();
}
