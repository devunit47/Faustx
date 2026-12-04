use super::{ParseError, detect_game_version, detect_locale, parse_item_text};
use crate::{GameVersion, ItemRarity};
use crate::{Influence, Locale};
use crate::{QueryOptions, StatFilter, StatKind, build_trade_query};
use faustx_data::{Catalog, ItemEntry, ItemKind, LocalizedText, StatEntry};

const JA_FLASK: &str = include_str!("../../tests/fixtures/divine_life_flask_ja.txt");
const EN_FLASK: &str = include_str!("../../tests/fixtures/divine_life_flask_en.txt");
const RATE: &str = "explicit.stat_173226756";

#[test]
fn japanese_viscera_without_rarity_covers_grades_and_slots() {
    use crate::VisceraGrade::{Greater, Lesser};

    let catalog = Catalog::default();
    for (suffix, grade) in [
        (" (上級)", Some(Greater)),
        ("（上級）", Some(Greater)),
        (" (低級)", Some(Lesser)),
        ("（低級）", Some(Lesser)),
        (" (下級)", Some(Lesser)),
        ("（下級）", Some(Lesser)),
        ("", None),
    ] {
        for (part, slot) in [
            ("頭部", "head"),
            ("頭", "head"),
            ("腕", "arm"),
            ("胴体", "body"),
            ("脚", "leg"),
            ("足", "leg"),
        ] {
            let text = format!(
                "アイテムクラス: 臓器\nテンプラーの旗{suffix}\n--------\n{part}\n--------\n\
                 アイテムレベル: 83\n--------\n{{ 暗黙モッド }}\n最大ライフ +13\n--------\n\
                 これを街または隠れ家にいるウィッカーマンのもとに持っていくと、取り付けることができる。"
            );
            assert_eq!(detect_locale(&text), Some(Locale::Ja));
            assert_eq!(detect_game_version(&text), Some(GameVersion::Poe1));
            let item = parse_item_text(&text, &catalog, None).unwrap();
            assert_eq!(item.source_locale, Locale::Ja);
            assert_eq!(item.game, GameVersion::Poe1);
            assert_eq!(item.rarity, ItemRarity::Unknown);
            assert_eq!(item.name, "テンプラーの旗");
            assert_eq!(item.base_type, "テンプラーの旗");
            assert_eq!(item.category, Some(format!("viscera.{slot}")));
            assert_eq!(item.properties["viscera_slot"], slot);
            assert_eq!(item.viscera_grade, grade);
            assert_eq!(item.item_level, Some(83));
            assert_eq!(item.modifiers.len(), 1);
            assert_eq!(item.modifiers[0].kind, StatKind::Implicit);
            assert_eq!(item.modifiers[0].raw_text, "最大ライフ +13");
        }
    }
}

#[test]
fn english_viscera_without_rarity_covers_grades_and_slots() {
    use crate::VisceraGrade::{Greater, Lesser};

    let catalog = Catalog::default();
    for (prefix, grade) in [
        ("Greater ", Some(Greater)),
        ("Lesser ", Some(Lesser)),
        ("GREATER ", Some(Greater)),
        ("", None),
    ] {
        for (part, slot) in [
            ("Head", "head"),
            ("Upper Limb", "arm"),
            ("Arm", "arm"),
            ("Torso", "body"),
            ("Body", "body"),
            ("Lower Limb", "leg"),
            ("Leg", "leg"),
        ] {
            let text = format!(
                "Item Class: Viscera\n{prefix}Templar Banner\n--------\n{part}\n--------\n\
                 +13 to maximum Life\n--------\nTake this to the Wickerman in a town or hideout to attach it."
            );
            assert_eq!(detect_locale(&text), Some(Locale::En));
            assert_eq!(detect_game_version(&text), Some(GameVersion::Poe1));
            let item = parse_item_text(&text, &catalog, None).unwrap();
            assert_eq!(item.source_locale, Locale::En);
            assert_eq!(item.game, GameVersion::Poe1);
            assert_eq!(item.rarity, ItemRarity::Unknown);
            assert_eq!(item.name, "Templar Banner");
            assert_eq!(item.base_type, "Templar Banner");
            assert_eq!(item.category, Some(format!("viscera.{slot}")));
            assert_eq!(item.properties["viscera_slot"], slot);
            assert_eq!(item.viscera_grade, grade);
            assert_eq!(item.modifiers.len(), 1);
            assert_eq!(item.modifiers[0].kind, StatKind::Implicit);
            assert_eq!(item.modifiers[0].raw_text, "+13 to maximum Life");
        }
    }
}

#[test]
fn missing_rarity_is_only_accepted_for_viscera() {
    let catalog = Catalog::default();
    for text in [
        "Item Class: Rings\nA Ring",
        "アイテムクラス: 指輪\n指輪",
        "Viscera\nGreater Templar Banner",
        "臓器のメモ\nテンプラーの旗",
    ] {
        assert_eq!(detect_locale(text), None);
        assert_eq!(
            parse_item_text(text, &catalog, None),
            Err(ParseError::MissingRarity)
        );
    }
    let item = parse_item_text("Item Class: Viscera\nTemplar Banner", &catalog, None).unwrap();
    assert_eq!(item.category.as_deref(), Some("viscera"));
    assert_eq!(item.viscera_slot(), None);
}

fn flask_catalog() -> Catalog {
    Catalog::read_json(&include_bytes!("../../tests/fixtures/divine_life_flask_catalog.json")[..])
        .unwrap()
}

#[test]
fn parses_gems_with_zero_width_spaces_and_preserves_clipboard_text() -> Result<(), ParseError> {
    let catalog = Catalog {
        items: vec![ItemEntry {
            id: "test.fireball".into(),
            game: GameVersion::Poe1,
            kind: ItemKind::Gem,
            category: "gem".into(),
            name: LocalizedText::new("ファイアボール", "Fireball"),
            base_type: None,
            aliases: Vec::new(),
            discriminator: None,
            trade_type: None,
        }],
        ..Catalog::default()
    };
    for (text, locale, name) in [
        (
            "\u{200b}\u{feff}Item Cla\u{200b}ss: Skill Gems\r\nRar\u{200b}ity: G\u{200b}em\r\n\
             \u{200b}Fire\u{200b}ball\r\n----\u{200b}----\r\nLe\u{200b}vel: 2\u{200b}0 (Max)\r\n",
            Locale::En,
            "Fireball",
        ),
        (
            "アイテムク\u{200b}ラス: スキルジェム\nレアリ\u{200b}ティ: ジェ\u{200b}ム\n\
             ファイア\u{200b}ボール\u{200b}\n----\u{200b}----\nレベ\u{200b}ル: 2\u{200b}0 (Max)",
            Locale::Ja,
            "ファイアボール",
        ),
    ] {
        assert_eq!(detect_locale(text), Some(locale));
        let item = parse_item_text(text, &catalog, None)?;
        assert_eq!(item.game, GameVersion::Poe1);
        assert_eq!(item.source_locale, locale);
        assert_eq!(item.rarity, ItemRarity::Gem);
        assert_eq!(item.name, name);
        assert_eq!(item.item_identity.as_deref(), Some("test.fireball"));
        assert_eq!(item.properties["level"], "20 (Max)");
        assert_eq!(item.raw_text, text);
    }
    assert_eq!(
        detect_game_version("ウェイストーン\u{200b}ティア: 10"),
        Some(GameVersion::Poe2)
    );
    Ok(())
}

#[test]
fn matches_modifiers_with_empty_parentheses_and_zero_width_spaces() -> Result<(), ParseError> {
    const STAT_ID: &str = "explicit.test_wicked_ward";
    let catalog = Catalog {
        stats: vec![StatEntry {
            game: GameVersion::Poe1,
            stat_id: STAT_ID.into(),
            template: LocalizedText::new(
                "邪悪な守護の範囲内のパッシブを割り当てられる",
                "Passives in Radius of Wicked Ward can be Allocated",
            ),
            kind: StatKind::Explicit,
            local_categories: Vec::new(),
        }],
        ..Catalog::default()
    };
    for (header, influence, modifier_text) in [
        (
            "Rar\u{200b}ity: Rare\nTest Jewel\nCobalt Jewel",
            "Sha\u{200b}per Item",
            "Passives in Radius of Wicked Wa\u{200b}rd() can be Allocated",
        ),
        (
            "レアリ\u{200b}ティ: レア\n試験のジュエル\nコバルトジュエル",
            "シェイパー\u{200b}アイテム",
            "邪悪な守\u{200b}護（　）の範囲内のパッシブを割り当てられる",
        ),
    ] {
        let text = format!("{header}\n----\u{200b}----\n{modifier_text}\n--------\n{influence}");
        assert_eq!(detect_game_version(&text), Some(GameVersion::Poe1));
        let item = parse_item_text(&text, &catalog, None)?;
        assert_eq!(item.flags.influences, [Influence::Shaper]);
        assert_eq!(item.modifiers.len(), 1);
        assert_eq!(item.modifiers[0].stat_id.as_deref(), Some(STAT_ID));
        assert_eq!(item.modifiers[0].raw_text, modifier_text);
        assert_eq!(item.raw_text, text);
    }
    Ok(())
}

#[test]
fn matches_fixed_map_implicits_with_display_ellipses() -> Result<(), ParseError> {
    const STAT_ID: &str = "implicit.test_map";
    let catalog = Catalog {
        stats: vec![StatEntry {
            game: GameVersion::Poe1,
            stat_id: STAT_ID.into(),
            template: LocalizedText::new(
                "エリアにはアンデッドが生息する",
                "Area is inhabited by Undead",
            ),
            kind: StatKind::Implicit,
            local_categories: Vec::new(),
        }],
        ..Catalog::default()
    };
    for (header, annotation, modifier_text) in [
        (
            "Item Class: Maps\nRarity: Unique\nTest Map\nMap",
            "{ Implicit Modifier }\n",
            "Area (...)  is inhabited by Undead",
        ),
        (
            "Item Class: Maps\nRarity: Unique\nTest Map\nMap",
            "",
            "Area is inhabited by Undead (implicit) ( \t… )",
        ),
        (
            "アイテムクラス: マップ\nレアリティ: ユニーク\n試験のマップ\nマップ",
            "{ 暗黙モッド }\n",
            "エリアには（ …　）アンデッドが生息する",
        ),
        (
            "アイテムクラス: マップ\nレアリティ: ユニーク\n試験のマップ\nマップ",
            "",
            "エリアにはアンデッドが生息する（...）（暗黙）",
        ),
    ] {
        let text = format!("{header}\n--------\n{annotation}{modifier_text}");
        let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe1))?;
        assert_eq!(item.modifiers.len(), 1);
        let modifier = &item.modifiers[0];
        assert_eq!(modifier.kind, StatKind::Implicit);
        assert_eq!(modifier.stat_id.as_deref(), Some(STAT_ID));
        assert_eq!(modifier.raw_text, modifier_text);
        assert_eq!(modifier.values, [] as [f64; 0]);
    }
    Ok(())
}

#[test]
fn preserves_roll_ranges_and_locality_markers_next_to_placeholders() -> Result<(), ParseError> {
    const STAT_ID: &str = "explicit.test_local";
    let stat = |stat_id: &str, ja: &str, en: &str| StatEntry {
        game: GameVersion::Poe1,
        stat_id: stat_id.into(),
        template: LocalizedText::new(ja, en),
        kind: StatKind::Explicit,
        local_categories: Vec::new(),
    };
    let catalog = Catalog {
        stats: vec![
            stat(
                STAT_ID,
                "アタックスピードが#%増加する (ローカル)",
                "#% increased Attack Speed (local)",
            ),
            stat(
                "explicit.test_global",
                "アタックスピードが#%増加する",
                "#% increased Attack Speed",
            ),
        ],
        ..Catalog::default()
    };
    for (header, modifier_text) in [
        (
            "Rarity: Rare\nTest Bow\nBow",
            "15(10-20)% increased Attack Speed (local) ( )",
        ),
        (
            "レアリティ: レア\n試験の弓\n弓",
            "アタックスピードが15(10-20)%増加する (ローカル)（…）",
        ),
    ] {
        let text = format!("{header}\n--------\n{modifier_text}");
        let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe1))?;
        assert_eq!(item.modifiers.len(), 1);
        let modifier = &item.modifiers[0];
        assert_eq!(modifier.stat_id.as_deref(), Some(STAT_ID));
        assert!(modifier.is_local);
        assert_eq!(modifier.values, [15.0]);
        assert_eq!(modifier.roll_ranges, [Some((10.0, 20.0))]);
        assert_eq!(modifier.raw_text, modifier_text);
    }
    Ok(())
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
            assert_eq!(item.modifiers, []);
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
        assert_eq!(item.modifiers, []);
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
