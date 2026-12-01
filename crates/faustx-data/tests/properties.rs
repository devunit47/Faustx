#![allow(clippy::unwrap_used)]

use faustx_data::{
    Catalog, CompiledCatalog, CrossLocaleIndex, GameVersion, ItemEntry, ItemKind, LocalizedText,
    LookupRequest, TradeData,
};
use proptest::prelude::*;
use serde_json::json;

const EMPTY: &str = r#"{"result":[]}"#;

fn data(items: &str) -> TradeData<'_> {
    TradeData {
        items,
        stats: EMPTY,
        static_data: EMPTY,
    }
}

proptest! {
    // 41f2a03: labels may change, but official numeric selectors and stable IDs may not.
    #[test]
    fn prop_numeric_labels_keep_identity(number in 1_u32..1_000_000, suffix in "[a-z]{1,20}", poe2 in any::<bool>()) {
        let game = if poe2 { GameVersion::Poe2 } else { GameVersion::Poe1 };
        let selector = number.to_string();
        let old = json!({"result":[{"id":"map","entries":[{"type":selector,"disc":"blighted"}]}]}).to_string();
        let english = format!("Map {suffix}");
        let japanese = format!("マップ {suffix}");
        let labels = |label: &str| json!({"result":[{"id":"map","entries":[{"type":selector,"disc":"blighted","text":label}]}]}).to_string();
        let mut catalog = Catalog::default();
        catalog.merge_trade_data(game, data(&old), data(&old)).unwrap();
        let id = catalog.items[0].id.clone();
        let en = labels(&english);
        let ja = labels(&japanese);
        catalog.merge_trade_data(game, data(&en), data(&ja)).unwrap();
        prop_assert_eq!(catalog.items.len(), 1);
        prop_assert_eq!(&catalog.items[0].id, &id);
        prop_assert_eq!(catalog.items[0].trade_type.as_deref(), Some(selector.as_str()));
        prop_assert_eq!(&catalog.items[0].name, &LocalizedText::new(&japanese, &english));
        let once = catalog.clone();
        catalog.merge_trade_data(game, data(&en), data(&ja)).unwrap();
        prop_assert_eq!(catalog, once);
    }

    // 6e4fe7a, e90201f: deduplication precedes limiting, identically in both index implementations.
    #[test]
    fn prop_lookup_deduplicates_before_limit(copies in 1_usize..30, limit in 0_usize..40, name in "[A-Z][a-z]{1,20}") {
        let mut catalog = Catalog::default();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            for i in 0..copies {
                catalog.items.push(ItemEntry { game, id: format!("id-{i}"), kind: ItemKind::Unique,
                    category: "accessory.belt".into(), name: LocalizedText::new(format!("固有 {name}"), &name),
                    base_type: Some(LocalizedText::new("ベルト", format!("Belt {i}"))), aliases: vec![],
                    discriminator: None, trade_type: None });
            }
        }
        let compiled = CompiledCatalog::from_catalog(&catalog).unwrap();
        prop_assert_eq!(compiled.to_catalog(), catalog.clone());
        let request = LookupRequest { query: name, limit: Some(limit), ..LookupRequest::default() };
        let owned = CrossLocaleIndex::new(&catalog).lookup_with_count(&request);
        prop_assert_eq!(&compiled.lookup_with_count(&request), &owned);
        prop_assert_eq!(owned.1, 2);
        prop_assert_eq!(owned.0.len(), limit.min(2));
    }

    // 8b8cb70: a common discriminator is not evidence of a bilingual unique-name pairing.
    #[test]
    fn prop_unique_pairing_never_guesses_from_shared_discriminator(count in 2_usize..15, shift in 1_usize..15) {
        let en: Vec<_> = (0..count).map(|i| json!({"type":format!("Base {i}"),"name":format!("Unique {i}"),"disc":"legacy"})).collect();
        let ja: Vec<_> = (0..count).map(|i| { let i = (i + shift) % count;
            json!({"type":format!("装備 {i}"),"name":format!("固有 {i}"),"disc":"legacy"}) }).collect();
        let wrap = |entries| json!({"result":[{"id":"armour","entries":entries}]}).to_string();
        let mut catalog = Catalog::default();
        let report = catalog.merge_trade_data(GameVersion::Poe1, data(&wrap(en)), data(&wrap(ja))).unwrap();
        prop_assert_eq!(report.unpaired_items, count);
        prop_assert!(catalog.items.iter().all(|item| item.name.ja.is_empty()));
    }

    #[test]
    fn prop_failed_catalog_import_is_atomic(suffix in ".{0,40}", broken_section in 0..3_usize) {
        let mut catalog = Catalog::builtin_seed();
        let before = catalog.clone();
        let malformed = format!("{{broken {suffix}");
        let mut sections = [EMPTY; 3];
        sections[broken_section] = &malformed;
        let broken = TradeData { items: sections[0], stats: sections[1], static_data: sections[2] };
        prop_assert!(catalog.merge_trade_data(GameVersion::Poe1, data(EMPTY), broken).is_err());
        prop_assert_eq!(catalog, before);
    }
}
