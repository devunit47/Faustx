use faustx_core::{CoreService, GameVersion, StatKind, parse_item_text};
use faustx_data::Catalog;

use super::{ITEM, ready_model};
use crate::model::{ClipboardLoad, ItemSelection, ModBounds, ModRow, RollRange};

#[test]
fn roll_range_maps_displayed_values_to_clamped_ratios_and_rounded_values() {
    let integer = RollRange {
        min: 5.,
        max: 10.,
        current: 6.,
    };
    assert!((integer.ratio(integer.current) - 0.2).abs() < f64::EPSILON);
    assert!(integer.ratio(1.).abs() < f64::EPSILON);
    assert!((integer.ratio(12.) - 1.).abs() < f64::EPSILON);
    for (ratio, expected) in [(-1., 5.), (0.49, 7.), (0.51, 8.), (1.2, 10.)] {
        assert!((integer.value_at(ratio) - expected).abs() < f64::EPSILON);
    }
    let fractional = RollRange {
        min: -3.5,
        max: -1.,
        current: -2.,
    };
    assert!((fractional.ratio(fractional.current) - 0.6).abs() < f64::EPSILON);
    assert!((fractional.value_at(0.26) - (-2.9)).abs() < f64::EPSILON);
    assert!((fractional.value_at(-0.2) - (-3.5)).abs() < f64::EPSILON);
}

#[test]
fn roll_slider_uses_matched_scalar_mods_with_a_valid_roll_range() {
    let (mut model, _) = ready_model();
    model.load_manual_clipboard(Ok(Some(ITEM.replace("+80", "+80(60-100)"))));
    let selection = model.item.as_mut().unwrap();
    let row = ModRow::Modifier(0);
    assert!(selection.roll_range(row).is_some());
    assert!(selection.roll_range(ModRow::Pseudo(0)).is_none());
    assert!(selection.roll_range(ModRow::Modifier(1)).is_none());
    selection.item.modifiers[0].values.push(1.);
    assert!(selection.roll_range(row).is_none());
    assert!(!selection.set_roll_bound(row, Some(0.5)));
    assert_eq!(selection.item.modifiers[0].values.pop(), Some(1.));
    selection.item.modifiers[0].roll_max = Some(60.);
    assert!(selection.roll_range(row).is_none());
    selection.item.modifiers[0].roll_max = Some(100.);
    selection.item.modifiers[0].stat_id = None;
    selection.item.modifiers[0].ambiguous_stat_ids.clear();
    assert!(selection.roll_range(row).is_none());
}

#[test]
fn roll_slider_updates_selection_and_query_in_the_displayed_direction() {
    let (mut model, jobs) = ready_model();
    model.load_manual_clipboard(Ok(Some(ITEM.replace("+80", "+80(60-100)"))));
    let selection = model.item.as_mut().unwrap();
    let row = ModRow::Modifier(0);
    selection.set_row_selected(row, false);
    selection.set_row_selected(ModRow::Modifier(1), false);
    assert!(selection.set_roll_bound(row, Some(0.75)));
    assert!(selection.row_selected(row));
    assert_eq!(selection.bounds(row).min, Some(90.));
    assert!(!selection.set_roll_bound(row, Some(0.75)));
    let id = selection.item.modifiers[0].stat_id.clone().unwrap();
    let stat = |selection: &ItemSelection| {
        selection
            .query()
            .stats
            .into_iter()
            .find(|stat| stat.stat_id == id)
            .unwrap()
    };
    assert_eq!(stat(selection).min, Some(90.));
    assert!(selection.set_roll_bound(row, None));
    assert_eq!(selection.bounds(row), ModBounds::default());
    assert!(selection.row_selected(row));
    assert_eq!(stat(selection).min, Some(72.));

    selection.item.modifiers[0].negated = true;
    assert!(selection.edit_bounds(row, "", "85.5"));
    assert!(selection.set_roll_bound(row, Some(1.2)));
    assert_eq!(
        selection.bounds(row),
        ModBounds {
            min: Some(85.),
            max: Some(85.5)
        }
    );
    assert!(selection.set_roll_bound(row, Some(0.5)));
    assert_eq!(
        (stat(selection).min, stat(selection).max),
        (Some(-85.5), Some(-80.))
    );
    assert!(selection.set_roll_bound(row, None));
    assert_eq!(selection.bounds(row).max, Some(85.5));
    assert_eq!(
        (stat(selection).min, stat(selection).max),
        (Some(-85.5), None)
    );
    assert!(selection.set_roll_bound(row, Some(0.5)));
    selection.set_row_selected(row, false);
    assert!(selection.set_roll_bound(row, None));
    assert!(!selection.row_selected(row));
    assert!(jobs.try_recv().is_err());
}

#[test]
fn automatic_maximum_can_be_edited_clamped_and_restored() {
    let mut selection = damage_taken_selection();
    let row = ModRow::Modifier(0);
    let range = |selection: &ItemSelection| {
        let query = selection.query();
        let stat = query
            .stats
            .iter()
            .find(|stat| stat.stat_id == "explicit.stat_3853018505")
            .unwrap();
        (stat.min, stat.max)
    };
    assert_eq!(range(&selection), (None, Some(46.2)));
    assert!(selection.edit_bounds(row, "", "44"));
    assert_eq!(range(&selection), (None, Some(44.)));
    assert!(selection.edit_bounds(row, "48", ""));
    assert_eq!(range(&selection), (Some(48.), Some(48.)));
    assert!(selection.edit_bounds(row, "", ""));
    assert_eq!(range(&selection), (None, Some(46.2)));
}

#[test]
fn maximum_roll_slider_edits_and_resets_the_upper_bound() {
    let mut selection = damage_taken_selection();
    let row = ModRow::Modifier(0);
    let range = selection.roll_range(row).unwrap();
    selection.set_row_selected(row, false);
    assert!((selection.roll_search_min(row, range) - 40.).abs() < f64::EPSILON);
    assert!((selection.roll_search_max(row, range) - 46.2).abs() < f64::EPSILON);
    assert!(selection.set_roll_bound(row, Some(0.4)));
    assert!(selection.row_selected(row));
    assert_eq!(selection.bounds(row).min, None);
    assert_eq!(selection.bounds(row).max, Some(44.));

    assert!(selection.edit_bounds(row, "43.5", "44"));
    assert!(!selection.set_roll_bound(row, Some(0.)));
    assert!(selection.set_roll_bound(row, Some(0.7)));
    assert!(selection.set_roll_bound(row, Some(0.)));
    assert_eq!(selection.bounds(row).max, Some(44.));

    // A right click sends no ratio and clears only the active bound.
    assert!(selection.set_roll_bound(row, None));
    assert_eq!(selection.bounds(row).min, Some(43.5));
    assert_eq!(selection.bounds(row).max, None);
    assert!((selection.roll_search_max(row, range) - 46.2).abs() < f64::EPSILON);
}

fn damage_taken_selection() -> ItemSelection {
    use faustx_data::{LocalizedText, StatEntry};

    let catalog = Catalog {
        stats: vec![StatEntry {
            game: GameVersion::Poe1,
            stat_id: "explicit.stat_3853018505".into(),
            template: LocalizedText::new("", "#% increased Physical Damage taken"),
            kind: StatKind::Explicit,
            local_categories: Vec::new(),
        }],
        ..Catalog::default()
    };
    let text = "Item Class: Helmets\nRarity: Unique\nAbyssus\nEzomyte Burgonet\n--------\n42(40-50)% increased Physical Damage taken";
    let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
    let mut selection = ItemSelection::new(item, Some(&catalog));
    selection.set_row_selected(ModRow::Modifier(0), true);
    selection
}

#[test]
fn individual_mod_and_pseudo_bounds_reach_the_trade_query() {
    let (mut model, _) = ready_model();
    assert_eq!(
        model.parse_clipboard(ITEM.to_owned(), None, false),
        ClipboardLoad::New
    );
    let selection = model.item.as_mut().unwrap();
    let id = selection.item.modifiers[0].stat_id.clone().unwrap();
    let pseudo_id = selection.item.pseudos[0].stat_id.clone();
    selection.options.listed_within = faustx_core::ListedWithin::OneWeek;
    assert!(selection.set_bounds(
        ModRow::Modifier(0),
        ModBounds {
            min: Some(70.0),
            max: Some(90.0)
        }
    ));
    assert!(selection.set_bounds(
        ModRow::Pseudo(0),
        ModBounds {
            min: Some(95.0),
            max: Some(120.0)
        }
    ));
    selection.mods[1] = true;
    let query = selection.query();
    assert_eq!(query.listed_within, faustx_core::ListedWithin::OneWeek);
    assert!(query.stats.contains(&faustx_core::StatFilter {
        stat_id: id.clone(),
        alternate_stat_ids: Vec::new(),
        min: Some(88.0),
        max: Some(110.0),
    }));
    assert!(query.stats.contains(&faustx_core::StatFilter {
        stat_id: pseudo_id,
        alternate_stat_ids: Vec::new(),
        min: Some(95.0),
        max: Some(120.0),
    }));
    assert!(!selection.set_bounds(
        ModRow::Modifier(0),
        ModBounds {
            min: Some(100.0),
            max: Some(90.0)
        }
    ));
    assert!(selection.set_bounds(ModRow::Modifier(0), ModBounds::default()));
    assert!(selection.query().stats.contains(&faustx_core::StatFilter {
        stat_id: id,
        alternate_stat_ids: Vec::new(),
        min: Some(90.0),
        max: None,
    }));
}

#[test]
fn duplicate_mods_are_selectable_and_keep_bounds_after_dictionary_refresh() {
    const TEXT: &str = include_str!("../../../../faustx-core/tests/fixtures/abyss_jewel_ja.txt");
    let catalog = Catalog::read_json(
        &include_bytes!("../../../../faustx-core/tests/fixtures/duplicate_mod_catalog.json")[..],
    )
    .unwrap();
    let mut initial = catalog.clone();
    initial
        .stats
        .retain(|stat| stat.stat_id != "explicit.stat_1330109706");
    let text = TEXT.replace(
            "毎秒17(17-20)のエナジーシールドを自動回復する",
            "毎秒17(17-20)のエナジーシールドを自動回復する\n毎秒20(17-20)のエナジーシールドを自動回復する",
        );
    let (mut model, _) = ready_model();
    model.dictionary = Some(CoreService::new(initial).dictionary());
    assert_eq!(
        model.parse_clipboard(text.clone(), Some(GameVersion::Poe1), false),
        ClipboardLoad::New
    );
    let selection = model.item.as_mut().unwrap();
    selection.set_all_filters(true);
    assert!(selection.edit_bounds(ModRow::Modifier(1), "17", "19"));
    assert!(selection.edit_bounds(ModRow::Modifier(2), "18", "20"));
    let refreshed = parse_item_text(&text, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert!(selection.refresh_item(refreshed, Some(&catalog), true));
    assert!(selection.all_filters_selected());
    assert_eq!(selection.bounds(ModRow::Modifier(1)).max, Some(19.0));
    assert!(selection.edit_bounds(ModRow::Modifier(1), "18", "19"));
    assert!(selection.query().stats.contains(&faustx_core::StatFilter {
        stat_id: "explicit.stat_1330109706".into(),
        alternate_stat_ids: vec!["explicit.stat_2561836520".into()],
        min: Some(36.0),
        max: Some(39.0),
    }));
}

#[test]
fn divine_life_flask_rows_are_selectable_and_invert_edited_bounds() {
    const JA: &str =
        include_str!("../../../../faustx-core/tests/fixtures/divine_life_flask_ja.txt");
    const EN: &str =
        include_str!("../../../../faustx-core/tests/fixtures/divine_life_flask_en.txt");
    const RATE: &str = "explicit.stat_173226756";
    let catalog =
        Catalog::read_json(
            &include_bytes!(
                "../../../../faustx-core/tests/fixtures/divine_life_flask_catalog.json"
            )[..],
        )
        .unwrap();
    let (mut model, _) = ready_model();
    model.dictionary = Some(CoreService::new(catalog).dictionary());
    for (text, base) in [(JA, "神々しいライフフラスコ"), (EN, "Divine Life Flask")] {
        assert_eq!(
            model.parse_clipboard(text.into(), Some(GameVersion::Poe1), false),
            ClipboardLoad::New,
        );
        let selection = model.item.as_mut().unwrap();
        assert_eq!(selection.item.base_type, base);
        assert_eq!(selection.selectable_filter_count(), 3);
        selection.set_all_filters(true);
        assert_eq!(selection.mods, [true, true, true]);
        let rate = ModRow::Modifier(1);
        assert!(selection.item.modifiers[1].negated);
        let expected = |min, max| faustx_core::StatFilter {
            stat_id: RATE.into(),
            alternate_stat_ids: Vec::new(),
            min,
            max,
        };
        assert_eq!(selection.bounds(rate), ModBounds::default());
        assert!(
            selection
                .query()
                .stats
                .contains(&expected(None, Some(-29.7)))
        );
        assert!(selection.edit_bounds(rate, "30", "35"));
        assert!(
            selection
                .query()
                .stats
                .contains(&expected(Some(-35.0), Some(-30.0)))
        );
        assert!(selection.edit_bounds(rate, "", "35"));
        assert!(
            selection
                .query()
                .stats
                .contains(&expected(Some(-35.0), None))
        );
        assert!(selection.edit_bounds(rate, "30", ""));
        assert!(
            selection
                .query()
                .stats
                .contains(&expected(None, Some(-30.0)))
        );
        assert!(selection.edit_bounds(rate, "", ""));
        assert!(
            selection
                .query()
                .stats
                .contains(&expected(None, Some(-29.7)))
        );
    }

    let text = format!("{EN}\n--------\n50% increased Recovery rate");
    assert_eq!(
        model.parse_clipboard(text, Some(GameVersion::Poe1), false),
        ClipboardLoad::New,
    );
    let selection = model.item.as_mut().unwrap();
    selection.set_all_filters(true);
    assert!(selection.edit_bounds(ModRow::Modifier(1), "30", "35"));
    assert!(selection.query().stats.contains(&faustx_core::StatFilter {
        stat_id: RATE.into(),
        alternate_stat_ids: Vec::new(),
        min: Some(10.0),
        max: Some(20.0),
    }));
}
