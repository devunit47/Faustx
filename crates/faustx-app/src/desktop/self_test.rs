mod price;

use std::time::{Duration, Instant};

use faustx_win32::{Command, ForegroundWindow, process_cpu_time, process_memory};
use gpui_kit::{App, AsyncApp, Bounds, Pixels, Size, point, px};

use crate::{
    model::Model,
    overlay::{Overlay, toast},
    settings::{MinimizeBehavior, WindowSizePreset},
    theme,
};

use super::{Desktop, OpenOverlay, Surface, ensure_font_names, memory_label, resize_overlay};
use price::verify_price_window;

pub(super) async fn run_self_test(desktop: &mut Desktop, cx: &mut AsyncApp) -> bool {
    let directory = faustx_win32::app_data_directory();
    let directory_existed = directory.exists();
    let idle_ok = sample("idle", cx).await;
    desktop.show(Surface::Main, None, false, None, cx);

    let native = desktop.open(Surface::Main).map(|open| open.native);
    let style_ok = native
        .is_some_and(|native| native.is_visible_borderless_app_window() && !native.is_topmost());
    println!("main HWND is borderless, taskbar eligible and initially unpinned: {style_ok}");
    let tabs_ok = verify_main_tabs(desktop, cx).await;
    println!("main tabs, initial watched rates and compact dictionary layout: {tabs_ok}");
    let typography_ok = verify_typography(desktop, cx).await;
    println!("font and rem size update and restore in the main window: {typography_ok}");
    let presets_ok = verify_window_presets(desktop, cx);
    println!("window presets resize the same borderless app HWND: {presets_ok}");
    desktop.handle(&Command::ResetOverlayPosition, cx);
    let reset_ok = cx.update(|cx| {
        desktop.model.read(cx).status.text(faustx_data::Locale::En) == "Window position reset"
    });
    println!("window position reset: {reset_ok}");
    let message = Model::open_trade_url(
        desktop.model.downgrade(),
        "file:///invalid-trade-url".into(),
        cx,
    )
    .await;
    let browser_error_ok = cx.update(|cx| {
        let status = desktop.model.read(cx).status.text(faustx_data::Locale::En);
        status.starts_with("Could not open the browser")
            && status == message.text(faustx_data::Locale::En)
    });
    println!("invalid browser URL is reported in GPUI: {browser_error_ok}");
    let visible_ok = sample("visible", cx).await;

    let price_ok = verify_price_window(desktop, cx).await;
    let main_ok = verify_main_window(desktop, cx)
        && cx.update(|cx| !desktop.model.read(cx).currency_rates_visible());
    let hidden_ok = sample("idle after hide", cx).await;
    let destroyed = native.is_some_and(|native| !native.exists());
    println!("overlay HWND destroyed: {destroyed}");
    let toast_ok = verify_toast(desktop, cx).await;
    let isolation_ok = cx.update(|cx| desktop.model.read(cx).data_dir.is_none())
        && (directory_existed || !directory.exists());
    println!("self-test data is isolated: {isolation_ok}");

    desktop.resident.tray_ready
        && desktop.resident.hotkey.is_some()
        && idle_ok
        && style_ok
        && presets_ok
        && tabs_ok
        && typography_ok
        && reset_ok
        && browser_error_ok
        && visible_ok
        && hidden_ok
        && destroyed
        && price_ok
        && main_ok
        && toast_ok
        && isolation_ok
}

async fn verify_main_tabs(desktop: &Desktop, cx: &mut AsyncApp) -> bool {
    let Some(open) = desktop.open(Surface::Main) else {
        return false;
    };
    let original = cx.update(|cx| {
        desktop
            .model
            .read(cx)
            .settings
            .window_size
            .unwrap_or_default()
    });
    resize_overlay(&desktop.model, open.native, WindowSizePreset::Compact, cx);
    let compact = viewport_matches(open, WindowSizePreset::Compact.size(), cx);
    let checked = Overlay::verify_main_tabs(&open.view, open.window, cx).await;
    let toolbar_fits = Overlay::verify_compact_toolbar(&open.view, cx).await;
    println!("main Compact toolbar with quote and long league at 24px (Ja/En): {toolbar_fits}");
    resize_overlay(&desktop.model, open.native, original, cx);
    compact && checked && toolbar_fits
}

async fn verify_typography(desktop: &Desktop, cx: &mut AsyncApp) -> bool {
    use gpui_kit::component::theme::Theme;

    let Some(open) = desktop.open(Surface::Main) else {
        return false;
    };
    cx.update(|cx| ensure_font_names(&desktop.model, cx));
    let (original, alternate_font) = cx.update(|cx| {
        let model = desktop.model.read(cx);
        let appearance = model.appearance();
        let alternate = model
            .installed_font_family("Segoe UI")
            .filter(|name| *name != appearance.font_family)
            .or_else(|| {
                model
                    .available_fonts()
                    .iter()
                    .map(String::as_str)
                    .find(|name| *name != appearance.font_family && !name.starts_with('@'))
            })
            .unwrap_or(".SystemUIFont")
            .to_owned();
        (appearance, alternate)
    });
    let applied = |window: &gpui_kit::Window, cx: &App, family: &str, size: u8| {
        let theme = Theme::global(cx);
        let size = f32::from(size);
        theme.font_family.as_ref() == family
            && theme.font_size == px(size)
            && theme.mono_font_size == px(size * (13. / 16.))
            && window.rem_size() == px(size)
    };
    let size = theme::MAX_FONT_SIZE;
    open.view.update(cx, |view, cx| {
        view.update_model(cx, |model| {
            model.select_font_family(Some(alternate_font.clone()));
            model.select_font_size(Some(size));
        });
    });
    // Root applies the new rem size on the refreshed frame.
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let changed = alternate_font != original.font_family
        && open
            .window
            .update(cx, |_, window, cx| {
                applied(window, cx, &alternate_font, size)
            })
            .unwrap_or(false);

    open.view.update(cx, |view, cx| {
        view.update_model(cx, |model| {
            model.select_font_family(None);
            model.select_font_size(None);
        });
    });
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let restored = open
        .window
        .update(cx, |_, window, cx| {
            applied(window, cx, &original.font_family, original.font_size)
        })
        .unwrap_or(false);
    changed && restored
}

fn verify_main_window(desktop: &mut Desktop, cx: &mut AsyncApp) -> bool {
    let Some(native) = desktop.open(Surface::Main).map(|open| open.native) else {
        return false;
    };
    let same_main = |desktop: &Desktop| {
        desktop
            .open(Surface::Main)
            .is_some_and(|open| open.native == native)
    };

    desktop.handle(&Command::OverlayBlurred(native), cx);
    let blur_keeps_main = same_main(desktop);
    desktop.handle(&Command::SetTopmost(native, true), cx);
    let pinned = native.is_topmost() && native.is_visible_borderless_app_window();
    desktop.handle(&Command::SetTopmost(native, false), cx);
    let pin_ok = pinned && !native.is_topmost() && native.is_visible_borderless_app_window();

    desktop.handle(&Command::MinimizeMain, cx);
    let taskbar_ok = native.is_minimized() && native.is_visible_borderless_app_window();
    let tray_show = Command::ShowFromTray {
        previous: None,
        settings: false,
    };
    desktop.handle(&tray_show, cx);
    let tray_restores = same_main(desktop) && !native.is_minimized();

    let set_behavior = |behavior, cx: &mut AsyncApp| {
        desktop.model.update(cx, |model, cx| {
            model.settings.minimize_behavior = behavior;
            cx.notify();
        });
    };
    set_behavior(MinimizeBehavior::Tray, cx);
    let tray_ready = desktop.resident.tray_ready;
    desktop.resident.tray_ready = false;
    desktop.handle(&Command::MinimizeMain, cx);
    desktop.resident.tray_ready = tray_ready;
    let fallback_ok = same_main(desktop)
        && native.is_minimized()
        && cx.update(|cx| !desktop.model.read(cx).settings.tray_guidance_shown);
    desktop.handle(&Command::ShowOverlay, cx);
    let show_restores = same_main(desktop) && !native.is_minimized();

    let saved = Some(
        Bounds {
            origin: point(px(42.), px(32.)),
            size: WindowSizePreset::Standard.size(),
        }
        .into(),
    );
    desktop.model.update(cx, |model, cx| {
        model.settings.window_bounds = saved;
        model.settings.minimize_behavior = MinimizeBehavior::Taskbar;
        cx.notify();
    });
    desktop.handle(&Command::MinimizeMain, cx);
    let minimized = native.is_minimized();
    desktop.model.update(cx, |model, cx| {
        model.settings.minimize_behavior = MinimizeBehavior::Tray;
        cx.notify();
    });
    desktop.handle(&Command::MinimizeMain, cx);
    let tray_hides = !same_main(desktop);
    let guidance_visible = desktop
        .toast
        .as_ref()
        .is_some_and(|toast| toast.native.is_visible())
        && cx.update(|cx| desktop.model.read(cx).settings.tray_guidance_shown);
    let bounds_preserved =
        minimized && cx.update(|cx| desktop.model.read(cx).settings.window_bounds == saved);
    desktop.model.update(cx, |model, _| model.dismiss_toasts());
    desktop.sync_toast(cx);
    desktop.handle(&tray_show, cx);
    let reopened = desktop.open(Surface::Main).map(|open| open.native);
    desktop.handle(&tray_show, cx);
    let show_reopens = reopened.is_some_and(|reopened| {
        reopened.is_visible()
            && desktop
                .open(Surface::Main)
                .is_some_and(|open| open.native == reopened)
    });
    let settings_and_close = verify_tray_settings_and_close(desktop, cx);
    println!(
        "main blur keeps window: {blur_keeps_main}, pin toggle: {pin_ok}, taskbar minimize: {taskbar_ok}, tray show restores: {tray_restores}, no-tray fallback: {fallback_ok}, show restores: {show_restores}, tray minimizes: {tray_hides}, saved bounds preserved: {bounds_preserved}, tray show is idempotent: {show_reopens}, tray guidance appears: {guidance_visible}"
    );
    blur_keeps_main
        && pin_ok
        && taskbar_ok
        && tray_restores
        && fallback_ok
        && show_restores
        && tray_hides
        && bounds_preserved
        && show_reopens
        && guidance_visible
        && settings_and_close
}

fn verify_tray_settings_and_close(desktop: &mut Desktop, cx: &mut AsyncApp) -> bool {
    if !desktop.resident.tray_ready {
        return false;
    }
    let Some(native) = desktop.open(Surface::Main).map(|open| open.native) else {
        return false;
    };
    desktop.handle(&Command::HideWindow(native), cx);
    let guidance_once = desktop.open(Surface::Main).is_none() && desktop.toast.is_none();
    desktop.handle(
        &Command::ShowFromTray {
            previous: None,
            settings: true,
        },
        cx,
    );
    let settings_open = desktop.open(Surface::Main).is_some_and(|open| {
        open.native.is_visible() && cx.update(|cx| open.view.read(cx).showing_settings())
    });
    desktop.hide(Surface::Main, false, cx);
    println!(
        "tray settings opens settings: {settings_open}, close does not repeat tray guidance: {guidance_once}"
    );
    settings_open && guidance_once
}

async fn verify_toast(desktop: &mut Desktop, cx: &mut AsyncApp) -> bool {
    use crate::worker::{Event, workflow::WorkflowUpdate};
    use faustx_core::whisper::parse_client_log_line;

    let events: Vec<_> = [
        r#"@From SelfTestBuyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard (stash tab "Normal"; position: left 5, top 12)"#,
        r#"@From SelfTestBuyerTwo: Hi, I would like to buy your Ring listed for 3 chaos in Standard (stash tab "Quad"; position: left 24, top 24)"#,
    ].into_iter().filter_map(parse_client_log_line).collect();
    let count = events.len();
    if count != 2 {
        return false;
    }
    let foreground = ForegroundWindow::capture();
    desktop.model.update(cx, |model, cx| {
        model.receive(Event::Workflow(WorkflowUpdate::MonitoringLog(true)));
        model.receive(Event::Workflow(WorkflowUpdate::LogEvents(events)));
        cx.notify();
    });
    desktop.sync_toast(cx);
    let Some(open) = &desktop.toast else {
        println!("self-test toast failed to open");
        return false;
    };
    let native = open.native;
    let styles = native.is_no_activate_topmost() && native.is_visible_borderless_topmost();
    let mouse = native.declines_mouse_activation();
    let focus = ForegroundWindow::capture() == foreground;
    println!("toast HWND visible, borderless, tool window, topmost and no-activate: {styles}");
    println!("toast mouse activation declined: {mouse}; foreground unchanged: {focus}");
    let visible = sample("toast visible", cx).await;
    let viewport_ok = desktop.toast.as_ref().is_some_and(|open| {
        open.window
            .update(cx, |_, window, _| {
                let actual = window.viewport_size();
                let width = px(f32::from(toast::width(theme::DEFAULT_FONT_SIZE)));
                let height = px(f32::from(toast::height(count, 0, theme::DEFAULT_FONT_SIZE)));
                (width - px(1.)..=width + px(1.)).contains(&actual.width)
                    && (height - px(1.)..=height + px(1.)).contains(&actual.height)
            })
            .unwrap_or(false)
    });
    println!(
        "toast viewport matches the notification count with normal and quad stashes: {viewport_ok}"
    );
    desktop.model.update(cx, |model, cx| {
        model.workflow.dismiss_toasts();
        cx.notify();
    });
    desktop.sync_toast(cx);
    // GPUI releases the view immediately and schedules native destruction on the UI thread.
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    let destroyed = desktop.toast.is_none() && !native.exists();
    println!("toast HWND destroyed after dismissal: {destroyed}");
    let idle = sample("idle after toast dismissal", cx).await;
    styles && mouse && focus && viewport_ok && visible && destroyed && idle
}

fn verify_window_presets(desktop: &Desktop, cx: &mut AsyncApp) -> bool {
    let Some(open) = desktop.open(Surface::Main) else {
        return false;
    };
    [
        WindowSizePreset::Compact,
        WindowSizePreset::Wide,
        WindowSizePreset::Standard,
    ]
    .into_iter()
    .all(|preset| {
        resize_overlay(&desktop.model, open.native, preset, cx);
        let settings_match =
            cx.update(|cx| desktop.model.read(cx).settings.window_size == Some(preset));
        settings_match
            && viewport_matches(open, preset.size(), cx)
            && open.native.is_visible_borderless_app_window()
    })
}

fn viewport_matches(open: &OpenOverlay, preferred: Size<Pixels>, cx: &mut AsyncApp) -> bool {
    open.window
        .update(cx, |_, window, cx| {
            let actual = window.viewport_size();
            let work_area = window
                .display(cx)
                .map_or(preferred, |display| display.visible_bounds().size);
            let width = preferred.width.min(work_area.width);
            let height = preferred.height.min(work_area.height);
            let matches = (width - px(1.)..=width + px(1.)).contains(&actual.width)
                && (height - px(1.)..=height + px(1.)).contains(&actual.height);
            if !matches {
                eprintln!("viewport: expected {width:?} × {height:?}, got {actual:?}");
            }
            matches
        })
        .unwrap_or(false)
}

async fn sample(label: &str, cx: &AsyncApp) -> bool {
    let started = Instant::now();
    let before = process_cpu_time().ok();
    cx.background_executor().timer(Duration::from_secs(1)).await;
    let cpu = before.zip(process_cpu_time().ok()).map(|(before, after)| {
        100.0 * after.saturating_sub(before).as_secs_f64() / started.elapsed().as_secs_f64()
    });
    let usage = process_memory().ok();
    let cpu_label = cpu.map_or_else(
        || "unavailable".to_owned(),
        |cpu| format!("{cpu:.2}% of one logical CPU"),
    );
    println!(
        "self-test {label}: {} / CPU {cpu_label}",
        memory_label(usage)
    );
    usage.is_some() && cpu.is_some()
}
