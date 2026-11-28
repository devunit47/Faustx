use std::{
    cell::Cell,
    process::ExitCode,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

use faustx_win32::{
    Command, ForegroundWindow, HotkeyPress, MemoryUsage, OverlayWindow, Resident,
    app_data_directory, cursor_monitor, cursor_position, process_cpu_time, process_memory,
    validate_hotkey_spec,
};
use futures::{StreamExt, channel::mpsc::UnboundedSender};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, DisplayId, Entity, Pixels, Point, QuitMode,
    Size, WindowBounds, WindowKind, WindowOptions, point, px, size,
};

use crate::{
    model::{ClipboardLoad, Message, Model},
    overlay::{
        Overlay, OverlayInfo,
        toast::{self, Toast},
    },
    settings::{OverlayPositionMode, SavedWindowBounds, ToastCorner, WindowSizePreset},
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
            let (resident, commands, events) = if self_test {
                Resident::start_for_self_test()
            } else {
                Resident::start_with_hotkey(preferred, state.settings.poe_only_hotkey)
            };
            report_resident(&resident);

            if let Some(spec) = preferred
                && !validate_hotkey_spec(spec)
                    .is_ok_and(|label| resident.hotkey.as_ref() == Some(&label))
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
            let last_bounds = state
                .settings
                .window_bounds
                .and_then(SavedWindowBounds::bounds);
            theme::apply(palette, cx);
            if let Some(updates) = updates {
                observe_worker(&model, updates, cx);
            }
            if !self_test {
                let commands = commands.clone();
                cx.observe(&model, move |_, _| {
                    drop(commands.unbounded_send(Command::SyncToast));
                })
                .detach();
            }
            let mut desktop = Desktop {
                resident,
                commands,
                open: None,
                toast: None,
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
                        cx.update(|cx| desktop.show(ForegroundWindow::capture(), true, cx));
                    }
                    if desktop.open.is_none()
                        && !desktop.resident.tray_ready
                        && desktop.resident.hotkey.is_none()
                    {
                        cx.update(|cx| cx.quit());
                        return;
                    }
                    app_outcome.set(ExitCode::SUCCESS);
                    desktop.run_commands(events, cx).await;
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

fn report_resident(resident: &Resident) {
    if resident.tray_ready {
        println!("Faustx はトレイ常駐中です。トレイを左クリックすると表示を切り替えます。");
    } else {
        println!("Faustx のトレイは利用できません。");
    }
    println!(
        "表示切替キー · {}",
        resident.hotkey.as_deref().unwrap_or("未登録")
    );
    if resident.hotkey.is_some() {
        println!("PoE で査定キーを押すと、設定したコピー方式でアイテムを査定します。");
    }
    for warning in &resident.warnings {
        eprintln!("{warning}");
    }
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
    remember_position: bool,
}

struct OpenToast {
    window: AnyWindowHandle,
    view: Entity<Toast>,
    native: OverlayWindow,
    bounds: Option<[i32; 4]>,
    border: u32,
}

struct Desktop {
    resident: Resident,
    commands: UnboundedSender<Command>,
    open: Option<OpenOverlay>,
    toast: Option<OpenToast>,
    last_bounds: Option<WindowBounds>,
    last_display: Option<DisplayId>,
    last_game: Option<faustx_data::GameVersion>,
    idle_memory: Option<MemoryUsage>,
    model: Entity<Model>,
}

impl Desktop {
    async fn run_commands(
        &mut self,
        mut events: futures::channel::mpsc::UnboundedReceiver<Command>,
        cx: &mut AsyncApp,
    ) {
        while let Some(command) = events.next().await {
            match command {
                Command::Hotkey(press) => self.handle_hotkey(press, cx).await,
                Command::SyncToast => self.sync_toast(cx),
                _ => {
                    if cx.update(|cx| self.handle(&command, cx)) {
                        break;
                    }
                }
            }
        }
    }

    fn handle(&mut self, command: &Command, cx: &mut App) -> bool {
        match command {
            Command::Hotkey(_) | Command::SyncToast => {}
            Command::ShowOverlay => {
                if let Some(open) = &self.open {
                    let _activated = open.native.activate();
                } else {
                    self.show(ForegroundWindow::capture(), true, cx);
                }
            }
            Command::Toggle(previous) if self.open.is_none() => {
                self.show(*previous, true, cx);
            }
            Command::Hide if !self.resident.tray_ready && self.resident.hotkey.is_none() => {
                return self.handle(&Command::Quit, cx);
            }
            Command::Toggle(_) | Command::Hide => self.hide(cx),
            Command::OverlayBlurred(native) => {
                if self
                    .open
                    .as_ref()
                    .is_some_and(|open| open.native == *native && !open.view.read(cx).is_pinned())
                    && self.model.read(cx).settings.auto_hide_on_blur
                    && !native.can_restore_focus()
                {
                    return self.handle(&Command::Hide, cx);
                }
            }
            Command::RefreshMemory => self.refresh_memory(cx),
            Command::ResetOverlayPosition => self.reset_position(cx),
            Command::SetHotkey(spec) => self.set_hotkey(spec.as_deref(), cx),
            Command::SetPoeOnly(value) => self.resident.set_poe_only(*value),
            Command::Quit => {
                self.close_toast(cx);
                self.hide(cx);
                cx.quit();
                return true;
            }
        }
        false
    }

    fn sync_toast(&mut self, cx: &mut AsyncApp) {
        let Some((height, corner, border)) = cx.update(|cx| {
            let model = self.model.read(cx);
            let height = toast_height(model)?;
            let palette = model.themes.palette(model.selected_theme_id());
            Some((height, model.settings.toast_corner, palette.window_border))
        }) else {
            cx.update(|cx| self.close_toast(cx));
            return;
        };
        let Some((area, dpi)) =
            OverlayWindow::toast_work_area(self.toast.as_ref().map(|open| open.native))
        else {
            return;
        };
        let bounds = toast_bounds(area, dpi, corner, height);
        if self.toast.is_none() {
            self.toast = cx.update(|cx| self.open_toast(height, border, cx));
        }
        let Some(open) = &mut self.toast else { return };
        if open.border != border {
            open.native.apply_frame_appearance(border);
            open.border = border;
        }
        // Win32 can synchronously deliver move/size events to GPUI.
        if open.bounds != Some(bounds) {
            if let Err(error) = open.native.show_toast_at(bounds) {
                eprintln!("ミニ通知バーを配置できませんでした ({error})");
                cx.update(|cx| self.close_toast(cx));
                return;
            }
            open.bounds = Some(bounds);
        }
        open.view.update(cx, |_, cx| cx.notify());
    }

    fn open_toast(&self, height: u16, border: u32, cx: &mut App) -> Option<OpenToast> {
        let preferred = size(px(f32::from(toast::WIDTH)), px(f32::from(height)));
        let options = WindowOptions {
            kind: WindowKind::PopUp,
            window_bounds: Some(WindowBounds::centered(None, preferred, cx)),
            titlebar: None,
            focus: false,
            show: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let model = self.model.clone();
        let commands = self.commands.clone();
        let mut native = None;
        let (window, view) = gpui_kit::open_window(options, cx, |window, cx| {
            native = OverlayWindow::from_window(window);
            let close_model = model.clone();
            window.on_window_should_close(cx, move |_, cx| {
                close_model.update(cx, |model, cx| {
                    model.workflow.dismiss_toasts();
                    cx.notify();
                });
                false
            });
            cx.new(|_| Toast::new(model, commands))
        })
        .map_err(|error| eprintln!("ミニ通知バーを開けませんでした ({error:#})"))
        .ok()?;
        let configured = native.and_then(|native| match native.configure_toast(border) {
            Ok(()) => Some(native),
            Err(error) => {
                eprintln!("ミニ通知バーを非アクティブにできませんでした ({error})");
                None
            }
        });
        if let Some(native) = configured {
            Some(OpenToast {
                window,
                view,
                native,
                bounds: None,
                border,
            })
        } else {
            drop(window.update(cx, |_, window, _| window.remove_window()));
            None
        }
    }

    fn close_toast(&mut self, cx: &mut App) {
        if let Some(open) = self.toast.take() {
            drop(
                open.window
                    .update(cx, |_, window, _| window.remove_window()),
            );
        }
    }

    async fn handle_hotkey(&mut self, press: HotkeyPress, cx: &mut AsyncApp) {
        if press.game.is_none() && self.open.is_some() {
            cx.update(|cx| self.hide(cx));
            return;
        }
        let mode = cx.update(|cx| self.model.read(cx).settings.copy_mode);
        let result = cx
            .background_executor()
            .spawn(async move { press.copy_item(mode) })
            .await;
        if press.game.is_some() && ForegroundWindow::capture() != press.previous {
            return;
        }
        cx.update(|cx| {
            let loaded = self.model.update(cx, |model, cx| {
                let loaded = model.apply_hotkey_copy(result, press.game);
                model.persist_settings();
                cx.notify();
                loaded
            });
            match hotkey_action(self.open.is_some(), loaded) {
                HotkeyAction::Show => self.show(press.previous, true, cx),
                HotkeyAction::Hide => self.hide(cx),
                HotkeyAction::Refresh => {
                    if let Some(open) = &mut self.open {
                        self.last_game = press.game;
                        open.previous = press.previous;
                        drop(open.window.update(cx, |_, window, cx| {
                            open.view.update(cx, |view, cx| {
                                view.refresh_appraisal(press.game, window, cx);
                            });
                        }));
                        let _activated = open.native.activate();
                    }
                }
                HotkeyAction::Keep => {}
            }
        });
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

    fn show(&mut self, previous: Option<ForegroundWindow>, focus: bool, cx: &mut App) {
        self.idle_memory = process_memory().ok();
        let preset = self.model.read(cx).settings.window_size;
        let preferred = preset.unwrap_or_default().size();
        let overlay_size = cx.primary_display().map_or(preferred, |display| {
            let work_area = display.visible_bounds().size;
            size(
                preferred.width.min(work_area.width),
                preferred.height.min(work_area.height),
            )
        });
        let remember_position =
            self.model.read(cx).settings.position_mode == OverlayPositionMode::Remembered;
        let bounds = if remember_position {
            self.restored_bounds(preset, cx)
        } else {
            cursor_bounds(preferred, cx)
        };
        let (window_bounds, display_id) = bounds.map_or_else(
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
                self.resident.set_overlay(Some(native));
                if focus && !native.activate() {
                    eprintln!("Windows がオーバーレイのフォーカス移動を許可しませんでした。");
                }
                self.open = Some(OpenOverlay {
                    window,
                    view,
                    native,
                    previous,
                    remember_position,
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

    fn restored_bounds(
        &self,
        preset: Option<WindowSizePreset>,
        cx: &App,
    ) -> Option<(Bounds<Pixels>, DisplayId)> {
        let Some(WindowBounds::Windowed(mut bounds)) = self.last_bounds else {
            return None;
        };
        let mut displays = cx.displays();
        // Window coordinates on Windows are scaled for the window's display.
        displays.sort_by_key(|display| Some(display.id()) != self.last_display);
        displays.into_iter().find_map(|display| {
            let area = display.visible_bounds();
            let mut fitted = fit_saved_bounds(bounds, area)?;
            if let Some(preset) = preset {
                bounds.size = preset.size();
                fitted = fit_saved_bounds(bounds, area)?;
            }
            Some((fitted, display.id()))
        })
    }

    fn hide(&mut self, cx: &mut App) {
        let Some(open) = self.open.take() else { return };
        self.resident.set_overlay(None);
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
            if open.remember_position
                && let WindowBounds::Windowed(bounds) = bounds
            {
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

    fn reset_position(&mut self, cx: &mut App) {
        let Some(open) = &self.open else { return };
        self.model.update(cx, |model, cx| {
            model.status = match open.native.center_on_primary_work_area() {
                Ok(()) => {
                    self.last_bounds = None;
                    self.last_display = None;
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

fn toast_height(model: &Model) -> Option<u16> {
    let whispers = model.workflow.toast_whispers().count();
    let live = model.workflow.toast_live_notices().count();
    (model.settings.toast_notifications && (whispers > 0 || live > 0))
        .then(|| toast::height(whispers, live))
}

fn toast_bounds(
    [left, top, right, bottom]: [i32; 4],
    dpi: u32,
    corner: ToastCorner,
    height: u16,
) -> [i32; 4] {
    let physical = |pixels| {
        let scaled = (i64::from(pixels) * i64::from(dpi) + 48) / 96;
        i32::try_from(scaled).unwrap_or(i32::MAX)
    };
    let space_x = right - left;
    let space_y = bottom - top;
    let gap_x = physical(16).min((space_x - 1) / 2);
    let gap_y = physical(16).min((space_y - 1) / 2);
    let width = physical(toast::WIDTH).min(space_x - 2 * gap_x);
    let height = physical(height).min(space_y - 2 * gap_y);
    let x = match corner {
        ToastCorner::TopLeft | ToastCorner::BottomLeft => left + gap_x,
        ToastCorner::TopRight | ToastCorner::BottomRight => right - gap_x - width,
    };
    let y = match corner {
        ToastCorner::TopLeft | ToastCorner::TopRight => top + gap_y,
        ToastCorner::BottomLeft | ToastCorner::BottomRight => bottom - gap_y - height,
    };
    [x, y, width, height]
}

pub fn resize_overlay(
    model: &Entity<Model>,
    native: OverlayWindow,
    preset: WindowSizePreset,
    cx: &mut AsyncApp,
) {
    let (width, height) = preset.dimensions();
    // SetWindowPos delivers WM_SIZE synchronously. GPUI must be free to update
    // the window's viewport while Win32 is processing the resize.
    let result = native.resize_in_work_area(width, height);
    model.update(cx, |model, cx| {
        match result {
            Ok(()) => {
                model.settings.window_size = Some(preset);
                model.persist_settings();
            }
            Err(error) => {
                model.status = Message::new(
                    format!("ウィンドウサイズを変更できませんでした · {error}"),
                    format!("Could not resize the window · {error}"),
                );
            }
        }
        cx.notify();
    });
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HotkeyAction {
    Show,
    Refresh,
    Hide,
    Keep,
}

fn hotkey_action(open: bool, loaded: ClipboardLoad) -> HotkeyAction {
    match (open, loaded) {
        (false, _) => HotkeyAction::Show,
        (true, ClipboardLoad::New) => HotkeyAction::Refresh,
        (true, ClipboardLoad::Same) => HotkeyAction::Hide,
        (true, ClipboardLoad::Ignored) => HotkeyAction::Keep,
    }
}

#[allow(clippy::cast_precision_loss)] // Win32 screen coordinates fit in f32 at desktop resolutions.
fn cursor_bounds(preferred: Size<Pixels>, cx: &App) -> Option<(Bounds<Pixels>, DisplayId)> {
    let cursor = cursor_position()?;
    let (monitor, dpi) = cursor_monitor(cursor)?;
    let display = cx
        .displays()
        .into_iter()
        .find(|display| u64::from(display.id()) == monitor)?;
    let scale = dpi as f32 / 96.;
    let cursor = point(px(cursor.0 as f32 / scale), px(cursor.1 as f32 / scale));
    Some((
        near_cursor_bounds(cursor, preferred, display.visible_bounds()),
        display.id(),
    ))
}

fn near_cursor_bounds(
    cursor: Point<Pixels>,
    preferred: Size<Pixels>,
    work_area: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let gap = px(12.);
    let size = size(
        preferred.width.min(work_area.size.width),
        preferred.height.min(work_area.size.height),
    );
    let right = cursor.x + gap;
    let x = if right + size.width <= work_area.right() {
        right
    } else {
        cursor.x - gap - size.width
    };
    Bounds {
        origin: point(x, cursor.y)
            .clamp(&work_area.origin, &(work_area.bottom_right() - size.into())),
        size,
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
    cx.update(|cx| desktop.show(None, false, cx));

    let native = desktop.open.as_ref().map(|open| open.native);
    let style_ok = native.is_some_and(OverlayWindow::is_visible_borderless_topmost);
    println!("visible HWND is borderless and topmost: {style_ok}");
    let presets_ok = verify_window_presets(desktop, cx);
    println!("window presets resize the same borderless and topmost HWND: {presets_ok}");
    let visible_ok = sample("visible", cx).await;

    cx.update(|cx| desktop.handle(&Command::Hide, cx));
    let hidden_ok = sample("idle after hide", cx).await;
    let destroyed = native.is_some_and(|native| !native.exists());
    println!("overlay HWND destroyed: {destroyed}");
    let toast_ok = verify_toast(desktop, cx).await;

    desktop.resident.tray_ready
        && desktop.resident.hotkey.is_some()
        && idle_ok
        && style_ok
        && presets_ok
        && visible_ok
        && hidden_ok
        && destroyed
        && toast_ok
}

async fn verify_toast(desktop: &mut Desktop, cx: &mut AsyncApp) -> bool {
    use crate::worker::{Event, workflow::WorkflowUpdate};
    use faustx_core::whisper::parse_client_log_line;

    let Some(event) = parse_client_log_line(
        "@From SelfTestBuyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
    ) else {
        return false;
    };
    let foreground = ForegroundWindow::capture();
    desktop.model.update(cx, |model, cx| {
        model.receive(Event::Workflow(WorkflowUpdate::MonitoringLog(true)));
        model.receive(Event::Workflow(WorkflowUpdate::LogEvents(vec![event])));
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
                let width = px(f32::from(toast::WIDTH));
                let height = px(f32::from(toast::height(1, 0)));
                (width - px(1.)..=width + px(1.)).contains(&actual.width)
                    && (height - px(1.)..=height + px(1.)).contains(&actual.height)
            })
            .unwrap_or(false)
    });
    println!("toast viewport matches the notification count: {viewport_ok}");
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
    let Some(open) = &desktop.open else {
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
        let bounds_match = open
            .window
            .update(cx, |_, window, cx| {
                let preferred = preset.size();
                let actual = window.viewport_size();
                let work_area = window
                    .display(cx)
                    .map_or(preferred, |display| display.visible_bounds().size);
                let width = preferred.width.min(work_area.width);
                let height = preferred.height.min(work_area.height);
                (width - px(1.)..=width + px(1.)).contains(&actual.width)
                    && (height - px(1.)..=height + px(1.)).contains(&actual.height)
            })
            .unwrap_or(false);
        settings_match && bounds_match && open.native.is_visible_borderless_topmost()
    })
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
    fn anchors_to_each_work_area_corner_and_scales_on_high_dpi() {
        let area = [-1280, -100, 0, 860];
        let height = toast::height(1, 1);
        assert_eq!(height, 156);
        for (corner, x, y) in [
            (ToastCorner::TopLeft, -1264, -84),
            (ToastCorner::TopRight, -376, -84),
            (ToastCorner::BottomLeft, -1264, 688),
            (ToastCorner::BottomRight, -376, 688),
        ] {
            assert_eq!(toast_bounds(area, 96, corner, height), [x, y, 360, 156]);
        }
        assert_eq!(
            toast_bounds(area, 144, ToastCorner::BottomRight, height),
            [-564, 602, 540, 234]
        );
        assert_eq!(
            toast_bounds([10, 20, 210, 120], 96, ToastCorner::BottomRight, height),
            [26, 36, 168, 68]
        );
        assert!(toast::height(30, 30) <= 320);
    }

    #[test]
    fn stops_requesting_a_toast_after_the_last_notification_is_removed() {
        use crate::worker::{Event, workflow::WorkflowUpdate};
        use faustx_core::whisper::parse_client_log_line;

        let mut model = Model::new(None, None);
        assert_eq!(toast_height(&model), None);
        model.receive(Event::Workflow(WorkflowUpdate::MonitoringLog(true)));
        let event = parse_client_log_line(
            "@From Buyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
        )
        .unwrap();
        model.receive(Event::Workflow(WorkflowUpdate::LogEvents(vec![event])));
        assert_eq!(toast_height(&model), Some(toast::height(1, 0)));
        let id = model.workflow.whispers.front().unwrap().id;
        model.workflow.dismiss_whisper(id);
        assert_eq!(toast_height(&model), None);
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

    #[test]
    fn places_overlay_on_either_side_of_cursor_and_clamps_to_work_area() {
        let area = rect(-1280., -100., 1280., 984.);
        let preferred = size(px(760.), px(560.));
        assert_eq!(
            near_cursor_bounds(point(px(-1200.), px(-120.)), preferred, area),
            rect(-1188., -100., 760., 560.)
        );
        assert_eq!(
            near_cursor_bounds(point(px(-10.), px(870.)), preferred, area),
            rect(-782., 324., 760., 560.)
        );
        let small_area = rect(30., 20., 640., 480.);
        assert_eq!(
            near_cursor_bounds(point(px(340.), px(240.)), preferred, small_area),
            small_area
        );
    }

    #[test]
    fn refreshes_open_overlay_for_a_new_item_and_toggles_for_a_duplicate() {
        assert_eq!(hotkey_action(false, ClipboardLoad::New), HotkeyAction::Show);
        assert_eq!(
            hotkey_action(true, ClipboardLoad::New),
            HotkeyAction::Refresh
        );
        assert_eq!(hotkey_action(true, ClipboardLoad::Same), HotkeyAction::Hide);
        assert_eq!(
            hotkey_action(true, ClipboardLoad::Ignored),
            HotkeyAction::Keep
        );
    }
}
