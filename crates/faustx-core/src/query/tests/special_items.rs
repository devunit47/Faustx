use faustx_data::{Catalog, LocalizedText, StatEntry, StatKind};
use serde_json::json;

use crate::{
    GameVersion, QueryOptions, SavedAppraisal, SavedTradeStore, SearchHistoryStore,
    TempleRoomPriority, build_trade_query, detect_game_version, parse_item_text,
};

#[test]
fn poe2_trials_and_logbooks_search_by_area_level_in_both_languages() {
    let catalog = Catalog::default();
    for (text, category) in [
        (
            "Item Class:  INSCRIBED ULTIMATUMS  \nRarity: Currency\nInscribed Ultimatum\n--------\nArea Level: 75\nNumber of Trials: 10\nItem Level: 80",
            "map.ultimatum",
        ),
        (
            "アイテムクラス: 銘刻されたアルティメイタム\nレアリティ: カレンシー\n銘刻されたアルティメイタム\n--------\nエリアレベル：７５\n試練の数：10\nアイテムレベル：80",
            "map.ultimatum",
        ),
        (
            "Item Class: Trial Coins\nRarity: Currency\nDjinn Barya\n--------\nArea Level: 75\nNumber of Trials: 3\nItem Level: 80",
            "map.barya",
        ),
        (
            "アイテムクラス: 試練のコイン\nレアリティ: カレンシー\nジンのバリャ\n--------\nエリアレベル：75\n試練の数：3\nアイテムレベル：80",
            "map.barya",
        ),
        (
            "Item Class: Expedition Logbooks\nRarity: Normal\nExpedition Logbook\n--------\nArea Level: 75\nItem Level: 80",
            "map.logbook",
        ),
        (
            "アイテムクラス: 探検日誌\nレアリティ: ノーマル\nエクスペディションログブック\n--------\nエリアレベル：75\nアイテムレベル：80",
            "map.logbook",
        ),
    ] {
        let logbook = category == "map.logbook";
        let hint = logbook.then_some(GameVersion::Poe2);
        if !logbook {
            assert_eq!(detect_game_version(text), Some(GameVersion::Poe2));
        }
        let item = parse_item_text(text, &catalog, hint).unwrap();
        assert_eq!(item.is_poe2_trial_item(), !logbook);
        assert_eq!(item.is_poe2_logbook(), logbook);
        assert_eq!(item.poe2_area_level_minimum(), Some(75));
        assert_eq!(item.properties.contains_key("number_of_trials"), !logbook);
        let query = build_trade_query(
            &item,
            &QueryOptions {
                min_item_level: Some(80),
                ..QueryOptions::default()
            },
        );
        let payload = query.to_official_payload(&catalog);
        let filters = &payload["query"]["filters"];
        assert_eq!(
            filters["type_filters"]["filters"]["category"]["option"],
            category
        );
        assert_eq!(
            filters["misc_filters"]["filters"]["area_level"],
            json!({"min": 75})
        );
        assert!(filters["type_filters"]["filters"]["ilvl"].is_null());
        assert!(filters["map_filters"].is_null());
    }
}

#[test]
fn poe2_trial_detection_falls_back_to_name_or_trial_properties() {
    let catalog = Catalog::default();
    for (text, category) in [
        (
            "Rarity: Currency\n djinn barya \n--------\nArea Level: 66",
            Some("map.barya"),
        ),
        (
            "レアリティ: カレンシー\nジンのバリャ\n--------\nエリアレベル: 66",
            Some("map.barya"),
        ),
        (
            "Rarity: Currency\nUnknown trial base\n--------\nArea Level: 66\nNumber of Trials: 2",
            None,
        ),
    ] {
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe2)).unwrap();
        assert!(item.is_poe2_trial_item());
        assert_eq!(item.category.as_deref(), category);
        assert_eq!(item.poe2_area_level_minimum(), Some(66));
        let legacy = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert!(!legacy.is_poe2_trial_item());
        assert_eq!(legacy.poe2_area_level_minimum(), None);
    }
}

fn room(suffix: &str, ja: &str, en: &str) -> StatEntry {
    StatEntry {
        game: GameVersion::Poe1,
        stat_id: format!("pseudo.pseudo_temple_{suffix}"),
        template: LocalizedText::new(format!("部屋あり：{ja}"), format!("Has Room: {en}")),
        kind: StatKind::Pseudo,
        local_categories: Vec::new(),
    }
}

#[test]
fn temple_room_priorities_match_the_330_room_ids() {
    use TempleRoomPriority::{Excluded, Hidden, Selected, Visible};
    for (priority, rooms) in [
        (
            Selected,
            "apex queens_chambers_3 corruption_room_3 gem_room_3 sacrifice_room_3 currency_vault_3 cartography_room_3",
        ),
        (
            Hidden,
            "currency_vault_1 cartography_room_1 legion_1 chests_2 breeding_room_2 workshop_2 torment_2 strongbox_2 trinket_room_2 breach_room_2 storm_room_3 armour_room_3 weapon_room_3 poison_room_3 boss_minions_3 trap_room_3 boss_fire_3 boss_lightning_3 healing_room_3",
        ),
        (
            Excluded,
            "banquet_hall antechamber passageways cloister tunnels cellar chasm_room halls tombs the_pits chests_1 breeding_room_1 workshop_1 torment_1 strongbox_1 trinket_room_1 breach_room_1 empowering_room_3 explosives_room_3",
        ),
        (
            Visible,
            "cartography_room_2 currency_vault_2 queens_chambers_2",
        ),
    ] {
        for suffix in rooms.split_whitespace() {
            assert_eq!(
                TempleRoomPriority::from_stat_id(&format!("pseudo.pseudo_temple_{suffix}")),
                Some(priority),
                "{suffix}"
            );
        }
    }
    for family in [
        "empowering_room",
        "explosives_room",
        "corruption_room",
        "gem_room",
        "sacrifice_room",
        "storm_room",
        "armour_room",
        "weapon_room",
        "poison_room",
        "boss_minions",
        "trap_room",
        "boss_fire",
        "boss_lightning",
        "healing_room",
    ] {
        for tier in [1, 2] {
            assert_eq!(
                TempleRoomPriority::from_stat_id(&format!("pseudo.pseudo_temple_{family}_{tier}")),
                Some(Excluded),
                "{family}_{tier}"
            );
        }
    }
}

#[test]
fn parses_bilingual_chronicles_and_emits_id_only_stat_filters() {
    let catalog = Catalog {
        stats: vec![
            room("apex", "アッツォアトルの頂上", "Apex of Atzoatl"),
            room(
                "corruption_room_3",
                "腐敗の根源 (ティア3)",
                "Locus of Corruption (Tier 3)",
            ),
            room("currency_vault_1", "貯蔵庫 (ティア1)", "Vault (Tier 1)"),
            room("tombs", "墓所", "Tombs"),
        ],
        ..Catalog::default()
    };
    let english = "Item Class: Misc Map Items\nRarity: Currency\nChronicle of Atzoatl\n--------\nArea Level: 85\n--------\nOpened Rooms:\nApex of Atzoatl\nVault (Tier 1)\nUnknown Room\nBlocked Rooms:\nLocus of Corruption (Tier 3)\nTombs";
    let japanese = "アイテムクラス: その他マップアイテム\nレアリティ: カレンシー\nアッツォアトルの歴史書\n--------\nエリアレベル: 84\n--------\n開放された部屋：\nアッツォアトルの頂上\n貯蔵庫（ティア1）\n--------\n塞がれた部屋:\n腐敗の根源 (ティア3)\n墓所";
    for text in [english, japanese] {
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe2)).unwrap();
        assert!(item.is_atzoatl_chronicle());
        assert_eq!(item.chronicle_area_level_minimum(), Some(84));
        assert_eq!(item.modifiers.len(), 4);
        assert!(item.modifiers.iter().all(|modifier| {
            modifier.is_matched() && modifier.kind == StatKind::Pseudo && modifier.values.is_empty()
        }));
        let query = build_trade_query(&item, &QueryOptions::default());
        let payload = query.to_official_payload(&catalog);
        assert_eq!(payload["query"]["type"], "Chronicle of Atzoatl");
        assert_eq!(
            payload["query"]["stats"][0]["filters"],
            json!([{"id": "pseudo.pseudo_temple_apex"}, {"id": "pseudo.pseudo_temple_corruption_room_3"}])
        );
        assert_eq!(
            payload["query"]["filters"]["map_filters"]["filters"]["area_level"],
            json!({"min": 84})
        );
    }
}

#[test]
fn recognises_chronicle_name_aliases_and_all_area_level_brackets() {
    for name in [
        "アトゾアトルの年代記",
        "アッツォアトルの年代記",
        "アトゾアトルの歴史書",
        "アッツォアトルの歴史書",
    ] {
        for (area, expected) in [
            (1, 1),
            (67, 1),
            (72, 68),
            (74, 73),
            (77, 75),
            (79, 78),
            (83, 80),
            (84, 84),
            (86, 84),
        ] {
            let text = format!("レアリティ: カレンシー\n{name}\n--------\nエリアレベル: {area}");
            let item = parse_item_text(&text, &Catalog::default(), None).unwrap();
            assert_eq!(item.chronicle_area_level_minimum(), Some(expected));
        }
    }
}

#[test]
fn matches_game_room_aliases_to_official_japanese_stats() {
    let aliases = [
        (
            "創造の揺りかご (ティア1)",
            "queens_chambers_1",
            "謁見の間 (ティア1)",
        ),
        (
            "アノマリー研究ラボ (ティア1)",
            "breach_room_1",
            "ブリーチ研究所 (ティア1)",
        ),
        (
            "創造の揺りかご (ティア2)",
            "queens_chambers_2",
            "君主の間 (ティア2)",
        ),
        ("武器庫 (ティア2)", "armour_room_2", "造兵廠 (ティア2)"),
        (
            "王家の鍛造場 (ティア2)",
            "boss_fire_2",
            "オムニテクト鍛造場 (ティア2)",
        ),
        (
            "大規模動力室 (ティア2)",
            "boss_lightning_2",
            "オムニテクト動力室 (ティア2)",
        ),
        (
            "創造の揺りかご (ティア3)",
            "queens_chambers_3",
            "アトジリの玉座 (ティア3)",
        ),
    ];
    let mut text =
        String::from("レアリティ: カレンシー\nアッツォアトルの年代記\n--------\n開放された部屋:\n");
    let catalog = Catalog {
        stats: aliases
            .iter()
            .map(|&(clipboard, suffix, official)| {
                text.push_str(clipboard);
                text.push('\n');
                room(suffix, official, suffix)
            })
            .collect(),
        ..Catalog::default()
    };
    let item = parse_item_text(&text, &catalog, None).unwrap();
    assert_eq!(item.modifiers.len(), aliases.len());
    for (modifier, (clipboard, suffix, _)) in item.modifiers.iter().zip(aliases) {
        assert_eq!(modifier.raw_text, clipboard);
        assert_eq!(
            modifier.stat_id,
            Some(format!("pseudo.pseudo_temple_{suffix}"))
        );
        assert_eq!(modifier.matched_template.as_ref().unwrap().en, suffix);
        assert_eq!(modifier.values, [] as [f64; 0]);
    }
}

#[test]
fn lens_experience_is_a_bilingual_u64_property_and_trade_minimum() {
    let catalog = Catalog::default();
    for (header, label, value) in [
        (
            "Rarity: Currency\nFacetor's Lens",
            "Stored Experience",
            "4,123,456,789",
        ),
        (
            "レアリティ: カレンシー\nファセターのレンズ",
            "蓄積経験値",
            "4 123 456 789",
        ),
        (
            "レアリティ: カレンシー\nファセターのレンズ",
            "貯蔵経験値",
            "4\u{202f}123\u{202f}456\u{202f}789",
        ),
        (
            "レアリティ: カレンシー\nファセターのレンズ",
            "保存経験値",
            "4.123.456.789",
        ),
    ] {
        let text = format!("{header}\n--------\n{label}： {value}");
        let item = parse_item_text(&text, &catalog, None).unwrap();
        assert_eq!(item.stored_experience, Some(4_123_456_789));
        assert_eq!(item.modifiers, [] as [crate::model::ParsedModifier; 0]);
        let query = build_trade_query(
            &item,
            &QueryOptions {
                min_stored_experience: Some(4_123_000_000),
                ..QueryOptions::default()
            },
        );
        let payload = query.to_official_payload(&catalog);
        assert_eq!(payload["query"]["type"], "Facetor's Lens");
        assert_eq!(
            payload["query"]["filters"]["misc_filters"]["filters"]["stored_experience"],
            json!({"min": 4_123_000_000_u64})
        );
        let restored = SavedAppraisal::restore(&query, "Lens", None, Some(&catalog)).unwrap();
        assert_eq!(restored.minimum_texts["stored_experience"], "4123");
        assert_eq!(restored.build_query(), query);
    }
}

#[test]
fn v1_saved_trade_and_history_restore_without_special_item_fields() {
    let query =
        json!({"game": "poe1", "base_type": "Two-Stone Ring", "status": "available", "stats": []});
    let saved: SavedTradeStore = serde_json::from_value(json!({
        "schema_version": 1,
        "folders": [{"id": "folder", "title": "Folder", "bookmarks": [{
            "id": "bookmark", "title": "Ring", "game": "poe1", "league": "Standard", "query": query
        }]}]
    }))
    .unwrap();
    let history: SearchHistoryStore = serde_json::from_value(json!({
        "schema_version": 1,
        "entries": [{
            "id": "history", "title": "Ring", "game": "poe1", "league": "Standard",
            "query": query, "searched_at_unix_secs": 1
        }]
    }))
    .unwrap();
    for store in [
        serde_json::to_value(saved).unwrap(),
        serde_json::to_value(history).unwrap(),
    ] {
        assert_eq!(store["schema_version"], 1);
        assert!(!store.to_string().contains("stored_experience"));
        assert!(!store.to_string().contains("area_level"));
    }
}
