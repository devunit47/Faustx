use faustx_core::{
    AffixKind, EquipmentMetrics, GameVersion, ItemRarity, ParsedItem, StatKind, parse_item_text,
};
use faustx_data::{Catalog, LocalizedText, StatEntry};

fn check_number(actual: Option<f64>, expected: f64) {
    assert!(
        actual.is_some_and(|value| (value - expected).abs() < 0.000_001),
        "{actual:?} != {expected}"
    );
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
            (m.armour_at_q20, 600.0),
            (m.evasion_at_q20, 240.0),
            (m.energy_shield_at_q20, 120.0),
            (m.ward_at_q20, 60.0),
        ] {
            check_number(actual, expected);
        }
        assert!(item.modifiers.is_empty());
    }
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
    let item = parse_item_text(text, &Catalog::default(), Some(GameVersion::Poe1)).unwrap();
    assert!(item.metrics.is_none());
    let mut legacy = serde_json::to_value(&item).unwrap();
    assert!(legacy.as_object_mut().unwrap().remove("metrics").is_some());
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
    assert_eq!(
        serde_json::from_value::<EquipmentMetrics>(serde_json::to_value(&metrics).unwrap())
            .unwrap(),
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
        assert!(item.modifiers.is_empty());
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
        assert_eq!(item.category.as_deref(), Some("map"));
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
        assert!(item.modifiers.is_empty());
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
        assert_eq!(row.values, [12.0, 24.0]);
        assert_eq!(row.roll_ranges, [Some((10.0, 15.0)), Some((20.0, 28.0))]);
        assert_eq!(row.stat_id.as_deref(), Some("explicit.stat_1940865751"));
        assert!(row.is_local);
        assert_eq!(item.modifiers[1].affix_kind, Some(AffixKind::Suffix));
    }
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
