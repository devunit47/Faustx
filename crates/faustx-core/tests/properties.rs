#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::io::Write as _;

use base64::Engine as _;
use faustx_core::query::official_trade_query_url;
use faustx_core::stash_search::stash_search;
use faustx_core::trade_conditions::{ConditionEdits, ConditionField, apply_edits};
use faustx_core::trade_import::parse_trade_import;
use faustx_core::{GameVersion, Locale, QueryOptions, TradeQuery, parse_item_text};
use faustx_data::{Catalog, LocalizedText, StatEntry, StatKind};
use proptest::prelude::*;
use serde_json::json;

fn game(poe2: bool) -> GameVersion {
    if poe2 {
        GameVersion::Poe2
    } else {
        GameVersion::Poe1
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: Some(Box::new(proptest::test_runner::FileFailurePersistence::Direct(
            concat!(env!("CARGO_MANIFEST_DIR"), "/proptest-regressions/integration/properties.txt")
        ))),
        ..ProptestConfig::default()
    })]
    // 30efe21, aa5089f: selecting any ambiguous match keeps all alternatives in one OR group.
    #[test]
    fn prop_ambiguous_mod_ids_are_order_independent(
        ids in prop::collection::btree_set("explicit\\.[a-z]{1,8}", 2..10), value in 1_u32..1000,
        selected in any::<usize>(),
    ) {
        let ids: Vec<_> = ids.into_iter().collect();
        let stats: Vec<_> = ids.iter().rev().chain(ids.iter()).map(|id| StatEntry {
            game: GameVersion::Poe1, stat_id: id.clone(), kind: StatKind::Explicit,
            template: LocalizedText::new("最大ライフ +#", "+# to maximum Life"), local_categories: vec![],
        }).collect();
        let catalog = Catalog { stats, ..Catalog::default() };
        let item = parse_item_text(&format!("Item Class: Rings\nRarity: Rare\nRing\n--------\n+{value} to maximum Life"), &catalog, Some(GameVersion::Poe1)).unwrap();
        prop_assert_eq!(item.modifiers[0].matched_stat_ids(), ids.iter().map(String::as_str).collect::<Vec<_>>());
        let query = faustx_core::build_trade_query(&item, &QueryOptions {
            selected_stat_ids: Some(vec![ids[selected % ids.len()].clone()]), min_margin: 0.0, ..QueryOptions::default()
        });
        let expected: Vec<_> = ids.iter().map(|id| json!({"id":id,"value":{"min":f64::from(value)}})).collect();
        prop_assert_eq!(&query.to_official_payload(&catalog)["query"]["stats"], &json!([
            {"type":"and","filters":[]}, {"type":"count","value":{"min":1},"filters":expected}
        ]));
    }

    // 0332f62, fa85b6c: Unicode and URL delimiters must survive both import formats.
    #[test]
    fn prop_official_url_round_trip(
        suffix in ".{0,40}", name in ".{0,40}", poe2 in any::<bool>(), japanese in any::<bool>(),
        minimum in 0_u32..10_000,
    ) {
        let game = game(poe2);
        let locale = if japanese { Locale::Ja } else { Locale::En };
        let league = format!("League {suffix}");
        let payload = json!({"query":{"type":format!("Item {name}"),
            "filters":{"misc_filters":{"filters":{"ilvl":{"min":minimum}}}}},"sort":{"price":"asc"}});
        let catalog = Catalog::default();
        let url = official_trade_query_url(game, locale, &league, &payload);
        let imported = parse_trade_import(&url, GameVersion::Poe1, locale, &catalog).unwrap();
        prop_assert_eq!(imported.league.as_deref(), Some(league.as_str()));
        prop_assert_eq!(imported.query.game, game);
        prop_assert_eq!(imported.query.to_official_payload(&catalog), payload.clone());

        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(payload.to_string().as_bytes()).unwrap();
        let compressed = gzip.finish().unwrap();
        for engine in [base64::engine::general_purpose::STANDARD,
            base64::engine::general_purpose::URL_SAFE_NO_PAD] {
            let compressed_url = format!("{}/{}", url.split('?').next().unwrap(), engine.encode(&compressed));
            let imported = parse_trade_import(&compressed_url, GameVersion::Poe1, locale, &catalog).unwrap();
            prop_assert_eq!(imported.league.as_deref(), Some(league.as_str()));
            prop_assert_eq!(imported.query.game, game);
            prop_assert_eq!(imported.query.to_official_payload(&catalog), payload.clone());
        }
    }

    // 5604718: a disabled condition cannot make an otherwise empty import meaningful.
    #[test]
    fn prop_disabled_only_imports_are_rejected(ids in prop::collection::vec("explicit\\.[a-z]{1,12}", 0..20)) {
        let filters: Vec<_> = ids.iter().map(|id| json!({"id":id,"disabled":true})).collect();
        let payload = json!({"query":{"stats":[{"type":"and","filters":filters}],"status":{"option":"online"}}});
        prop_assert!(parse_trade_import(&payload.to_string(), GameVersion::Poe1, Locale::En, &Catalog::default()).is_err());
    }

    // 93b3616: malformed raw query shapes must be rejected, regardless of other selectors.
    #[test]
    fn prop_malformed_raw_queries_are_rejected(name in "[a-z]{1,20}", bad in prop_oneof![Just(json!(null)), Just(json!(42)), Just(json!("bad")), Just(json!(true))]) {
        let payload = json!({"query":{"type":name,"stats":bad}});
        prop_assert!(parse_trade_import(&payload.to_string(), GameVersion::Poe2, Locale::En, &Catalog::default()).is_err());
    }

    // b8b35ef, 585b7a3: edits preserve every unrelated field, including unknown extensions.
    #[test]
    fn prop_price_edits_preserve_unrelated_json(min in 0_u32..10_000, width in 0_u32..10_000, extension in ".{0,40}") {
        let payload = json!({"query":{"type":"Ring","stats":[],"extension":extension},"sort":{"price":"desc"},"future":[1,2,3]});
        let edits = ConditionEdits { price: BTreeMap::from([
            (ConditionField::Min, Some(min.to_string())),
            (ConditionField::Max, Some((min + width).to_string())),
        ]), ..ConditionEdits::default() };
        let actual = apply_edits(&payload, &edits).unwrap();
        let mut expected = payload.clone();
        expected["query"]["filters"]["trade_filters"]["filters"]["price"] = json!({"min":min,"max":min + width});
        prop_assert_eq!(&actual, &expected);
        prop_assert_eq!(apply_edits(&actual, &edits).unwrap(), actual);
        prop_assert_eq!(apply_edits(&payload, &ConditionEdits::default()).unwrap(), payload);
    }

    // 59285b2: AND terms with the same context retain exactly the strongest threshold.
    #[test]
    fn prop_stash_duplicates_collapse_to_highest_minimum(minima in prop::collection::vec(0_u32..1_000_000, 1..30), japanese in any::<bool>()) {
        let text = if japanese { "アイテムクラス: 指輪\nレアリティ: レア\n指輪\n--------\n最大ライフ +80" }
            else { "Item Class: Rings\nRarity: Rare\nRing\n--------\n+80 to maximum Life" };
        let item = parse_item_text(text, &Catalog::builtin_seed(), Some(GameVersion::Poe1)).unwrap();
        let modifier = &item.modifiers[0];
        let highest = f64::from(*minima.iter().max().unwrap());
        let expected = stash_search([(modifier, Some(highest))]);
        prop_assert!(!expected.is_empty());
        prop_assert_eq!(stash_search(minima.iter().map(|&min| (modifier, Some(f64::from(min))))), expected.clone());
        prop_assert_eq!(stash_search(minima.iter().rev().map(|&min| (modifier, Some(f64::from(min))))), expected);
    }

    // c39373e, 30efe21: line-ending/locale variants preserve parsed rolls and explicit game hints.
    #[test]
    fn prop_bilingual_clipboard_rolls_agree(life in 1_u32..1000, level in 1_u32..101, poe2 in any::<bool>(), crlf in any::<bool>()) {
        let en = format!("Item Class: Rings\nRarity: Rare\nRing\n--------\nItem Level: {level}\n--------\n+{life} to maximum Life");
        let ja = format!("アイテムクラス: 指輪\nレアリティ: レア\n指輪\n--------\nアイテムレベル: {level}\n--------\n最大ライフ +{life}");
        let catalog = Catalog::builtin_seed();
        for text in [en, ja] {
            let text = if crlf { text.replace('\n', "\r\n") } else { text };
            let item = parse_item_text(&text, &catalog, Some(game(poe2))).unwrap();
            prop_assert_eq!(item.game, game(poe2));
            prop_assert_eq!(item.item_level, Some(level));
            prop_assert_eq!(item.modifiers.len(), 1);
            prop_assert_eq!(&item.modifiers[0].values, &[f64::from(life)]);
            prop_assert!(item.modifiers[0].is_matched());
        }
    }

    // 2716b06: nonunique rarity survives deselecting every modifier and changing numeric filters.
    #[test]
    fn prop_nonunique_scope_is_independent_of_mod_selection(rarity in prop::sample::select(vec!["Normal","Magic","Rare"]), level in 1_u32..101, poe2 in any::<bool>()) {
        let item = parse_item_text(&format!("Item Class: Rings\nRarity: {rarity}\nRing\n--------\n+80 to maximum Life"), &Catalog::default(), Some(game(poe2))).unwrap();
        let query = faustx_core::build_trade_query(&item, &QueryOptions { selected_stat_ids: Some(vec![]), min_item_level: Some(level), ..QueryOptions::default() });
        let payload = query.to_official_payload(&Catalog::default());
        prop_assert_eq!(&payload["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"], "nonunique");
        prop_assert!(query.stats.is_empty());
        prop_assert_eq!(serde_json::from_str::<TradeQuery>(&serde_json::to_string(&query).unwrap()).unwrap(), query);
    }

    #[test]
    fn prop_empty_query_preserves_legacy_defaults(poe2 in any::<bool>()) {
        let game = game(poe2);
        let legacy: TradeQuery = serde_json::from_value(json!({"game":game,"status":"available","stats":[]})).unwrap();
        prop_assert_eq!(TradeQuery::empty(game), legacy);
    }

}
