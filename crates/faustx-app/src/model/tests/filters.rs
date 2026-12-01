use std::sync::mpsc;

use faustx_core::{
    FracturedFilter, GameVersion, ItemRarity, QueryOptions, RangeFilter, parse_item_text,
};
use faustx_data::Catalog;

use super::{ITEM, ready_model};
use crate::{
    model::{
        AppraisalPreset, ClipboardLoad, HiddenModReason, ItemSelection, MinimumFilter, ModBounds,
        ModRow, Model,
    },
    worker::Job,
};

#[test]
fn disabling_key_mods_starts_unchecked_and_bulk_selection_skips_unmatched() {
    for text in [ITEM.to_owned(), ITEM.replace("Rare", "Magic")] {
        let (mut model, _) = ready_model();
        model.settings.auto_select_key_mods = false;
        assert_eq!(model.parse_clipboard(text, None, false), ClipboardLoad::New);
        let item = model.item.as_mut().unwrap();
        assert_eq!(item.mods, [false, false]);
        assert!(!item.pseudos.is_empty());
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
        assert!(item.query().stats.is_empty());
    }
}

#[test]
fn item_level_edit_enables_minimum_and_retains_text_when_disabled() {
    let filter = MinimumFilter::ItemLevel;
    let mut item =
        parse_item_text(ITEM, &Catalog::builtin_seed(), Some(GameVersion::Poe1)).unwrap();
    item.item_level = Some(85);
    for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
        let mut selection = ItemSelection::new(item.clone(), None);
        selection.preset = preset;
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
    }
    item.item_level = None;
    let mut selection = ItemSelection::new(item, None);
    assert_eq!(selection.minimum_text(filter), Some(""));
    assert!(selection.edit_minimum(filter, "84"));
    assert_eq!(selection.query().min_item_level, Some(84));
}

#[test]
fn memory_strands_edit_updates_poe1_payload_for_both_presets() {
    let filter = MinimumFilter::MemoryStrands;
    let catalog = Catalog::builtin_seed();
    let mut item = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert_eq!(
        ItemSelection::new(item.clone(), None).minimum_text(filter),
        None
    );
    item.memory_strands = Some(78);

    for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
        let mut selection = ItemSelection::new(item.clone(), None);
        selection.preset = preset;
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
    }

    item.game = GameVersion::Poe2;
    let mut selection = ItemSelection::new(item, None);
    assert_eq!(selection.minimum_text(filter), None);
    assert!(!selection.edit_minimum(filter, "56"));
    assert_eq!(selection.query().min_memory_strands, None);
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
fn socket_minimum_edits_apply_in_both_presets() {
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
        for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
            let mut selection = ItemSelection::new(item.clone(), Some(&catalog));
            selection.preset = preset;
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
}

#[test]
fn equipment_bounds_auto_select_and_pause_in_base_preset() {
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
    assert_eq!(
        selection.hidden_reason(physical),
        Some(HiddenModReason::RedundantMetric)
    );
    assert!(!selection.is_row_visible(physical));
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
    assert!(query.equipment.pdps.is_empty());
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
    selection.show_hidden_mods = true;
    selection.set_row_selected(physical, true);
    selection.show_hidden_mods = false;
    assert!(selection.is_row_visible(physical));
    selection.preset = AppraisalPreset::BaseItem;
    assert!(selection.query().equipment.dps.is_empty());
    selection.preset = AppraisalPreset::Finished;
    assert_eq!(selection.query().equipment.dps, bounds);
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
fn appraisal_presets_preserve_mod_bounds_and_apply_scope_and_influence() {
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
    let finished = selection.query();
    assert_eq!(
        finished.to_official_payload(&catalog)["query"]["type"],
        "Two-Stone Ring"
    );
    assert_eq!(finished.influences, [faustx_core::Influence::Elder]);
    assert_eq!(finished.stats.len(), 2);

    selection.preset = AppraisalPreset::BaseItem;
    selection.scope_base = false;
    selection.price_currency = Some("divine".into());
    model.search_prices();
    let Job::Prices(search, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected a price search");
    };
    assert!(search.query.stats.is_empty());
    assert!(search.query.rarity.is_none());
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
    selection.preset = AppraisalPreset::Finished;
    assert_eq!(selection.bounds(ModRow::Modifier(0)), bounds);
    assert_eq!(selection.query().stats, finished.stats);
}

#[test]
fn base_item_preset_uses_english_base_instead_of_the_unique_name() {
    let catalog = Catalog::builtin_seed();
    let item = parse_item_text(
        "アイテムクラス: ベルト\nレアリティ：ユニーク\nヘッドハンター\n革のベルト",
        &catalog,
        Some(GameVersion::Poe1),
    )
    .unwrap();
    let mut selection = ItemSelection::new(item, Some(&catalog));
    assert_eq!(
        selection.query().to_official_payload(&catalog)["query"]["name"],
        "Headhunter"
    );
    selection.preset = AppraisalPreset::BaseItem;
    let query = selection.query().to_official_payload(&catalog);
    assert_eq!(query["query"]["type"], "Leather Belt");
    assert!(query["query"].get("name").is_none());
    assert!(
        query["query"]["filters"]["type_filters"]["filters"]
            .get("rarity")
            .is_none()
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
    assert!(model.settings.remember_trade_filters);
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
fn fractured_state_defaults_to_the_item_and_can_be_changed_in_either_preset() {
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
    for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
        selection.preset = preset;
        for value in [
            FracturedFilter::No,
            FracturedFilter::Any,
            FracturedFilter::Yes,
        ] {
            selection.options.fractured = value;
            assert_eq!(selection.query().fractured, value);
        }
    }
}

#[test]
fn empty_affix_minimums_are_optional_for_magic_and_rare_items_in_either_preset() {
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
        for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
            selection.preset = preset;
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
}

#[test]
fn listing_filters_persist_across_items_and_restarts_only_when_enabled() -> std::io::Result<()> {
    use faustx_core::{CorruptedFilter, ListedWithin, TradeStatus};

    let directory = crate::settings::tests::TestDirectory::new()?;
    let (mut model, _) = ready_model();
    model.data_dir = Some(directory.0.clone());
    assert_eq!(
        model.parse_clipboard(ITEM.into(), None, false),
        ClipboardLoad::New
    );
    model.update_trade_filters(|item| {
        item.options.status = TradeStatus::Instant;
        item.options.listed_within = ListedWithin::TwoWeeks;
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
    assert_eq!(item.options.listed_within, ListedWithin::TwoWeeks);
    assert_eq!(item.options.corrupted, CorruptedFilter::Any);
    assert_eq!(item.price_currency.as_deref(), Some("exalted"));
    assert_eq!(item.margin, 15);

    restored.remember_trade_filters(false);
    restored.update_trade_filters(|item| item.margin = 20);
    restored.persist_settings();
    let mut disabled = Model::new(None, Some(directory.0.clone()));
    disabled.set_item(Some(selection.item));
    let item = disabled.item.unwrap();
    assert!(!disabled.settings.remember_trade_filters);
    assert_eq!(disabled.settings.saved_mod_margin, 15);
    assert_eq!(item.options, QueryOptions::default());
    assert_eq!(item.price_currency, None);
    assert_eq!(item.margin, 10);
    Ok(())
}
