use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use faustx_core::{QueryOptions, SavedTradeBookmark, build_trade_query, parse_item_text};
use faustx_win32::{Command, OverlayWindow, Resident};
use gpui_kit::{
    AsyncApp, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point,
};

use crate::{
    model::{MinimumFilter, ModBounds, ModRow, Model},
    overlay::Overlay,
    settings::{PriceWindowHeight, PriceWindowSizePreset},
    worker::{Event, Job, Output, Search},
};

use super::{Desktop, OpenOverlay, Surface, viewport_matches};

mod item_filters;

pub(super) async fn verify_price_window(desktop: &mut Desktop, cx: &mut AsyncApp) -> bool {
    let loaded = desktop.model.update(cx, |model, cx| {
        model.dictionary = Some(faustx_core::CoreService::default().dictionary());
        let item = "Item Class: Bows\nRarity: Rare\nStorm Volley\nSpine Bow\n--------\nPhysical Damage: 100-200\nAttacks per Second: 1.5\n--------\nSockets: W-W-W-W-W W\n--------\nItem Level: 84\n--------\nMemory Strands: 78\n--------\n+80 to maximum Life";
        model.load_manual_clipboard(Ok(Some(item.to_owned())));
        cx.notify();
        model.item.as_ref().is_some_and(|selection| {
            let query = selection.query();
            query.equipment.dps.min.is_some()
                && query.stats.iter().any(|stat| stat.stat_id == "pseudo.pseudo_total_life")
        })
    });
    desktop.show(Surface::Price, None, false, Some(true), cx);
    let Some(open) = desktop.open(Surface::Price) else {
        return false;
    };
    let native = open.native;
    let size_ok = viewport_matches(
        open,
        PriceWindowSizePreset::default().size(PriceWindowHeight::Standard),
        cx,
    );
    let style_ok = native.is_visible_borderless_topmost();
    let inputs_ok = loaded
        && open
            .window
            .update(cx, |_, window, cx| {
                open.view
                    .update(cx, |view, cx| view.self_test_edit_price_inputs(window, cx))
            })
            .unwrap_or(false)
        && cx.update(|cx| {
            desktop.model.read(cx).item.as_ref().is_some_and(|item| {
                let query = item.query();
                query.min_item_level == Some(83)
                    && query.min_memory_strands == Some(56)
                    && query.price_range.min == Some(1.5)
                    && query.price_range.max == Some(12.5)
                    && query.equipment.min_sockets == Some(5)
                    && query.equipment.min_links == Some(4)
                    && query.equipment.dps.min == Some(190.)
                    && query.equipment.dps.max == Some(240.)
                    && item.bounds(ModRow::Modifier(0))
                        == ModBounds {
                            min: Some(70.),
                            max: Some(90.),
                        }
            })
        });
    let roll_ok = verify_roll_slider(desktop, cx).await;
    let poe2_item_states_ok = verify_poe2_item_states(desktop, cx).await;
    let unique_filters_ok = item_filters::verify_unique_filters(desktop, cx).await;
    let special_minimums_ok = verify_special_minimums(desktop, cx).await;
    let listing_hover_ok = verify_listing_hover_presets(desktop, cx).await;
    let pin_ok = verify_price_watch(desktop, native, cx).await;
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let destroyed = !native.exists();
    let main_preserved = desktop
        .open(Surface::Main)
        .is_some_and(|main| main.native.exists());
    println!(
        "price HWND size: {size_ok}, borderless/topmost: {style_ok}, pin state: {pin_ok}, inline bounds and minimums: {inputs_ok}, destroyed: {destroyed}, main preserved: {main_preserved}"
    );
    size_ok
        && style_ok
        && pin_ok
        && inputs_ok
        && roll_ok
        && special_minimums_ok
        && poe2_item_states_ok
        && unique_filters_ok
        && listing_hover_ok
        && destroyed
        && main_preserved
}

async fn verify_poe2_item_states(desktop: &Desktop, cx: &mut AsyncApp) -> bool {
    use faustx_core::{GameVersion, Locale, SanctifiedFilter};

    const ITEM: &str = "Item Class: Rings\nRarity: Unique\nExample\nRuby Ring\n--------\nItem Level: 80\n--------\n{ Vaal Unique Modifier }\n+5 to maximum Life\n--------\nSanctified";
    let Some(open) = desktop.open(Surface::Price) else {
        return false;
    };
    let (game, locale, font_size) = cx.update(|cx| {
        let model = desktop.model.read(cx);
        (model.market.game, model.locale, model.settings.font_size)
    });
    let mut passed = true;
    for locale in [Locale::Ja, Locale::En] {
        open.view.update(cx, |view, cx| {
            view.start_roll_layout_check(0, cx);
            view.update_model(cx, |model| {
                model.locale = locale;
                model.select_font_size(Some(crate::theme::MAX_FONT_SIZE));
                model.settings.price_window_size = Some(PriceWindowSizePreset::Compact);
                model.settings.price_window_height = PriceWindowHeight::Standard;
                model.switch_game(GameVersion::Poe2);
                model.load_manual_clipboard(Ok(Some(ITEM.to_owned())));
            });
        });
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        let (fits, defaults) = cx.update(|cx| {
            let fits = open.view.read(cx).poe2_item_state_controls_fit();
            let defaults = desktop.model.read(cx).item.as_ref().is_some_and(|item| {
                let query = item.query();
                query.sanctified == SanctifiedFilter::Yes && query.mutated == Some(true)
            });
            (fits, defaults)
        });
        println!(
            "price Compact PoE2 item states at 24px ({locale:?}): fit {fits}, defaults {defaults}"
        );
        passed &= fits && defaults;
    }
    open.view.update(cx, |view, cx| {
        view.update_model(cx, |model| {
            model.switch_game(game);
            model.locale = locale;
            model.select_font_size(font_size);
        });
    });
    passed
}

async fn verify_special_minimums(desktop: &Desktop, cx: &mut AsyncApp) -> bool {
    use faustx_core::Locale::{En, Ja};

    let Some(open) = desktop.open(Surface::Price) else {
        return false;
    };
    let font_size = cx.update(|cx| desktop.model.read(cx).settings.font_size);
    let mut passed = true;
    for (locale, chronicle, lens) in [
        (
            Ja,
            "レアリティ: カレンシー\nアッツォアトルの年代記\n--------\nエリアレベル: 84",
            "レアリティ: カレンシー\nファセターのレンズ\n--------\n蓄積経験値: 123,456,789",
        ),
        (
            En,
            "Rarity: Currency\nChronicle of Atzoatl\n--------\nArea Level: 84",
            "Rarity: Currency\nFacetor's Lens\n--------\nStored Experience: 123,456,789",
        ),
    ] {
        for (text, filter, initial, edited) in [
            (chronicle, MinimumFilter::AreaLevel, "84", "83"),
            (lens, MinimumFilter::StoredExperience, "123", "125"),
        ] {
            open.view.update(cx, |view, cx| {
                view.start_roll_layout_check(0, cx);
                view.update_model(cx, |model| {
                    model.locale = locale;
                    model.select_font_size(Some(crate::theme::MAX_FONT_SIZE));
                    model.settings.price_window_size = Some(PriceWindowSizePreset::Compact);
                    model.settings.price_window_height = PriceWindowHeight::Standard;
                    model.load_manual_clipboard(Ok(Some(text.to_owned())));
                });
            });
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let (fitted, edited_input) = open
                .window
                .update(cx, |_, window, cx| {
                    open.view.update(cx, |view, cx| {
                        (
                            view.special_minimum_control_fits(),
                            view.self_test_edit_special_minimum(
                                filter, initial, edited, window, cx,
                            ),
                        )
                    })
                })
                .unwrap_or_default();
            let changed = cx.update(|cx| {
                desktop.model.read(cx).item.as_ref().is_some_and(|item| {
                    let query = item.query();
                    match filter {
                        MinimumFilter::AreaLevel => query.map_filters.min_area_level == Some(83),
                        MinimumFilter::StoredExperience => {
                            query.min_stored_experience == Some(125_000_000)
                        }
                        _ => false,
                    }
                })
            });
            println!(
                "price Compact {filter:?} minimum at 24px ({locale:?}): fits {fitted}, input {edited_input}, query {changed}"
            );
            passed &= fitted && edited_input && changed;
        }
    }
    open.view.update(cx, |view, cx| {
        view.update_model(cx, |model| {
            model.locale = Ja;
            model.select_font_size(font_size);
        });
    });
    passed
}

async fn verify_roll_slider(desktop: &Desktop, cx: &mut AsyncApp) -> bool {
    const ITEM: &str =
        include_str!("../../../../faustx-core/tests/fixtures/highwayman_ring_ja.txt");
    const CATALOG: &[u8] =
        include_bytes!("../../../../faustx-core/tests/fixtures/duplicate_mod_catalog.json");
    let Ok(catalog) = faustx_data::Catalog::read_json(CATALOG) else {
        return false;
    };
    let Some(open) = desktop.open(Surface::Price) else {
        return false;
    };
    let index = desktop.model.update(cx, |model, cx| {
        model.dictionary = Some(faustx_core::CoreService::new(catalog).dictionary());
        model.locale = faustx_data::Locale::Ja;
        model.load_manual_clipboard(Ok(Some(ITEM.to_owned())));
        cx.notify();
        model
            .item
            .as_ref()?
            .item
            .modifiers
            .iter()
            .position(|modifier| modifier.stat_id.as_deref() == Some("explicit.stat_2250533757"))
    });
    let Some(index) = index else {
        println!("price roll fixture did not match");
        return false;
    };
    let mut layouts_ok = true;
    let catalyst_fits = verify_compact_catalyst_control(desktop, open, index, cx).await;
    for preset in PriceWindowSizePreset::ALL {
        for height in PriceWindowHeight::ALL {
            open.view
                .update(cx, |view, cx| view.start_roll_layout_check(index, cx));
            desktop.model.update(cx, |model, cx| {
                model.settings.price_window_size = Some(preset);
                model.settings.price_window_height = height;
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let size_ok = viewport_matches(open, preset.size(height), cx);
            let unclipped = cx.update(|cx| open.view.read(cx).checked_roll_layout().is_some());
            println!("price {preset:?}/{height:?}: viewport {size_ok}, roll layout {unclipped}");
            layouts_ok &= size_ok && unclipped;
        }
    }
    let interactions_ok = verify_roll_interaction(open, ModRow::Modifier(index), cx).await;
    println!(
        "Highwayman roll slider and unclipped heading/checkbox at all presets: {layouts_ok}, pointer and min input sync: {interactions_ok}"
    );
    catalyst_fits && layouts_ok && interactions_ok
}

async fn verify_compact_catalyst_control(
    desktop: &Desktop,
    open: &OpenOverlay,
    index: usize,
    cx: &mut AsyncApp,
) -> bool {
    let font_size = cx.update(|cx| desktop.model.read(cx).settings.font_size);
    let mut fits = true;
    for locale in [faustx_data::Locale::Ja, faustx_data::Locale::En] {
        open.view.update(cx, |view, cx| {
            view.start_roll_layout_check(index, cx);
            view.update_model(cx, |model| {
                model.locale = locale;
                model.select_font_size(Some(crate::theme::MAX_FONT_SIZE));
                model.settings.price_window_size = Some(PriceWindowSizePreset::Compact);
                model.settings.price_window_height = PriceWindowHeight::Standard;
            });
        });
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        let fits_locale = cx.update(|cx| open.view.read(cx).not_catalysed_control_fits());
        println!("price Compact Not Catalysed checkbox at 24px ({locale:?}): {fits_locale}");
        fits &= fits_locale;
    }
    open.view.update(cx, |view, cx| {
        view.update_model(cx, |model| {
            model.locale = faustx_data::Locale::Ja;
            model.select_font_size(font_size);
        });
    });
    fits
}

async fn verify_listing_hover_presets(desktop: &Desktop, cx: &mut AsyncApp) -> bool {
    let Some(open) = desktop.open(Surface::Price) else {
        return false;
    };
    let mut passed = true;
    for preset in PriceWindowSizePreset::ALL {
        desktop.model.update(cx, |model, cx| {
            model.settings.price_window_size = Some(preset);
            model.settings.price_window_height = PriceWindowHeight::Standard;
            cx.notify();
        });
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        if preset == PriceWindowSizePreset::Compact {
            let toolbar_fits = Overlay::verify_compact_toolbar(&open.view, cx).await;
            println!("price Compact toolbar with long league at 24px (Ja/En): {toolbar_fits}");
            let actions_fit = verify_bookmark_actions(desktop, open, None, cx).await;
            println!("price Compact bookmark actions at 24px (Ja/En): {actions_fit}");
            let viscera_fits = verify_bookmark_actions(
                desktop,
                open,
                Some("アイテムクラス: 臓器\n彫刻された臀部（低級）\n--------\n足"),
                cx,
            )
            .await;
            println!("price Compact Viscera bookmark actions at 24px (Ja/En): {viscera_fits}");
            passed &= toolbar_fits && actions_fit && viscera_fits;
        }
        passed &= viewport_matches(open, preset.size(PriceWindowHeight::Standard), cx);
        passed &= Overlay::verify_listing_hover(&open.view, open.window, preset, cx).await;
    }
    passed
}

async fn verify_bookmark_actions(
    desktop: &Desktop,
    open: &OpenOverlay,
    clipboard: Option<&str>,
    cx: &mut AsyncApp,
) -> bool {
    let (sender, jobs) = mpsc::channel();
    let original = desktop.model.update(cx, |model, cx| {
        let query = if let Some(clipboard) = clipboard {
            let item = parse_item_text(clipboard, model.dictionary.as_deref()?, None).ok()?;
            build_trade_query(&item, &QueryOptions::default())
        } else {
            model.item.as_ref()?.query()
        };
        let mut fixture =
            Model::with_settings(Some(Arc::new(sender)), None, (model.settings.clone(), None));
        fixture.dictionary.clone_from(&model.dictionary);
        fixture.item_revision = model.item_revision;
        let search = Search {
            query,
            league: model.market.league.clone(),
            title: "Compact bookmark actions".into(),
            appraisal: None,
        };
        let game = search.query.game;
        let (_, id) = fixture
            .local
            .saved
            .get_mut(game)
            .add_to_folder(
                None,
                "Fixture",
                SavedTradeBookmark {
                    id: String::new(),
                    title: search.title.clone(),
                    game,
                    league: search.league.clone(),
                    query: search.query.clone(),
                    appraisal: None,
                    tags: Vec::new(),
                    note: String::new(),
                    target_price_note: String::new(),
                    follow_active_league: false,
                    target_price: None,
                    alert_only_under_target: false,
                },
            )
            .ok()?;
        fixture.replay_bookmark(search, id);
        if !matches!(jobs.try_recv(), Ok(Job::Prices(..))) {
            return None;
        }
        fixture.receive(Event::Complete(Ok(Output::History(Vec::new()))));
        if !fixture.can_overwrite_prices() {
            return None;
        }
        cx.notify();
        Some(Box::new(std::mem::replace(model, fixture)))
    });
    let Some(original) = original else {
        return false;
    };
    let fits = Overlay::verify_price_bookmark_actions(&open.view, cx).await;
    open.view.update(cx, |view, cx| {
        view.update_model(cx, |model| *model = *original);
    });
    fits
}

async fn verify_roll_interaction(open: &OpenOverlay, row: ModRow, cx: &mut AsyncApp) -> bool {
    let Some((track, _)) = cx.update(|cx| open.view.read(cx).checked_roll_layout()) else {
        return false;
    };
    let position = |ratio| point(track.left() + track.size.width * ratio, track.center().y);
    let dispatch = |event, cx: &mut AsyncApp| {
        open.window
            .update(cx, |_, window, cx| window.dispatch_event(event, cx))
            .is_ok()
    };
    let down = |button, ratio, cx: &mut AsyncApp| {
        dispatch(
            PlatformInput::MouseDown(MouseDownEvent {
                button,
                position: position(ratio),
                click_count: 1,
                ..MouseDownEvent::default()
            }),
            cx,
        )
    };
    let up = |button, ratio, cx: &mut AsyncApp| {
        dispatch(
            PlatformInput::MouseUp(MouseUpEvent {
                button,
                position: position(ratio),
                click_count: 1,
                ..MouseUpEvent::default()
            }),
            cx,
        )
    };
    let min_is = |expected, cx: &mut AsyncApp| {
        cx.update(|cx| {
            open.view.update(cx, |view, cx| {
                view.self_test_roll_min(row, cx).as_deref() == Some(expected)
            })
        })
    };
    let click = down(MouseButton::Left, 0.4, cx) && min_is("7", cx);
    let drag = dispatch(
        PlatformInput::MouseMove(MouseMoveEvent {
            pressed_button: Some(MouseButton::Left),
            position: position(1.2),
            ..MouseMoveEvent::default()
        }),
        cx,
    ) && up(MouseButton::Left, 1.2, cx)
        && min_is("10", cx);
    let edit = open
        .window
        .update(cx, |_, window, cx| {
            open.view.update(cx, |view, cx| {
                view.self_test_edit_roll_min(row, "8", window, cx)
            })
        })
        .unwrap_or(false);
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let marker = cx.update(|cx| {
        open.view
            .read(cx)
            .checked_roll_layout()
            .is_some_and(|(_, min)| (min - 0.6).abs() < f64::EPSILON)
    });
    let reset =
        down(MouseButton::Right, 0.4, cx) && up(MouseButton::Right, 0.4, cx) && min_is("5.4", cx);
    println!(
        "price roll click: {click}, drag outside: {drag}, input edit: {edit}, rendered marker: {marker}, reset: {reset}"
    );
    click && drag && edit && marker && reset
}

async fn verify_price_watch(
    desktop: &mut Desktop,
    native: OverlayWindow,
    cx: &mut AsyncApp,
) -> bool {
    let initially_pinned = desktop.outside_click_target(cx).is_none()
        && !desktop.resident.is_outside_click_watch_active();
    desktop.handle(&Command::OutsideClick(native), cx);
    desktop.handle(&Command::OverlayBlurred(native), cx);
    let mut pin_ok = initially_pinned;
    for pinned in [false, true, false] {
        let Some(open) = desktop.open(Surface::Price) else {
            return false;
        };
        open.view.update(cx, |view, cx| view.set_pinned(pinned, cx));
        desktop.handle(&Command::SetPricePinned(native, pinned), cx);
        pin_ok &= wait_for_price_watch(&desktop.resident, !pinned, cx).await;
    }
    desktop.handle(&Command::OutsideClick(native), cx);
    let removed = wait_for_price_watch(&desktop.resident, false, cx).await;
    println!("price mouse hook follows pin: {pin_ok}, removed after outside close: {removed}");
    pin_ok && removed && desktop.open(Surface::Price).is_none()
}

async fn wait_for_price_watch(resident: &Resident, active: bool, cx: &AsyncApp) -> bool {
    let start = Instant::now();
    while resident.is_outside_click_watch_active() != active {
        if start.elapsed() >= Duration::from_secs(1) {
            return false;
        }
        cx.background_executor()
            .timer(Duration::from_millis(10))
            .await;
    }
    true
}
