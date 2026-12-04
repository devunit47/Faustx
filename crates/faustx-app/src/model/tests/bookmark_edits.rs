use faustx_core::{
    BookmarkPatch, GameVersion, Locale, SavedAppraisal, SavedTradeBookmark, SavedTradeStore,
    trade_conditions::{ConditionEdits, ConditionField},
};
use faustx_data::{Catalog, CatalogView};

use super::{ITEM, empty_result, ready_model, receive_poe1_saved};
use crate::{
    model::Model,
    worker::{Event, Job, JobError, Output, PricesOutput, SavedAction, Search},
};

fn imported_bookmark_store(
    payload: &serde_json::Value,
    catalog: &dyn CatalogView,
) -> (SavedTradeStore, String) {
    let imported = faustx_core::trade_import::parse_trade_import(
        &payload.to_string(),
        GameVersion::Poe1,
        Locale::En,
        catalog,
    )
    .unwrap();
    let mut store = SavedTradeStore::default();
    let folder = store.create_folder("Imported").unwrap();
    let id = store
        .add_bookmark(
            &folder,
            SavedTradeBookmark {
                id: String::new(),
                title: imported.title,
                game: GameVersion::Poe1,
                league: "Covens".into(),
                query: imported.query,
                appraisal: None,
                tags: vec![],
                note: String::new(),
                target_price_note: "unchanged".into(),
                follow_active_league: false,
                target_price: None,
                alert_only_under_target: false,
            },
        )
        .unwrap();
    (store, id)
}

fn external_bookmark_fixture(model: &Model) -> (SavedTradeStore, String, Search) {
    let payload = serde_json::json!({
        "query": {
            "type": "Divine Orb",
            "status": { "option": "online" },
            "stats": [
                { "type": "count", "value": { "min": 1 }, "filters": [] },
                { "type": "future", "extra": true }
            ]
        },
        "sort": { "price": "asc" }
    });
    let catalog = model.dictionary.as_ref().unwrap();
    let (store, id) = imported_bookmark_store(&payload, catalog.as_ref());
    let bookmark = &store.folders[0].bookmarks[0];
    let search = Search {
        query: bookmark.query.clone(),
        league: bookmark.league.clone(),
        title: bookmark.title.clone(),
        appraisal: bookmark.appraisal.clone(),
    };
    (store, id, search)
}

fn external_price_edits(maximum: &str) -> ConditionEdits {
    use faustx_core::trade_conditions::ConditionField::{Max, Option};
    ConditionEdits {
        price: [
            (Max, Some(maximum.to_owned())),
            (Option, Some("divine".into())),
        ]
        .into(),
        ..ConditionEdits::default()
    }
}

#[test]
fn external_research_uses_edited_payload_for_search_link_and_save_as() {
    use faustx_core::trade_conditions::{ConditionField, GroupEdits, StatEdits};
    use serde_json::json;

    let (mut model, jobs) = ready_model();
    let (store, _, search) = external_bookmark_fixture(&model);
    model.local.saved.poe1 = store;
    model.replay_search(search.clone());
    assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
    model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
    assert!(model.external_bookmark_id().is_none());
    assert!(!model.can_save_external_bookmark());
    model
        .save_external_bookmark(&external_price_edits("3"))
        .unwrap();
    assert!(jobs.try_recv().is_err());

    let original_url = model.price_browser_url();
    let revision = model.item_revision;
    let mut edits = external_price_edits("3");
    edits
        .status
        .insert(ConditionField::Option, Some("any".into()));
    edits.groups.insert(
        0,
        GroupEdits {
            row: StatEdits {
                remove: true,
                ..StatEdits::default()
            },
            ..GroupEdits::default()
        },
    );
    model.search_external_prices(&edits).unwrap();
    let Job::Prices(request, _, id) = jobs.try_recv().unwrap() else {
        unreachable!("expected edited search job");
    };
    let mut expected = search.query.raw_official_payload.unwrap();
    expected["query"]["status"]["option"] = json!("any");
    expected["query"]["filters"] = json!({
        "trade_filters": { "filters": { "price": { "option": "divine", "max": 3 } } }
    });
    expected["query"]["stats"] = json!([{ "type": "future", "extra": true }]);
    assert_eq!(request.query.raw_official_payload.as_ref(), Some(&expected));
    assert_eq!(
        model.official_external_search().unwrap().query,
        request.query
    );
    assert_ne!(revision, model.item_revision);
    let url = model.price_browser_url();
    assert_ne!(original_url, url);
    let catalog = model.dictionary.as_ref().unwrap();
    let imported = faustx_core::trade_import::parse_trade_import(
        &url,
        request.query.game,
        model.locale,
        catalog.as_ref(),
    )
    .unwrap();
    assert_eq!(
        imported.query.raw_official_payload.as_ref(),
        Some(&expected)
    );

    model.receive(Event::TradeComplete(
        id,
        Ok(Output::Prices(Box::new(PricesOutput {
            search: request.clone(),
            prices: empty_result(),
            history: Vec::new(),
            listing_market: crate::worker::ListingMarket::default(),
            history_warning: None,
        }))),
    ));
    let revision = model.item_revision;
    model
        .search_external_prices(&ConditionEdits::default())
        .unwrap();
    assert!(
        matches!(jobs.try_recv(), Ok(Job::Prices(repeated, _, _)) if repeated.query == request.query)
    );
    assert_eq!(model.item_revision, revision);
    model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
    model.save_prices();
    assert!(
        matches!(jobs.try_recv(), Ok(Job::Saved(SavedAction::Add(saved, _))) if saved.query == request.query)
    );
}

#[test]
fn invalid_external_edits_dispatch_neither_search_nor_overwrite() {
    let (mut model, jobs) = ready_model();
    let (store, id, search) = external_bookmark_fixture(&model);
    model.local.saved.poe1 = store;
    model.replay_bookmark(search.clone(), id);
    assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
    model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
    let revision = model.item_revision;
    let invalid = external_price_edits("-1");
    let error = model.search_external_prices(&invalid).unwrap_err();
    assert!(error.contains("Prices must be nonnegative"));
    assert_eq!(model.save_external_bookmark(&invalid), Err(error));
    assert!(jobs.try_recv().is_err());
    assert!(model.can_submit());
    assert_eq!(
        model.official_external_search().unwrap().query,
        search.query
    );
    assert_eq!(model.item_revision, revision);
}

#[test]
fn external_bookmark_overwrite_includes_pending_edits_without_changing_active_search() {
    let (mut model, jobs) = ready_model();
    let (mut store, id, search) = external_bookmark_fixture(&model);
    model.local.saved.poe1 = store.clone();
    model.replay_bookmark(search.clone(), id.clone());
    assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
    model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
    assert_eq!(model.external_bookmark_id(), Some(id.as_str()));
    assert!(model.can_save_external_bookmark());
    model
        .workflow
        .watched
        .insert((GameVersion::Poe1, id.clone()));

    model
        .save_external_bookmark(&external_price_edits("4"))
        .unwrap();
    let Job::Saved(SavedAction::Edit(GameVersion::Poe1, edited_id, patch)) =
        jobs.try_recv().unwrap()
    else {
        unreachable!("expected bookmark overwrite");
    };
    assert_eq!(edited_id, id);
    let stored_query = patch.query.clone().unwrap();
    assert_eq!(
        stored_query
            .raw_official_payload
            .as_ref()
            .unwrap()
            .pointer("/query/filters/trade_filters/filters/price"),
        Some(&serde_json::json!({ "option": "divine", "max": 4 }))
    );
    store.update_bookmark(&id, patch).unwrap();
    receive_poe1_saved(
        &mut model,
        store.clone(),
        Some((GameVersion::Poe1, edited_id)),
    );
    let bookmark = model.saved_bookmark(GameVersion::Poe1, &id).unwrap();
    assert_eq!(bookmark.query, stored_query);
    assert_eq!(bookmark.target_price_note, "unchanged");
    assert!(
        model
            .workflow
            .watched
            .contains(&(GameVersion::Poe1, id.clone()))
    );
    assert_eq!(
        model.official_external_search().unwrap().query,
        search.query
    );

    store.delete_bookmark(&id).unwrap();
    receive_poe1_saved(&mut model, store, None);
    assert!(model.external_bookmark_id().is_none());
    assert!(!model.can_save_external_bookmark());
    model
        .save_external_bookmark(&ConditionEdits::default())
        .unwrap();
    assert!(jobs.try_recv().is_err());
}

fn appraisal_bookmark_fixture(model: &mut Model) -> (SavedTradeStore, String, Search) {
    model.parse_clipboard(ITEM.to_owned(), None, false);
    let mut search = model.current_search().unwrap();
    search.title = "Original bookmark".into();
    let mut store = SavedTradeStore::default();
    let folder = store.create_folder("Appraisals").unwrap();
    let id = store
        .add_bookmark(
            &folder,
            SavedTradeBookmark {
                id: String::new(),
                title: search.title.clone(),
                game: search.query.game,
                league: search.league.clone(),
                query: search.query.clone(),
                appraisal: search.appraisal.clone(),
                tags: vec![],
                note: String::new(),
                target_price_note: String::new(),
                follow_active_league: false,
                target_price: None,
                alert_only_under_target: false,
            },
        )
        .unwrap();
    model.local.saved.poe1 = store.clone();
    (store, id, search)
}

#[test]
fn appraisal_overwrite_saves_the_current_query_and_snapshot_for_replay() {
    let (mut model, jobs) = ready_model();
    let (mut store, id, search) = appraisal_bookmark_fixture(&mut model);
    model.replay_bookmark(search.clone(), id.clone());
    assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
    model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
    assert_eq!(
        model.price_bookmark_title().as_deref(),
        Some("Original bookmark")
    );
    assert!(model.can_overwrite_prices());

    model.update_trade_filters(|item| {
        item.set_all_filters(false);
        item.show_hidden_mods = true;
        assert!(item.edit_price_range(" 1.50 ", "20"));
    });
    let expected = model.current_search().unwrap();
    assert_ne!(expected.query, search.query);
    assert_ne!(expected.appraisal, search.appraisal);
    model.overwrite_prices();
    let Job::Saved(SavedAction::Edit(GameVersion::Poe1, edited, patch)) = jobs.try_recv().unwrap()
    else {
        unreachable!("expected a bookmark overwrite");
    };
    assert_eq!(edited, id);
    assert_eq!(patch.query.as_ref(), Some(&expected.query));
    assert_eq!(patch.appraisal, expected.appraisal);
    store.update_bookmark(&id, patch).unwrap();
    let directory = crate::settings::tests::TestDirectory::new().unwrap();
    let saved_file = directory
        .0
        .join(faustx_core::saved_trades_file_name(GameVersion::Poe1));
    store.save_to_path(&saved_file).unwrap();
    let store = SavedTradeStore::load_from_path(&saved_file).unwrap();
    let bookmark = &store.folders[0].bookmarks[0];
    let replay = Search {
        query: bookmark.query.clone(),
        league: bookmark.league.clone(),
        title: bookmark.title.clone(),
        appraisal: bookmark.appraisal.clone(),
    };
    assert_eq!(replay.title, search.title);
    receive_poe1_saved(&mut model, store, Some((GameVersion::Poe1, edited)));
    assert!(model.can_overwrite_prices());
    model.save_prices();
    let Job::Saved(SavedAction::Add(added, _)) = jobs.try_recv().unwrap() else {
        unreachable!("expected a new bookmark");
    };
    assert_eq!(added.query, expected.query);
    assert_eq!(added.appraisal, expected.appraisal);
    model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
    model.replay_bookmark(replay, id);
    let Job::Prices(restored, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected a replay search");
    };
    assert_eq!(restored.query, expected.query);
    assert_eq!(
        model.current_search().unwrap().appraisal,
        expected.appraisal
    );
}

#[test]
fn appraisal_overwrite_target_is_cleared_when_leaving_the_bookmark() {
    let (mut model, jobs) = ready_model();
    let (mut store, id, search) = appraisal_bookmark_fixture(&mut model);
    for clear in [
        |model: &mut Model, _: &Search| {
            model.load_manual_clipboard(Ok(Some(ITEM.replace("Storm Coil", "Storm Eye"))));
        },
        |model: &mut Model, search: &Search| model.replay_search(search.clone()),
        |model: &mut Model, _: &Search| model.clear_market_results(false),
    ] {
        model.replay_bookmark(search.clone(), id.clone());
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
        model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
        assert!(model.can_overwrite_prices());
        clear(&mut model, &search);
        assert!(model.price_bookmark.is_none());
        assert!(!model.can_overwrite_prices());
        if let Ok(job) = jobs.try_recv() {
            assert!(matches!(job, Job::Prices(..)));
            model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
        }
    }
    model.replay_bookmark(search, id.clone());
    assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
    store.delete_bookmark(&id).unwrap();
    receive_poe1_saved(&mut model, store, None);
    assert!(model.price_bookmark.is_none());
    assert!(!model.can_overwrite_prices());
}

#[test]
fn appraisal_overwrite_waits_for_valid_price_and_minimum_inputs() {
    use crate::model::MinimumFilter;

    let (mut model, jobs) = ready_model();
    let (_, id, search) = appraisal_bookmark_fixture(&mut model);
    model.replay_bookmark(search, id);
    assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
    model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
    model.edit_price_range("10", "5");
    assert!(!model.can_overwrite_prices());
    model.overwrite_prices();
    model.save_prices();
    assert!(jobs.try_recv().is_err());
    model.edit_price_range("1", "5");
    assert!(model.can_overwrite_prices());

    model.update_trade_filters(|item| item.set_minimum_enabled(MinimumFilter::ItemLevel, true));
    model.edit_price_minimum(MinimumFilter::ItemLevel, "-");
    assert!(!model.can_overwrite_prices());
    model.overwrite_prices();
    assert!(jobs.try_recv().is_err());
    model.edit_price_minimum(MinimumFilter::ItemLevel, "83");
    assert!(model.can_overwrite_prices());
}

#[test]
fn edited_official_bookmark_round_trips_through_storage_and_replay() {
    use faustx_core::trade_conditions::{ConditionField, GroupEdits, StatEdits};
    use serde_json::json;

    let (mut model, jobs) = ready_model();
    let directory = crate::settings::tests::TestDirectory::new().unwrap();
    let saved_path = directory
        .0
        .join(faustx_core::saved_trades_file_name(GameVersion::Poe1));
    let catalog = Catalog::builtin_seed();
    let payload = json!({
        "query": {
            "status": {"option": "online"},
            "stats": [{"type": "weight", "value": {"min": 5}, "filters": [
                {"id": "explicit.fixture", "value": {"weight": 1}}
            ]}],
            "filters": {"misc_filters": {"filters": {"corrupted": {"option": "false"}}}}
        },
        "sort": {"price": "desc"}
    });
    let (mut store, id) = imported_bookmark_store(&payload, &catalog);
    model.local.saved.poe1 = store.clone();
    let key = (GameVersion::Poe1, id.clone());
    model.editing_bookmark = Some(key.clone());
    model.workflow.watched.insert(key.clone());
    let edits = ConditionEdits {
        status: [(ConditionField::Option, Some("any".into()))].into(),
        groups: [(
            0,
            GroupEdits {
                row: StatEdits {
                    values: [(ConditionField::Min, Some("15".into()))].into(),
                    ..StatEdits::default()
                },
                filters: [(
                    0,
                    StatEdits {
                        values: [(ConditionField::Weight, Some("2.5".into()))].into(),
                        ..StatEdits::default()
                    },
                )]
                .into(),
            },
        )]
        .into(),
        ..ConditionEdits::default()
    };
    let invalid = ConditionEdits {
        price: [(ConditionField::Max, Some("-1".into()))].into(),
        ..ConditionEdits::default()
    };
    assert!(
        model
            .save_bookmark_edit(GameVersion::Poe1, &id, BookmarkPatch::default(), &invalid)
            .is_err()
    );
    assert!(jobs.try_recv().is_err());
    model
        .save_bookmark_edit(
            GameVersion::Poe1,
            &id,
            BookmarkPatch {
                title: Some("Updated title".into()),
                ..BookmarkPatch::default()
            },
            &edits,
        )
        .unwrap();
    let Job::Saved(SavedAction::Edit(GameVersion::Poe1, edited, patch)) = jobs.try_recv().unwrap()
    else {
        unreachable!("expected bookmark edit job");
    };
    assert_eq!(id, edited);
    store.update_bookmark(&edited, patch).unwrap();
    store.save_to_path(&saved_path).unwrap();
    let store = SavedTradeStore::load_from_path(&saved_path).unwrap();
    assert_eq!(store.schema_version, 1);
    receive_poe1_saved(&mut model, store, Some((GameVersion::Poe1, edited)));
    assert!(model.editing_bookmark.is_none());
    assert!(model.workflow.watched.contains(&key));
    let bookmark = model.saved_bookmarks("").next().unwrap().1;
    assert_eq!(bookmark.target_price_note, "unchanged");
    let search = Search {
        league: bookmark.league.clone(),
        title: bookmark.title.clone(),
        query: bookmark.query.clone(),
        appraisal: bookmark.appraisal.clone(),
    };
    assert_eq!(search.league, "Covens");
    assert!(!bookmark.follow_active_league);
    model.replay_bookmark(search, bookmark.id.clone());
    let Job::Prices(replayed, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected replay search job");
    };
    let mut expected = payload;
    expected["query"]["status"]["option"] = json!("any");
    expected["query"]["stats"][0]["value"]["min"] = json!(15);
    expected["query"]["stats"][0]["filters"][0]["value"]["weight"] = json!(2.5);
    assert_eq!(replayed.query.to_official_payload(&catalog), expected);
    assert_eq!(replayed.title, "Updated title");
    assert_eq!(replayed.league, "Standard");
}

fn assert_appraisal_price_edit(
    bookmark: &SavedTradeBookmark,
    original: Option<&SavedAppraisal>,
    bound_texts: [&str; 2],
) {
    let expected = original.cloned().map(|mut appraisal| {
        appraisal
            .price_currency
            .clone_from(&bookmark.query.price_currency);
        appraisal
            .options
            .price_currency
            .clone_from(&bookmark.query.price_currency);
        appraisal.options.price_range = bookmark.query.price_range;
        appraisal.price_range_texts = bound_texts.map(str::to_owned);
        appraisal
    });
    assert_eq!(bookmark.appraisal, expected);
}

#[test]
fn edited_structured_bookmark_price_round_trips_through_storage_and_replay() {
    use ConditionField::{Max, Min, Option as Currency};
    use serde_json::json;

    let catalog = Catalog::builtin_seed();
    for with_snapshot in [false, true] {
        let (mut model, jobs) = ready_model();
        model.parse_clipboard(ITEM.to_owned(), None, false);
        let item = model.item.as_mut().unwrap();
        item.price_currency = Some("chaos".into());
        assert!(item.edit_price_range("", "10"));
        let search = model.current_search().unwrap();
        let store = &mut model.local.saved.poe1;
        let folder = store.create_folder("Appraisals").unwrap();
        let original_snapshot = search.appraisal.filter(|_| with_snapshot);
        let id = store
            .add_bookmark(
                &folder,
                SavedTradeBookmark {
                    id: String::new(),
                    title: search.title,
                    game: search.query.game,
                    league: search.league,
                    query: search.query,
                    appraisal: original_snapshot.clone(),
                    tags: vec![],
                    note: String::new(),
                    target_price_note: String::new(),
                    follow_active_league: false,
                    target_price: None,
                    alert_only_under_target: false,
                },
            )
            .unwrap();
        for invalid in ["invalid", "NaN", "inf", "-1", "11"] {
            let edits = ConditionEdits {
                price: [(Min, Some(invalid.into()))].into(),
                ..ConditionEdits::default()
            };
            let error = model
                .save_bookmark_edit(GameVersion::Poe1, &id, BookmarkPatch::default(), &edits)
                .unwrap_err();
            assert!(error.contains("検索価格") && error.contains(" / Enter "));
            assert!(jobs.try_recv().is_err());
        }

        let price_path = "/query/filters/trade_filters/filters/price";
        for (expected, bound_texts, edits) in [
            (
                Some(json!({"min": 0.0, "max": 2.0, "option": "divine"})),
                ["0", "2"],
                [
                    (Min, Some("0".into())),
                    (Max, Some("2".into())),
                    (Currency, Some("divine".into())),
                ],
            ),
            (None, ["", ""], [(Min, None), (Max, None), (Currency, None)]),
        ] {
            model
                .save_bookmark_edit(
                    GameVersion::Poe1,
                    &id,
                    BookmarkPatch::default(),
                    &ConditionEdits {
                        price: edits.into(),
                        ..ConditionEdits::default()
                    },
                )
                .unwrap();
            let Job::Saved(SavedAction::Edit(GameVersion::Poe1, edited, patch)) =
                jobs.try_recv().unwrap()
            else {
                unreachable!("expected bookmark edit job");
            };
            assert_eq!(id, edited);
            let mut store = model.local.saved.poe1.clone();
            store.update_bookmark(&edited, patch).unwrap();
            let store = SavedTradeStore::import_json(&store.export_json().unwrap()).unwrap();
            assert_eq!(store.schema_version, 1);
            receive_poe1_saved(&mut model, store, Some((GameVersion::Poe1, edited)));
            let bookmark = model.saved_bookmarks("").next().unwrap().1;
            assert_appraisal_price_edit(bookmark, original_snapshot.as_ref(), bound_texts);
            model.replay_search(Search {
                league: bookmark.league.clone(),
                title: bookmark.title.clone(),
                query: bookmark.query.clone(),
                appraisal: bookmark.appraisal.clone(),
            });
            for replay in [true, false] {
                if !replay {
                    model.search_prices();
                }
                let Job::Prices(search, _, _) = jobs.try_recv().unwrap() else {
                    unreachable!("expected price search job");
                };
                let payload = search.query.to_official_payload(&catalog);
                assert_eq!(payload.pointer(price_path), expected.as_ref());
                model.receive(Event::Complete(Err(JobError::Detail("fixture".into()))));
            }
        }
    }
}
