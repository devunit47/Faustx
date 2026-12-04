use faustx_core::{GameVersion, PseudoStat, SavedAppraisal, StatKind};
use faustx_data::{Catalog, LocalizedText, StatEntry};
use serde_json::json;

use crate::{
    model::{ClipboardLoad, HiddenModReason, ItemSelection, MinimumFilter, ModBounds, ModRow},
    worker::Job,
};

use super::ready_model;

const UNIQUE_FILTERS_CATALOG: &[u8] =
    include_bytes!("../../../../faustx-core/tests/fixtures/unique_filters_catalog.json");

#[test]
fn unidentified_unique_picker_defaults_and_restores_both_games() {
    let catalog = Catalog::read_json(UNIQUE_FILTERS_CATALOG).unwrap();
    for (game, initial, choice, expected_name) in [
        (GameVersion::Poe1, None, "bisco", "Bisco's Leash"),
        (
            GameVersion::Poe2,
            Some("headhunter"),
            "headhunter",
            "Headhunter",
        ),
    ] {
        let item = faustx_core::parse_item_text(
            "アイテムクラス: ベルト\nレアリティ: ユニーク\nヘビーベルト\n--------\n未鑑定",
            &catalog,
            Some(game),
        )
        .unwrap();
        let mut selection = ItemSelection::new(item, Some(&catalog));
        let initial_query = selection.query();
        assert_eq!(initial_query.item_identity.as_deref(), initial);
        assert_eq!(initial_query.identified, Some(false));
        selection.select_unique(None);
        let payload = selection.query().to_official_payload(&catalog);
        assert_eq!(payload["query"]["type"], "Heavy Belt");
        assert!(payload["query"].get("name").is_none());
        selection.set_scope_base(false);
        selection.select_unique(Some(choice.into()));
        selection.set_identification_filter(Some(true));
        let saved: SavedAppraisal =
            serde_json::from_value(serde_json::to_value(selection.snapshot()).unwrap()).unwrap();
        let mut restored = ItemSelection::from_snapshot(saved, Some(&catalog));
        let payload = restored.query().to_official_payload(&catalog);
        assert_eq!(payload["query"]["name"], expected_name);
        assert_eq!(
            payload["query"]["filters"]["misc_filters"]["filters"]["identified"],
            json!({"option": "true"})
        );
        restored.set_identification_filter(None);
        assert!(restored.query().identified.is_none());
    }
}

#[test]
fn mageblood_groups_copied_legacies_and_excludes_the_other_twelve() {
    let catalog = Catalog::read_json(UNIQUE_FILTERS_CATALOG).unwrap();
    let text = "Item Class: Belts\nRarity: Unique\nMageblood\nUtility Belt\n--------\n{ Unique Modifier }\nLegacy of Quicksilver\n{ Unique Modifier }\nLegacy of Quicksilver\n{ Unique Modifier }\nLegacy of Quicksilver\n{ Unique Modifier }\nLegacy of Gold";
    let item = faustx_core::parse_item_text(text, &catalog, Some(GameVersion::Poe2)).unwrap();
    let mut selection = ItemSelection::new(item, Some(&catalog));
    selection.margin = 85;
    assert_eq!(selection.selectable_filter_count(), 2);
    assert_eq!(selection.mage_legacy_count(ModRow::Modifier(0)), Some(3));
    selection.set_all_filters(false);
    assert_eq!(selection.query().stats, [] as [faustx_core::StatFilter; 0]);
    selection.set_all_filters(true);
    let query = selection.query();
    let payload = query.to_official_payload(&catalog);
    let stats = &payload["query"]["stats"];
    assert_eq!(
        stats[0]["filters"],
        json!([
            {"id": "explicit.stat_264262054|5", "value": {"min": 1.}},
            {"id": "explicit.stat_264262054|8", "value": {"min": 3.}},
        ])
    );
    let others: Vec<_> = (1..=14)
        .filter(|id| ![5, 8].contains(id))
        .map(|id| json!({"id": format!("explicit.stat_264262054|{id}")}))
        .collect();
    let filters = stats[1]["filters"].as_array().unwrap();
    assert_eq!(stats[1]["type"], "not");
    assert_eq!(filters.len(), 12);
    assert!(others.iter().all(|filter| filters.contains(filter)));
    let snapshot = selection.snapshot();
    let mut restored = ItemSelection::from_snapshot(snapshot, Some(&catalog));
    assert_eq!(restored.query(), query);
    restored.options.excluded_stats.clear();
    assert!(restored.query().to_official_payload(&catalog)["query"]["stats"][1].is_null());
}

#[test]
fn poe2_trials_and_logbooks_use_appraisal_with_an_editable_area_level() {
    let catalog = Catalog::default();
    for text in [
        "Item Class: Inscribed Ultimatums\nRarity: Currency\nInscribed Ultimatum\n--------\nArea Level: 78\nNumber of Trials: 10\nItem Level: 82",
        "アイテムクラス: 銘刻されたアルティメイタム\nレアリティ: カレンシー\n銘刻されたアルティメイタム\n--------\nエリアレベル: 78\n試練の数: 10\nアイテムレベル: 82",
        "Item Class: Trial Coins\nRarity: Currency\nDjinn Barya\n--------\nArea Level: 78\nNumber of Trials: 3\nItem Level: 82",
        "アイテムクラス: 試練のコイン\nレアリティ: カレンシー\nジンのバリャ\n--------\nエリアレベル: 78\n試練の数: 3\nアイテムレベル: 82",
        "Item Class: Expedition Logbooks\nRarity: Currency\nExpedition Logbook\n--------\nArea Level: 78\nItem Level: 82",
    ] {
        let (mut model, _) = ready_model();
        assert_eq!(
            model.parse_clipboard(text.into(), Some(GameVersion::Poe2), false),
            ClipboardLoad::New
        );
        let selection = model.item.as_mut().unwrap();
        assert!(!selection.uses_currency_panel());
        assert_eq!(selection.minimum_text(MinimumFilter::ItemLevel), None);
        let area = MinimumFilter::AreaLevel;
        assert_eq!(selection.minimum_text(area), Some("78"));
        let query = selection.query();
        assert_eq!(
            query.to_official_payload(&catalog)["query"]["filters"]["misc_filters"]["filters"]["area_level"],
            json!({"min": 78})
        );
        assert!(query.min_item_level.is_none());
        selection.set_minimum_enabled(area, false);
        assert!(selection.query().map_filters.is_empty());
        assert!(selection.edit_minimum(area, "79"));
        let saved = serde_json::to_string(&selection.snapshot()).unwrap();
        let restored = ItemSelection::from_snapshot(serde_json::from_str(&saved).unwrap(), None);
        assert_eq!(restored.minimum_text(area), Some("79"));
        assert_eq!(restored.query().map_filters.min_area_level, Some(79));
    }
}

#[test]
fn poe2_waystone_affix_count_is_initially_selected_for_appraisal() {
    for text in [
        "Item Class: Waystones\nRarity: Magic\nTest\nWaystone (Tier 5)\n--------\nWaystone Tier: 5\n--------\n{ Prefix Modifier }\nMonsters are Deadly",
        "アイテムクラス: ウェイストーン\nレアリティ: マジック\n試験\nウェイストーン (ティア 5)\n--------\nウェイストーンティア: 5\n--------\n{ 接頭辞モッド }\nモンスターが強化される",
    ] {
        let (mut model, _) = ready_model();
        model.settings.auto_select_key_mods = true;
        assert_eq!(
            model.parse_clipboard(text.into(), Some(GameVersion::Poe2), false),
            ClipboardLoad::New
        );
        let selection = model.item.as_ref().unwrap();
        assert!(selection.row_selected(ModRow::Pseudo(0)));
        let payload = selection.query().to_official_payload(&Catalog::default());
        assert_eq!(
            payload["query"]["stats"][0]["filters"],
            json!([{"id": PseudoStat::MAP_AFFIX_COUNT, "value": {"min": 1.0}}])
        );
        assert_eq!(
            payload["query"]["filters"]["map_filters"]["filters"]["map_tier"],
            json!({"min": 5.0, "max": 5.0})
        );
    }
}

fn room_catalog() -> Catalog {
    Catalog {
        stats: [
            ("legion_2", "兵舎 (ティア2)", "Legion Room (Tier 2)"),
            (
                "cartography_room_3",
                "アトラス・オブ・ワールド (ティア3)",
                "Atlas of Worlds (Tier 3)",
            ),
            (
                "cartography_room_1",
                "測量士の調査室 (ティア1)",
                "Surveyor's Study (Tier 1)",
            ),
            ("banquet_hall", "宴会場", "Banquet Hall"),
        ]
        .map(|(suffix, ja, en)| StatEntry {
            game: GameVersion::Poe1,
            stat_id: format!("pseudo.pseudo_temple_{suffix}"),
            template: LocalizedText::new(format!("部屋あり: {ja}"), format!("Has Room: {en}")),
            kind: StatKind::Pseudo,
            local_categories: Vec::new(),
        })
        .to_vec(),
        ..Catalog::default()
    }
}

#[test]
fn chronicle_rooms_follow_value_rules_and_area_level_is_editable_both_languages() {
    let catalog = room_catalog();
    let english = "Item Class: Misc Map Items\nRarity: Currency\nChronicle of Atzoatl\n--------\nArea Level: 84\n--------\nOpen Rooms:\nLegion Room (Tier 2)\nAtlas of Worlds (Tier 3)\nObstructed Rooms:\nSurveyor's Study (Tier 1)\nBanquet Hall";
    let japanese = "アイテムクラス: その他マップアイテム\nレアリティ: カレンシー\nアッツォアトルの年代記\n--------\nエリアレベル: 84\n--------\n開放された部屋:\n兵舎 (ティア2)\nアトラス・オブ・ワールド (ティア3)\n塞がれた部屋:\n測量士の調査室 (ティア1)\n宴会場";
    for text in [english, japanese] {
        let (mut model, _) = ready_model();
        model.settings.auto_select_key_mods = false;
        model.dictionary = Some(faustx_core::CoreService::new(catalog.clone()).dictionary());
        assert_eq!(
            model.parse_clipboard(text.into(), None, false),
            ClipboardLoad::New
        );
        let item = model.item.as_mut().unwrap();
        let [visible, selected, hidden, excluded] = std::array::from_fn(ModRow::Modifier);
        assert_eq!(item.candidate_filter_count(), 3);
        assert!(item.is_row_visible(visible));
        assert!(!item.row_selected(visible));
        assert!(item.row_selected(selected));
        assert_eq!(
            item.hidden_reason(hidden),
            Some(HiddenModReason::TempleRoom)
        );
        assert!(!item.is_row_visible(hidden));
        assert!(!item.is_row_visible(excluded));
        assert!(!item.set_bounds(
            selected,
            ModBounds {
                min: Some(1.),
                max: None
            }
        ));
        assert!(item.roll_range(selected).is_none());
        let area = MinimumFilter::AreaLevel;
        assert_eq!(item.minimum_text(area), Some("84"));
        assert_eq!(item.query().map_filters.min_area_level, Some(84));
        item.set_minimum_enabled(area, false);
        assert!(item.query().map_filters.is_empty());
        assert!(item.edit_minimum(area, "83"));
        assert_eq!(item.query().map_filters.min_area_level, Some(83));
        item.show_hidden_mods = true;
        assert!(item.is_row_visible(hidden));
        assert!(!item.is_row_visible(excluded));
        item.set_row_selected(hidden, true);
        item.set_row_selected(excluded, true);
        let query = item.query();
        assert_eq!(
            query.to_official_payload(&catalog)["query"]["stats"][0]["filters"],
            json!([
                {"id": "pseudo.pseudo_temple_cartography_room_1"}, {"id": "pseudo.pseudo_temple_cartography_room_3"}
            ])
        );
        let restored = SavedAppraisal::restore(&query, "Chronicle", None, Some(&catalog)).unwrap();
        let restored = ItemSelection::from_snapshot(restored, Some(&catalog));
        assert_eq!(restored.minimum_text(area), Some("83"));
        assert_eq!(restored.query(), query);
    }
}

#[test]
fn lens_uses_million_units_and_restores_edited_or_disabled_minimum() {
    let filter = MinimumFilter::StoredExperience;
    for text in [
        "Item Class: Stackable Currency\nRarity: Currency\nFacetor's Lens\n--------\nStored Experience: 123,456,789",
        "アイテムクラス: スタック可能カレンシー\nレアリティ: カレンシー\nファセターのレンズ\n--------\n貯蔵経験値: 123 456 789",
    ] {
        let (mut model, _) = ready_model();
        model.parse_clipboard(text.into(), None, false);
        let item = model.item.as_mut().unwrap();
        assert_eq!(item.minimum_text(filter), Some("123"));
        assert_eq!(item.query().min_stored_experience, Some(123_000_000));
        assert!(item.edit_minimum(filter, "124"));
        assert_eq!(item.query().min_stored_experience, Some(124_000_000));
        assert!(!item.edit_minimum(filter, "18446744073710"));
        assert!(item.invalid_minimum(filter));
        assert_eq!(item.query().min_stored_experience, Some(124_000_000));
        assert!(item.edit_minimum(filter, "125"));
        for enabled in [true, false] {
            item.set_minimum_enabled(filter, enabled);
            let expected = enabled.then_some(125_000_000);
            let snapshot = serde_json::to_string(&item.snapshot()).unwrap();
            let restored =
                ItemSelection::from_snapshot(serde_json::from_str(&snapshot).unwrap(), None);
            assert_eq!(restored.item.stored_experience, Some(123_456_789));
            assert_eq!(restored.minimum_text(filter), Some("125"));
            assert_eq!(restored.query().min_stored_experience, expected);
        }
    }
}

#[test]
fn old_v1_appraisal_snapshot_has_no_new_minimums_for_ordinary_items() {
    let (mut model, _) = ready_model();
    model.parse_clipboard(super::ITEM.into(), None, false);
    let item = model.item.as_ref().unwrap();
    let json = serde_json::to_string(&item.snapshot()).unwrap();
    assert!(!json.contains("stored_experience"));
    assert!(!json.contains("area_level"));
    let restored = ItemSelection::from_snapshot(serde_json::from_str(&json).unwrap(), None);
    assert_eq!(restored.query(), item.query());
    assert_eq!(restored.minimum_text(MinimumFilter::StoredExperience), None);
    assert_eq!(restored.minimum_text(MinimumFilter::AreaLevel), None);
}

#[test]
fn legacy_chronicle_keeps_the_area_filter_disabled_until_enabled() {
    let (mut model, _) = ready_model();
    model.parse_clipboard(
        "Rarity: Currency\nChronicle of Atzoatl\n--------\nArea Level: 84".into(),
        None,
        false,
    );
    let mut snapshot = model.item.as_ref().unwrap().snapshot();
    snapshot.options.map_filters = None;
    snapshot.minimum_texts.remove("area_level");
    let json = serde_json::to_string(&snapshot).unwrap();
    let mut restored = ItemSelection::from_snapshot(serde_json::from_str(&json).unwrap(), None);
    assert!(restored.query().map_filters.is_empty());
    assert_eq!(restored.minimum_text(MinimumFilter::AreaLevel), Some("84"));
    restored.set_minimum_enabled(MinimumFilter::AreaLevel, true);
    assert_eq!(restored.query().map_filters.min_area_level, Some(84));
}

#[test]
fn hotkey_search_uses_the_appraisal_path_for_both_special_items() {
    for (text, area, experience) in [
        (
            "Rarity: Currency\nChronicle of Atzoatl\n--------\nArea Level: 84",
            Some(84),
            None,
        ),
        (
            "レアリティ: カレンシー\nファセターのレンズ\n--------\n保存経験値: 123,456,789",
            None,
            Some(123_000_000),
        ),
    ] {
        let (mut model, jobs) = ready_model();
        model.settings.auto_search_on_hotkey = true;
        assert_eq!(
            model.parse_clipboard(text.into(), Some(GameVersion::Poe1), true),
            ClipboardLoad::New
        );
        assert!(!model.item.as_ref().unwrap().uses_currency_panel());
        let Job::Prices(search, _, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected an item appraisal");
        };
        assert_eq!(search.query.map_filters.min_area_level, area);
        assert_eq!(search.query.min_stored_experience, experience);
        assert!(
            !jobs
                .try_iter()
                .any(|job| matches!(job, Job::ReferencePrice { .. }))
        );
    }
}
