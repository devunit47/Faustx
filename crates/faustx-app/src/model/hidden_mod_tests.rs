use super::*;
use faustx_data::{LocalizedText, StatEntry};

const BEACON_ADVANCED: &str = "アイテムクラス: 靴
レアリティ: ユニーク
狂気ののろし
ツートンカラーブーツ
--------
{ 暗黙モッド — 耐性 }
冷気および雷耐性 +12%
--------
{ ユニークモッド }
エンブレースマッドネスを付与 — スケールできない値
{ ユニークモッド — ダメージ, 混沌 }
混沌ダメージが39(20-40)%増加する
{ ユニークモッド — スピード }
移動スピードが30%増加する
{ ユニークモッド — 混沌, 状態異常 }
栄光の狂気の影響を受けている時に全てのダメージが毒を付与する — スケールできない値
{ ユニークモッド — ダメージ, 混沌 }
栄光の狂気の影響を受けている時にプレイヤーが倒した敵は40%の確率で爆発し、そのライフの4分の1を混沌ダメージとして与える";

fn stat(id: &str, kind: StatKind, ja: &str) -> StatEntry {
    StatEntry {
        game: GameVersion::Poe1,
        stat_id: id.into(),
        template: LocalizedText::new(ja, ""),
        kind,
        local_categories: Vec::new(),
    }
}

fn select(text: &str, catalog: &Catalog) -> ItemSelection {
    let item = parse_item_text(text, catalog, Some(GameVersion::Poe1)).unwrap();
    ItemSelection::new(item, Some(catalog))
}

fn beacon_catalog() -> Catalog {
    Catalog {
        stats: vec![stat(
            "explicit.stat_2250533757",
            StatKind::Explicit,
            "移動スピードが#%増加する",
        )],
        ..Catalog::default()
    }
}

#[test]
fn advanced_beacon_keeps_implicit_variable_and_checked_rows_visible() {
    let mut selection = select(BEACON_ADVANCED, &beacon_catalog());
    let fixed = Some(HiddenModReason::UniqueFixed);
    assert_eq!(
        selection.mod_hidden,
        [None, fixed, None, fixed, fixed, fixed]
    );
    assert_eq!(selection.item.modifiers[0].kind, StatKind::Implicit);
    assert_eq!(selection.item.modifiers[2].roll_min, Some(20.));
    assert_eq!(selection.item.modifiers[2].roll_max, Some(40.));
    assert_eq!(selection.hidden_filter_count(), 4);
    assert!(!selection.show_hidden_mods);
    assert_eq!(
        selection
            .rows()
            .filter(|&row| selection.is_row_visible(row))
            .collect::<Vec<_>>(),
        [ModRow::Modifier(0), ModRow::Modifier(2)]
    );
    selection.show_hidden_mods = true;
    assert!(selection.rows().all(|row| selection.is_row_visible(row)));
    assert_eq!(selection.hidden_filter_count(), 4);
    let checked = ModRow::Modifier(3);
    assert!(selection.edit_bounds(checked, "28", ""));
    selection.show_hidden_mods = false;
    assert!(selection.is_row_visible(checked));
    assert_eq!(selection.hidden_filter_count(), 3);
    assert_eq!(selection.query().stats[0].min, Some(28.));
}

#[test]
fn plain_beacon_keeps_numeric_modifiers_visible() {
    let plain = BEACON_ADVANCED
        .lines()
        .filter(|line| !line.starts_with('{'))
        .collect::<Vec<_>>()
        .join("\n")
        .replace(" — スケールできない値", "")
        .replace("(20-40)", "")
        .replace("冷気および雷耐性 +12%", "冷気および雷耐性 +12% (implicit)");
    let selection = select(&plain, &beacon_catalog());
    let fixed = Some(HiddenModReason::UniqueFixed);
    assert_eq!(selection.mod_hidden, [None, fixed, None, None, fixed, None]);
    assert_eq!(selection.hidden_filter_count(), 2);
}

#[test]
fn slink_gloves_show_single_source_life_and_hide_redundant_resists() {
    const GLOVES: &str = "アイテムクラス: 手袋
レアリティ: レア
嵐の手
スリンクグローブ
--------
{ イーター・オブ・ワールズ 暗黙モッド 「小」 }
プレイヤーが付与した衰弱は11(12-10)%遅く消える
{ シアリング・エグザーク 暗黙モッド 「小」 }
アタックスピードが5%増加する
--------
{ プレフィックスモッド (ティア: 1) }
回避力 +140(121-160)
{ サフィックスモッド }
スタンおよびブロック復帰が20%増加する
{ プレフィックスモッド (ティア: 1) }
最大ライフ +113(110-119)
{ サフィックスモッド }
火耐性 +40%
{ サフィックスモッド }
雷耐性 +36%
{ クラフトモッド }
火および混沌耐性 +15%";
    let mut catalog = Catalog::builtin_seed();
    let mut evasion = stat("explicit.stat_53045048", StatKind::Explicit, "回避力 +#");
    evasion.local_categories.push("armour".into());
    catalog.stats.push(evasion);
    let mut selection = select(GLOVES, &catalog);
    let aggregated = Some(HiddenModReason::AggregatedByPseudo);
    assert_eq!(
        selection.mod_hidden,
        [None, None, None, None, None, aggregated, aggregated, None]
    );
    assert_eq!(selection.item.modifiers[0].kind, StatKind::Implicit);
    assert_eq!(selection.item.modifiers[1].kind, StatKind::Implicit);
    assert!(selection.item.modifiers[2].is_local);
    assert_eq!(selection.item.modifiers[4].tier, Some(1));
    assert_eq!(selection.item.modifiers[4].roll_min, Some(110.));
    assert_eq!(selection.item.modifiers[7].kind, StatKind::Crafted);
    assert_eq!(
        selection.item.pseudos[0].stat_id,
        "pseudo.pseudo_total_life"
    );
    assert!(selection.is_row_visible(ModRow::Pseudo(0)));
    assert!(selection.is_row_visible(ModRow::Modifier(4)));
    assert!(selection.is_row_visible(ModRow::Pseudo(1)));
    assert_eq!(
        selection.item.pseudos[1].stat_id,
        "pseudo.pseudo_total_elemental_resistance"
    );
    assert_eq!(selection.hidden_filter_count(), 2);

    selection.show_hidden_mods = true;
    selection.refresh_item(selection.item.clone(), None, false);
    assert_eq!(selection.hidden_filter_count(), 0);
    selection.refresh_item(selection.item.clone(), Some(&catalog), false);
    assert!(selection.show_hidden_mods);
    assert_eq!(selection.hidden_filter_count(), 2);
}

#[test]
fn single_source_elemental_total_remains_visible() {
    let selection = select(
        "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\n+40% to Fire Resistance",
        &Catalog::builtin_seed(),
    );
    assert_eq!(selection.mod_hidden, [None]);
    assert!(selection.is_row_visible(ModRow::Pseudo(0)));
    assert!(
        selection.item.pseudos[0]
            .stat_id
            .ends_with("pseudo_total_elemental_resistance")
    );
}

#[test]
fn pure_explicit_resists_can_hide_but_hybrid_resists_life_and_strength_stay_visible() {
    let catalog = Catalog::builtin_seed();
    let selection = select(
        "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\n\
         +47% to Fire Resistance\n+44% to Lightning Resistance (crafted)\n\
         +15% to Fire and Chaos Resistances\n+20% to Chaos Resistance\n\
         +60 to maximum Life\n+8 to maximum Life\n+20 to Strength",
        &catalog,
    );
    let aggregated = Some(HiddenModReason::AggregatedByPseudo);
    assert_eq!(
        selection.mod_hidden,
        [aggregated, None, None, aggregated, None, None, None]
    );
    assert_eq!(selection.pseudos.len(), 3);
    assert!(
        (0..selection.pseudos.len()).all(|index| selection.is_row_visible(ModRow::Pseudo(index)))
    );
}

#[test]
fn rare_local_mods_hide_only_when_their_equipment_metrics_are_present() {
    let mut catalog = Catalog::builtin_seed();
    catalog.stats.extend([
        stat("explicit.stat_53045048", StatKind::Explicit, "回避力 +#"),
        stat("fractured.stat_53045048", StatKind::Fractured, "回避力 +#"),
    ]);
    for (text, expected) in [
        (
            "アイテムクラス: 手袋\nレアリティ: レア\n嵐の手\nスリンクグローブ\n--------\n回避力: 2105\n--------\n回避力 +462",
            true,
        ),
        (
            "アイテムクラス: 手袋\nレアリティ: マジック\n嵐の手袋\n--------\n回避力: 2105\n--------\n回避力 +462",
            false,
        ),
        (
            "アイテムクラス: 手袋\nレアリティ: レア\n嵐の手\n手袋\n--------\n回避力: 2105\n--------\n回避力 +462 (フラクチャー)",
            false,
        ),
        (
            "アイテムクラス: 手袋\nレアリティ: レア\n嵐の手\n手袋\n--------\n回避力 +462",
            false,
        ),
        (
            "Item Class: Bows\nRarity: Rare\nStorm Volley\nBow\n--------\nPhysical Damage: 100-200\nAttacks per Second: 1.5\n--------\n15% increased Attack Speed",
            true,
        ),
    ] {
        let mut selection = select(text, &catalog);
        let row = ModRow::Modifier(0);
        assert!(selection.item.modifiers[0].is_local, "{text}");
        assert_eq!(
            selection.hidden_reason(row),
            expected.then_some(HiddenModReason::ReflectedInEquipment),
            "{text}"
        );
        assert_eq!(selection.is_row_visible(row), !expected);
        selection.set_row_selected(row, true);
        assert!(selection.is_row_visible(row));
    }
}

#[test]
fn rare_shield_block_mods_are_reflected_in_the_block_row() {
    let catalog = Catalog {
        stats: [
            (
                "explicit.stat_2481353198",
                "ブロック率が#%増加する",
                "#% increased Chance to Block",
            ),
            (
                "explicit.stat_4253454700",
                "ブロック率 +#%",
                "+#% Chance to Block",
            ),
        ]
        .map(|(id, ja, en)| StatEntry {
            template: LocalizedText::new(ja, en),
            ..stat(id, StatKind::Explicit, ja)
        })
        .into(),
        ..Catalog::default()
    };
    for text in [
        "Item Class: Shields\nRarity: Rare\nStorm Guard\nShield\n--------\nChance to Block: 30%\n--------\n10% increased Chance to Block\n+5% Chance to Block",
        "アイテムクラス: 盾\nレアリティ: レア\n嵐の守護\n盾\n--------\nブロック率: 30%\n--------\nブロック率が10%増加する\nブロック率 +5%",
    ] {
        let selection = select(text, &catalog);
        assert_eq!(
            selection.equipment[0].metric,
            faustx_core::SavedEquipmentMetric::Block
        );
        assert_eq!(selection.equipment[0].value, Some(30.0));
        assert_eq!(
            selection.mod_hidden,
            [Some(HiddenModReason::ReflectedInEquipment); 2]
        );
    }
}

#[test]
fn flask_only_hides_automation_enchants() {
    for text in [
        "Item Class: Utility Flasks\nRarity: Magic\nGranite Flask\n--------\n\
         Used when Charges reach full (enchant)\n\
         Reused at the end of this Flask's effect (enchant)\n\
         60% increased Effect (enchant)",
        "アイテムクラス: ユーティリティフラスコ\nレアリティ: マジック\n花崗岩のフラスコ\n--------\n\
         { エンチャントモッド }\nチャージが満タンになった時に使用される\n\
         { エンチャントモッド }\n効果終了時に再使用される\n\
         { エンチャントモッド }\n効果が60%増加する",
    ] {
        let selection = select(text, &Catalog::default());
        let automation = Some(HiddenModReason::FlaskUtilityEnchant);
        assert_eq!(selection.mod_hidden, [automation, automation, None]);
        assert!(
            selection
                .item
                .modifiers
                .iter()
                .all(|modifier| modifier.kind == StatKind::Enchant)
        );
        assert!(selection.is_row_visible(ModRow::Modifier(2)));
    }
}

#[test]
fn non_unique_maps_and_waystones_only_hide_explicit_mods() {
    let catalog = Catalog::default();
    let mut selection = select(
        "Item Class: Maps\nRarity: Rare\nStorm Expanse\nDunes Map\n--------\n\
         Area is inhabited by 2 additional Rogue Exiles (implicit)\n\
         Area contains 4 additional Strongboxes (enchant)\n\
         Monsters deal 30% increased Damage",
        &catalog,
    );
    let map_roll = Some(HiddenModReason::MapRoll);
    assert_eq!(selection.mod_hidden, [None, None, map_roll]);
    let mut item = selection.item.clone();
    item.category = Some("map.waystone".into());
    selection.refresh_item(item.clone(), Some(&catalog), false);
    assert_eq!(selection.mod_hidden, [None, None, map_roll]);
    item.rarity = ItemRarity::Unique;
    selection.refresh_item(item, Some(&catalog), false);
    assert_eq!(selection.mod_hidden, [None, None, None]);
}

#[test]
fn master_checkbox_uses_visible_rows_and_clears_revealed_checks() {
    let mut selection = select(
        "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\n\
         +113 to maximum Life\n+40% to Fire Resistance\n+36% to Lightning Resistance",
        &Catalog::builtin_seed(),
    );
    assert_eq!(selection.selectable_filter_count(), 3);
    selection.set_all_filters(true);
    assert_eq!(selection.mods, [true, false, false]);
    assert_eq!(selection.pseudos, [true, true]);
    assert!(selection.all_filters_selected());
    assert_eq!(selection.query().stats.len(), 3);
    selection.show_hidden_mods = true;
    assert_eq!(selection.selectable_filter_count(), 5);
    assert!(!selection.all_filters_selected());
    selection.set_all_filters(true);
    assert_eq!(selection.hidden_filter_count(), 0);
    selection.show_hidden_mods = false;
    assert_eq!(selection.selectable_filter_count(), 5);
    assert!(selection.all_filters_selected());
    selection.set_all_filters(false);
    assert_eq!(selection.selectable_filter_count(), 3);
    assert_eq!(selection.hidden_filter_count(), 2);
    assert!(!selection.all_filters_selected());
    assert_eq!(selection.query().stats, []);
}
