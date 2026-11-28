use faustx_core::{
    GameVersion, QueryOptions, StatKind, build_trade_query, compare_items, parse_item_text,
};
use faustx_data::{Catalog, LocalizedText, StatEntry};
use serde_json::json;

const ABYSS: &str = include_str!("fixtures/abyss_jewel_ja.txt");
const HIGHWAYMAN: &str = include_str!("fixtures/highwayman_ring_ja.txt");
const ES_IDS: [&str; 2] = ["explicit.stat_1330109706", "explicit.stat_2561836520"];
const RARITY_IDS: [&str; 2] = ["implicit.stat_190932737", "implicit.stat_3917489142"];

fn catalog() -> serde_json::Result<Catalog> {
    Catalog::read_json(&include_bytes!("fixtures/duplicate_mod_catalog.json")[..])
}

#[test]
fn japanese_abyss_jewel_keeps_only_its_four_matched_mods() {
    let catalog = catalog().unwrap();
    let item = parse_item_text(ABYSS, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert_eq!(item.category.as_deref(), Some("jewel.abyss"));
    assert_eq!(item.modifiers.len(), 4);
    assert!(
        item.modifiers
            .iter()
            .all(faustx_core::ParsedModifier::is_matched)
    );
    assert_eq!(item.modifiers[1].matched_stat_ids(), ES_IDS);
    assert_eq!(item.modifiers[1].roll_ranges, [Some((17.0, 20.0))]);
    assert_eq!(item.properties["abyss"], "アビス");

    let query = build_trade_query(
        &item,
        &QueryOptions {
            min_margin: 0.0,
            ..QueryOptions::default()
        },
    );
    let payload = query.to_official_payload(&catalog);
    assert_eq!(
        payload["query"]["stats"][1],
        json!({"type":"count","value":{"min":1},"filters":[
            {"id":ES_IDS[0],"value":{"min":17.0}},
            {"id":ES_IDS[1],"value":{"min":17.0}}
        ]})
    );
    assert_eq!(
        payload["query"]["stats"][0]["filters"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn japanese_highwayman_accepts_either_implicit_id_in_the_selection() {
    let catalog = catalog().unwrap();
    let item = parse_item_text(HIGHWAYMAN, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert_eq!(item.modifiers.len(), 6);
    assert!(
        item.modifiers
            .iter()
            .all(faustx_core::ParsedModifier::is_matched)
    );
    assert_eq!(item.modifiers[0].matched_stat_ids(), RARITY_IDS);
    assert_eq!(item.modifiers[0].roll_ranges, [Some((6.0, 15.0))]);
    assert_eq!(item.modifiers[3].values, [100.0]);
    assert!(item.modifiers[3].roll_ranges.is_empty());
    let query = build_trade_query(
        &item,
        &QueryOptions {
            selected_stat_ids: Some(vec![RARITY_IDS[1].into()]),
            min_margin: 0.0,
            ..QueryOptions::default()
        },
    );
    assert_eq!(
        query.to_official_payload(&catalog)["query"]["stats"],
        json!([
            {"type":"and","filters":[]},
            {"type":"count","value":{"min":1},"filters":[
                {"id":RARITY_IDS[0],"value":{"min":15.0}},
                {"id":RARITY_IDS[1],"value":{"min":15.0}}
            ]}
        ])
    );
}

#[test]
fn multiline_local_matches_keep_all_ids_and_aggregate_in_both_directions() {
    let stats = ["explicit.z", "explicit.a", "explicit.z"]
        .into_iter()
        .map(|id| StatEntry {
            game: GameVersion::Poe2,
            kind: StatKind::Explicit,
            stat_id: id.into(),
            template: LocalizedText::new("", "#% increased Effect\nApplies to the weapon (Local)"),
            local_categories: vec!["weapon".into()],
        })
        .collect();
    let catalog = Catalog {
        stats,
        ..Catalog::default()
    };
    let parse = |direction: &str, first: u32| {
        let text = format!(
            "Item Class: Bows\nRarity: Rare\nBow\n--------\n{first}(11-20)% {direction} Effect\nApplies to the weapon\n20% {direction} Effect\nApplies to the weapon"
        );
        parse_item_text(&text, &catalog, Some(GameVersion::Poe2)).unwrap()
    };
    for (direction, negated) in [("increased", false), ("reduced", true)] {
        let item = parse(direction, 12);
        assert_eq!(item.modifiers.len(), 2);
        for row in &item.modifiers {
            assert_eq!(row.matched_stat_ids(), ["explicit.a", "explicit.z"]);
            assert!(row.stat_id.is_none() && row.is_local && row.matched_template.is_some());
            assert_eq!(row.negated, negated);
        }
        assert_eq!(item.modifiers[0].values, [12.0]);
        assert_eq!(item.modifiers[0].roll_ranges, [Some((11.0, 20.0))]);
        let query = build_trade_query(
            &item,
            &QueryOptions {
                min_margin: 0.0,
                ..QueryOptions::default()
            },
        );
        assert_eq!(query.stats.len(), 1);
        assert_eq!(query.stats[0].alternate_stat_ids, ["explicit.z"]);
        let (min, max) = if negated {
            (None, Some(-32.0))
        } else {
            (Some(32.0), None)
        };
        assert_eq!((query.stats[0].min, query.stats[0].max), (min, max));
        let comparison = compare_items(&item, &parse(direction, 14));
        assert_eq!(comparison.stats.len(), 1);
        assert_eq!(comparison.stats[0].stat_id, "explicit.a");
        assert!((comparison.stats[0].delta - 2.0).abs() < f64::EPSILON);
    }
}

#[test]
fn detailed_sections_keep_tagged_unknown_mods_and_untagged_known_mods() {
    let text = "アイテムクラス: アビスジュエル\nレアリティ: マジック\nジュエル\n--------\n\
                何も見えない。\n--------\n{ プレフィックスモッド }\n未登録 A\n--------\n\
                未登録 B (implicit)\n--------\n毎秒17のエナジーシールドを自動回復する";
    let item = parse_item_text(text, &catalog().unwrap(), Some(GameVersion::Poe1)).unwrap();
    assert_eq!(item.modifiers.len(), 3);
    assert_eq!(item.modifiers[0].raw_text, "未登録 A");
    assert_eq!(item.modifiers[1].kind, StatKind::Implicit);
    assert_eq!(item.modifiers[2].matched_stat_ids(), ES_IDS);
}

#[test]
fn normal_jewel_copy_keeps_properties_and_excludes_usage_text() {
    for (text, radius) in [
        (
            "Item Class: Abyss Jewel\nRarity: Magic\nJewel\n--------\nAbyss\nRadius: Large\nLimited to: 1\n--------\nPlace into an Abyssal Socket. Right click to remove.",
            "Large",
        ),
        (
            "アイテムクラス: アビスジュエル\nレアリティ: マジック\nジュエル\n--------\nアビス\n範囲: 大\nリミテッド: 1\n--------\nアイテムのアビスソケットにはめる。右クリックして取り外す。",
            "大",
        ),
    ] {
        let item = parse_item_text(text, &Catalog::default(), Some(GameVersion::Poe1)).unwrap();
        assert_eq!(item.category.as_deref(), Some("jewel.abyss"));
        assert_eq!(item.properties["jewel_radius"], radius);
        assert_eq!(item.properties["jewel_limit"], "1");
        assert!(item.modifiers.is_empty());
    }
}
