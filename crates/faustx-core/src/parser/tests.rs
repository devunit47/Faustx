use super::parse_item_text;
use crate::{GameVersion, ItemRarity};
use crate::{QueryOptions, StatFilter, StatKind, build_trade_query};
use faustx_data::{Catalog, LocalizedText, StatEntry};

const JA_FLASK: &str = include_str!("../../tests/fixtures/divine_life_flask_ja.txt");
const EN_FLASK: &str = include_str!("../../tests/fixtures/divine_life_flask_en.txt");
const RATE: &str = "explicit.stat_173226756";

fn flask_catalog() -> Catalog {
    Catalog::read_json(&include_bytes!("../../tests/fixtures/divine_life_flask_catalog.json")[..])
        .unwrap()
}

#[test]
fn keeps_eldritch_implicits_and_parses_item_markers_and_memory_strands_separately() {
    let catalog = Catalog::default();
    for (text, implicit, crafted) in [
        (
            "レアリティ: レア\n嵐の兜\n兜\n--------\n\
                 { 暗黙モッド — シアリング・エグザーク }\n火ダメージが10%増加する\n\
                 { クラフトモッド }\n最大ライフ +20\n\
                 シアリング・エグザークアイテム\nイーター・オブ・ワールズアイテム\nメモリーストランド: 56",
            "火ダメージが10%増加する",
            "最大ライフ +20",
        ),
        (
            "Rarity: Rare\nStorm Helm\nHelmet\n--------\n\
                 10% increased Fire Damage (implicit)\n+20 to maximum Life (crafted)\n\
                 SEARING EXARCH ITEM\nEater of Worlds Item\nMemory Strands: 56",
            "10% increased Fire Damage (implicit)",
            "+20 to maximum Life (crafted)",
        ),
    ] {
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert!(item.flags.searing_exarch && item.flags.eater_of_worlds);
        assert_eq!(item.memory_strands, Some(56));
        assert_eq!(item.modifiers.len(), 2);
        assert_eq!(item.modifiers[0].kind, StatKind::Implicit);
        assert_eq!(item.modifiers[0].raw_text, implicit);
        assert_eq!(item.modifiers[1].kind, StatKind::Crafted);
        assert_eq!(item.modifiers[1].raw_text, crafted);

        let mut options = QueryOptions::default();
        let memory_level = |query: &crate::TradeQuery| {
            query.to_official_payload(&catalog)["query"]["filters"]["misc_filters"]["filters"]
                ["memory_level"]
                .clone()
        };
        assert!(memory_level(&build_trade_query(&item, &options)).is_null());
        options.min_memory_strands = item.memory_strands;
        let mut query = build_trade_query(&item, &options);
        assert_eq!(memory_level(&query), serde_json::json!({ "min": 56 }));
        query.game = GameVersion::Poe2;
        assert!(memory_level(&query).is_null());
    }
}

#[test]
fn parses_divine_life_flask_properties_and_signed_recovery_rate() {
    let catalog = flask_catalog();
    for (text, base, rate_text) in [
        (
            JA_FLASK,
            "神々しいライフフラスコ",
            "回復レートが33%減少する",
        ),
        (EN_FLASK, "Divine Life Flask", "33% reduced Recovery rate"),
    ] {
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert_eq!(item.base_type, base);
        assert_eq!(item.category.as_deref(), Some("flask"));
        for key in ["recovers", "charge_cost", "current_charges"] {
            assert!(item.properties.contains_key(key), "{key}");
        }
        assert_eq!(item.modifiers.len(), 3);
        for (modifier, (id, negated)) in item.modifiers.iter().zip([
            ("explicit.stat_700317374", false),
            (RATE, true),
            ("explicit.stat_182714578", false),
        ]) {
            assert_eq!(modifier.stat_id.as_deref(), Some(id));
            assert_eq!(modifier.negated, negated);
        }
        assert_eq!(item.modifiers[0].roll_ranges, [Some((53.0, 58.0))]);
        assert_eq!(item.modifiers[1].raw_text, rate_text);
        assert_eq!(item.modifiers[1].values, [33.0]);
        assert_eq!(item.modifiers[2].raw_text.lines().count(), 2);
        assert!(
            build_trade_query(&item, &QueryOptions::default())
                .stats
                .contains(&StatFilter {
                    stat_id: RATE.into(),
                    alternate_stat_ids: Vec::new(),
                    min: None,
                    max: Some(-29.7),
                })
        );
    }
}

#[test]
fn rows_sharing_a_stat_id_are_aggregated_in_api_direction() {
    let catalog = flask_catalog();
    let text = format!("{EN_FLASK}\n--------\n50% increased Recovery rate");
    let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert!(
        build_trade_query(&item, &QueryOptions::default())
            .stats
            .contains(&StatFilter {
                stat_id: RATE.into(),
                alternate_stat_ids: Vec::new(),
                min: Some(12.0),
                max: Some(20.3),
            })
    );
}

#[test]
fn direct_matches_win_and_tied_directional_matches_keep_all_ids() {
    let mut catalog = flask_catalog();
    let extra = |stat_id: &str, ja: &str| StatEntry {
        game: GameVersion::Poe1,
        stat_id: stat_id.into(),
        template: LocalizedText::new(ja, ""),
        kind: StatKind::Explicit,
        local_categories: Vec::new(),
    };
    catalog
        .stats
        .push(extra("explicit.test_rise", "回復レートが#%上昇する"));
    let text = JA_FLASK.replace("33%減少する", "33%低下する");
    let parse =
        |catalog: &Catalog| parse_item_text(&text, catalog, Some(GameVersion::Poe1)).unwrap();
    let ambiguous = parse(&catalog);
    assert_eq!(ambiguous.modifiers[1].stat_id, None);
    assert!(ambiguous.modifiers[1].negated);
    assert_eq!(
        ambiguous.modifiers[1].matched_stat_ids(),
        [RATE, "explicit.test_rise"]
    );

    catalog.stats[3].local_categories.push("flask".into());
    let local = parse(&catalog);
    assert_eq!(
        local.modifiers[1].stat_id.as_deref(),
        Some("explicit.test_rise")
    );
    assert!(local.modifiers[1].negated);

    catalog
        .stats
        .push(extra("explicit.test_direct", "回復レートが#%低下する"));
    let direct = parse(&catalog);
    assert_eq!(
        direct.modifiers[1].stat_id.as_deref(),
        Some("explicit.test_direct")
    );
    assert!(!direct.modifiers[1].negated);
    let mut legacy = serde_json::to_value(&direct.modifiers[1]).unwrap();
    assert!(legacy.as_object_mut().unwrap().remove("negated").is_some());
    assert_eq!(
        serde_json::from_value::<crate::ParsedModifier>(legacy).unwrap(),
        direct.modifiers[1],
    );
}

#[test]
fn limits_inverse_matching_to_whole_words_and_one_template_value() {
    let mut catalog = flask_catalog();
    catalog.stats.push(StatEntry {
        game: GameVersion::Poe1,
        stat_id: "explicit.test_multi".into(),
        template: LocalizedText::new("", "#% faster Recovery for # seconds"),
        kind: StatKind::Explicit,
        local_categories: Vec::new(),
    });
    let text = "Item Class: Life Flasks\nRarity: Magic\nDivine Life Flask\n--------\n33% slower Recovery for 5 seconds\n33% increasedly Recovery rate";
    catalog.stats.push(StatEntry {
        stat_id: "explicit.test_substring".into(),
        template: LocalizedText::new("", "#% reducedly Recovery rate"),
        ..catalog.stats[0].clone()
    });
    let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert_eq!(item.modifiers.len(), 2);
    assert!(
        item.modifiers
            .iter()
            .all(|modifier| modifier.stat_id.is_none())
    );
}

#[test]
fn parses_poe2_flask_categories_and_properties_in_both_locales() {
    for (class_en, class_ja, category) in [
        ("Life Flasks", "ライフフラスコ", "flask.life"),
        ("Mana Flasks", "マナフラスコ", "flask.mana"),
        ("Charms", "チャーム", "flask.charm"),
        ("Flasks", "フラスコ", "flask"),
    ] {
        for (header, charge_cost) in [
            (
                format!("Item Class: {class_en}\nRarity: Normal\nTest Base"),
                "Consumes 10 Charges on use",
            ),
            (
                format!("アイテムクラス: {class_ja}\nレアリティ: ノーマル\nテストベース"),
                "使用時に10チャージを消費",
            ),
        ] {
            let item = parse_item_text(
                &format!("{header}\n--------\n{charge_cost}"),
                &Catalog::default(),
                Some(GameVersion::Poe2),
            )
            .unwrap();
            assert_eq!(item.rarity, ItemRarity::Normal);
            assert_eq!(item.category.as_deref(), Some(category));
            assert_eq!(item.properties["charge_cost"], charge_cost);
            assert!(item.modifiers.is_empty());
            assert_eq!(
                build_trade_query(&item, &QueryOptions::default())
                    .category
                    .as_deref(),
                Some(category)
            );
        }
    }
}

#[test]
fn separates_flask_style_properties_from_non_flask_mods() {
    for (header, lines, first_key, game) in [
        (
            "Item Class: Charms\nRarity: Normal\nStone Charm",
            "Lasts 2.50 Seconds\nConsumes 10 Charges on use",
            "duration",
            GameVersion::Poe2,
        ),
        (
            "アイテムクラス: チンキ\nレアリティ: ノーマル\n鉄木のチンキ",
            "6秒間持続する\n使用時に12チャージを消費",
            "duration",
            GameVersion::Poe1,
        ),
        (
            "アイテムクラス: マナフラスコ\nレアリティ: ノーマル\nマナフラスコ",
            "4秒間で110マナ回復\n使用時に10チャージを消費",
            "recovers",
            GameVersion::Poe2,
        ),
    ] {
        let item = parse_item_text(
            &format!("{header}\n--------\n{lines}"),
            &Catalog::default(),
            Some(game),
        )
        .unwrap();
        assert!(item.modifiers.is_empty());
        assert_eq!(item.properties[first_key], lines.lines().next().unwrap());
        assert_eq!(
            item.properties["charge_cost"],
            lines.lines().nth(1).unwrap()
        );
    }
    let text = "Item Class: Rings\nRarity: Magic\nRing\n--------\nRecovers 20 Life over 4 Seconds\nLasts 2 Seconds";
    let item = parse_item_text(text, &Catalog::default(), Some(GameVersion::Poe1)).unwrap();
    assert_eq!(item.modifiers.len(), 2);
    assert!(item.properties.is_empty());
}
