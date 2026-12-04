use faustx_data::{Catalog, ItemEntry, ItemKind, LocalizedText, StatEntry};
use serde_json::json;

use crate::{
    AffixKind, AppraisalConditions, GameVersion, MapBlight, ParsedItem, PseudoStat, QueryOptions,
    SavedAppraisal, SavedAppraisalPreset, StatKind, TradeQuery, build_trade_query, parse_item_text,
};

const MAP_EN: &str = "Item Class: Maps\nRarity: Rare\nTest\nStrand Map\n--------\n";
const MAP_JA: &str = "アイテムクラス: マップ\nレアリティ: レア\n試験\n浜辺マップ\n--------\n";
const RARE_ONLY: &str = "explicit.test_rare_only";
const ROLLED: &str = "explicit.test_roll";

#[test]
fn map_properties_generate_filters_and_pseudos_in_both_languages() {
    for (header, lines) in [
        (
            MAP_EN,
            "Map Area: Strand\nArea Level: 83\nMonster Level: 84\nItem Quantity: +81% (augmented)\n\
             Atlas Drops: +46%\nItem Rarity: +22%\nMonster Pack Size: +19%\n\
             More Maps: +96%\nMore Scarabs: +100%\nMore Threads: +120%\nMore Currency: +111%\n\
             More Divination Cards: +88%",
        ),
        (
            MAP_JA,
            "マップエリア：浜辺\nエリアレベル：83\nモンスターレベル：84\nアイテム数量：＋８１％\n\
             アトラスドロップ：+46%\nアイテムレアリティ：+22%\nモンスターパックサイズ：+19%\n\
             マップ量が上昇：+96%\n追加スカラベ：+100%\nスレッド量が上昇：+120%\n追加カレンシー：+111%\n\
             占いカード増加：+88%",
        ),
    ] {
        let catalog = Catalog::default();
        let item = parse_item_text(&format!("{header}{lines}"), &catalog, None).unwrap();
        assert!(item.modifiers.is_empty(), "{:?}", item.modifiers);
        assert!(item.properties.contains_key("map_area"));
        assert_eq!(item.properties["area_level"], "83");
        assert_eq!(item.properties["monster_level"], "84");
        assert_eq!(item.pseudos.len(), 4);
        for (id, value) in [
            ("pseudo.pseudo_map_more_map_drops", 96.0_f64),
            (PseudoStat::MAP_MORE_SCARABS, 120.0),
            ("pseudo.pseudo_map_more_currency_drops", 111.0),
            (PseudoStat::MAP_MORE_DIVINATION_CARDS, 88.0),
        ] {
            let pseudo = item
                .pseudos
                .iter()
                .find(|pseudo| pseudo.stat_id == id)
                .unwrap();
            assert_eq!(pseudo.value.to_bits(), value.to_bits());
        }
        assert_eq!(
            item.pseudos[1].label,
            LocalizedText::new("スレッド量", "More Threads")
        );
        let query = build_trade_query(
            &item,
            &QueryOptions {
                min_margin: 0.0,
                selected_stat_ids: Some(item.pseudos.iter().map(|p| p.stat_id.clone()).collect()),
                ..QueryOptions::default()
            },
        );
        let payload = query.to_official_payload(&catalog);
        assert_eq!(
            payload["query"]["filters"]["map_filters"]["filters"],
            json!({
                "map_iiq": {"min": 81.0},
                "map_bonus": {"min": 46.0},
                "map_iir": {"min": 22.0},
                "map_packsize": {"min": 19.0}
            })
        );
        let stats = payload["query"]["stats"][0]["filters"].as_array().unwrap();
        assert!(stats.contains(&json!({
            "id": "pseudo.pseudo_map_more_card_drops",
            "value": {"min": 88.0}
        })));
        let restored = SavedAppraisal::restore(&query, "Strand Map", None, Some(&catalog)).unwrap();
        assert_eq!(
            restored.build_query().to_official_payload(&catalog),
            payload
        );
    }
}

#[test]
fn legacy_scarab_property_keeps_its_label() {
    let catalog = Catalog::default();
    for (header, label) in [(MAP_EN, "More Scarabs"), (MAP_JA, "スカラベ量が上昇")] {
        let text = format!("{header}{label}: +95%");
        let item = parse_item_text(&text, &catalog, None).unwrap();
        assert_eq!(item.pseudos[0].stat_id, PseudoStat::MAP_MORE_SCARABS);
        assert_eq!(
            item.pseudos[0].label,
            LocalizedText::new("スカラベ量", "More Scarabs")
        );
    }
}

#[test]
fn poe2_waystones_search_exact_tier_and_positive_properties_in_both_languages() {
    let catalog = Catalog::default();
    for text in [
        "Item Class: Waystones\nRarity: Rare\nTest\nWaystone (Tier 15)\n--------\nWaystone Tier: 15\nItem Rarity: +20%\nMonster Pack Size: +33%\nWaystone Drop Chance: +50%\nMonster Effectiveness: +80%\nMonster Rarity: +60%\nMagic Monsters: +10%\nRare Monsters: +12%",
        "アイテムクラス: ウェイストーン\nレアリティ: レア\n試験\nウェイストーン (ティア 15)\n--------\nウェイストーンのティア：１５\nアイテムレアリティ：＋２０％\nモンスターパックサイズ：+33%\nウェイストーンのドロップ確率：+50%\nモンスターの効力：+80%\nモンスターのレアリティ：+60%\nマジックモンスター：+10%\nレアモンスター：+12%",
    ] {
        let mut item = parse_item_text(text, &catalog, None).unwrap();
        assert!(item.is_poe2_waystone());
        assert_eq!(item.modifiers, [] as [crate::model::ParsedModifier; 0]);
        assert_eq!(item.properties["map_waystone_drop_chance"], "+50%");
        assert_eq!(item.properties["map_monster_effectiveness"], "+80%");
        assert_eq!(item.properties["map_monster_rarity"], "+60%");
        let query = build_trade_query(&item, &QueryOptions::default());
        let payload = query.to_official_payload(&catalog);
        assert_eq!(
            payload["query"]["filters"]["map_filters"]["filters"],
            json!({
                "map_tier": {"min": 15.0, "max": 15.0},
                "map_bonus": {"min": 50.0},
                "map_iir": {"min": 20.0},
                "map_packsize": {"min": 33.0},
                "map_magic_monsters": {"min": 80.0},
                "map_rare_monsters": {"min": 60.0}
            })
        );
        let saved = SavedAppraisal::restore(&query, "Waystone", None, Some(&catalog)).unwrap();
        assert_eq!(saved.build_query(), query);
        let base_only = AppraisalConditions {
            preset: SavedAppraisalPreset::BaseItem,
            ..AppraisalConditions::from(QueryOptions::default())
        };
        assert_eq!(
            base_only.build_query(&item).to_official_payload(&catalog)["query"]["filters"]["map_filters"]
                ["filters"],
            json!({"map_tier": {"min": 15.0, "max": 15.0}})
        );
        item.properties.remove("map_monster_effectiveness");
        item.properties.remove("map_monster_rarity");
        item.properties.insert("map_rarity".into(), "0%".into());
        item.properties.insert("map_pack_size".into(), "-5%".into());
        let query = build_trade_query(&item, &QueryOptions::default());
        assert_eq!(
            query.to_official_payload(&catalog)["query"]["filters"]["map_filters"]["filters"],
            json!({
                "map_tier": {"min": 15.0, "max": 15.0},
                "map_bonus": {"min": 50.0},
                "map_magic_monsters": {"min": 10.0},
                "map_rare_monsters": {"min": 12.0}
            })
        );
    }
}

#[test]
fn poe2_waystones_count_explicit_and_fractured_affixes_below_eight() {
    let catalog = Catalog::default();
    let drops = "{ Prefix Modifier \"Test\" }\nMore Drops\nMore Pack Size\n\
                 { Fractured Modifier \"Test\" }\nEnemies are Deadly\n\
                 { Implicit Modifier }\nArea has a Shrine";
    let text = format!("Item Class: Waystones\nRarity: Rare\nWaystone\n--------\n{drops}");
    for (text, expected) in [
        (text.clone(), Some(2.0_f64)),
        (text.replace("Rarity: Rare", "Rarity: Unique"), None),
        (text.replace("Waystones", "Maps"), None),
    ] {
        let item = parse_item_text(&text, &catalog, None).unwrap();
        let affix_count = item
            .pseudos
            .iter()
            .find(|p| p.stat_id == PseudoStat::MAP_AFFIX_COUNT);
        assert_eq!(
            affix_count.map(|p| p.value.to_bits()),
            expected.map(f64::to_bits)
        );
    }
}

fn blight_entry(id: &str, category: &str, ja: &str, en: &str, disc: Option<&str>) -> ItemEntry {
    ItemEntry {
        game: GameVersion::Poe1,
        id: id.into(),
        kind: if category == "map" {
            ItemKind::Map
        } else {
            ItemKind::Currency
        },
        category: category.into(),
        name: LocalizedText::new(ja, en),
        base_type: None,
        aliases: Vec::new(),
        discriminator: disc.map(str::to_owned),
        trade_type: disc.map(|_| "10021".into()),
    }
}

fn blight_catalogs() -> (Catalog, Catalog) {
    let generic = blight_entry(
        "wrong",
        "currency",
        "ブライトに覆われたマップ",
        "Blighted Map",
        None,
    );
    let fallback = Catalog {
        items: vec![generic.clone()],
        ..Catalog::default()
    };
    let catalog = Catalog {
        items: vec![
            generic,
            blight_entry(
                "other",
                "map",
                "ブライトマップ (別のエリア)",
                "Blighted Map (Elsewhere)",
                Some("blighted"),
            ),
            blight_entry(
                "blighted",
                "map",
                "ブライトマップ (浜辺)",
                "Blighted Strand Map",
                Some("blighted"),
            ),
            blight_entry(
                "ravaged",
                "map",
                "ブライト荒廃マップ（浜辺）",
                "Blight-ravaged Map (Strand)",
                Some("uberblighted"),
            ),
        ],
        ..Catalog::default()
    };
    (catalog, fallback)
}

#[test]
fn japanese_blight_variants_resolve_the_area_and_fall_back_to_the_official_flag() {
    let (catalog, fallback) = blight_catalogs();
    for (header, area, identity) in [
        (
            "ブライトに覆われたマップ (ティア 3)",
            "\nマップエリア: 浜辺",
            "blighted",
        ),
        ("ブライトマップ（浜辺）", "", "blighted"),
        (
            "ブライトに破壊されたマップ",
            "\nマップエリア: 浜辺",
            "ravaged",
        ),
        (
            "ブライトに蹂躙されたマップ",
            "\nマップエリア: 浜辺",
            "ravaged",
        ),
        ("ブライト荒廃マップ（浜辺）", "", "ravaged"),
        (
            "浜辺マップ",
            "\n{ 暗黙モッド }\nエリアは真菌に覆われている\n3回アノイントすることができる — スケールできない値",
            "blighted",
        ),
        (
            "浜辺マップ",
            "\n{ 暗黙モッド }\nエリアは成長する真菌に寄生されている\n最大3回アノイントできる",
            "blighted",
        ),
    ] {
        let text =
            format!("アイテムクラス: マップ\nレアリティ: ノーマル\n{header}\n--------{area}");
        let (state, filter, disc) = if identity == "blighted" {
            (MapBlight::Blighted, "map_blighted", "blighted")
        } else {
            (MapBlight::Uberblighted, "map_uberblighted", "uberblighted")
        };
        for (catalog, resolved) in [(&catalog, true), (&fallback, false)] {
            let item = parse_item_text(&text, catalog, None).unwrap();
            assert_eq!(item.map_blight, Some(state), "{text}");
            assert_eq!(item.item_identity.as_deref(), resolved.then_some(identity));
            assert_eq!(item.category.as_deref(), Some("map"));
            assert_eq!(item.properties["map_area"], "浜辺");
            let query = build_trade_query(&item, &QueryOptions::default());
            let payload = query.to_official_payload(catalog);
            assert_eq!(
                payload["query"]["filters"]["map_filters"]["filters"],
                json!({filter: {"option": "true"}})
            );
            if resolved {
                assert_eq!(
                    payload["query"]["type"],
                    json!({"option": "10021", "discriminator": disc})
                );
            } else {
                assert!(payload["query"].get("type").is_none());
            }
        }
    }
}

#[test]
fn english_blight_map_names_extract_areas_and_incomplete_indicators_do_not_match() {
    let (catalog, fallback) = blight_catalogs();
    for (name, state) in [
        ("Blighted Strand Map (Tier 16)", MapBlight::Blighted),
        ("Blight-ravaged Map (Strand)", MapBlight::Uberblighted),
    ] {
        let item = parse_item_text(
            &format!("Item Class: Maps\nRarity: Normal\n{name}"),
            &catalog,
            None,
        )
        .unwrap();
        assert_eq!(item.map_blight, Some(state));
        assert_eq!(item.properties["map_area"], "Strand");
        assert!(item.item_identity.is_some());
        let unresolved = parse_item_text(&item.raw_text, &fallback, None).unwrap();
        let payload =
            build_trade_query(&unresolved, &QueryOptions::default()).to_official_payload(&fallback);
        assert!(payload["query"].get("type").is_none());
    }
    for lines in [
        "エリアは真菌に覆われている",
        "最大3回アノイントできる",
        "Note: ブライト荒廃マップ",
    ] {
        let item = parse_item_text(&format!("{MAP_JA}{lines}"), &catalog, None).unwrap();
        assert_eq!(item.map_blight, None);
    }
}

fn mod_catalog() -> Catalog {
    Catalog {
        stats: [
            (
                RARE_ONLY,
                StatKind::Explicit,
                "希少効果 +#",
                "Rare effect +#",
            ),
            (
                ROLLED,
                StatKind::Explicit,
                "通常効果 +#",
                "Regular effect +#",
            ),
            (
                "fractured.test_roll",
                StatKind::Fractured,
                "固定効果 +#",
                "Fixed effect +#",
            ),
        ]
        .into_iter()
        .map(|(stat_id, kind, ja, en)| StatEntry {
            game: GameVersion::Poe1,
            stat_id: stat_id.into(),
            template: LocalizedText::new(ja, en),
            kind,
            local_categories: Vec::new(),
        })
        .collect(),
        ..Catalog::default()
    }
}

#[test]
fn map_affix_count_counts_annotations_not_unmatched_lines() {
    let catalog = mod_catalog();
    for (header, annotations, count, affix_kind) in [
        (
            MAP_EN,
            "{ Rare-only Prefix Modifier \"Rare\" }\nRare effect +7\nUnknown second line of the same mod\n\
             { Fractured Suffix Modifier \"Fixed\" }\nFixed effect +7\n",
            8,
            AffixKind::Prefix,
        ),
        (
            MAP_JA,
            "{ サフィックスモッド「希少」 (レアのみ) }\n希少効果 +7\n同じモッドの未照合行\n\
             { フラクチャー プレフィックスモッド「固定」 }\n固定効果 +7\n",
            9,
            AffixKind::Suffix,
        ),
    ] {
        let common = if header == MAP_EN {
            "{ Prefix Modifier }\nRegular effect +9\n"
        } else {
            "{ プレフィックスモッド }\n通常効果 +9\n"
        };
        let text = format!("{header}{annotations}{}", common.repeat(count - 2));
        let item = parse_item_text(&text, &catalog, None).unwrap();
        assert!(item.modifiers[0].rare_only);
        assert_eq!(item.modifiers[0].affix_kind, Some(affix_kind));
        assert_eq!(item.modifiers[0].stat_id.as_deref(), Some(RARE_ONLY));
        assert_eq!(item.modifiers[2].kind, StatKind::Fractured);
        let pseudo = &item.pseudos[0];
        let value = f64::from(u32::try_from(count).unwrap());
        assert_eq!(pseudo.stat_id, PseudoStat::MAP_AFFIX_COUNT);
        assert_eq!(pseudo.label, LocalizedText::new("Mod 数", "Affix Mods"));
        assert_eq!(pseudo.value.to_bits(), value.to_bits());
        let query = build_trade_query(
            &item,
            &QueryOptions {
                selected_stat_ids: Some(vec![RARE_ONLY.into(), pseudo.stat_id.clone()]),
                ..QueryOptions::default()
            },
        );
        let payload = query.to_official_payload(&catalog);
        let filters = payload["query"]["stats"][0]["filters"].as_array().unwrap();
        assert!(filters.iter().any(|filter| filter["id"] == RARE_ONLY));
        assert!(
            filters.contains(&json!({"id": PseudoStat::MAP_AFFIX_COUNT, "value": {"min": value}}))
        );
        let unique = text
            .replace("Rarity: Rare", "Rarity: Unique")
            .replace("レアリティ: レア", "レアリティ: ユニーク");
        assert_eq!(
            parse_item_text(&unique, &catalog, None).unwrap().pseudos,
            [] as [PseudoStat; 0]
        );
    }
    let short = format!(
        "{MAP_EN}{}",
        "{ Prefix Modifier }\nRegular effect +9\n".repeat(7)
    );
    assert_eq!(
        parse_item_text(&short, &catalog, None).unwrap().pseudos,
        [] as [PseudoStat; 0]
    );
    let normal_copy = format!(
        "{MAP_JA}{}--------\n自身のマップデバイスで使用することでこのティアまたはそれよりティアの低いマップに移動する。マップは一度のみ使用できる。",
        "通常効果 +9\n".repeat(7)
    );
    let item = parse_item_text(&normal_copy, &catalog, None).unwrap();
    assert_eq!(item.modifiers.len(), 7);
    assert_eq!(item.pseudos, [] as [PseudoStat; 0]);
}

#[test]
fn omitted_map_fields_and_rare_only_flags_round_trip_v1_json() {
    let catalog = mod_catalog();
    let item = parse_item_text(
        &format!("{MAP_EN}{{ Rare-only }}\nRare effect +7"),
        &catalog,
        None,
    )
    .unwrap();
    let mut legacy = serde_json::to_value(item).unwrap();
    assert!(legacy.get("map_blight").is_none());
    assert!(
        legacy["modifiers"][0]
            .as_object_mut()
            .unwrap()
            .remove("rare_only")
            .is_some()
    );
    let restored: ParsedItem = serde_json::from_value(legacy.clone()).unwrap();
    assert!(!restored.modifiers[0].rare_only);
    assert_eq!(serde_json::to_value(restored).unwrap(), legacy);
    let legacy_query: TradeQuery = serde_json::from_str(super::OLD_QUERY).unwrap();
    assert!(legacy_query.map_filters.is_empty());
    assert!(
        serde_json::to_value(legacy_query)
            .unwrap()
            .get("map_filters")
            .is_none()
    );
    let options: QueryOptions = serde_json::from_str("{}").unwrap();
    assert!(options.map_filters.is_none());
    assert!(
        serde_json::to_value(options)
            .unwrap()
            .get("map_filters")
            .is_none()
    );
}
