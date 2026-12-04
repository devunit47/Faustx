use faustx_data::{Catalog, LocalizedText, StatEntry, StatKind};
use serde_json::json;

use crate::{
    FracturedFilter, GameVersion, QueryOptions, StatFilter, TradeQuery, build_trade_query,
    parse_item_text, unidentified_unique_candidates,
};

#[test]
fn unidentified_unique_candidates_are_bilingual_and_game_local() {
    let catalog = Catalog::read_json(
        &include_bytes!("../../../tests/fixtures/unique_filters_catalog.json")[..],
    )
    .unwrap();
    for (game, expected) in [
        (GameVersion::Poe1, vec!["bisco", "mageblood-poe1"]),
        (GameVersion::Poe2, vec!["headhunter"]),
    ] {
        for text in [
            "Item Class: Belts\nRarity: Unique\nHEAVY BELT\n--------\nUnidentified",
            "アイテムクラス: ベルト\nレアリティ: ユニーク\nﾍﾋﾞｰﾍﾞﾙﾄ\n--------\n未鑑定",
        ] {
            let item = parse_item_text(text, &catalog, Some(game)).unwrap();
            let candidates = unidentified_unique_candidates(&catalog, &item);
            assert_eq!(
                candidates.iter().map(|entry| entry.id).collect::<Vec<_>>(),
                expected
            );
            let options = QueryOptions {
                identified: Some(false),
                selected_unique_identity: Some(candidates[0].id.into()),
                ..QueryOptions::default()
            };
            let payload = build_trade_query(&item, &options).to_official_payload(&catalog);
            let query = &payload["query"];
            assert_eq!(query["name"], candidates[0].name.en);
            assert_eq!(query["type"], "Heavy Belt");
            assert_eq!(
                query["filters"]["misc_filters"]["filters"]["identified"],
                json!({"option": "false"})
            );
        }
    }
}

#[test]
fn poe2_payload_resolves_equivalent_trade_stats_only_when_catalogued() {
    let catalog = Catalog {
        stats: [
            (GameVersion::Poe2, "explicit.stat_1"),
            (GameVersion::Poe2, "explicit.stat_2"),
            (GameVersion::Poe2, "explicit.stat_3"),
            (GameVersion::Poe1, "explicit.stat_4"),
        ]
        .map(|(game, id)| StatEntry {
            game,
            stat_id: id.into(),
            template: LocalizedText::new("", id),
            kind: StatKind::Explicit,
            local_categories: Vec::new(),
        })
        .to_vec(),
        ..Catalog::default()
    };
    let filter = |id: &str, min| StatFilter {
        stat_id: id.into(),
        alternate_stat_ids: Vec::new(),
        min,
        max: None,
    };
    let mut query = TradeQuery::empty(GameVersion::Poe2);
    query.stats = vec![
        filter("fractured.stat_1", Some(5.)),
        filter("explicit.stat_1", Some(7.)),
        filter("desecrated.stat_2", None),
        StatFilter {
            alternate_stat_ids: vec!["explicit.stat_3".into(), "desecrated.stat_3".into()],
            ..filter("crafted.stat_3", Some(4.))
        },
        filter("crafted.stat_4", None),
    ];
    let stats = |query: &TradeQuery| query.to_official_payload(&catalog)["query"]["stats"].clone();
    assert_eq!(
        stats(&query),
        json!([{ "type": "and", "filters": [
            { "id": "explicit.stat_1", "value": { "min": 7. } },
            { "id": "explicit.stat_2" },
            { "id": "explicit.stat_3", "value": { "min": 4. } },
            { "id": "crafted.stat_4" },
        ]}]),
    );
    query.fractured = FracturedFilter::Yes;
    assert_eq!(stats(&query)[0]["filters"][0]["id"], "fractured.stat_1");
    assert_eq!(stats(&query)[0]["filters"][2]["id"], "explicit.stat_2");
    query.game = GameVersion::Poe1;
    query.fractured = FracturedFilter::Any;
    assert_eq!(stats(&query)[0]["filters"][0]["id"], "fractured.stat_1");
    assert_eq!(stats(&query)[0]["filters"][2]["id"], "desecrated.stat_2");
    assert_eq!(stats(&query)[1]["filters"][0]["id"], "crafted.stat_3");
}

#[test]
fn identification_and_excluded_stats_are_optional_and_tier_is_consistent() {
    let catalog = Catalog::default();
    let mut query: TradeQuery = serde_json::from_str(super::OLD_QUERY).unwrap();
    let legacy = serde_json::to_value(&query).unwrap();
    assert!(legacy.get("identified").is_none());
    assert!(legacy.get("excluded_stats").is_none());
    let options: QueryOptions = serde_json::from_str("{}").unwrap();
    let options = serde_json::to_value(options).unwrap();
    for key in ["identified", "selected_unique_identity", "excluded_stats"] {
        assert!(options.get(key).is_none());
    }
    query.unidentified_tier = Some(3);
    query.identified = Some(true);
    let payload = query.to_official_payload(&catalog);
    let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
    assert_eq!(misc["identified"], json!({"option": "true"}));
    assert!(misc.get("unidentified_tier").is_none());
}

#[test]
fn parses_option_ranges_in_detailed_bilingual_mageblood_text() {
    let catalog = Catalog::read_json(
        &include_bytes!("../../../tests/fixtures/unique_filters_catalog.json")[..],
    )
    .unwrap();
    for text in [
        "Item Class: Belts\nRarity: Unique\nMageblood\nUtility Belt\n--------\n{ Unique Modifier }\nLegacy of Diamond(Amethyst-Topaz) — Unscalable Value",
        "アイテムクラス: ベルト\nレアリティ: ユニーク\nメイジブラッド\n実用的なベルト\n--------\n{ ユニークモッド }\nダイアモンドの遺産（アメジスト－トパーズ） — スケールできない値",
    ] {
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe2)).unwrap();
        assert_eq!(item.modifiers.len(), 1);
        let modifier = &item.modifiers[0];
        assert_eq!(
            modifier.stat_id.as_deref(),
            Some("explicit.stat_264262054|4")
        );
        assert_eq!(modifier.ambiguous_stat_ids, [] as [String; 0]);
        assert_eq!(
            build_trade_query(&item, &QueryOptions::default()).stats[0].min,
            Some(1.)
        );
    }
}
