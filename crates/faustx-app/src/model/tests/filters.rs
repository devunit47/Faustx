use std::sync::mpsc;

use faustx_core::{
    FracturedFilter, GameVersion, ItemRarity, RangeFilter, SanctifiedFilter, TradeRarity,
    parse_item_text,
};
use faustx_data::Catalog;

use super::{ITEM, ready_model};
use crate::{
    model::{
        ClipboardLoad, HiddenModReason, ItemSelection, MinimumFilter, ModBounds, ModRow, Model,
    },
    worker::Job,
};

#[test]
fn initial_price_scope_depends_on_game_category_rarity_and_identification() {
    use ItemRarity::*;

    let catalog = Catalog::builtin_seed();
    let mut item = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe1)).unwrap();
    let categories = [
        (Some("weapon"), true),
        (Some("weapon.bow"), true),
        (Some("armour"), true),
        (Some("armour.helmet"), true),
        (Some("accessory"), true),
        (Some("accessory.ring"), true),
        (Some("jewel"), true),
        (Some("jewel.base"), true),
        (Some("jewel.abyss"), true),
        (Some("jewel.cluster"), false),
        (Some("jewel.other"), false),
        (Some("weapons.bow"), false),
        (Some("currency"), false),
        (Some("gem"), false),
        (Some("card"), false),
        (Some("flask"), false),
        (Some("flask.life"), false),
        (Some("tincture"), false),
        (Some("map"), false),
        (Some("map.waystone"), false),
        (Some("map.tablet"), false),
        (Some("map.scarab"), false),
        (Some("map.fragment"), false),
        (Some("idol"), false),
        (Some("heistmission.contract"), false),
        (Some("logbook"), false),
        (None, false),
    ];
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        item.game = game;
        for (category, equipment) in categories {
            item.category = category.map(str::to_owned);
            for rarity in [
                Normal,
                Magic,
                Rare,
                Unique,
                Currency,
                Gem,
                DivinationCard,
                Quest,
                Unknown,
            ] {
                item.rarity = rarity;
                for unidentified in [false, true] {
                    item.flags.unidentified = unidentified;
                    let category_scope =
                        if game == GameVersion::Poe2 && category == Some("map.waystone") {
                            rarity != Unique
                        } else {
                            equipment && matches!(rarity, Magic | Rare) && !unidentified
                        };
                    let selection = ItemSelection::new(item.clone(), None);
                    assert_eq!(
                        selection.scope_base(),
                        !category_scope,
                        "{game:?}, {category:?}, {rarity:?}, unidentified={unidentified}"
                    );
                }
            }
        }
    }
}

#[test]
fn dictionary_refresh_applies_the_default_and_preserves_chosen_or_restored_scope() {
    let catalog = Catalog::builtin_seed();
    let resolved = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe1)).unwrap();
    let mut unresolved = resolved.clone();
    unresolved.category = None;

    let mut selection = ItemSelection::new(unresolved.clone(), None);
    assert!(selection.scope_base());
    assert!(selection.refresh_item(resolved.clone(), Some(&catalog), true));
    assert!(!selection.scope_base());

    // Returning to the original value is still an explicit choice.
    let mut chosen = ItemSelection::new(unresolved, None);
    chosen.set_scope_base(false);
    chosen.set_scope_base(true);
    let mut restored = ItemSelection::from_snapshot(chosen.snapshot(), None);
    for selection in [&mut chosen, &mut restored] {
        assert!(selection.refresh_item(resolved.clone(), Some(&catalog), true));
        assert!(selection.scope_base());
    }
}

#[test]
fn disabling_key_mods_starts_unchecked_and_bulk_selection_skips_unmatched() {
    for text in [ITEM.to_owned(), ITEM.replace("Rare", "Magic")] {
        let (mut model, _) = ready_model();
        model.settings.auto_select_key_mods = false;
        assert_eq!(model.parse_clipboard(text, None, false), ClipboardLoad::New);
        let item = model.item.as_mut().unwrap();
        assert_eq!(item.mods, [false, false]);
        assert_ne!(item.pseudos, [] as [bool; 0]);
        assert!(item.pseudos.iter().all(|selected| !selected));
        item.item.modifiers[1].stat_id = None;
        item.show_hidden_mods = true;
        assert!(!item.all_filters_selected());
        item.set_all_filters(true);
        assert!(item.all_filters_selected());
        assert_eq!(item.mods, [true, false]);
        assert!(item.pseudos.iter().all(|selected| *selected));
        item.mods[0] = false;
        assert!(!item.all_filters_selected());
        item.set_all_filters(true);
        assert!(item.all_filters_selected());
        item.set_all_filters(false);
        assert!(!item.all_filters_selected());
        assert_eq!(item.query().stats, []);
    }
}

#[test]
fn item_level_edit_enables_minimum_and_retains_text_when_disabled() {
    let filter = MinimumFilter::ItemLevel;
    let mut item =
        parse_item_text(ITEM, &Catalog::builtin_seed(), Some(GameVersion::Poe1)).unwrap();
    item.item_level = Some(85);
    let mut selection = ItemSelection::new(item.clone(), None);
    assert_eq!(selection.minimum_text(filter), Some("85"));
    assert_eq!(selection.query().min_item_level, None);
    assert!(selection.edit_minimum(filter, "84"));
    assert_eq!(selection.query().min_item_level, Some(84));
    selection.set_minimum_enabled(filter, false);
    assert_eq!(selection.query().min_item_level, None);
    assert_eq!(selection.minimum_text(filter), Some("84"));
    selection.set_minimum_enabled(filter, true);
    assert_eq!(selection.query().min_item_level, Some(84));
    for invalid in ["8x", "84.5", "-84", "4294967296"] {
        assert!(!selection.edit_minimum(filter, invalid));
        assert!(selection.has_uncommitted_minimum());
        assert_eq!(selection.query().min_item_level, Some(84));
    }
    assert!(selection.edit_minimum(filter, ""));
    assert!(!selection.has_uncommitted_minimum());
    assert_eq!(selection.query().min_item_level, None);
    selection.set_minimum_enabled(filter, true);
    assert_eq!(selection.query().min_item_level, Some(85));
    item.item_level = None;
    let mut selection = ItemSelection::new(item, None);
    assert_eq!(selection.minimum_text(filter), Some(""));
    assert!(selection.edit_minimum(filter, "84"));
    assert_eq!(selection.query().min_item_level, Some(84));
}

#[test]
fn memory_strands_edit_updates_poe1_payload() {
    let filter = MinimumFilter::MemoryStrands;
    let catalog = Catalog::builtin_seed();
    let mut item = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert_eq!(
        ItemSelection::new(item.clone(), None).minimum_text(filter),
        None
    );
    item.memory_strands = Some(78);

    let mut selection = ItemSelection::new(item.clone(), None);
    assert_eq!(selection.minimum_text(filter), Some("78"));
    assert_eq!(selection.query().min_memory_strands, None);
    assert!(selection.edit_minimum(filter, "56"));
    assert_eq!(selection.query().min_memory_strands, Some(56));
    selection.set_minimum_enabled(filter, false);
    assert_eq!(selection.query().min_memory_strands, None);
    assert_eq!(selection.minimum_text(filter), Some("56"));
    selection.set_minimum_enabled(filter, true);
    assert_eq!(selection.query().min_memory_strands, Some(56));
    assert!(!selection.edit_minimum(filter, "-1"));
    assert!(selection.has_uncommitted_minimum());
    assert!(selection.edit_minimum(filter, "56"));
    assert!(!selection.has_uncommitted_minimum());

    let payload = selection.query().to_official_payload(&catalog);
    assert_eq!(
        payload["query"]["filters"]["misc_filters"]["filters"]["memory_level"]["min"],
        56
    );

    item.game = GameVersion::Poe2;
    let mut selection = ItemSelection::new(item, None);
    assert_eq!(selection.minimum_text(filter), None);
    assert!(!selection.edit_minimum(filter, "56"));
    assert_eq!(selection.query().min_memory_strands, None);
}

#[test]
fn unidentified_tier_is_enabled_and_editable_for_poe1_items() {
    let filter = MinimumFilter::UnidentifiedTier;
    let catalog = Catalog::builtin_seed();
    let text = "Rarity: Rare\nStorm Coil\nRuby Ring\n--------\nUnidentified (Tier: 3)";
    let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
    let mut selection = ItemSelection::new(item, Some(&catalog));
    assert_eq!(selection.minimum_text(filter), Some("3"));
    assert_eq!(selection.query().unidentified_tier, Some(3));
    assert!(selection.edit_minimum(filter, "04"));
    for invalid in ["0", "-1", "4.5", "５", "4294967296"] {
        assert!(!selection.edit_minimum(filter, invalid));
        assert!(selection.has_uncommitted_minimum());
        assert_eq!(selection.query().unidentified_tier, Some(4));
    }
    assert!(selection.edit_minimum(filter, "04"));
    assert!(!selection.has_uncommitted_minimum());
    assert_eq!(selection.item.unidentified_tier, Some(3));
    let payload = selection.query().to_official_payload(&catalog);
    let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
    assert_eq!(misc["identified"]["option"], "false");
    assert_eq!(
        misc["unidentified_tier"],
        serde_json::json!({"min":4,"max":4})
    );

    selection.set_minimum_enabled(filter, false);
    let value = serde_json::to_value(selection.snapshot()).unwrap();
    let snapshot = serde_json::from_value(value).unwrap();
    let mut restored = ItemSelection::from_snapshot(snapshot, Some(&catalog));
    assert_eq!(restored.query().unidentified_tier, None);
    assert_eq!(restored.minimum_text(filter), Some("04"));
    let payload = restored.query().to_official_payload(&catalog);
    let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
    assert!(misc.get("identified").is_none());
    assert!(misc.get("unidentified_tier").is_none());
    restored.set_minimum_enabled(filter, true);
    assert_eq!(restored.query().unidentified_tier, Some(4));
}

#[test]
fn poe2_unidentified_tier_can_be_edited_restored_and_disabled() {
    let catalog = Catalog::default();
    let filter = MinimumFilter::UnidentifiedTier;
    let text = "アイテムクラス: 弓\nレアリティ: マジック\nウォーボウ\n--------\n未鑑定 (ティア2)";
    let item = parse_item_text(text, &catalog, Some(GameVersion::Poe2)).unwrap();
    assert!(item.flags.unidentified);
    assert_eq!(item.modifiers.len(), 0);
    let mut selection = ItemSelection::new(item, Some(&catalog));
    assert_eq!(selection.minimum_text(filter), Some("2"));
    assert_eq!(selection.query().unidentified_tier, Some(2));
    assert!(selection.edit_minimum(filter, "3"));
    let mut restored = ItemSelection::from_snapshot(selection.snapshot(), Some(&catalog));
    let payload = restored.query().to_official_payload(&catalog);
    let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
    assert_eq!(misc["identified"]["option"], "false");
    assert_eq!(
        misc["unidentified_tier"],
        serde_json::json!({"min":3,"max":3})
    );
    restored.set_minimum_enabled(filter, false);
    assert_eq!(restored.query().unidentified_tier, None);
}

#[test]
fn corruption_choices_are_item_filters_and_survive_appraisal_restore() {
    use faustx_core::CorruptedFilter::{Any, No, Yes};

    let catalog = Catalog::builtin_seed();
    for (state, twice) in [("Corrupted", false), ("Twice Corrupted", true)] {
        let text = format!("Rarity: Normal\nRuby Ring\n--------\n{state}");
        let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe1)).unwrap();
        let mut selection = ItemSelection::new(item, Some(&catalog));
        assert_eq!(selection.item.flags.twice_corrupted, twice);
        assert_eq!(selection.query().corrupted, Any);
        selection.set_corruption_filter((Yes, Some(twice)));
        let mut restored = ItemSelection::from_snapshot(selection.snapshot(), Some(&catalog));
        let payload = restored.query().to_official_payload(&catalog);
        let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
        assert_eq!(misc["corrupted"]["option"], "true");
        assert_eq!(misc["twice_corrupted"]["option"], twice.to_string());
        restored.set_corruption_filter((No, None));
        let payload = restored.query().to_official_payload(&catalog);
        let misc = &payload["query"]["filters"]["misc_filters"]["filters"];
        assert_eq!(misc["corrupted"]["option"], "false");
        assert!(misc.get("twice_corrupted").is_none());
    }
}

#[test]
fn gem_and_equipment_quality_minimums_start_with_expected_selection() {
    let catalog = Catalog::default();
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        let item = parse_item_text("Item Class: Skill Gems\nRarity: Gem\nFireball\n--------\nLevel: 20 (Max)\nQuality: +20%", &catalog, Some(game)).unwrap();
        let mut selection = ItemSelection::new(item, None);
        assert_eq!(selection.minimum_text(MinimumFilter::GemLevel), Some("20"));
        assert_eq!(selection.query().min_gem_level, Some(20));
        assert_eq!(selection.query().min_quality, Some(20));
        selection.set_minimum_enabled(MinimumFilter::GemLevel, false);
        assert_eq!(selection.query().min_gem_level, None);
        assert!(selection.edit_minimum(MinimumFilter::GemLevel, "19"));
        assert_eq!(selection.query().min_gem_level, Some(19));
        assert!(selection.edit_minimum(MinimumFilter::Quality, "0"));
        assert_eq!(selection.query().min_quality, Some(0));
        let item = parse_item_text(
            "Item Class: Skill Gems\nRarity: Gem\nFireball\n--------\nLevel: 20",
            &catalog,
            Some(game),
        )
        .unwrap();
        let selection = ItemSelection::new(item, None);
        assert_eq!(selection.minimum_text(MinimumFilter::Quality), Some(""));
        assert_eq!(selection.query().min_quality, None);
        let item = parse_item_text(
            "Item Class: Bows\nRarity: Normal\nBow\n--------\nQuality: +20%",
            &catalog,
            Some(game),
        )
        .unwrap();
        let mut selection = ItemSelection::new(item, None);
        assert_eq!(selection.minimum_text(MinimumFilter::GemLevel), None);
        assert_eq!(selection.minimum_text(MinimumFilter::Quality), Some("20"));
        assert_eq!(selection.query().min_quality, None);
        selection.set_minimum_enabled(MinimumFilter::Quality, true);
        assert_eq!(selection.query().min_quality, Some(20));
    }
}

#[test]
fn poe1_accessories_without_quality_default_to_not_catalysed() {
    let catalog = Catalog::default();
    for (en, ja) in [
        ("Rings", "指輪"),
        ("Amulets", "アミュレット"),
        ("Belts", "ベルト"),
        ("Wands", "ワンド"),
    ] {
        for (text, quality_label) in [
            (
                format!("Item Class: {en}\nRarity: Rare\nStorm Coil\nBase"),
                "Quality (Attribute Modifiers)",
            ),
            (
                format!("アイテムクラス: {ja}\nレアリティ: ユニーク\n嵐の輪\nベース"),
                "品質（能力値モッド）",
            ),
        ] {
            for game in [GameVersion::Poe1, GameVersion::Poe2] {
                for quality in [None, Some(0), Some(20)] {
                    let text = quality.map_or_else(
                        || text.clone(),
                        |value| format!("{text}\n--------\n{quality_label}: +{value}%"),
                    );
                    let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
                    assert_eq!(item.quality, quality, "{text}");
                    let expected = game == GameVersion::Poe1 && quality.is_none() && en != "Wands";
                    let selection = ItemSelection::new(item, None);
                    assert_eq!(selection.options.not_catalysed, expected, "{text}");
                    let payload = selection.query().to_official_payload(&catalog);
                    let filters = &payload["query"]["filters"];
                    assert_eq!(
                        filters["misc_filters"]["filters"].get("quality"),
                        expected.then(|| serde_json::json!({"max": 0})).as_ref(),
                        "{text}"
                    );
                    assert!(filters["type_filters"]["filters"].get("quality").is_none());
                }
            }
        }
    }
}

#[test]
fn not_catalysed_toggle_researches_and_saves_and_old_appraisals_restore_off() {
    use faustx_core::SavedAppraisal;
    use serde_json::{json, to_value};

    let (mut model, jobs) = ready_model();
    assert_eq!(
        model.parse_clipboard(ITEM.into(), Some(GameVersion::Poe1), false),
        ClipboardLoad::New
    );
    let initial = model.item.as_ref().unwrap().snapshot();
    let mut saved = to_value(&initial).unwrap();
    assert_eq!(saved["options"]["not_catalysed"], true);
    let restored =
        ItemSelection::from_snapshot(serde_json::from_value(saved.clone()).unwrap(), None);
    assert!(restored.query().not_catalysed);
    saved["options"]
        .as_object_mut()
        .unwrap()
        .remove("not_catalysed");
    let legacy: SavedAppraisal = serde_json::from_value(saved).unwrap();
    assert!(
        !ItemSelection::from_snapshot(legacy, None)
            .query()
            .not_catalysed
    );

    model.update_trade_filters(|item| item.options.not_catalysed = false);
    assert!(model.can_hover_search(false, false));
    model.search_prices();
    let Job::Prices(search, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected a price search");
    };
    assert!(!search.query.not_catalysed);
    let payload = search.query.to_official_payload(&Catalog::default());
    assert!(
        payload["query"]["filters"]["misc_filters"]["filters"]
            .get("quality")
            .is_none()
    );
    assert!(
        to_value(&search.query)
            .unwrap()
            .get("not_catalysed")
            .is_none()
    );
    model.receive(crate::worker::Event::Complete(Err(
        crate::worker::JobError::Detail("fixture".into()),
    )));

    model.update_trade_filters(|item| item.options.not_catalysed = true);
    model.save_prices();
    let Job::Saved(crate::worker::SavedAction::Add(search, _)) = jobs.try_recv().unwrap() else {
        unreachable!("expected a save job");
    };
    assert!(search.query.not_catalysed);
    assert_eq!(
        to_value(search.appraisal).unwrap()["options"]["not_catalysed"],
        json!(true)
    );
}

#[test]
fn socket_minimum_edits_apply() {
    let catalog = Catalog::builtin_seed();
    for (game, property, cases) in [
        (
            GameVersion::Poe1,
            "Sockets: W-W-W-W-W W",
            &[
                (MinimumFilter::Sockets, "6", 5),
                (MinimumFilter::Links, "5", 4),
            ][..],
        ),
        (
            GameVersion::Poe2,
            "Rune Sockets: S S",
            &[(MinimumFilter::RuneSockets, "2", 1)][..],
        ),
    ] {
        let text = format!("Item Class: Bows\nRarity: Normal\nBow\n--------\n{property}");
        let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
        let mut selection = ItemSelection::new(item.clone(), Some(&catalog));
        for &(filter, initial, edited) in cases {
            let query_minimum = |selection: &ItemSelection| {
                let filters = selection.query().equipment;
                match filter {
                    MinimumFilter::Sockets => filters.min_sockets,
                    MinimumFilter::Links => filters.min_links,
                    MinimumFilter::RuneSockets => filters.min_rune_sockets,
                    MinimumFilter::ItemLevel
                    | MinimumFilter::GemLevel
                    | MinimumFilter::Quality
                    | MinimumFilter::MemoryStrands
                    | MinimumFilter::EmptyPrefixes
                    | MinimumFilter::UnidentifiedTier
                    | MinimumFilter::AreaLevel
                    | MinimumFilter::StoredExperience
                    | MinimumFilter::EmptySuffixes => unreachable!(),
                }
            };
            assert_eq!(selection.minimum_text(filter), Some(initial));
            assert_eq!(query_minimum(&selection), None);
            selection.set_minimum_enabled(filter, true);
            assert_eq!(query_minimum(&selection), initial.parse().ok());
            assert!(selection.edit_minimum(filter, &edited.to_string()));
            assert_eq!(query_minimum(&selection), Some(edited));
            assert!(!selection.edit_minimum(filter, "2.5"));
            assert!(selection.has_uncommitted_minimum());
            assert_eq!(query_minimum(&selection), Some(edited));
            assert!(selection.edit_minimum(filter, ""));
            assert!(!selection.has_uncommitted_minimum());
            assert_eq!(query_minimum(&selection), None);
        }
    }
}

#[test]
fn equipment_bounds_are_retained_when_deselected() {
    let catalog = Catalog::builtin_seed();
    let item = parse_item_text(
            "Item Class: Bows\nRarity: Rare\nStorm Volley\nBow\n--------\nPhysical Damage: 100-200\nAttacks per Second: 2\n--------\n{ Prefix Modifier \"Tyrannical\" (Tier: 1) }\n100% increased Physical Damage",
            &catalog,
            Some(GameVersion::Poe1),
        ).unwrap();
    let mut selection = ItemSelection::new(item, Some(&catalog));
    selection.select_key_mods(Some(&catalog));
    let total = ModRow::Equipment(0);
    let physical = ModRow::Equipment(1);
    assert_eq!(selection.hidden_reason(physical), None);
    assert!(selection.is_row_visible(physical));
    assert_eq!(
        selection.hidden_reason(ModRow::Modifier(0)),
        Some(HiddenModReason::ReflectedInEquipment)
    );
    assert_eq!(
        selection
            .rows()
            .filter(|&row| selection.row_selected(row))
            .collect::<Vec<_>>(),
        [total]
    );
    selection.set_all_filters(true);
    assert!(selection.all_filters_selected());
    let query = selection.query();
    assert_eq!(query.equipment.dps.min, Some(270.0));
    assert_eq!(query.equipment.aps.min, Some(1.8));
    assert_eq!(query.equipment.pdps.min, Some(270.0));
    selection.set_all_filters(false);
    assert!(!selection.row_selected(total));
    assert!(!selection.edit_bounds(total, "310", "300"));
    assert!(selection.edit_bounds(total, "260.5", "340"));
    assert!(selection.row_selected(total));
    let bounds = RangeFilter {
        min: Some(260.5),
        max: Some(340.0),
    };
    assert_eq!(selection.query().equipment.dps, bounds);
    selection.set_row_selected(physical, true);
    selection.set_row_selected(total, false);
    assert!(selection.query().equipment.dps.is_empty());
    selection.set_row_selected(total, true);
    assert_eq!(selection.query().equipment.dps, bounds);
}

#[test]
fn physical_wands_show_both_dps_rows_but_only_auto_select_total() {
    use faustx_core::{Locale, SavedEquipmentMetric};

    let catalog = Catalog::default();
    for (locale, text, label) in [
        (
            Locale::En,
            "Item Class: Wands\nRarity: Rare\nStorm Needle\nWand\n--------\nPhysical Damage: 100-200\nAttacks per Second: 2",
            "Physical DPS",
        ),
        (
            Locale::Ja,
            "アイテムクラス: ワンド\nレアリティ: レア\n嵐の針\nワンド\n--------\n物理ダメージ: 100-200\n秒間アタック回数: 2",
            "物理 DPS",
        ),
    ] {
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert_eq!(item.category.as_deref(), Some("weapon.wand"));
        let mut selection = ItemSelection::new(item, None);
        selection.select_key_mods(None);
        let (index, physical) = selection
            .equipment
            .iter()
            .enumerate()
            .find(|(_, row)| row.metric == SavedEquipmentMetric::Pdps)
            .unwrap();
        let row = ModRow::Equipment(index);
        assert_eq!(physical.label(locale), label);
        assert_eq!(physical.hidden, None);
        assert!(selection.is_row_visible(row));
        let query = selection.query();
        assert_eq!(query.equipment.dps.min, Some(270.0));
        assert!(query.equipment.pdps.is_empty());
        selection.set_row_selected(row, true);
        assert_eq!(selection.query().equipment.pdps.min, Some(270.0));
    }
}

#[test]
fn direct_bound_edits_apply_to_each_row_and_empty_text_clears_overrides() {
    let (mut model, _) = ready_model();
    assert_eq!(
        model.parse_clipboard(ITEM.to_owned(), None, false),
        ClipboardLoad::New
    );
    let selection = model.item.as_mut().unwrap();
    let first = ModRow::Modifier(0);
    let second = ModRow::Modifier(1);
    let pseudo = ModRow::Pseudo(0);
    assert!(selection.edit_bounds(first, " 70 ", ""));
    assert!(selection.edit_bounds(first, " 70 ", "90"));
    assert!(selection.edit_bounds(second, "14", ""));
    assert!(selection.edit_bounds(pseudo, "", "120"));
    assert!(!selection.edit_bounds(first, "100", "90"));
    assert!(!selection.edit_bounds(first, "70", "NaN"));
    assert!(!selection.edit_bounds(first, "-", "90"));
    assert_eq!(
        selection.bounds(first),
        ModBounds {
            min: Some(70.),
            max: Some(90.)
        }
    );
    assert_eq!(
        selection.bounds(second),
        ModBounds {
            min: Some(14.),
            max: None
        }
    );
    assert_eq!(
        selection.bounds(pseudo),
        ModBounds {
            min: None,
            max: Some(120.)
        }
    );
    assert!(selection.edit_bounds(first, "100", "125"));
    assert!(selection.edit_bounds(first, "", "125"));
    assert_eq!(
        selection.bounds(first),
        ModBounds {
            min: None,
            max: Some(125.)
        }
    );
    assert!(selection.edit_bounds(first, "", " "));
    assert_eq!(selection.bounds(first), ModBounds::default());
    assert!(
        selection
            .query()
            .stats
            .iter()
            .any(|stat| stat.min == Some(86.) && stat.max.is_none())
    );
}

#[test]
fn unchecking_mods_keeps_nonunique_scope_and_other_filters() {
    let (mut model, jobs) = ready_model();
    let text = format!("{ITEM}\n--------\nShaper Item\nElder Item");
    assert_eq!(model.parse_clipboard(text, None, false), ClipboardLoad::New);
    let catalog = Catalog::builtin_seed();
    let selection = model.item.as_mut().unwrap();
    let bounds = ModBounds {
        min: Some(70.0),
        max: Some(90.0),
    };
    assert!(selection.set_bounds(ModRow::Modifier(0), bounds));
    selection.pseudos[0] = true;
    selection.options.min_item_level = Some(84);
    selection.influences[1] = true;
    selection.set_scope_base(true);
    let finished = selection.query();
    assert_eq!(
        finished.to_official_payload(&catalog)["query"]["type"],
        "Two-Stone Ring"
    );
    assert_eq!(finished.influences, [faustx_core::Influence::Elder]);
    assert_eq!(finished.stats.len(), 2);

    selection.set_all_filters(false);
    selection.set_scope_base(false);
    selection.price_currency = Some("divine".into());
    model.search_prices();
    let Job::Prices(search, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected a price search");
    };
    assert_eq!(search.query.stats, []);
    assert_eq!(search.query.rarity, Some(TradeRarity::NonUnique));
    assert_eq!(search.query.min_item_level, Some(84));
    assert_eq!(search.query.influences, [faustx_core::Influence::Elder]);
    let payload = search.query.to_official_payload(&catalog);
    assert!(payload["query"].get("type").is_none());
    assert_eq!(
        payload["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
        "accessory.ring"
    );
    assert_eq!(
        payload["query"]["filters"]["trade_filters"]["filters"]["price"]["option"],
        "divine"
    );

    let selection = model.item.as_mut().unwrap();
    selection.set_row_selected(ModRow::Modifier(0), true);
    selection.set_row_selected(ModRow::Pseudo(0), true);
    assert_eq!(selection.bounds(ModRow::Modifier(0)), bounds);
    assert_eq!(selection.query().stats, finished.stats);
}

#[test]
fn unchecking_mods_preserves_the_unique_name_and_rarity() {
    let catalog = Catalog::builtin_seed();
    let item = parse_item_text(
        "アイテムクラス: ベルト\nレアリティ：ユニーク\nヘッドハンター\n革のベルト",
        &catalog,
        Some(GameVersion::Poe1),
    )
    .unwrap();
    let mut selection = ItemSelection::new(item, Some(&catalog));
    selection.set_all_filters(false);
    let query = selection.query();
    assert_eq!(query.stats, []);
    assert_eq!(query.rarity, Some(TradeRarity::Unique));
    let payload = query.to_official_payload(&catalog);
    assert_eq!(payload["query"]["name"], "Headhunter");
    assert_eq!(
        payload["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
        "unique"
    );
}

#[test]
fn restores_the_primary_dual_currency_for_the_copied_items_game() {
    let (mut model, _) = ready_model();
    let catalog = Catalog::builtin_seed();
    for (game, saved, restored) in [
        (GameVersion::Poe1, "exalted_divine", "chaos_divine"),
        (GameVersion::Poe2, "chaos_divine", "exalted_divine"),
        (GameVersion::Poe1, "chaos_divine", "chaos_divine"),
        (GameVersion::Poe2, "exalted_divine", "exalted_divine"),
    ] {
        model.settings.saved_price_currency = Some(saved.into());
        model.set_item(Some(parse_item_text(ITEM, &catalog, Some(game)).unwrap()));
        let selection = model.item.as_ref().unwrap();
        assert_eq!(selection.price_currency.as_deref(), Some(restored));
        assert_eq!(
            selection.query().to_official_payload(&catalog)["query"]["filters"]["trade_filters"]["filters"]
                ["price"]["option"],
            restored
        );
    }
}

#[test]
fn price_range_blocks_invalid_searches_and_resets_for_new_items() {
    let (mut model, jobs) = ready_model();
    assert_eq!(
        model.parse_clipboard(ITEM.into(), None, false),
        ClipboardLoad::New
    );
    model.update_trade_filters(|item| {
        item.price_currency = Some("divine".into());
        assert!(item.edit_price_range("0", "5.5"));
    });
    for (min, max) in [
        ("-1", "5"),
        ("1", "-2"),
        ("7", "5"),
        ("NaN", ""),
        ("", "inf"),
        ("未確定", ""),
    ] {
        assert!(!model.item.as_mut().unwrap().edit_price_range(min, max));
        model.search_prices();
        assert!(matches!(jobs.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
    let item = model.item.as_mut().unwrap();
    assert!(item.edit_price_range("", "5.5"));
    assert_eq!(
        item.query().price_range,
        RangeFilter {
            min: None,
            max: Some(5.5)
        }
    );
    assert!(item.edit_price_range("0", "5.5"));
    model.search_prices();
    let Job::Prices(search, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected a price search");
    };
    assert_eq!(
        search.query.price_range,
        RangeFilter {
            min: Some(0.0),
            max: Some(5.5)
        }
    );
    assert_eq!(
        model.parse_clipboard(ITEM.replace("Storm Coil", "Storm Eye"), None, false),
        ClipboardLoad::New
    );
    let item = model.item.as_ref().unwrap();
    assert_eq!(item.price_range_texts, ["", ""]);
    assert!(!item.invalid_price_range());
    assert!(item.query().price_range.is_empty());
    assert_eq!(item.price_currency.as_deref(), Some("divine"));
}

#[test]
fn fractured_state_defaults_to_the_item_and_can_be_changed() {
    let catalog = Catalog::builtin_seed();
    let item = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert_eq!(
        ItemSelection::new(item.clone(), None).query().fractured,
        FracturedFilter::Any
    );
    let mut item = item;
    item.flags.fractured = true;
    let mut selection = ItemSelection::new(item, None);
    assert_eq!(selection.query().fractured, FracturedFilter::Yes);
    for value in [
        FracturedFilter::No,
        FracturedFilter::Any,
        FracturedFilter::Yes,
    ] {
        selection.options.fractured = value;
        assert_eq!(selection.query().fractured, value);
    }
}

#[test]
fn poe2_unfractured_equipment_defaults_to_no_and_can_be_changed() {
    let catalog = Catalog::builtin_seed();
    let item = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe2)).unwrap();
    for (rarity, expected) in [
        (ItemRarity::Normal, FracturedFilter::No),
        (ItemRarity::Magic, FracturedFilter::No),
        (ItemRarity::Rare, FracturedFilter::No),
        (ItemRarity::Unique, FracturedFilter::Any),
    ] {
        let mut item = item.clone();
        item.rarity = rarity;
        let mut selection = ItemSelection::new(item, None);
        assert_eq!(selection.query().fractured, expected);
        selection.options.fractured = FracturedFilter::Any;
        assert_eq!(selection.query().fractured, FracturedFilter::Any);
        selection.options.fractured = FracturedFilter::Yes;
        assert_eq!(selection.query().fractured, FracturedFilter::Yes);
    }
}

#[test]
fn poe2_unique_defaults_follow_sanctified_and_mutation_clipboard_states() {
    let catalog = Catalog::default();
    for (mods, sanctified, mutated) in [
        (
            "{ Vaal Unique Modifier }\n+5 to maximum Life\n--------\nSanctified",
            SanctifiedFilter::Yes,
            Some(true),
        ),
        (
            "{ Unique Modifier }\n+5 to maximum Life",
            SanctifiedFilter::Any,
            Some(false),
        ),
        ("+5 to maximum Life", SanctifiedFilter::Any, None),
    ] {
        let text =
            format!("Item Class: Rings\nRarity: Unique\nExample\nRuby Ring\n--------\n{mods}");
        let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe2)).unwrap();
        let selection = ItemSelection::new(item, None);
        let query = selection.query();
        assert_eq!(query.sanctified, sanctified);
        assert_eq!(query.mutated, mutated);
    }
}

#[test]
fn empty_affix_minimums_are_optional_for_magic_and_rare_items() {
    let catalog = Catalog::builtin_seed();
    let mut item = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe1)).unwrap();
    for rarity in [ItemRarity::Normal, ItemRarity::Magic, ItemRarity::Rare] {
        item.rarity = rarity;
        let mut selection = ItemSelection::new(item.clone(), None);
        let available = matches!(rarity, ItemRarity::Magic | ItemRarity::Rare);
        for filter in [MinimumFilter::EmptyPrefixes, MinimumFilter::EmptySuffixes] {
            assert_eq!(selection.minimum_text(filter), available.then_some("1"));
            assert_eq!(filter.minimum(&selection.options), None);
        }
        if !available {
            continue;
        }
        selection.set_minimum_enabled(MinimumFilter::EmptyPrefixes, true);
        selection.set_minimum_enabled(MinimumFilter::EmptySuffixes, true);
        let query = selection.query();
        assert_eq!(query.min_empty_prefixes, Some(1));
        assert_eq!(query.min_empty_suffixes, Some(1));
        selection.set_minimum_enabled(MinimumFilter::EmptyPrefixes, false);
        selection.set_minimum_enabled(MinimumFilter::EmptySuffixes, false);
        let query = selection.query();
        assert_eq!(query.min_empty_prefixes, None);
        assert_eq!(query.min_empty_suffixes, None);
    }
}

#[test]
fn listing_filters_persist_across_items_and_restarts() -> std::io::Result<()> {
    use faustx_core::{CorruptedFilter, TradeStatus};

    let directory = crate::settings::tests::TestDirectory::new()?;
    let (mut model, _) = ready_model();
    model.data_dir = Some(directory.0.clone());
    assert_eq!(
        model.parse_clipboard(ITEM.into(), None, false),
        ClipboardLoad::New
    );
    model.update_trade_filters(|item| {
        item.options.status = TradeStatus::Instant;
        item.options.corrupted = CorruptedFilter::No;
        item.options.min_item_level = Some(84);
        item.price_currency = Some("exalted".into());
        item.margin = 15;
    });
    model.persist_settings();
    assert_eq!(
        model.parse_clipboard(ITEM.replace("Storm Coil", "Storm Eye"), None, false),
        ClipboardLoad::New
    );
    let selection = model.item.unwrap();
    assert_eq!(selection.options.min_item_level, None);
    assert_eq!(selection.options.corrupted, CorruptedFilter::Any);
    let mut restored = Model::new(None, Some(directory.0.clone()));
    restored.set_item(Some(selection.item.clone()));
    let item = restored.item.as_ref().unwrap();
    assert_eq!(item.options.status, TradeStatus::Instant);
    assert_eq!(item.options.corrupted, CorruptedFilter::Any);
    assert_eq!(item.price_currency.as_deref(), Some("exalted"));
    assert_eq!(item.margin, 15);
    Ok(())
}
