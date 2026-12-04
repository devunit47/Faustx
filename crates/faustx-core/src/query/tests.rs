use faustx_data::Catalog;
use serde_json::{Value, json};

use super::{QueryOptions, build_trade_query};
use crate::model::{
    AutoBoundMode, CorruptedFilter, EquipmentFilters, FracturedFilter, GameVersion, RangeFilter,
    StatFilter, TradeQuery, TradeStatus,
};

mod browser;
mod item_states;
mod maps;
mod special_items;
mod unique_filters;
mod viscera;

const OLD_QUERY: &str =
    r#"{"game":"poe1","rarity":"rare","status":"available","stats":[],"listed_within":"one_week"}"#;

#[test]
fn smaller_rolls_use_automatic_maximum_in_trade_queries() {
    use faustx_data::{LocalizedText, StatEntry, StatKind};

    for (game, kind, id, template, line, negated, maximum) in [
        (
            GameVersion::Poe1,
            StatKind::Enchant,
            "enchant.stat_3086156145",
            "Adds # Passive Skills",
            "Adds 8 Passive Skills (enchant)",
            false,
            8.,
        ),
        (
            GameVersion::Poe1,
            StatKind::Explicit,
            "explicit.stat_1085446536",
            "Adds # Small Passive Skills which grant nothing",
            "Adds 3 Small Passive Skills which grant nothing",
            false,
            3.,
        ),
        (
            GameVersion::Poe1,
            StatKind::Crafted,
            "crafted.stat_677564538",
            "Non-Channelling Skills have # to Total Mana Cost",
            "Non-Channelling Skills have -7 to Total Mana Cost (crafted)",
            false,
            -6.3,
        ),
        (
            GameVersion::Poe2,
            StatKind::Explicit,
            "explicit.stat_396200591",
            "Skills have # seconds to Cooldown",
            "Skills have -3.5 seconds to Cooldown",
            false,
            -3.15,
        ),
        (
            GameVersion::Poe1,
            StatKind::Explicit,
            "explicit.stat_3853018505",
            "#% increased Physical Damage taken",
            "42% increased Physical Damage taken",
            false,
            46.2,
        ),
        (
            GameVersion::Poe1,
            StatKind::Explicit,
            "explicit.stat_3639275092",
            "#% increased Attribute Requirements",
            "30% increased Attribute Requirements",
            false,
            33.,
        ),
        (
            GameVersion::Poe1,
            StatKind::Explicit,
            "explicit.stat_3639275092",
            "#% increased Attribute Requirements",
            "30% reduced Attribute Requirements",
            true,
            -27.,
        ),
    ] {
        let catalog = Catalog {
            stats: vec![StatEntry {
                game,
                stat_id: id.into(),
                template: LocalizedText::new("", template),
                kind,
                local_categories: Vec::new(),
            }],
            ..Catalog::default()
        };
        let item = crate::parse_item_text(
            &format!("Rarity: Rare\nTest Item\nUnknown Base\n--------\n{line}"),
            &catalog,
            Some(game),
        )
        .unwrap();
        assert_eq!(item.modifiers[0].negated, negated, "{line}");
        let query = build_trade_query(
            &item,
            &QueryOptions {
                min_margin: 0.1,
                ..QueryOptions::default()
            },
        );
        assert_eq!(query.stats.len(), 1, "{line}");
        let filter = &query.stats[0];
        assert_eq!(filter.stat_id, id, "{line}");
        assert_eq!((filter.min, filter.max), (None, Some(maximum)), "{line}");
    }
}

#[test]
fn automatic_maximum_requires_agreement_between_stat_candidates() {
    let mut item = crate::parse_item_text(
        "Item Class: Rings\nRarity: Rare\nTest Ring\nTwo-Stone Ring\n--------\n+80 to maximum Life",
        &Catalog::default(),
        Some(GameVersion::Poe1),
    )
    .unwrap();
    let modifier = &mut item.modifiers[0];
    modifier.stat_id = Some("enchant.stat_3086156145".into());
    modifier.ambiguous_stat_ids = vec!["explicit.stat_1085446536|1".into()];
    assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::ExactMax);
    modifier
        .ambiguous_stat_ids
        .push("implicit.stat_3853018505".into());
    assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::MinWithMargin);
    modifier.stat_id = None;
    modifier.ambiguous_stat_ids = vec![
        "fractured.stat_3853018505".into(),
        "crafted.stat_677564538".into(),
    ];
    assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::MaxWithMargin);
    modifier.ambiguous_stat_ids.push("explicit.stat_1".into());
    assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::MinWithMargin);
    modifier.ambiguous_stat_ids.clear();
    assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::MinWithMargin);
}

#[test]
fn equipment_filters_use_game_specific_groups_and_integer_socket_minima() {
    let catalog = Catalog::default();
    let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
    assert_eq!(query.equipment, EquipmentFilters::default());
    let only_min = |min| RangeFilter {
        min: Some(min),
        max: None,
    };
    query.equipment = EquipmentFilters {
        dps: RangeFilter {
            min: Some(300.5),
            max: Some(600.5),
        },
        pdps: only_min(210.0),
        edps: RangeFilter {
            min: None,
            max: Some(120.5),
        },
        aps: only_min(1.6),
        crit: only_min(6.5),
        armour: only_min(800.0),
        evasion: only_min(900.0),
        energy_shield: only_min(200.0),
        ward: only_min(340.0),
        block: only_min(25.0),
        min_sockets: Some(6),
        min_links: Some(5),
        min_rune_sockets: Some(2),
    };
    let poe1 = query.to_official_payload(&catalog);
    let poe1 = &poe1["query"]["filters"];
    let weapon = json!({
        "dps": {"min": 300.5, "max": 600.5}, "pdps": {"min": 210.0},
        "edps": {"max": 120.5}, "aps": {"min": 1.6}, "crit": {"min": 6.5}
    });
    let armour = json!({
        "ar": {"min": 800.0}, "ev": {"min": 900.0}, "es": {"min": 200.0},
        "ward": {"min": 340.0}, "block": {"min": 25.0}
    });
    assert_eq!(poe1["weapon_filters"]["filters"], weapon);
    assert_eq!(poe1["armour_filters"]["filters"], armour);
    assert_eq!(
        poe1["socket_filters"]["filters"],
        json!({"sockets":{"min":6}, "links":{"min":5}})
    );
    assert!(poe1.get("equipment_filters").is_none());
    query.game = GameVersion::Poe2;
    let poe2 = query.to_official_payload(&catalog);
    let poe2 = &poe2["query"]["filters"];
    let mut combined = weapon;
    combined
        .as_object_mut()
        .unwrap()
        .extend(armour.as_object().unwrap().clone());
    combined["rune_sockets"] = json!({"min": 2});
    assert_eq!(poe2["equipment_filters"]["filters"], combined);
    for group in ["weapon_filters", "armour_filters", "socket_filters"] {
        assert!(poe2.get(group).is_none());
    }
    assert!(query.has_valid_stat_filters());
    assert_eq!(
        serde_json::from_value::<TradeQuery>(serde_json::to_value(&query).unwrap()).unwrap(),
        query
    );
}

#[test]
fn invalid_equipment_bounds_fail_saved_query_validation() {
    let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
    for bounds in [
        RangeFilter {
            min: Some(f64::NAN),
            max: None,
        },
        RangeFilter {
            min: None,
            max: Some(f64::INFINITY),
        },
        RangeFilter {
            min: Some(100.0),
            max: Some(99.0),
        },
    ] {
        query.equipment.armour = bounds;
        assert!(!query.has_valid_stat_filters());
    }
}

#[test]
fn legacy_query_ignores_removed_filter_and_defaults_optional_fields() -> serde_json::Result<()> {
    let query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
    assert!(serde_json::to_value(&query)?.get("listed_within").is_none());
    let payload = query.to_official_payload(&Catalog::default());
    assert!(
        payload["query"]["filters"]["trade_filters"]["filters"]
            .get("indexed")
            .is_none()
    );
    assert_eq!(query.corrupted, CorruptedFilter::Any);
    assert_eq!(query.fractured, FracturedFilter::Any);
    assert!(query.price_range.is_empty());
    assert_eq!(query.min_empty_prefixes, None);
    assert_eq!(query.min_empty_suffixes, None);
    assert_eq!(query.min_item_level, None);
    assert_eq!(query.min_gem_level, None);
    assert_eq!(query.min_quality, None);
    assert!(!query.not_catalysed);
    let options: QueryOptions = serde_json::from_str("{}")?;
    assert_eq!(options, QueryOptions::default());
    let serialized = [
        serde_json::to_value(&query)?,
        serde_json::to_value(options)?,
    ];
    for value in serialized {
        assert!(value.get("min_gem_level").is_none());
        assert!(value.get("min_quality").is_none());
        assert!(value.get("not_catalysed").is_none());
        assert!(value.get("price_range").is_none());
        assert!(value.get("min_empty_prefixes").is_none());
        assert!(value.get("min_empty_suffixes").is_none());
    }
    let payload = query.to_official_payload(&Catalog::default());
    assert_eq!(
        payload["query"]["filters"],
        json!({"type_filters":{"filters":{"rarity":{"option":"rare"}}}})
    );
    Ok(())
}

#[test]
fn not_catalysed_uses_poe1_quality_maximum_unless_a_minimum_is_set() {
    let catalog = Catalog::default();
    let text = "Item Class: Amulets\nRarity: Normal\nAmber Amulet";
    let item = crate::parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
    let mut options = QueryOptions {
        not_catalysed: true,
        ..QueryOptions::default()
    };
    let query = build_trade_query(&item, &options);
    let quality = |query: &TradeQuery| {
        query.to_official_payload(&catalog)["query"]["filters"]["misc_filters"]["filters"]
            ["quality"]
            .clone()
    };
    assert_eq!(quality(&query), json!({"max": 0}));
    let saved = crate::SavedAppraisal::restore(&query, "Amber Amulet", None, Some(&catalog));
    assert_eq!(saved.unwrap().build_query(), query);

    options.min_quality = Some(0);
    assert_eq!(
        quality(&build_trade_query(&item, &options)),
        json!({"min": 0})
    );

    let mut poe2 = query;
    poe2.game = GameVersion::Poe2;
    let filters = &poe2.to_official_payload(&catalog)["query"]["filters"];
    for group in ["misc_filters", "type_filters"] {
        assert!(filters[group]["filters"].get("quality").is_none());
    }
}

#[test]
fn price_range_and_currency_share_the_price_filter() -> serde_json::Result<()> {
    let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
    let catalog = Catalog::default();
    for (currency, min, max, expected) in [
        (None, None, None, Value::Null),
        (Some("divine"), None, None, json!({ "option": "divine" })),
        (None, Some(0.0), None, json!({ "min": 0.0 })),
        (None, None, Some(7.5), json!({ "max": 7.5 })),
        (
            Some("divine"),
            Some(1.5),
            Some(7.5),
            json!({ "option": "divine", "min": 1.5, "max": 7.5 }),
        ),
    ] {
        query.price_currency = currency.map(str::to_owned);
        query.price_range = RangeFilter { min, max };
        assert!(query.has_valid_stat_filters());
        let payload = query.to_official_payload(&catalog);
        let price = payload["query"]["filters"]["trade_filters"]["filters"].get("price");
        assert_eq!(price, (!expected.is_null()).then_some(&expected));
    }
    for (min, max) in [
        (Some(-1.0), None),
        (None, Some(-1.0)),
        (Some(3.0), Some(2.0)),
        (None, Some(f64::INFINITY)),
        (Some(f64::NAN), None),
    ] {
        query.price_range = RangeFilter { min, max };
        assert!(!query.has_valid_stat_filters());
    }
    Ok(())
}

#[test]
fn fractured_state_is_sent_for_both_games() -> serde_json::Result<()> {
    let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
    let catalog = Catalog::default();
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        query.game = game;
        for (fractured, option) in [
            (FracturedFilter::Any, None),
            (FracturedFilter::No, Some("false")),
            (FracturedFilter::Yes, Some("true")),
        ] {
            query.fractured = fractured;
            let payload = query.to_official_payload(&catalog);
            assert_eq!(
                payload["query"]["filters"]["misc_filters"]["filters"].get("fractured_item"),
                option.map(|option| json!({ "option": option })).as_ref(),
            );
        }
    }
    Ok(())
}

#[test]
fn empty_affix_minimums_respect_selected_stats_for_both_games() -> serde_json::Result<()> {
    const PREFIX: &str = "pseudo.pseudo_number_of_empty_prefix_mods";
    const SUFFIX: &str = "pseudo.pseudo_number_of_empty_suffix_mods";
    let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
    let catalog = Catalog::default();
    query.min_empty_prefixes = Some(1);
    query.min_empty_suffixes = Some(2);
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        query.game = game;
        query.stats.clear();
        let payload = query.to_official_payload(&catalog);
        assert_eq!(
            payload["query"]["stats"][0],
            json!({ "type": "and", "filters": [
                { "id": PREFIX, "value": { "min": 1 } },
                { "id": SUFFIX, "value": { "min": 2 } },
            ]}),
        );
        query.stats.push(StatFilter {
            stat_id: PREFIX.to_owned(),
            alternate_stat_ids: Vec::new(),
            min: Some(3.0),
            max: None,
        });
        assert_eq!(
            query.to_official_payload(&catalog)["query"]["stats"][0]["filters"],
            json!([
                { "id": PREFIX, "value": { "min": 3.0 } },
                { "id": SUFFIX, "value": { "min": 2 } },
            ]),
        );
    }
    Ok(())
}

#[test]
fn alternate_ids_are_optional_validated_and_use_the_same_bounds() -> serde_json::Result<()> {
    let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
    let legacy = json!({"stat_id":"explicit.a","min":10.0,"max":20.0});
    query.stats.push(serde_json::from_value(legacy.clone())?);
    assert_eq!(serde_json::to_value(&query.stats[0])?, legacy);
    query.stats[0].alternate_stat_ids = vec!["explicit.b".into(), "explicit.b".into()];
    assert!(query.has_valid_stat_filters());
    assert_eq!(
        query.to_official_payload(&Catalog::default())["query"]["stats"][1],
        json!({"type":"count","value":{"min":1},"filters":[
            {"id":"explicit.a","value":{"min":10.0,"max":20.0}},
            {"id":"explicit.b","value":{"min":10.0,"max":20.0}}
        ]})
    );
    query.stats[0].alternate_stat_ids.push(" ".into());
    assert!(!query.has_valid_stat_filters());
    Ok(())
}

#[test]
fn puts_gem_level_and_quality_in_verified_official_groups() {
    let catalog = Catalog::default();
    for (game, quality_group, other_group) in [
        (GameVersion::Poe1, "misc_filters", "type_filters"),
        (GameVersion::Poe2, "type_filters", "misc_filters"),
    ] {
        let item = crate::parse_item_text(
            "Item Class: Skill Gems\nRarity: Gem\nFireball\n--------\nLevel: 20\nQuality: +23%",
            &catalog,
            Some(game),
        )
        .unwrap();
        let query = build_trade_query(
            &item,
            &QueryOptions {
                min_gem_level: item.gem_level(),
                min_quality: item.quality,
                ..QueryOptions::default()
            },
        );
        let payload = query.to_official_payload(&catalog);
        let filters = &payload["query"]["filters"];
        assert_eq!(
            filters["misc_filters"]["filters"]["gem_level"],
            json!({"min": 20})
        );
        assert_eq!(
            filters[quality_group]["filters"]["quality"],
            json!({"min": 23})
        );
        assert!(filters[other_group]["filters"].get("quality").is_none());
        assert!(
            filters["type_filters"]["filters"]
                .get("gem_level")
                .is_none()
        );
    }
}

#[test]
fn emits_trade_filters_in_the_correct_groups_for_each_game() -> serde_json::Result<()> {
    let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
    query.min_item_level = Some(84);
    for (game, stats_group) in [
        (GameVersion::Poe1, "misc_filters"),
        (GameVersion::Poe2, "type_filters"),
    ] {
        query.game = game;
        for (status, status_option, corrupted, corrupted_option) in [
            (
                TradeStatus::Instant,
                "securable",
                CorruptedFilter::No,
                "false",
            ),
            (TradeStatus::Online, "online", CorruptedFilter::Yes, "true"),
            (
                TradeStatus::Available,
                "available",
                CorruptedFilter::No,
                "false",
            ),
            (TradeStatus::Any, "any", CorruptedFilter::Yes, "true"),
        ] {
            query.status = status;
            query.corrupted = corrupted;
            let payload = query.to_official_payload(&Catalog::default());
            let filters = &payload["query"]["filters"];
            assert_eq!(payload["query"]["status"]["option"], status_option);
            assert_eq!(
                filters["misc_filters"]["filters"]["corrupted"]["option"],
                corrupted_option
            );
            assert_eq!(filters[stats_group]["filters"]["ilvl"]["min"], 84);
            let other_group = if game == GameVersion::Poe1 {
                "type_filters"
            } else {
                "misc_filters"
            };
            assert!(filters[other_group]["filters"].get("ilvl").is_none());
        }
    }
    Ok(())
}
