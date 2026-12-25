use faustx_core::{
    AffixKind, EquipmentMetrics, GameVersion, ItemRarity, ParsedItem, QueryOptions, StatKind,
    build_trade_query, parse_item_text,
};
use faustx_data::{Catalog, LocalizedText, PseudoComponent, PseudoRule, StatEntry, TradeData};

fn check_number(actual: Option<f64>, expected: f64) {
    assert!(
        actual.is_some_and(|value| (value - expected).abs() < 0.000_001),
        "{actual:?} != {expected}"
    );
}

#[test]
fn counts_socket_groups_and_rune_socket_formats() {
    let catalog = Catalog::default();
    for (sockets, expected) in [
        ("W-W-W-W-W W", (Some(6), Some(5))),
        ("R-G-B-W-R-G", (Some(6), Some(6))),
        ("R-G B", (Some(3), Some(2))),
        ("R G B", (Some(3), Some(1))),
        ("  ", (None, None)),
    ] {
        let text = format!("Item Class: Bows\nRarity: Normal\nBow\n--------\nSockets: {sockets}");
        let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert_eq!((item.socket_count(), item.max_links()), expected);
        assert_eq!(item.rune_socket_count(), None);
    }
    for (runes, expected) in [
        ("S S", Some(2)),
        ("S-S", Some(2)),
        ("2", Some(2)),
        ("", None),
        ("0", Some(0)),
    ] {
        let text =
            format!("Item Class: Bows\nRarity: Normal\nBow\n--------\nRune Sockets: {runes}");
        let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe2)).unwrap();
        assert_eq!(item.rune_socket_count(), expected);
    }
}

#[test]
fn hybrid_resistances_and_strength_contribute_to_their_totals() {
    let catalog = Catalog::builtin_seed();
    for (game, sign, strength_weight) in
        [(GameVersion::Poe1, "+", 0.5), (GameVersion::Poe2, "", 2.0)]
    {
        let text = format!(
            "アイテムクラス: 指輪\nレアリティ: レア\n嵐の指輪\nルビーの指輪\n--------\n\
             火耐性 {sign}47%\n雷耐性 {sign}44%\n火および混沌耐性 {sign}15%\n最大ライフ {sign}60\n筋力 {sign}20"
        );
        let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
        let value = |id| {
            item.pseudos
                .iter()
                .find(|row| row.stat_id == id)
                .map(|row| row.value)
        };
        check_number(value("pseudo.pseudo_total_elemental_resistance"), 106.0);
        check_number(value("pseudo.pseudo_total_chaos_resistance"), 15.0);
        check_number(
            value("pseudo.pseudo_total_life"),
            60.0 + 20.0 * strength_weight,
        );
        let text = format!("{text}\n火および冷気耐性 {sign}10%");
        let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
        check_number(
            item.pseudos
                .iter()
                .find(|row| row.stat_id == "pseudo.pseudo_total_elemental_resistance")
                .map(|row| row.value),
            126.0,
        );
        let conjunction = if game == GameVersion::Poe1 {
            "および"
        } else {
            "と"
        };
        let text = format!(
            "{text}\n筋力{conjunction}器用さ {sign}8\n筋力{conjunction}知性 {sign}6\n全ての能力値 {sign}4"
        );
        let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
        check_number(
            item.pseudos
                .iter()
                .find(|row| row.stat_id == "pseudo.pseudo_total_life")
                .map(|row| row.value),
            60.0 + 38.0 * strength_weight,
        );
    }
}

#[test]
fn computes_weapon_dps_and_only_scales_physical_damage_at_q20() {
    let en = "Item Class: Bows\nRarity: Rare\nStorm Volley\nSpine Bow\n--------\nQuality: +10% (augmented)\nPhysical Damage: 110-220 (augmented)\nElemental Damage: 10-20, 30-50 (augmented)\nChaos Damage: 6-14\nCritical Strike Chance: 6.50% (augmented)\nAttacks per Second: 1.5 (augmented)";
    let ja = "アイテムクラス: 弓\nレアリティ: レア\n嵐の一斉射撃\nスパインボウ\n--------\n品質: ＋１０％（増加済み）\n物理ダメージ: １１０－２２０（増加済み）\n元素ダメージ: 10-20、30-50 (増加済み)\n混沌ダメージ: 6-14\nクリティカル率: 6.50% (増加済み)\n秒間アタック回数: 1.5 (増加済み)";
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        for text in [en, ja] {
            let metrics = parse_item_text(text, &Catalog::default(), Some(game))
                .unwrap()
                .metrics
                .unwrap();
            check_number(metrics.physical_dps, 247.5);
            check_number(metrics.elemental_dps, 82.5);
            check_number(metrics.chaos_dps, 15.0);
            check_number(metrics.total_dps, 345.0);
            check_number(metrics.physical_dps_at_q20, 270.0);
            check_number(metrics.total_dps_at_q20, 367.5);
            check_number(metrics.critical_chance, 6.5);
            check_number(metrics.attacks_per_second, 1.5);
        }
    }
}

#[test]
fn computes_defences_from_displayed_values_in_both_languages() {
    for (game, text) in [
        (
            GameVersion::Poe1,
            "Item Class: Helmets\nRarity: Rare\nStorm Helmet\nHelmet\n--------\nQuality: +12%\nArmour: 560 (augmented)\nEvasion Rating: 224\nEnergy Shield: 112\nWard: 56\nChance to Block: 20%",
        ),
        (
            GameVersion::Poe2,
            "アイテムクラス: フォーカス\nレアリティ: レア\n嵐のフォーカス\nフォーカス\n--------\n品質: +12%\nアーマー: 560\n回避力: 224 (増加済み)\nエナジーシールド: 112 (増加済み)\nルーンワード: 56\nブロック率: 20%",
        ),
    ] {
        let item = parse_item_text(text, &Catalog::default(), Some(game)).unwrap();
        let m = item.metrics.unwrap();
        for (actual, expected) in [
            (m.armour, 560.0),
            (m.evasion, 224.0),
            (m.energy_shield, 112.0),
            (m.ward, 56.0),
            (m.block_chance, 20.0),
            (m.armour_at_q20, 600.0),
            (m.evasion_at_q20, 240.0),
            (m.energy_shield_at_q20, 120.0),
            (m.ward_at_q20, 60.0),
        ] {
            check_number(actual, expected);
        }
        assert_eq!(item.modifiers, []);
    }
    let shield = parse_item_text(
        "Item Class: Shields\nRarity: Normal\nShield\n--------\nChance to Block: 25%",
        &Catalog::default(),
        Some(GameVersion::Poe1),
    )
    .unwrap();
    check_number(shield.metrics.unwrap().block_chance, 25.0);
}

#[test]
fn handles_zero_quality_high_quality_and_quality_that_affects_another_stat() {
    let base = "Item Class: Wands\nRarity: Normal\nWand\n--------\nPhysical Damage: 10-20\nAttacks per Second: 2";
    let catalog = Catalog::default();
    let metrics = |text: &str| {
        parse_item_text(text, &catalog, Some(GameVersion::Poe1))
            .unwrap()
            .metrics
            .unwrap()
    };
    check_number(metrics(base).total_dps_at_q20, 36.0);
    for quality in [20, 30] {
        let text = format!("{base}\nQuality: +{quality}%");
        assert!(metrics(&text).total_dps_at_q20.is_none());
    }
    let diverted = format!(
        "{base}\nQuality: +6%\n--------\nQuality does not increase Physical Damage (enchant)"
    );
    assert!(metrics(&diverted).total_dps_at_q20.is_none());
}

#[test]
fn skips_unusable_equipment_values_and_reads_legacy_json() {
    let text = "Item Class: Bows\nRarity: Normal\nBow\n--------\nPhysical Damage: 20-10\nAttacks per Second: 1.00";
    let mut item = parse_item_text(text, &Catalog::default(), Some(GameVersion::Poe1)).unwrap();
    let parsed_metrics = item.metrics.take().unwrap();
    assert!(parsed_metrics.total_dps.is_none());
    let mut legacy = serde_json::to_value(&item).unwrap();
    assert!(legacy.as_object_mut().unwrap().remove("metrics").is_some());
    let legacy_flags = legacy["flags"].as_object_mut().unwrap();
    legacy_flags.remove("searing_exarch").unwrap();
    legacy_flags.remove("eater_of_worlds").unwrap();
    assert!(legacy.get("memory_strands").is_none());
    assert!(
        legacy
            .as_object_mut()
            .unwrap()
            .remove("augment_sections")
            .is_some()
    );
    assert_eq!(serde_json::from_value::<ParsedItem>(legacy).unwrap(), item);
    let metrics = EquipmentMetrics {
        total_dps: Some(123.0),
        ..EquipmentMetrics::default()
    };
    let mut legacy_metrics = serde_json::to_value(&metrics).unwrap();
    let fields = legacy_metrics.as_object_mut().unwrap();
    fields.remove("attacks_per_second");
    fields.remove("block_chance");
    assert_eq!(
        serde_json::from_value::<EquipmentMetrics>(legacy_metrics).unwrap(),
        metrics
    );
}

#[test]
fn supports_weapon_and_offhand_clipboard_classes() {
    for (en, ja, category, game) in [
        (
            "One Hand Axes",
            "片手斧",
            "weapon.oneaxe",
            GameVersion::Poe1,
        ),
        (
            "Two Hand Maces",
            "両手メイス",
            "weapon.twomace",
            GameVersion::Poe2,
        ),
        (
            "Crossbows",
            "クロスボウ",
            "weapon.crossbow",
            GameVersion::Poe2,
        ),
        (
            "Quarterstaves",
            "クォータースタッフ",
            "weapon.warstaff",
            GameVersion::Poe2,
        ),
        ("Spears", "槍", "weapon.spear", GameVersion::Poe2),
        ("Traps", "トラップ", "weapon.trap", GameVersion::Poe2),
        (
            "Crest Shields",
            "クレストシールド",
            "armour.shield",
            GameVersion::Poe2,
        ),
        (
            "Tower Shields",
            "タワーシールド",
            "armour.shield",
            GameVersion::Poe2,
        ),
        ("Targes", "タージ", "armour.shield", GameVersion::Poe2),
        ("Flails", "フレイル", "weapon", GameVersion::Poe2),
        ("Shields", "盾", "armour.shield", GameVersion::Poe1),
        (
            "Bucklers",
            "バックラー",
            "armour.buckler",
            GameVersion::Poe2,
        ),
        ("Foci", "フォーカス", "armour.focus", GameVersion::Poe2),
        (
            "Cluster Jewels",
            "クラスタージュエル",
            "jewel",
            GameVersion::Poe1,
        ),
        (
            "Utility Flasks",
            "ユーティリティフラスコ",
            "flask",
            GameVersion::Poe1,
        ),
    ] {
        for text in [
            format!("Item Class: {en}\nRarity: Normal\nTest"),
            format!("アイテムクラス: {ja}\nレアリティ: ノーマル\nテスト"),
        ] {
            let item = parse_item_text(&text, &Catalog::default(), Some(game)).unwrap();
            assert_eq!(item.category.as_deref(), Some(category), "{text}");
        }
    }
}

#[test]
fn keeps_gem_level_separate_from_requirements_and_parses_corruption() {
    for (game, text) in [
        (
            GameVersion::Poe1,
            "Item Class: Skill Gems\nRarity: Gem\nFireball\n--------\nLevel: 20 (Max)\nQuality: +19%\n--------\nRequirements:\nLevel: 70\nInt: 155\n--------\nCorrupted",
        ),
        (
            GameVersion::Poe2,
            "アイテムクラス: スキルジェム\nレアリティ: ジェム\nファイアボール\n--------\nレベル: 20\n品質: +19%\n--------\n要求: \nレベル: 70\n知性: 155\n--------\n炎の投射物を発射する\nコラプト済み",
        ),
    ] {
        let item = parse_item_text(text, &Catalog::default(), Some(game)).unwrap();
        assert_eq!(item.rarity, ItemRarity::Gem);
        assert!(item.properties["level"].starts_with("20"));
        assert_eq!(item.properties["required_level"], "70");
        assert_eq!(item.quality, Some(19));
        assert!(item.flags.corrupted);
        assert_eq!(item.modifiers, []);
    }
}

#[test]
fn parses_map_and_waystone_tiers_in_both_languages() {
    for (text, game) in [
        (
            "Item Class: Maps\nRarity: Rare\nGrim Coast\nBeach Map\n--------\nMap Tier: 12\n--------\nMonsters deal 20% extra Damage",
            Some(GameVersion::Poe1),
        ),
        (
            "アイテムクラス: マップ\nレアリティ: レア\n荒涼の海岸\n浜辺のマップ\n--------\nマップティア: 12\n--------\nモンスターのダメージが20%増加する",
            Some(GameVersion::Poe1),
        ),
        (
            "Item Class: Waystones\nRarity: Rare\nGrim Trail\nWaystone (Tier 12)\n--------\nWaystone Tier: 12\n--------\nMonsters deal 20% extra Damage",
            None,
        ),
        (
            "アイテムクラス: ウェイストーン\nレアリティ: レア\n荒涼の道\nウェイストーン（ティア12）\n--------\nウェイストーンのティア: 12\n--------\nモンスターのダメージが20%増加する",
            None,
        ),
    ] {
        let item = parse_item_text(text, &Catalog::default(), game).unwrap();
        assert_eq!(item.game, game.unwrap_or(GameVersion::Poe2));
        assert_eq!(item.properties["map_tier"], "12");
        let category = match item.game {
            GameVersion::Poe1 => "map",
            GameVersion::Poe2 => "map.waystone",
        };
        assert_eq!(item.category.as_deref(), Some(category));
        assert_eq!(item.modifiers.len(), 1);
        assert!(item.metrics.is_none());
    }
}

#[test]
fn reads_card_and_socketable_item_properties_without_description_mods() {
    for (text, game, rarity, category) in [
        (
            "Item Class: Divination Cards\nRarity: Normal\nThe Gambler\n--------\nStack Size: 1/5\n--------\nRandom Card",
            Some(GameVersion::Poe1),
            ItemRarity::DivinationCard,
            "card",
        ),
        (
            "アイテムクラス: 占いカード\nレアリティ: 占いカード\nギャンブラー\n--------\nスタック数: 1/5\n--------\nランダムなカード",
            Some(GameVersion::Poe1),
            ItemRarity::DivinationCard,
            "card",
        ),
        (
            "Item Class: Runes\nRarity: Currency\nIron Rune\n--------\nStack Size: 1/5\n--------\nMartial Weapon: 20% increased Physical Damage",
            None,
            ItemRarity::Currency,
            "currency",
        ),
        (
            "アイテムクラス: ソウルコア\nレアリティ: ノーマル\nソウルコア\n--------\nスタック数: 1/5\n--------\nアーマー: 耐性",
            None,
            ItemRarity::Currency,
            "currency",
        ),
    ] {
        let item = parse_item_text(text, &Catalog::default(), game).unwrap();
        assert_eq!(item.game, game.unwrap_or(GameVersion::Poe2));
        assert_eq!(item.properties["stack_size"], "1/5");
        assert_eq!(item.rarity, rarity);
        assert_eq!(item.category.as_deref(), Some(category));
        assert_eq!(item.modifiers, []);
    }
}

#[test]
fn parses_positive_stack_size_from_english_and_japanese_properties() {
    for (property, expected) in [
        ("Stack Size: 15/20", Some(15)),
        ("Stack Size: 1,200/5,000", Some(1_200)),
        ("Stack Size: 10", Some(10)),
        ("スタック数: 1 200 / 5 000", Some(1_200)),
        ("スタックサイズ: 3/20", Some(3)),
        ("Stack Size: 0/20", None),
        ("Stack Size: -1/20", None),
        ("Stack Size: +1/20", None),
        ("Stack Size: 1x/20", None),
        ("Stack Size: /20", None),
        ("Stack Size: 4,294,967,296", None),
        ("", None),
    ] {
        let header = if property.starts_with("スタック") {
            "レアリティ: 通貨\nカオスオーブ"
        } else {
            "Rarity: Currency\nChaos Orb"
        };
        let text = format!("{header}\n--------\n{property}");
        let item = parse_item_text(&text, &Catalog::default(), Some(GameVersion::Poe1)).unwrap();
        assert_eq!(item.stack_size(), expected, "{property}");
    }
}

#[test]
fn counts_augment_sections_and_distinguishes_suffix_tags() {
    let en = "Item Class: Crossbows\nRarity: Rare\nStorm Bolt\nCrossbow\n--------\nAugment Sockets: 2\n--------\n+10 to Strength (rune)\n+10% to Fire Resistance (rune)\n--------\nAugments:\n+10 to Dexterity\n--------\n+20 to Life (implicit)\n+30 to Life (fractured) (crafted)\n+5 to Life (crafted)\n+6 to Life (enchant)";
    let ja = "アイテムクラス: クロスボウ\nレアリティ: レア\n嵐の矢\nクロスボウ\n--------\nルーンソケット: 2\n--------\n筋力 +10（ルーン）\n火耐性 +10% (ルーン)\n--------\nルーン効果：\n器用さ +10\n--------\n最大ライフ +20 (暗黙)\n最大ライフ +30 (フラクチャー) (クラフト)\n最大ライフ +5 (クラフト)\n最大ライフ +6 (エンチャント)";
    for text in [en, ja] {
        let item = parse_item_text(text, &Catalog::default(), None).unwrap();
        assert_eq!(item.game, GameVersion::Poe2);
        assert_eq!(item.augment_sections, 2);
        assert_eq!(item.properties["rune_sockets"], "2");
        assert!(item.flags.fractured);
        assert_eq!(
            item.modifiers
                .iter()
                .map(|row| row.kind)
                .collect::<Vec<_>>(),
            [
                StatKind::Rune,
                StatKind::Rune,
                StatKind::Rune,
                StatKind::Implicit,
                StatKind::Fractured,
                StatKind::Crafted,
                StatKind::Enchant
            ],
        );
    }
}

#[test]
fn advanced_copies_keep_rolled_ranges_affix_headers_and_modifier_quality() {
    for (text, game, affix) in [
        (
            "Item Class: Daggers\nRarity: Rare\nEdge\nDagger\n--------\n{ Prefix Modifier \"Sharp\" (Tier: 2) (Quality: +12%) }\nAdds 12(10-15) to 24(20-28) Physical Damage\n{ Suffix Modifier \"Keen\" (Tier: 1) }\n20% increased Critical Strike Chance",
            GameVersion::Poe1,
            "Sharp",
        ),
        (
            "アイテムクラス: 槍\nレアリティ: レア\n刃\n槍\n--------\n{ 接頭辞モッド「鋭利」 (ティア：2) (品質: +12%) }\n12（10－15）から24（20－28）の物理ダメージを追加する\n{ サフィックスモッド「俊敏」 (ティア: 1) }\nアタックスピードが20%増加する",
            GameVersion::Poe2,
            "鋭利",
        ),
    ] {
        let mut catalog = Catalog::builtin_seed();
        catalog.stats.push(stat(
            game,
            "1940865751",
            "#から#の物理ダメージを追加する",
            "Adds # to # Physical Damage",
        ));
        let item = parse_item_text(text, &catalog, Some(game)).unwrap();
        let row = &item.modifiers[0];
        assert_eq!(row.affix.as_deref(), Some(affix));
        assert_eq!(row.affix_kind, Some(AffixKind::Prefix));
        assert_eq!(row.tier, Some(2));
        check_number(row.quality_effect_percent, 12.0);
        check_number(row.trade_value(), 18.0);
        assert_eq!(row.effective_values, [] as [f64; 0]);
        assert_eq!(row.values, [12.0, 24.0]);
        assert_eq!(row.roll_ranges, [Some((10.0, 15.0)), Some((20.0, 28.0))]);
        assert_eq!(row.stat_id.as_deref(), Some("explicit.stat_1940865751"));
        assert!(row.is_local);
        assert_eq!(item.modifiers[1].affix_kind, Some(AffixKind::Suffix));
    }
}

#[test]
fn detailed_copies_match_displaced_fixed_rolls_and_literal_rolls_in_both_languages() {
    let catalog = Catalog {
        stats: vec![
            stat(
                GameVersion::Poe2,
                "levels",
                "全てのスペルスキルのレベル +#",
                "+# to Level of all Spell Skills",
            ),
            stat(
                GameVersion::Poe2,
                "strongbox",
                "マップの探検に埋まったストロングボックスが1個出現する",
                "Expeditions contain 1 buried Strongbox in Map",
            ),
        ],
        ..Catalog::default()
    };
    for (unique, tablet) in [
        (
            "Item Class: Amulets\nRarity: Unique\nTest\nAmulet\n--------\n{ Unique Modifier }\n+2(3) to Level of all Spell Skills\n--------\nCorrupted",
            "Item Class: Tablets\nRarity: Magic\nExpedition Tablet\n--------\n{ Prefix Modifier }\nExpeditions contain 1(1-2) buried Strongbox in Map",
        ),
        (
            "アイテムクラス: アミュレット\nレアリティ: ユニーク\n試験\nアミュレット\n--------\n{ ユニークモッド }\n全てのスペルスキルのレベル ＋２（３）\n--------\nコラプト済み",
            "アイテムクラス: タブレット\nレアリティ: マジック\n探検のタブレット\n--------\n{ 接頭辞モッド }\nマップの探検に埋まったストロングボックスが１（１－２）個出現する",
        ),
    ] {
        let unique = parse_item_text(unique, &catalog, Some(GameVersion::Poe2)).unwrap();
        let row = &unique.modifiers[0];
        assert!(unique.flags.corrupted);
        assert_eq!(row.stat_id.as_deref(), Some("explicit.stat_levels"));
        assert_eq!(row.roll_ranges, [Some((3.0, 3.0))]);
        check_number(row.trade_value(), 2.0);
        let tablet = parse_item_text(tablet, &catalog, Some(GameVersion::Poe2)).unwrap();
        let row = &tablet.modifiers[0];
        assert_eq!(row.stat_id.as_deref(), Some("explicit.stat_strongbox"));
        assert_eq!(row.values, [] as [f64; 0]);
        assert!(row.trade_value().is_none());
        let query = build_trade_query(&tablet, &QueryOptions::default());
        let filter = &query.to_official_payload(&catalog)["query"]["stats"][0]["filters"][0];
        assert_eq!(
            filter,
            &serde_json::json!({"id": "explicit.stat_strongbox"})
        );
    }
}

#[test]
fn increased_modifier_headers_apply_truncated_trade_rolls_and_pseudos() {
    const CATALOG_STATS: [(&str, &str, &str, f64); 4] = [
        ("life", "最大ライフ +#", "+# to Maximum Life", 81.0),
        ("mana", "最大マナ +#", "+# to Maximum Mana", 3.5),
        ("spirit", "スピリット +#", "+# to Spirit", 1.88),
        ("resistance", "火耐性 +#%", "+#% to Fire Resistance", 53.0),
    ];
    let catalog = Catalog {
        stats: CATALOG_STATS
            .map(|(id, ja, en, _)| stat(GameVersion::Poe2, id, ja, en))
            .to_vec(),
        pseudo_rules: vec![PseudoRule {
            game: GameVersion::Poe2,
            pseudo_stat_id: "pseudo.test_life".into(),
            label: LocalizedText::new("ライフ", "Life"),
            components: vec![PseudoComponent {
                stat_id: "explicit.stat_life".into(),
                weight: 1.0,
            }],
        }],
        ..Catalog::default()
    };
    for text in [
        "Item Class: Rings\nRarity: Rare\nTest\nRing\n--------\n{ Prefix Modifier — 53% Increased }\n+53(40-60) to Maximum Life\n+2.3(1.0-5.0) to Maximum Mana\n+1.23(1.00-1.30) to Spirit\n+53(40-60)% to Fire Resistance — Unscalable Value",
        "アイテムクラス: 指輪\nレアリティ: レア\n試験\n指輪\n--------\n{ 接頭辞モッド — ５３％増加 }\n最大ライフ +53(40-60)\n最大マナ +2.3(1.0-5.0)\n{ 接頭辞モッド — 53% 上昇 }\nスピリット +1.23(1.00-1.30)\n火耐性 +53(40-60)% — スケールできない値",
    ] {
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe2)).unwrap();
        let parsed_json = serde_json::to_string(&item).unwrap();
        let saved_item: ParsedItem = serde_json::from_str(&parsed_json).unwrap();
        assert_eq!(item, saved_item);
        let query = build_trade_query(
            &item,
            &QueryOptions {
                min_margin: 0.0,
                selected_stat_ids: Some(
                    CATALOG_STATS
                        .map(|(id, ..)| format!("explicit.stat_{id}"))
                        .into_iter()
                        .chain(["pseudo.test_life".into()])
                        .collect(),
                ),
                ..QueryOptions::default()
            },
        );
        for (id, _, _, expected) in CATALOG_STATS {
            let id = format!("explicit.stat_{id}");
            let modifier = item
                .modifiers
                .iter()
                .find(|row| row.stat_id.as_deref() == Some(id.as_str()))
                .unwrap();
            check_number(modifier.trade_value(), expected);
            let filter = query
                .stats
                .iter()
                .find(|filter| filter.stat_id == id)
                .unwrap();
            check_number(filter.min, expected);
        }
        check_number(Some(item.pseudos[0].value), 81.0);
        check_number(
            query
                .stats
                .iter()
                .find(|f| f.stat_id == "pseudo.test_life")
                .unwrap()
                .min,
            81.0,
        );
    }
}

#[test]
fn multiline_scaled_modifiers_keep_each_unscalable_roll() {
    let catalog = Catalog {
        stats: vec![StatEntry {
            stat_id: "fractured.stat_hybrid".into(),
            kind: StatKind::Fractured,
            ..stat(
                GameVersion::Poe2,
                "hybrid",
                "最大ライフ +#\n最大マナ +#",
                "+# to Maximum Life\n+# to Maximum Mana",
            )
        }],
        ..Catalog::default()
    };
    let item = parse_item_text(
        "Item Class: Rings\nRarity: Rare\nTest\nRing\n--------\n{ Fractured Prefix Modifier — 53% Increased }\n+53(40-60) to Maximum Life — Unscalable Value (fractured)\n+53(40-60) to Maximum Mana",
        &catalog,
        Some(GameVersion::Poe2),
    )
    .unwrap();
    assert_eq!(item.modifiers.len(), 1);
    let modifier = &item.modifiers[0];
    assert_eq!(modifier.stat_id.as_deref(), Some("fractured.stat_hybrid"));
    assert_eq!(modifier.values, [53.0, 53.0]);
    assert_eq!(modifier.effective_values, [53.0, 81.0]);
    check_number(modifier.trade_value(), 67.0);
}

fn stat(game: GameVersion, id: &str, ja: &str, en: &str) -> StatEntry {
    StatEntry {
        game,
        stat_id: format!("explicit.stat_{id}"),
        template: LocalizedText::new(ja, en),
        kind: StatKind::Explicit,
        local_categories: Vec::new(),
    }
}

#[test]
fn beacon_of_madness_matches_unscalable_mods_and_omits_flavour_text() {
    const GRANTS: &str = "explicit.effect_2338856567";
    const POISON: &str = "explicit.stat_3359218839";
    let catalog = Catalog {
        stats: [
            (GRANTS, "エンブレースマッドネスを付与", "Grants Embrace Madness"),
            ("explicit.stat_736967255", "混沌ダメージが#%増加する", "#% increased Chaos Damage"),
            ("explicit.stat_2250533757", "移動スピードが#%増加する", "#% increased Movement Speed"),
            (POISON, "栄光の狂気の影響を受けている時に全てのダメージが毒を付与する", "All Damage inflicts Poison while affected by Glorious Madness"),
            ("explicit.stat_2780297117", "栄光の狂気の影響を受けている時にプレイヤーが倒した敵は#%の確率で爆発し、そのライフの4分の1を混沌ダメージとして与える", "Enemies you Kill while affected by Glorious Madness have a #% chance to Explode, dealing a quarter of their Life as Chaos Damage"),
        ].into_iter().map(|(id, ja, en)| StatEntry {
            stat_id: id.into(),
            ..stat(GameVersion::Poe1, "", ja, en)
        }).collect(),
        ..Catalog::default()
    };
    let ja = "アイテムクラス: 靴
レアリティ: ユニーク
狂気ののろし
ツートンカラーブーツ
--------
{ ユニークモッド }
エンブレースマッドネスを付与 — スケールできない値
{ ユニークモッド — ダメージ, 混沌 }
混沌ダメージが39(20-40)%増加する
{ ユニークモッド — スピード }
移動スピードが30%増加する
{ ユニークモッド — 混沌, 状態異常 }
栄光の狂気の影響を受けている時に全てのダメージが毒を付与する — スケールできない値
(Poison: ...)
{ ユニークモッド — ダメージ, 混沌 }
栄光の狂気の影響を受けている時にプレイヤーが倒した敵は40%の確率で爆発し、そのライフの4分の1を混沌ダメージとして与える
--------
思想ほど速く広がるものはない。";
    let en = "Item Class: Boots
Rarity: Unique
Beacon of Madness
Two-Toned Boots
--------
Grants Embrace Madness — Unscalable Value
39(20-40)% increased Chaos Damage
30% increased Movement Speed
All Damage inflicts Poison while affected by Glorious Madness - Unscalable Value
Enemies you Kill while affected by Glorious Madness have a 40% chance to Explode, dealing a quarter of their Life as Chaos Damage
--------
Nothing spreads faster than an idea.
An additional line of flavour text.";
    for text in [
        ja.to_owned(),
        ja.replace(" — スケールできない値", " - スケールできない値"),
        en.into(),
    ] {
        let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert_eq!(item.modifiers.len(), 5);
        for (row, entry) in item.modifiers.iter().zip(&catalog.stats) {
            assert_eq!(row.stat_id.as_deref(), Some(entry.stat_id.as_str()));
            assert!(!row.raw_text.contains("スケールできない値"));
            assert!(!row.raw_text.contains("Unscalable Value"));
        }
    }
    // Plain Ctrl+C has neither annotation headers nor roll ranges.
    let plain = en
        .replace(" — Unscalable Value", "")
        .replace(" - Unscalable Value", "")
        .replace("(20-40)", "");
    let item = parse_item_text(&plain, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert_eq!(item.modifiers.len(), 5);
    assert!(item.modifiers.iter().all(|row| row.stat_id.is_some()));
}

#[test]
fn slink_gloves_match_the_descending_withered_roll_with_other_eldritch_fields() {
    let game = GameVersion::Poe1;
    let catalog = Catalog {
        stats: vec![
            StatEntry {
                stat_id: "implicit.stat_1625982517".into(),
                kind: StatKind::Implicit,
                ..stat(
                    game,
                    "",
                    "プレイヤーが付与した衰弱は#%速く消える",
                    "Withered you Inflict expires #% faster",
                )
            },
            StatEntry {
                stat_id: "implicit.stat_681332047".into(),
                kind: StatKind::Implicit,
                ..stat(
                    game,
                    "",
                    "アタックスピードが#%増加する",
                    "#% increased Attack Speed",
                )
            },
            StatEntry {
                stat_id: "crafted.stat_3299347043".into(),
                kind: StatKind::Crafted,
                ..stat(game, "", "最大ライフ +#", "+# to maximum Life")
            },
        ],
        ..Catalog::default()
    };
    let ja = "アイテムクラス: 手袋
レアリティ: レア
嵐の手
スリンクグローブ
--------
メモリーストランド: 78
--------
{ イーター・オブ・ワールズ 暗黙モッド 「小」 }
プレイヤーが付与した衰弱は11(12-10)%遅く消える
{ シアリング・エグザーク 暗黙モッド 「小」 }
アタックスピードが5%増加する
--------
{ クラフトモッド }
最大ライフ +20
--------
シアリング・エグザークアイテム
イーター・オブ・ワールズアイテム";
    let en = "Item Class: Gloves
Rarity: Rare
Storm Hand
Slink Gloves
--------
Memory Strands: 78
--------
Withered you Inflict expires 11(12-10)% slower (implicit)
5% increased Attack Speed (implicit)
--------
+20 to maximum Life (crafted)
--------
Searing Exarch Item
Eater of Worlds Item";
    for text in [ja, en] {
        let item = parse_item_text(text, &catalog, Some(game)).unwrap();
        assert_eq!(item.memory_strands, Some(78));
        assert!(item.flags.searing_exarch && item.flags.eater_of_worlds);
        assert_eq!(item.modifiers.len(), 3);
        for (row, entry) in item.modifiers.iter().zip(&catalog.stats) {
            assert_eq!(row.stat_id.as_deref(), Some(entry.stat_id.as_str()));
            assert_eq!(row.kind, entry.kind);
        }
        let withered = &item.modifiers[0];
        assert!(withered.negated);
        assert_eq!(withered.values, [11.0]);
        assert_eq!(withered.roll_min, Some(10.0));
        assert_eq!(withered.roll_max, Some(12.0));
        assert_eq!(withered.roll_ranges, [Some((10.0, 12.0))]);
    }
}

#[test]
fn resolves_official_local_ids_without_seed_metadata() {
    let game = GameVersion::Poe1;
    let catalog = Catalog {
        stats: vec![
            stat(
                game,
                "210067635",
                "アタックスピードが#%増加する (ローカル)",
                "#% increased Attack Speed (Local)",
            ),
            stat(
                game,
                "681332047",
                "アタックスピードが#%増加する",
                "#% increased Attack Speed",
            ),
            stat(
                game,
                "2375316951",
                "クリティカル率が#%増加する",
                "#% increased Critical Strike Chance",
            ),
            stat(
                game,
                "587431675",
                "グローバルクリティカル率が#%増加する",
                "#% increased Global Critical Strike Chance",
            ),
            stat(
                game,
                "1509134228",
                "物理ダメージが#%増加する",
                "#% increased Physical Damage",
            ),
            stat(
                game,
                "3484657501",
                "アーマー +# (ローカル)",
                "+# to Armour (Local)",
            ),
            stat(game, "809229260", "アーマー +#", "+# to Armour"),
        ],
        ..Catalog::default()
    };
    for (class, raw, id, local) in [
        ("Wands", "20% increased Attack Speed", "210067635", true),
        (
            "Wands",
            "20% increased Attack Speed (global)",
            "681332047",
            false,
        ),
        ("Rings", "20% increased Attack Speed", "681332047", false),
        (
            "Wands",
            "20% increased Critical Strike Chance",
            "2375316951",
            true,
        ),
        (
            "Wands",
            "20% increased Global Critical Strike Chance",
            "587431675",
            false,
        ),
        ("Bows", "20% increased Physical Damage", "1509134228", true),
        (
            "Rings",
            "20% increased Physical Damage",
            "1509134228",
            false,
        ),
        ("Shields", "+100 to Armour", "3484657501", true),
        ("Rings", "+100 to Armour", "809229260", false),
        ("Quivers", "+100 to Armour", "809229260", false),
    ] {
        let text = format!("Item Class: {class}\nRarity: Normal\nTest\n--------\n{raw}");
        let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
        let row = &item.modifiers[0];
        assert_eq!(
            row.stat_id.as_deref(),
            Some(format!("explicit.stat_{id}").as_str()),
            "{text}"
        );
        assert_eq!(row.is_local, local, "{text}");
    }
}
#[test]
fn parses_japanese_syndicate_garb_with_official_catalog_entries() {
    let mut catalog = Catalog::builtin_seed();
    catalog.merge_trade_data(
        GameVersion::Poe1,
        TradeData {
            items: r#"{"result":[{"id":"armour","entries":[{"type":"Syndicate's Garb"}]}]}"#,
            stats: r#"{"result":[{"id":"explicit","entries":[{"id":"explicit.stat_53045048","text":"+# to Evasion Rating (Local)"},{"id":"explicit.stat_2144192055","text":"+# to Evasion Rating"}]}]}"#,
            static_data: r#"{"result":[]}"#,
        },
        TradeData {
            items: r#"{"result":[{"id":"armour","entries":[{"type":"シンジケートの服"}]}]}"#,
            stats: r#"{"result":[{"id":"explicit","entries":[{"id":"explicit.stat_53045048","text":"回避力 +# (ローカル)"},{"id":"explicit.stat_2144192055","text":"回避力 +#"}]}]}"#,
            static_data: r#"{"result":[]}"#,
        },
    ).unwrap();
    let text = "アイテムクラス: 鎧
レアリティ: マジック
逃亡する シンジケートの服

--------
品質: +22% (augmented)
回避力: 2105 (augmented)

--------
装備要求:
レベル: 84
器用さ: 293

--------
ソケット: W-W-W-W-W W

--------
アイテムレベル: 85

--------
{ プレフィックスモッド「逃亡する」 (ティア: 1) — 防御, 回避力 }
回避力 +462(401-500)";
    let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert_eq!(item.rarity, ItemRarity::Magic);
    assert_eq!(item.base_type, "シンジケートの服");
    assert_eq!(item.localized_name.unwrap().en, "Syndicate's Garb");
    assert_eq!(item.properties["required_level"], "84");
    assert_eq!(item.properties["dexterity"], "293");
    assert_eq!(item.modifiers.len(), 1);
    let modifier = &item.modifiers[0];
    assert_eq!(modifier.stat_id.as_deref(), Some("explicit.stat_53045048"));
    assert!(modifier.is_local);
    assert_eq!(modifier.tier, Some(1));
    assert_eq!(modifier.affix.as_deref(), Some("逃亡する"));
    assert_eq!(modifier.affix_kind, Some(AffixKind::Prefix));
    assert_eq!(modifier.values, [462.0]);
    assert_eq!(modifier.roll_min, Some(401.0));
    assert_eq!(modifier.roll_max, Some(500.0));
}

#[test]
fn japanese_requirements_help_and_flags_are_not_modifiers() {
    use faustx_core::Influence;

    let catalog = Catalog::builtin_seed();
    for (game, header, corrupted, mirrored) in [
        (GameVersion::Poe1, "装備要求:", "コラプト状態", "ミラー品"),
        (
            GameVersion::Poe2,
            "装備条件：",
            "ダブルコラプト状態",
            "ミラー状態",
        ),
        (GameVersion::Poe2, "装備条件:", "コラプト", "ミラー品"),
    ] {
        let text = format!(
            "アイテムクラス: 鎧\nレアリティ: マジック\n中立の テスト鎧
--------
{header}
レベル: 84
--------
このアイテムを使用できません。条件を満たしていません。
You cannot use this item. Its requirements are not met.
(アーマー、回避力、エナジーシールドは標準的な防御力である)
（キーワード: 説明）
--------
{corrupted}
{mirrored}
スプリット
シンセサイズ済みアイテム
シェイパーのアイテム
エルダーのアイテム
クルセイダーのアイテム
リディーマーのアイテム
ハンターのアイテム
ウォーロードのアイテム"
        );
        let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
        assert_eq!(item.properties["required_level"], "84");
        assert!(item.modifiers.is_empty(), "{:?}", item.modifiers);
        assert!(
            item.flags.corrupted
                && item.flags.mirrored
                && item.flags.split
                && item.flags.synthesised
        );
        assert_eq!(
            item.flags.influences,
            [
                Influence::Shaper,
                Influence::Elder,
                Influence::Crusader,
                Influence::Redeemer,
                Influence::Hunter,
                Influence::Warlord,
            ]
        );
    }
}

#[test]
fn poe2_dps_includes_labelled_ranges_and_separate_element_lines_once() {
    for damage in [
        "Elemental Damage: 46-74 (cold), 6-190 (lightning)",
        "元素ダメージ: 46-74 (cold)、6-190 (lightning) (augmented)",
        "冷気ダメージ: 46-74 (cold)\n雷ダメージ: 6-190 (lightning)",
        "Cold Damage: 46-74 (cold)\nFire Damage: 6-190 (fire)",
        "Elemental Damage: 46-74, 6-190\nCold Damage: 46-74 (cold)",
    ] {
        let text = format!(
            "Item Class: One Hand Maces\nRarity: Rare\nBeast Smasher\nFortified Hammer\n--------\nPhysical Damage: 86-119 (augmented)\n{damage}\nAttacks per Second: 1.30"
        );
        let metrics = parse_item_text(&text, &Catalog::default(), Some(GameVersion::Poe2))
            .unwrap()
            .metrics
            .unwrap();
        check_number(metrics.elemental_dps, 205.4);
        check_number(metrics.total_dps, 338.65);
        check_number(metrics.total_dps_at_q20, 365.3);
    }
    let text = "アイテムクラス: 短剣\nレアリティ: レア\n狂喜の切断\n呪詛の刃\n--------\n物理ダメージ: 140-257 (augmented)\n冷気ダメージ: 6-14 (cold)\n混沌ダメージ: 1-3 (chaos)\n秒間アタック回数: 1.80";
    let metrics = parse_item_text(text, &Catalog::default(), Some(GameVersion::Poe2))
        .unwrap()
        .metrics
        .unwrap();
    check_number(metrics.total_dps, 378.9);
}

#[test]
fn exceptional_prefix_is_removed_only_from_poe2_equipment_bases() {
    let catalog = Catalog::default();
    for (game, class, rarity, name, expected) in [
        (
            GameVersion::Poe2,
            "Crest Shields",
            "Normal",
            "Exceptional Sekheman Crest Shield",
            "Sekheman Crest Shield",
        ),
        (
            GameVersion::Poe2,
            "Bows",
            "Rare",
            "Storm\nExceptional War Bow",
            "War Bow",
        ),
        (
            GameVersion::Poe1,
            "Bows",
            "Normal",
            "Exceptional War Bow",
            "Exceptional War Bow",
        ),
        (
            GameVersion::Poe2,
            "Stackable Currency",
            "Currency",
            "Exceptional Eldritch Ember",
            "Exceptional Eldritch Ember",
        ),
    ] {
        let text = format!(
            "Item Class: {class}\nRarity: {rarity}\n{name}\n--------\nQuality: +21% (augmented)"
        );
        let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
        assert_eq!(item.base_type, expected);
        assert_eq!(item.quality, Some(21));
        assert_eq!(
            build_trade_query(&item, &QueryOptions::default())
                .base_type
                .as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn japanese_longsword_needs_one_unambiguous_base_trait() {
    use faustx_data::{ItemEntry, ItemKind};
    let game = GameVersion::Poe2;
    let mut catalog = Catalog::default();
    for (ja, en) in [
        ("", "Flourished Longsword"),
        ("装飾のロングソード", "Ornate Longsword"),
    ] {
        catalog.items.push(ItemEntry {
            game,
            id: en.into(),
            kind: ItemKind::BaseType,
            category: "weapon".into(),
            name: LocalizedText::new(ja, en),
            base_type: None,
            aliases: vec![],
            discriminator: None,
            trade_type: None,
        });
    }
    for (line, expected) in [
        ("スキルを付与: パリィ", Some("Flourished Longsword")),
        (
            "{ 暗黙モッド }\nジュエルで着飾った",
            Some("Ornate Longsword"),
        ),
        ("スキルを付与: パリィ\nジュエルで着飾った", None),
        ("", None),
    ] {
        let text = format!(
            "アイテムクラス: 両手剣\nレアリティ: ノーマル\n装飾のロングソード\n--------\n{line}"
        );
        for data in [&catalog, &Catalog::default()] {
            let item = parse_item_text(&text, data, Some(game)).unwrap();
            let query = build_trade_query(&item, &QueryOptions::default());
            assert_eq!(
                query.to_official_payload(data)["query"]["type"].as_str(),
                expected
            );
        }
    }
}
