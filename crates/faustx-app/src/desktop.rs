use std::{
    cell::Cell,
    process::ExitCode,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

use faustx_win32::{
    Command, ForegroundWindow, MemoryUsage, OverlayWindow, Resident, app_data_directory,
    process_cpu_time, process_memory, validate_hotkey_spec,
};
use futures::{StreamExt, channel::mpsc::UnboundedSender};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, DisplayId, Entity, Pixels, QuitMode,
    WindowBounds, WindowKind, WindowOptions, px, size,
};

use crate::{
    model::{Message, Model},
    overlay::{Overlay, OverlayInfo},
    settings::SavedWindowBounds,
    theme, worker,
};

pub fn run(self_test: bool, show: bool) -> ExitCode {
    let outcome = Rc::new(Cell::new(ExitCode::FAILURE));
    let (watchdog_done, done) = mpsc::channel::<()>();
    if self_test {
        std::thread::spawn(move || {
            if done.recv_timeout(Duration::from_secs(20)) == Err(mpsc::RecvTimeoutError::Timeout) {
                eprintln!("Faustx self-test timed out");
                std::process::exit(2);
            }
        });
    }

    let app_outcome = outcome.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            cx.set_quit_mode(QuitMode::Explicit);
            gpui_kit::init(cx);
            // Absence of a data directory also disables the worker's startup sync.
            let data_dir = (!self_test).then(app_data_directory);
            let (jobs, updates) = start_worker(data_dir.clone());
            let mut state = Model::new(jobs, data_dir);
            let preferred = state.settings.hotkey.as_deref();
            let (resident, commands, mut events) = if self_test {
                Resident::start_for_self_test()
            } else {
                Resident::start_with_hotkey(preferred)
            };
            if resident.tray_ready {
                println!("Faustx はトレイ常駐中です。トレイを左クリックすると表示を切り替えます。");
            } else {
                println!("Faustx のトレイは利用できません。");
            }
            println!("表示切替キー · {}", resident.hotkey.as_deref().unwrap_or("未登録"));
            if resident.hotkey.is_some() {
                println!("表示切替キーで開くと、クリップボードを一度読み取って PoE アイテムを解析します。");
            }
            for warning in &resident.warnings {
                eprintln!("{warning}");
            }

            if let Some(spec) = preferred
                && !validate_hotkey_spec(spec).is_ok_and(|label| resident.hotkey.as_ref() == Some(&label))
            {
                let reason = resident.warnings.first().map_or(spec, String::as_str);
                state.hotkey_status = Some(Message::new(
                    format!("保存済みホットキーを使えません · {reason}"),
                    format!("Saved hotkey unavailable · {reason}"),
                ));
            }
            state.active_hotkey.clone_from(&resident.hotkey);
            let model = cx.new(|_| state);
            let state = model.read(cx);
            let palette = state.themes.palette(state.selected_theme_id());
            let last_bounds = state.settings.window_bounds.and_then(SavedWindowBounds::bounds);
            theme::apply(palette, cx);
            if let Some(updates) = updates {
                observe_worker(&model, updates, cx);
            }
            let mut desktop = Desktop {
                resident,
                commands,
                open: None,
                last_bounds: last_bounds.map(WindowBounds::Windowed),
                last_display: None,
                last_game: None,
                idle_memory: process_memory().ok(),
                model,
            };
            println!("idle: {}", memory_label(desktop.idle_memory));

            cx.spawn(async move |cx| {
                if self_test {
                    let passed = run_self_test(&mut desktop, cx).await;
                    app_outcome.set(if passed {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::FAILURE
                    });
                    cx.update(|cx| desktop.handle(&Command::Quit, cx));
                } else if show || desktop.resident.tray_ready || desktop.resident.hotkey.is_some() {
                    if show {
                        cx.update(|cx| desktop.show(ForegroundWindow::capture(), true, false, cx));
                    }
                    if desktop.open.is_none()
                        && !desktop.resident.tray_ready
                        && desktop.resident.hotkey.is_none()
                    {
                        cx.update(|cx| cx.quit());
                        return;
                    }
                    app_outcome.set(ExitCode::SUCCESS);
                    while let Some(command) = events.next().await {
                        if cx.update(|cx| desktop.handle(&command, cx)) {
                            break;
                        }
                    }
                } else {
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });

    // There is no watchdog receiver in a normal run.
    let _watchdog_notification = watchdog_done.send(());
    outcome.get()
}

fn start_worker(
    directory: Option<std::path::PathBuf>,
) -> (
    Option<mpsc::Sender<worker::Job>>,
    Option<futures::channel::mpsc::UnboundedReceiver<worker::Event>>,
) {
    match worker::start(directory) {
        Ok((jobs, updates)) => (Some(jobs), Some(updates)),
        Err(error) => {
            eprintln!("ワーカーを起動できませんでした ({error})");
            (None, None)
        }
    }
}

fn observe_worker(
    model: &Entity<Model>,
    mut updates: futures::channel::mpsc::UnboundedReceiver<worker::Event>,
    cx: &mut App,
) {
    let model = model.downgrade();
    cx.spawn(async move |cx| {
        while let Some(event) = updates.next().await {
            if model
                .update(cx, |model, cx| {
                    model.receive(event);
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
        }
        drop(model.update(cx, |model, cx| {
            model.worker_stopped();
            cx.notify();
        }));
    })
    .detach();
}

struct OpenOverlay {
    window: AnyWindowHandle,
    view: Entity<Overlay>,
    native: OverlayWindow,
    previous: Option<ForegroundWindow>,
}

struct Desktop {
    resident: Resident,
    commands: UnboundedSender<Command>,
    open: Option<OpenOverlay>,
    last_bounds: Option<WindowBounds>,
    last_display: Option<DisplayId>,
    last_game: Option<faustx_data::GameVersion>,
    idle_memory: Option<MemoryUsage>,
    model: Entity<Model>,
}

impl Desktop {
    fn handle(&mut self, command: &Command, cx: &mut App) -> bool {
        match command {
            Command::Hotkey(previous) if self.open.is_none() => {
                self.show(*previous, true, true, cx);
            }
            Command::Toggle(previous) if self.open.is_none() => {
                self.show(*previous, true, false, cx);
            }
            Command::Hide if !self.resident.tray_ready && self.resident.hotkey.is_none() => {
                return self.handle(&Command::Quit, cx);
            }
            Command::Hotkey(_) | Command::Toggle(_) | Command::Hide => self.hide(cx),
            Command::RefreshMemory => self.refresh_memory(cx),
            Command::ResetOverlayPosition => self.reset_position(cx),
            Command::SetHotkey(spec) => self.set_hotkey(spec.as_deref(), cx),
            Command::Quit => {
                self.hide(cx);
                cx.quit();
                return true;
            }
        }
        false
    }

    fn set_hotkey(&mut self, spec: Option<&str>, cx: &mut App) {
        let result = match spec {
            Some(spec) => self.resident.set_hotkey(spec),
            None => self.resident.reset_hotkey(),
        };
        self.model.update(cx, |model, cx| {
            let message = match result {
                Ok(label) => {
                    model.active_hotkey = Some(label.clone());
                    model.settings.hotkey = spec.map(|_| label.clone());
                    model.persist_settings();
                    if let Some(warning) = &model.settings_save_warning {
                        Message::new(
                            format!("ホットキーを変更しました · 保存に失敗しました ({warning})"),
                            format!("Hotkey changed · could not save ({warning})"),
                        )
                    } else {
                        Message::new(
                            format!("ホットキーを変更しました · {label}"),
                            format!("Hotkey updated · {label}"),
                        )
                    }
                }
                Err(error) => Message::new(
                    format!("ホットキーを変更できませんでした · {error}"),
                    format!("Could not change hotkey · {error}"),
                ),
            };
            model.hotkey_status = Some(message.clone());
            model.status = message;
            cx.notify();
        });
    }

    fn show(
        &mut self,
        previous: Option<ForegroundWindow>,
        focus: bool,
        read_on_open: bool,
        cx: &mut App,
    ) {
        self.idle_memory = process_memory().ok();
        let preferred = size(px(760.0), px(560.0));
        let overlay_size = cx.primary_display().map_or(preferred, |display| {
            let work_area = display.visible_bounds().size;
            size(
                preferred.width.min(work_area.width),
                preferred.height.min(work_area.height),
            )
        });
        let (window_bounds, display_id) = self.restored_bounds(cx).map_or_else(
            || (WindowBounds::centered(None, overlay_size, cx), None),
            |(bounds, display)| (WindowBounds::Windowed(bounds), Some(display)),
        );
        let options = WindowOptions {
            kind: WindowKind::PopUp,
            window_bounds: Some(window_bounds),
            display_id,
            titlebar: None,
            focus: false,
            is_movable: true,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };

        let game = previous.and_then(ForegroundWindow::game_version);
        if game.is_some() {
            self.last_game = game;
        }
        let info = OverlayInfo {
            tray_ready: self.resident.tray_ready,
            idle_memory: self.idle_memory,
            game: self.last_game,
        };
        let model = self.model.clone();
        model.update(cx, |model, cx| {
            model.clear_conversion();
            if let Some(game) = game {
                model.switch_game(game);
                model.persist_settings();
            }
            if read_on_open {
                model.read_clipboard(true);
            }
            cx.notify();
        });
        let commands = self.commands.clone();
        let mut native = None;
        let result = gpui_kit::open_window(options, cx, |window, cx| {
            native = OverlayWindow::from_window(window);
            let close_commands = commands.clone();
            window.on_window_should_close(cx, move |_, _| {
                // The command receiver may already be closed during shutdown.
                drop(close_commands.unbounded_send(Command::Hide));
                false
            });
            cx.new(|cx| Overlay::new(info, model, commands, native, window, cx))
        });

        match (result, native) {
            (Ok((window, view)), Some(native)) => {
                if let Err(error) = native.configure() {
                    eprintln!("オーバーレイを枠なし最前面にできませんでした ({error})");
                    drop(window.update(cx, |_, window, _| window.remove_window()));
                    return;
                }
                let model = self.model.read(cx);
                let palette = model.themes.palette(model.selected_theme_id());
                native.apply_frame_appearance(palette.window_border);
                if focus && !native.activate() {
                    eprintln!("Windows がオーバーレイのフォーカス移動を許可しませんでした。");
                }
                self.open = Some(OpenOverlay {
                    window,
                    view,
                    native,
                    previous,
                });
                self.refresh_memory(cx);
            }
            (Ok((window, _)), None) => {
                eprintln!("オーバーレイの HWND を取得できませんでした。");
                drop(window.update(cx, |_, window, _| window.remove_window()));
            }
            (Err(error), _) => eprintln!("オーバーレイを開けませんでした ({error:#})"),
        }
    }

    fn restored_bounds(&self, cx: &App) -> Option<(Bounds<Pixels>, DisplayId)> {
        let Some(WindowBounds::Windowed(bounds)) = self.last_bounds else {
            return None;
        };
        let mut displays = cx.displays();
        // Window coordinates on Windows are scaled for the window's display.
        displays.sort_by_key(|display| Some(display.id()) != self.last_display);
        displays.into_iter().find_map(|display| {
            fit_saved_bounds(bounds, display.visible_bounds()).map(|bounds| (bounds, display.id()))
        })
    }

    fn hide(&mut self, cx: &mut App) {
        let Some(open) = self.open.take() else { return };
        if open.native.can_restore_focus()
            && let Some(previous) = open.previous
        {
            if previous.restore() {
                println!("focus restored");
            } else {
                eprintln!("直前のウィンドウにフォーカスを戻せませんでした。");
            }
        }
        // A window already removed by GPUI needs no further cleanup.
        drop(open.window.update(cx, |_, window, cx| {
            let bounds = window.window_bounds();
            if let WindowBounds::Windowed(bounds) = bounds {
                self.last_bounds = Some(WindowBounds::Windowed(bounds));
                self.last_display = window.display(cx).map(|display| display.id());
                self.model.update(cx, |model, cx| {
                    model.settings.window_bounds = Some(bounds.into());
                    model.persist_settings();
                    cx.notify();
                });
            }
            window.remove_window();
        }));
        // Defer sampling until GPUI releases the window and its renderer.
        cx.defer(|_| println!("idle after hide: {}", memory_label(process_memory().ok())));
    }

    fn reset_position(&self, cx: &mut App) {
        let Some(open) = &self.open else { return };
        self.model.update(cx, |model, cx| {
            model.status = match open.native.center_on_primary_work_area() {
                Ok(()) => {
                    model.settings.window_bounds = None;
                    model.persist_settings();
                    Message::new("位置をリセットしました", "Window position reset")
                }
                Err(error) => Message::new(
                    format!("位置をリセットできませんでした · {error}"),
                    format!("Could not reset window position · {error}"),
                ),
            };
            cx.notify();
        });
    }

    fn refresh_memory(&mut self, cx: &mut App) {
        let usage = process_memory().ok();
        if let Some(open) = &self.open {
            println!("visible: {}", memory_label(usage));
            open.view
                .update(cx, |overlay, cx| overlay.set_visible_memory(usage, cx));
        } else {
            self.idle_memory = usage;
            println!("idle: {}", memory_label(usage));
        }
    }
}

fn fit_saved_bounds(bounds: Bounds<Pixels>, work_area: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    let overlap = bounds.intersect(&work_area).size;
    if overlap.width <= px(0.) || overlap.height <= px(0.) {
        return None;
    }
    let size = size(
        bounds.size.width.min(work_area.size.width),
        bounds.size.height.min(work_area.size.height),
    );
    Some(Bounds {
        origin: bounds
            .origin
            .clamp(&work_area.origin, &(work_area.bottom_right() - size.into())),
        size,
    })
}

pub fn memory_label(usage: Option<MemoryUsage>) -> String {
    usage.map_or_else(
        || "計測できませんでした".to_owned(),
        |usage| usage.to_string(),
    )
}

async fn run_self_test(desktop: &mut Desktop, cx: &mut AsyncApp) -> bool {
    let idle_ok = sample("idle", cx).await;
    cx.update(|cx| desktop.show(None, false, false, cx));

    let native = desktop.open.as_ref().map(|open| open.native);
    let style_ok = native.is_some_and(OverlayWindow::is_visible_borderless_topmost);
    println!("visible HWND is borderless and topmost: {style_ok}");
    let visible_ok = sample("visible", cx).await;

    cx.update(|cx| desktop.handle(&Command::Hide, cx));
    let hidden_ok = sample("idle after hide", cx).await;
    let destroyed = native.is_some_and(|native| !native.exists());
    println!("overlay HWND destroyed: {destroyed}");

    desktop.resident.tray_ready
        && desktop.resident.hotkey.is_some()
        && idle_ok
        && style_ok
        && visible_ok
        && hidden_ok
        && destroyed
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

#[cfg(test)]
mod tests {
    use gpui_kit::point;

    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(width), px(height)),
        }
    }

    #[test]
    fn keeps_position_on_a_connected_secondary_display() {
        let saved = rect(-1100., 100., 720., 560.);
        assert_eq!(
            fit_saved_bounds(saved, rect(-1280., 0., 1280., 984.)),
            Some(saved)
        );
    }

    #[test]
    fn clamps_to_the_work_area() {
        assert_eq!(
            fit_saved_bounds(rect(1500., -50., 720., 560.), rect(0., 0., 1920., 1040.)),
            Some(rect(1200., 0., 720., 560.))
        );
    }

    #[test]
    fn shrinks_to_a_smaller_work_area() {
        let work_area = rect(50., 30., 640., 480.);
        assert_eq!(
            fit_saved_bounds(rect(100., 60., 720., 560.), work_area),
            Some(work_area)
        );
    }

    #[test]
    fn rejects_positions_outside_the_work_area() {
        let work_area = rect(0., 0., 1920., 1040.);
        assert_eq!(
            fit_saved_bounds(rect(-1280., 0., 720., 560.), work_area),
            None
        );
        assert_eq!(
            fit_saved_bounds(rect(1920., 0., 720., 560.), work_area),
            None
        );
    }
}
