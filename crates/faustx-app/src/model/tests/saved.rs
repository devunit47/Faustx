use faustx_core::{
    CoreService, FracturedFilter, GameSavedTrades, GameVersion, LEGACY_SAVED_TRADES_FILE, Locale,
    MarketScope, RangeFilter, SavedAppraisal, TradeRarity, TradeStatus, parse_item_text,
};
use faustx_data::{Catalog, CatalogView};

use super::{ITEM, empty_result, ready_model};
use crate::{
    model::{
        ClipboardLoad, ItemSelection, MinimumFilter, ModRow, ModSelectionSource, Model,
        price::searching,
    },
    settings::game_key,
    worker::{
        Event, HISTORY_FILE, HistoryAction, Job, JobError, Output, PricesOutput, SavedAction,
        Search,
    },
};

#[test]
fn lookup_browser_url_uses_hit_game_league_and_localized_filters() {
    use faustx_core::trade_import::parse_trade_import;
    use faustx_data::{LookupKind, LookupRequest};

    let (mut model, _) = ready_model();
    model.market = MarketScope {
        game: GameVersion::Poe1,
        league: "Current League".into(),
    };
    model
        .settings
        .leagues
        .insert(game_key(GameVersion::Poe2).into(), "Other League".into());
    model.settings.saved_trade_status = TradeStatus::Any;
    let service = CoreService::default();

    for (game, path, league) in [
        (GameVersion::Poe1, "trade/search", "Current League"),
        (GameVersion::Poe2, "trade2/search/poe2", "Other League"),
    ] {
        for (kind, name, japanese) in [
            (LookupKind::Item, "Headhunter", "ヘッドハンター"),
            (LookupKind::Currency, "Divine Orb", "神のオーブ"),
            (LookupKind::Stat, "maximum Life", ""),
        ] {
            let hit = service
                .lookup_cross_locale(&LookupRequest {
                    query: name.into(),
                    game: Some(game),
                    kind: Some(kind),
                    limit: Some(1),
                })
                .remove(0);
            for (locale, host, selector) in
                [(Locale::Ja, "jp", japanese), (Locale::En, "www", name)]
            {
                model.locale = locale;
                let url = model.lookup_browser_url(&hit).unwrap();
                let page = format!(
                    "https://{host}.pathofexile.com/{path}/{}?q=",
                    league.replace(' ', "%20")
                );
                assert!(url.starts_with(&page), "{url}");
                let parsed =
                    parse_trade_import(&url, model.market.game, locale, service.catalog()).unwrap();
                assert_eq!(parsed.league.as_deref(), Some(league));
                assert_eq!(parsed.query.game, game);
                let payload = parsed.query.raw_official_payload.unwrap();
                let query = &payload["query"];
                assert_eq!(query["status"]["option"], "available");
                match kind {
                    LookupKind::Item => {
                        assert_eq!(query["name"], selector);
                        let base = match (game, locale) {
                            (GameVersion::Poe1, Locale::Ja) => "革のベルト",
                            (GameVersion::Poe1, Locale::En) => "Leather Belt",
                            (GameVersion::Poe2, Locale::Ja) => "ヘビーベルト",
                            (GameVersion::Poe2, Locale::En) => "Heavy Belt",
                        };
                        assert_eq!(query["type"], base);
                    }
                    LookupKind::Currency => assert_eq!(query["type"], selector),
                    LookupKind::Stat => {
                        assert_eq!(query["stats"][0]["filters"][0]["id"], hit.id);
                    }
                }
            }
        }
    }
}

#[test]
fn lookup_browser_url_requires_dictionary_and_trade_selector() {
    use faustx_data::{LookupKind, LookupRequest};

    let service = CoreService::default();
    let mut hit = service
        .lookup_cross_locale(&LookupRequest {
            query: "Headhunter".into(),
            game: Some(GameVersion::Poe1),
            kind: Some(LookupKind::Item),
            limit: Some(1),
        })
        .remove(0);
    assert_eq!(Model::new(None, None).lookup_browser_url(&hit), None);

    let (model, _) = ready_model();
    hit.id = "stale-id".into();
    assert_eq!(model.lookup_browser_url(&hit), None);
}

#[test]
fn replay_restores_the_saved_market_and_keeps_the_query_available() {
    let (mut model, jobs) = ready_model();
    assert_ne!(
        model.parse_clipboard(ITEM.to_owned(), None, false),
        ClipboardLoad::Ignored
    );
    let mut search = model.current_search().unwrap();
    search.league = "Saved League".into();
    model.switch_game(GameVersion::Poe2);
    model.replay_search(search.clone());
    let Job::Prices(request, _, id) = jobs.try_recv().unwrap() else {
        unreachable!("replay dispatched a different job");
    };
    assert_eq!(model.market.game, search.query.game);
    assert_eq!(request.league, "Saved League");
    assert_eq!(request.query, search.query);
    let item = model.item.as_ref().unwrap();
    assert!(item.mod_selection_source == ModSelectionSource::Edited);
    assert_eq!(item.query(), search.query);
    model.receive(Event::TradeComplete(
        id,
        Ok(Output::Prices(Box::new(PricesOutput {
            search,
            prices: empty_result(),
            history: Vec::new(),
            listing_market: crate::worker::ListingMarket::default(),
            history_warning: Some("disk full".into()),
        }))),
    ));
    assert!(model.prices.is_some());
    assert_eq!(model.warnings, ["search-history.json · disk full"]);
    model.save_prices();
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Saved(SavedAction::Add(..)))
    ));
}

#[test]
fn legacy_replay_preserves_selectors_and_stat_groups_while_allowing_edits() {
    use faustx_core::{CorruptedFilter, Influence, StatFilter};

    let (mut model, jobs) = ready_model();
    model.load_manual_clipboard(Ok(Some(ITEM.into())));
    model.update_trade_filters(|item| item.set_scope_base(true));
    let mut search = model.current_search().unwrap();
    search.appraisal = None;
    let query = &mut search.query;
    query.status = TradeStatus::Online;
    query.corrupted = CorruptedFilter::No;
    query.fractured = FracturedFilter::Yes;
    query.min_item_level = Some(83);
    query.min_quality = Some(20);
    query.min_empty_prefixes = Some(2);
    query.min_empty_suffixes = Some(1);
    query.min_memory_strands = Some(4);
    query.equipment.min_sockets = Some(6);
    query.equipment.min_links = Some(5);
    query.equipment.dps = RangeFilter {
        min: None,
        max: Some(450.),
    };
    query.equipment.armour = RangeFilter {
        min: Some(0.),
        max: None,
    };
    query.price_currency = Some("divine".into());
    query.price_range = RangeFilter {
        min: Some(2.5),
        max: Some(15.),
    };
    query.influences = vec![Influence::Hunter, Influence::Shaper];
    query.stats = vec![
        StatFilter {
            stat_id: "pseudo.pseudo_total_life".into(),
            alternate_stat_ids: vec!["pseudo.other".into()],
            min: None,
            max: None,
        },
        StatFilter {
            stat_id: "explicit.stat_3299347043".into(),
            alternate_stat_ids: vec![
                "explicit.a".into(),
                "explicit.0".into(),
                "explicit.a".into(),
            ],
            min: Some(23.),
            max: Some(70.),
        },
        StatFilter {
            stat_id: "explicit.stat_3299347043".into(),
            alternate_stat_ids: Vec::new(),
            min: None,
            max: Some(40.),
        },
    ];
    let mut category_search = search.clone();
    category_search.query.item_identity = None;
    category_search.query.base_type = None;
    for (source, exact) in [(search, true), (category_search, false)] {
        let original = source.query.clone();
        model.replay_search(source);
        let Job::Prices(replayed, _, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected a legacy replay job");
        };
        assert_eq!(replayed.query, original);
        let item = model.item.as_ref().unwrap();
        assert_eq!(item.item.base_type, "Two-Stone Ring");
        assert_eq!(item.item.raw_text, "");
        assert_eq!(item.scope_base(), exact);
        assert_eq!(item.minimum_text(MinimumFilter::ItemLevel), Some("83"));
        assert_eq!(item.minimum_text(MinimumFilter::Quality), Some("20"));
        assert_eq!(item.minimum_text(MinimumFilter::EmptyPrefixes), Some("2"));
        assert_eq!(item.price_range_texts, ["2.5", "15"]);
        assert_eq!(item.item.modifiers[0].values, [] as [f64; 0]);
        assert_eq!(item.query(), original);
        let catalog = model
            .dictionary
            .as_ref()
            .map(|catalog| catalog.as_ref() as &dyn CatalogView);
        assert_eq!(
            ItemSelection::from_snapshot(replayed.appraisal.unwrap(), catalog).query(),
            original
        );

        model.receive(Event::Complete(Err(JobError::Detail("fixture".into()))));
        model.update_trade_filters(|item| {
            assert!(item.edit_bounds(ModRow::Modifier(0), "30", "70"));
            item.set_row_selected(ModRow::Pseudo(0), false);
            item.set_row_selected(ModRow::Equipment(0), false);
        });
        model.search_prices();
        let Job::Prices(edited, _, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected an edited search job");
        };
        let mut expected = original;
        expected.stats.remove(0);
        expected.stats[0].min = Some(30.);
        expected.equipment.dps = RangeFilter::default();
        assert_eq!(edited.query, expected);
        model.receive(Event::Complete(Err(JobError::Detail("fixture".into()))));
    }
}

#[test]
fn dictionary_base_replay_uses_catalog_category_without_adding_a_selector() {
    use faustx_data::{LookupKind, LookupRequest};

    let (mut model, jobs) = ready_model();
    let service = CoreService::default();
    let hit = service
        .lookup_cross_locale(&LookupRequest {
            query: "Two-Stone Ring".into(),
            game: Some(GameVersion::Poe1),
            kind: Some(LookupKind::Item),
            limit: Some(1),
        })
        .remove(0);
    let expected = service.query_from_lookup_hit(&hit).unwrap();
    model.replay_search(Search {
        query: expected.clone(),
        league: model.market.league.clone(),
        title: hit.text.en,
        appraisal: None,
    });
    let Job::Prices(replayed, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected a replay job");
    };
    assert_eq!(replayed.query, expected);
    let item = model.item.as_mut().unwrap();
    assert!(item.item.category.is_some());
    assert_eq!(item.query(), expected);
    item.set_scope_base(false);
    let broad = item.query();
    assert!(broad.item_identity.is_none());
    assert_eq!(broad.category, item.item.category);
    assert_eq!(broad.rarity, None);
}

#[test]
fn legacy_base_appraisal_deserializes_with_modifier_and_equipment_rows_unchecked() {
    let catalog = Catalog::builtin_seed();
    let item = parse_item_text(
        "Item Class: Bows\nRarity: Rare\nStorm Volley\nBow\n--------\nPhysical Damage: 100-200\nAttacks per Second: 2\n--------\n+80 to maximum Life",
        &catalog,
        Some(GameVersion::Poe1),
    )
    .unwrap();
    let mut selection = ItemSelection::new(item, Some(&catalog));
    let modifier = ModRow::Modifier(0);
    let equipment = ModRow::Equipment(0);
    assert!(selection.edit_bounds(modifier, "55", "90"));
    assert!(selection.edit_bounds(equipment, "250", "350"));
    let mut json = serde_json::to_value(selection.snapshot()).unwrap();
    assert_eq!(json["preset"], "finished");
    json["preset"] = "base_item".into();
    json["options"]["listed_within"] = "two_weeks".into();
    let saved: SavedAppraisal = serde_json::from_value(json).unwrap();
    let legacy_query = saved.build_query();
    let conditions: faustx_core::AppraisalConditions =
        serde_json::from_value(serde_json::to_value(saved.conditions()).unwrap()).unwrap();
    assert_eq!(conditions.build_query(&saved.item), legacy_query);
    assert_eq!(legacy_query.rarity, None);
    assert_eq!(legacy_query.stats, []);
    assert!(legacy_query.equipment.dps.is_empty());

    let mut restored = ItemSelection::from_snapshot(saved, Some(&catalog));
    assert!(restored.rows().all(|row| !restored.row_selected(row)));
    assert_eq!(restored.query().rarity, Some(TradeRarity::NonUnique));
    assert_eq!(restored.query().stats, []);
    assert!(restored.query().equipment.dps.is_empty());
    restored.set_row_selected(modifier, true);
    restored.set_row_selected(equipment, true);
    assert_eq!(restored.query().stats[0].min, Some(55.));
    assert_eq!(restored.query().equipment.dps.min, Some(250.));

    let reconstructed =
        SavedAppraisal::restore(&legacy_query, "Bow", None, Some(&catalog)).unwrap();
    let mut json = serde_json::to_value(reconstructed).unwrap();
    json["preset"] = "base_item".into();
    json["query_shape"]["preset"] = "base_item".into();
    let saved = serde_json::from_value(json).unwrap();
    let restored = ItemSelection::from_snapshot(saved, Some(&catalog));
    assert_eq!(restored.query(), legacy_query);
}

#[test]
fn official_payload_replay_keeps_using_the_external_search() {
    let (mut model, jobs) = ready_model();
    model.load_manual_clipboard(Ok(Some(ITEM.into())));
    let mut search = model.current_search().unwrap();
    search.appraisal = None;
    search.query.raw_official_payload = Some(serde_json::json!({
        "query": { "type": "Divine Orb", "stats": [{ "type": "weighted", "value": { "min": 12 } }] },
        "sort": { "price": "asc" }
    }));
    let query = search.query.clone();
    model.replay_search(search);
    let Job::Prices(replayed, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected a replay job");
    };
    assert!(model.item.is_none());
    assert_eq!(model.external_search.as_ref().unwrap().query, query);
    assert_eq!(replayed.query, query);
    assert!(replayed.appraisal.is_none());
}

#[test]
fn official_clipboard_import_rejects_empty_or_invalid_searches_before_submission() {
    let (mut model, jobs) = ready_model();
    for input in [None, Some(""), Some(" \t\n"), Some(" \u{feff} \n")] {
        model.import_official_clipboard(Ok(input.map(str::to_owned)));
        assert_eq!(
            model.status.text(Locale::En),
            "The clipboard contains no official Trade URL or JSON"
        );
        assert!(jobs.try_recv().is_err());
    }
    for (input, error) in [
        ("ordinary text", "Invalid official search JSON"),
        (
            "https://example.com/trade/search/Standard?q=%7B%7D",
            "Paste an official Trade URL",
        ),
        (
            "https://www.pathofexile.com/trade/search/Standard/abc",
            "A search ID alone",
        ),
        ("{}", "Cannot import an empty search"),
        (r#"{"query":{}}"#, "Cannot import an empty search"),
        (
            r#"{"query":{"status":{"option":"online"},"stats":[]}}"#,
            "Cannot import an empty search",
        ),
        (
            r#"{"query":{"status":{"option":"online"},"stats":[{"type":"and","filters":[]}]}}"#,
            "Cannot import an empty search",
        ),
        (
            r#"{"query":{"filters":{}}}"#,
            "Cannot import an empty search",
        ),
        (r#"{"foo":"bar"}"#, "Invalid official search JSON"),
        (
            r#"{"schema_version":1,"folders":[{"id":"x","title":"X","bookmarks":[]}]}"#,
            "This is a saved trades JSON",
        ),
        (
            "https://www.pathofexile.com/trade/search/Standard?q=%7B%7D",
            "Cannot import an empty search",
        ),
    ] {
        model.import_official_clipboard(Ok(Some(input.into())));
        assert!(model.status.text(Locale::En).starts_with(error), "{input}");
        assert!(jobs.try_recv().is_err(), "{input}");
    }
    assert!(model.local.saved.all_bookmarks().next().is_none());
}

#[test]
fn deleting_a_folder_clears_filter_and_editor_after_persistence() {
    let (mut model, jobs) = ready_model();
    model.set_saved_folder(GameVersion::Poe1, Some("folder".into()));
    model.editing_bookmark = Some((GameVersion::Poe1, "bookmark".into()));
    model.save_action(SavedAction::DeleteFolder(
        GameVersion::Poe1,
        "folder".into(),
    ));
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Saved(SavedAction::DeleteFolder(..)))
    ));
    model.receive(Event::Complete(Err(JobError::Detail(
        "write failed".into(),
    ))));
    assert_eq!(model.saved_folder(GameVersion::Poe1), Some("folder"));
    assert_eq!(
        model.editing_bookmark,
        Some((GameVersion::Poe1, "bookmark".into()))
    );
    model.receive(Event::Complete(Ok(Output::Saved {
        saved: GameSavedTrades::default(),
        imported: None,
        edited: None,
        saved_game: None,
    })));
    assert!(model.saved_folder(GameVersion::Poe1).is_none());
    assert!(model.editing_bookmark.is_none());
}

#[test]
fn history_update_replaces_local_entries_and_clears_its_warning() {
    let (mut model, jobs) = ready_model();
    model.warnings = vec![
        format!("{HISTORY_FILE} · invalid JSON"),
        format!("{LEGACY_SAVED_TRADES_FILE} · invalid JSON"),
    ];
    model.submit(Job::History(HistoryAction::ClearUnpinned), searching());
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::History(HistoryAction::ClearUnpinned))
    ));
    model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
    assert_eq!(model.local.history, []);
    assert_eq!(
        model.warnings,
        [format!("{LEGACY_SAVED_TRADES_FILE} · invalid JSON")]
    );
    assert!(!model.busy);
}
