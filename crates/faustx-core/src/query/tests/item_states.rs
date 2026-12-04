use faustx_data::Catalog;
use serde_json::{Value, json};

use crate::{
    CorruptedFilter, GameVersion, QueryOptions, SanctifiedFilter, SavedAppraisal, TradeQuery,
    TradeRarity, build_trade_query, detect_game_version, parse_item_text,
};

#[test]
fn sanctified_clipboard_flags_are_poe2_signals_and_not_modifiers() {
    let catalog = Catalog::default();
    for flag in ["Sanctified", "聖別済み", "聖別済", "聖別状態", "聖別"] {
        let text = format!("Rarity: Rare\nRuby Ring\n--------\n{flag}");
        assert_eq!(detect_game_version(&text), Some(GameVersion::Poe2));
        let item = parse_item_text(&text, &catalog, None).unwrap();
        assert!(item.flags.sanctified);
        assert_eq!(item.modifiers, [] as [crate::model::ParsedModifier; 0]);
    }
}

#[test]
fn mutated_unique_state_depends_on_clipboard_evidence_and_identification() {
    let catalog = Catalog::default();
    for (header, modifier, expected, signals_poe2) in [
        (
            "Rarity: Unique",
            "{ Vaal Unique Modifier }\n+5 to maximum Life",
            Some(true),
            true,
        ),
        (
            "レアリティ: ユニーク",
            "{ ヴァールユニークモディファイア }\n最大ライフ +5",
            Some(true),
            true,
        ),
        (
            "Rarity: Unique",
            "+5 to maximum Life (mutated)",
            Some(true),
            true,
        ),
        (
            "レアリティ: ユニーク",
            "最大ライフ +5（変異） (implicit)",
            Some(true),
            true,
        ),
        (
            "Rarity: Unique",
            "{ Unique Modifier }\n+5 to maximum Life",
            Some(false),
            false,
        ),
        ("Rarity: Unique", "+5 to maximum Life", None, false),
        (
            "Rarity: Unique",
            "+5 to maximum Life\n--------\nNote: example (mutated)",
            None,
            false,
        ),
        (
            "Rarity: Unique",
            "+5 to maximum Life (mutated)\n--------\nUnidentified",
            None,
            true,
        ),
        ("Rarity: Rare", "+5 to maximum Life (mutated)", None, true),
    ] {
        let text = format!("{header}\nRuby Ring\n--------\n{modifier}");
        let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe2)).unwrap();
        assert_eq!(item.flags.mutated, expected, "{text}");
        assert_eq!(
            detect_game_version(&text),
            signals_poe2.then_some(GameVersion::Poe2)
        );
        let poe1 = parse_item_text(&text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert_eq!(poe1.flags.mutated, None, "{text}");
    }
}

#[test]
fn poe2_item_state_filters_round_trip_and_emit_only_explicit_options() -> serde_json::Result<()> {
    let catalog = Catalog::default();
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        for (sanctified, mutated, expected) in [
            (SanctifiedFilter::Any, None, [Value::Null, Value::Null]),
            (
                SanctifiedFilter::No,
                Some(true),
                [json!("false"), json!("true")],
            ),
            (
                SanctifiedFilter::Yes,
                Some(false),
                [json!("true"), json!("false")],
            ),
        ] {
            let mut query = TradeQuery::empty(game);
            query.rarity = Some(TradeRarity::Unique);
            query.sanctified = sanctified;
            query.mutated = mutated;
            let restored =
                SavedAppraisal::restore(&query, "Ruby Ring", None, Some(&catalog)).unwrap();
            let saved: SavedAppraisal = serde_json::from_value(serde_json::to_value(restored)?)?;
            assert_eq!(saved.build_query(), query);
            let payload = query.to_official_payload(&catalog);
            let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
            for (field, value) in ["sanctified", "mutated"].into_iter().zip(expected) {
                if game == GameVersion::Poe2 && !value.is_null() {
                    assert_eq!(misc[field], json!({"option": value}));
                } else {
                    assert!(misc.get(field).is_none());
                }
            }
        }
    }
    Ok(())
}

#[test]
fn unidentified_tier_is_parsed_and_searched_as_an_exact_range() {
    let catalog = Catalog::builtin_seed();
    for (header, state) in [
        (
            "アイテムクラス: ベルト\nレアリティ: ユニーク\nヘビーベルト",
            "未鑑定 (Tier: 3)",
        ),
        (
            "アイテムクラス: ベルト\nレアリティ: ユニーク\nヘビーベルト",
            "未鑑定（ティア: 3）",
        ),
        (
            "アイテムクラス: ベルト\nレアリティ: ユニーク\nヘビーベルト",
            "未鑑定 (ティア：3)",
        ),
        (
            "Item Class: Belts\nRarity: Unique\nHeavy Belt",
            "Unidentified (Tier: 3)",
        ),
        (
            "Item Class: Belts\nRarity: Unique\nHeavy Belt",
            "Unidentified (Tier 3)",
        ),
    ] {
        let item = parse_item_text(
            &format!("{header}\n--------\n{state}"),
            &catalog,
            Some(GameVersion::Poe1),
        )
        .unwrap();
        assert!(item.is_unidentified_unique());
        assert_eq!(item.unidentified_tier, Some(3));
        assert_eq!(item.modifiers, [] as [crate::model::ParsedModifier; 0]);
        let payload = build_trade_query(
            &item,
            &QueryOptions {
                unidentified_tier: item.unidentified_tier,
                ..QueryOptions::default()
            },
        )
        .to_official_payload(&catalog);
        assert_eq!(payload["query"]["type"], "Heavy Belt");
        assert!(payload["query"].get("name").is_none());
        let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
        assert_eq!(misc["identified"], json!({"option":"false"}));
        assert_eq!(misc["unidentified_tier"], json!({"min":3,"max":3}));
    }
}

#[test]
fn invalid_unidentified_tiers_keep_the_state_without_creating_a_filter() {
    let catalog = Catalog::default();
    for tier in ["0", "-1", "+3", "3.5", "4294967296", ""] {
        let item = parse_item_text(
            &format!("Rarity: Unique\nHeavy Belt\n--------\nUnidentified (Tier: {tier})"),
            &catalog,
            Some(GameVersion::Poe1),
        )
        .unwrap();
        assert!(item.is_unidentified_unique());
        assert_eq!(item.unidentified_tier, None);
        assert_eq!(item.modifiers, [] as [crate::model::ParsedModifier; 0]);
    }
    for (game, tier) in [(GameVersion::Poe1, 0), (GameVersion::Poe2, 3)] {
        let mut query = TradeQuery::empty(game);
        query.unidentified_tier = Some(tier);
        let payload = query.to_official_payload(&catalog);
        let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
        assert!(misc.get("identified").is_none());
        assert!(misc.get("unidentified_tier").is_none());
    }
}

#[test]
fn corruption_and_modification_state_lines_stay_out_of_the_modifiers() {
    let catalog = Catalog::builtin_seed();
    for (header, modifier, state, twice, unmodifiable) in [
        (
            "Rarity: Normal\nRuby Ring",
            "+30 to maximum Life",
            "Corrupted",
            false,
            false,
        ),
        (
            "Rarity: Normal\nRuby Ring",
            "+30 to maximum Life",
            "Twice Corrupted",
            true,
            false,
        ),
        (
            "Rarity: Normal\nRuby Ring",
            "+30 to maximum Life",
            "Unmodifiable",
            false,
            true,
        ),
        (
            "レアリティ: ノーマル\nルビーの指輪",
            "最大ライフ +30",
            "二重コラプト",
            true,
            false,
        ),
        (
            "レアリティ: ノーマル\nルビーの指輪",
            "最大ライフ +30",
            "ダブルコラプト状態",
            true,
            false,
        ),
        (
            "レアリティ: ノーマル\nルビーの指輪",
            "最大ライフ +30",
            "変更不可",
            false,
            true,
        ),
    ] {
        let item = parse_item_text(
            &format!("{header}\n--------\n{modifier}\n{state}"),
            &catalog,
            Some(GameVersion::Poe1),
        )
        .unwrap();
        assert!(item.flags.corrupted);
        assert_eq!(item.flags.twice_corrupted, twice);
        assert_eq!(item.flags.unmodifiable, unmodifiable);
        assert_eq!(item.modifiers.len(), 1);
        assert_eq!(item.modifiers[0].raw_text, modifier);
    }
}

#[test]
fn twice_corrupted_only_refines_an_explicit_poe1_corruption_filter() {
    use CorruptedFilter::{Any, No, Yes};

    let catalog = Catalog::builtin_seed();
    for (game, corrupted, twice, expected_corrupted, expected_twice) in [
        (
            GameVersion::Poe1,
            Yes,
            Some(false),
            json!("true"),
            json!("false"),
        ),
        (
            GameVersion::Poe1,
            Yes,
            Some(true),
            json!("true"),
            json!("true"),
        ),
        (GameVersion::Poe1, Yes, None, json!("true"), Value::Null),
        (
            GameVersion::Poe1,
            No,
            Some(true),
            json!("false"),
            Value::Null,
        ),
        (
            GameVersion::Poe1,
            Any,
            Some(false),
            Value::Null,
            Value::Null,
        ),
        (
            GameVersion::Poe2,
            Yes,
            Some(true),
            json!("true"),
            Value::Null,
        ),
    ] {
        let item = parse_item_text("Rarity: Normal\nRuby Ring", &catalog, Some(game)).unwrap();
        let query = build_trade_query(
            &item,
            &QueryOptions {
                corrupted,
                twice_corrupted: twice,
                ..QueryOptions::default()
            },
        );
        let payload = query.to_official_payload(&catalog);
        let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
        assert_eq!(misc["corrupted"]["option"], expected_corrupted);
        assert_eq!(misc["twice_corrupted"]["option"], expected_twice);
    }
}

#[test]
fn query_only_saved_appraisal_restores_item_state_and_editable_tier() {
    let catalog = Catalog::builtin_seed();
    let mut query = TradeQuery::empty(GameVersion::Poe1);
    query.corrupted = CorruptedFilter::Yes;
    query.unidentified_tier = Some(3);
    for twice in [false, true] {
        query.twice_corrupted = Some(twice);
        let restored = SavedAppraisal::restore(&query, "Ruby Ring", None, Some(&catalog)).unwrap();
        assert!(restored.item.flags.corrupted);
        assert_eq!(restored.item.flags.twice_corrupted, twice);
        assert!(restored.item.flags.unidentified);
        assert_eq!(restored.item.unidentified_tier, Some(3));
        assert_eq!(restored.minimum_texts["unidentified_tier"], "3");
        let serialized = serde_json::to_vec(&restored).unwrap();
        let saved: SavedAppraisal = serde_json::from_slice(&serialized).unwrap();
        assert_eq!(saved.build_query(), query);
    }
}

#[test]
fn old_appraisal_and_query_json_default_new_item_state_fields() -> serde_json::Result<()> {
    let saved: SavedAppraisal = serde_json::from_value(json!({
        "item": {
            "game": "poe1", "source_locale": "en", "item_class": "Rings", "rarity": "normal",
            "name": "Ruby Ring", "base_type": "Ruby Ring", "properties": {},
            "modifiers": [], "pseudos": [], "raw_text": "",
            "flags": {"corrupted": true, "mirrored": false, "unidentified": true,
                "fractured": false, "synthesised": false, "split": false, "influences": []}
        },
        "mods": [], "mod_bounds": [], "pseudos": [], "pseudo_bounds": [], "equipment": {},
        "margin": 10, "options": {"corrupted":"yes"}, "scope_base": true, "preset": "finished",
        "influences": [], "price_range_texts": ["", ""], "minimum_texts": {}
    }))?;
    assert!(saved.item.flags.corrupted);
    assert!(saved.item.flags.unidentified);
    assert!(!saved.item.flags.twice_corrupted);
    assert!(!saved.item.flags.unmodifiable);
    assert!(!saved.item.flags.sanctified);
    assert_eq!(saved.item.flags.mutated, None);
    assert_eq!(saved.options.sanctified, SanctifiedFilter::Any);
    assert_eq!(saved.options.mutated, None);
    assert_eq!(saved.item.unidentified_tier, None);
    assert_eq!(saved.options.twice_corrupted, None);
    let value = serde_json::to_value(&saved)?;
    assert!(value["item"]["flags"].get("twice_corrupted").is_none());
    assert!(value["item"]["flags"].get("unmodifiable").is_none());
    for field in ["sanctified", "mutated"] {
        assert!(value["item"]["flags"].get(field).is_none());
        assert!(value["options"].get(field).is_none());
    }
    for part in ["item", "options"] {
        assert!(value[part].get("unidentified_tier").is_none());
    }
    let old_query: TradeQuery = serde_json::from_value(json!({
        "game":"poe1", "status":"available", "stats":[], "corrupted":"yes"
    }))?;
    assert_eq!(old_query.corrupted, CorruptedFilter::Yes);
    assert_eq!(old_query.twice_corrupted, None);
    assert_eq!(old_query.unidentified_tier, None);
    for query in [saved.build_query(), old_query] {
        let value = serde_json::to_value(&query)?;
        assert!(value.get("twice_corrupted").is_none());
        assert!(value.get("unidentified_tier").is_none());
        assert!(value.get("sanctified").is_none());
        assert!(value.get("mutated").is_none());
        let payload = query.to_official_payload(&Catalog::default());
        let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
        assert_eq!(misc, &json!({"corrupted":{"option":"true"}}));
    }
    Ok(())
}
