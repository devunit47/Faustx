use std::{
    cell::Cell,
    process::ExitCode,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

use faustx_data::GameVersion;
use faustx_win32::{
    ChatError, ChatTarget, Command, CopyMode, ForegroundWindow, HotkeyPress, MemoryUsage,
    OverlayWindow, Resident, clipboard_sequence_number, cursor_monitor, cursor_position,
    process_cpu_time, process_memory, read_changed_external_clipboard_text, send_chat_command,
    validate_hotkey_spec, write_clipboard_text,
};
use futures::{StreamExt, channel::mpsc::UnboundedSender};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AssetSource, AsyncApp, Bounds, DisplayId, Entity,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    QuitMode, Size, Task, WindowBounds, WindowKind, WindowOptions, point, px, size,
};

use crate::{
    diagnostics,
    model::{ClipboardLoad, Message, ModBounds, ModRow, Model, chat_error_message},
    overlay::{
        Overlay, OverlayInfo,
        toast::{self, Toast},
    },
    settings::{
        ChatMode, MinimizeBehavior, OverlayPositionMode, PriceWindowHeight, PriceWindowSizePreset,
        SavedWindowBounds, Settings, ToastCorner, WindowSizePreset,
    },
    theme, worker,
};

gpui_kit::assets::icon_assets!(
    OverlayIcons,
    [
        Pin,
        Minus,
        ClipboardPaste,
        BookmarkPlus,
        Scale,
        Clock,
        Settings,
        ChevronDown,
        ChevronRight,
        ChevronUp,
        FolderOpen,
        Folder,
        ExternalLink,
        Close,
        Loader
    ]
);

struct AppAssets;

pub(crate) const HEADER_ICON: &str = "icons/faustx-16.png";

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == HEADER_ICON {
            return Ok(Some(
                include_bytes!("../../../assets/icons/faustx-16.png")
                    .as_slice()
                    .into(),
            ));
        }
        OverlayIcons.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        let mut paths = OverlayIcons.list(path)?;
        if HEADER_ICON.starts_with(path) {
            paths.push(HEADER_ICON.into());
        }
        Ok(paths)
    }
}

#[cfg(test)]
#[test]
fn every_used_icon_is_available() -> gpui_kit::Result<()> {
    use gpui_kit::assets::IconName;

    // Includes component-provided clear and loading controls.
    let icons = [
        IconName::Pin,
        IconName::Minus,
        IconName::ClipboardPaste,
        IconName::BookmarkPlus,
        IconName::Scale,
        IconName::Clock,
        IconName::Settings,
        IconName::ChevronDown,
        IconName::ChevronRight,
        IconName::ChevronUp,
        IconName::FolderOpen,
        IconName::Folder,
        IconName::ExternalLink,
        IconName::Close,
        IconName::Loader,
    ];
    let listed = AppAssets.list("icons/")?;
    for path in icons
        .into_iter()
        .map(IconName::path)
        .chain([HEADER_ICON.into()])
    {
        assert!(listed.contains(&path));
        assert!(
            AppAssets
                .load(&path)?
                .is_some_and(|bytes| !bytes.is_empty()),
            "{path}"
        );
    }
    assert_eq!(listed.len(), icons.len() + 1);
    Ok(())
}

#[cfg(test)]
#[test]
fn header_icon_loads_as_a_multicolor_png() -> gpui_kit::Result<()> {
    use gpui_kit::{Image, ImageFormat, SvgRenderer};
    use std::sync::Arc;

    let bytes = AppAssets
        .load(HEADER_ICON)?
        .ok_or_else(|| std::io::Error::other("missing header icon"))?;
    let image = Image::from_bytes(ImageFormat::Png, bytes.into_owned())
        .to_image_data(SvgRenderer::new(Arc::new(AppAssets)))?;
    assert_eq!(image.size(0), size(16_u32.into(), 16_u32.into()));
    let pixels = image.as_bytes(0).unwrap_or_default();
    assert_eq!(pixels.len(), 16 * 16 * 4);
    assert!(pixels[3] < 255);
    let (pixels, _) = pixels.as_chunks::<4>();
    assert!(pixels.contains(&[255; 4]));
    assert!(pixels.contains(&[255, 249, 126, 255]));
    Ok(())
}

pub fn run(
    self_test: bool,
    startup: Option<Surface>,
    data_dir: Option<std::path::PathBuf>,
    settings: (Settings, Option<String>),
) -> ExitCode {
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
        .with_assets(AppAssets)
        .run(move |cx| {
            cx.set_quit_mode(QuitMode::Explicit);
            gpui_kit::init(cx);
            log::info!("{}", diagnostics::environment(settings.0.locale));
            let startup_crashes = data_dir
                .as_deref()
                .map(diagnostics::log_directory)
                .map_or_else(Vec::new, |directory| {
                    diagnostics::unacknowledged(&directory)
                        .inspect_err(|error| {
                            log::warn!("could not scan crash reports: {}", error.kind());
                        })
                        .unwrap_or_default()
                });
            let (jobs, updates) = start_worker(data_dir.clone(), settings.0.game);
            let mut state = Model::with_settings(jobs, data_dir, settings);
            if !startup_crashes.is_empty() {
                state.crash_notice = Some(Message::new(
                    "前回は異常終了しました",
                    "Faustx previously crashed",
                ));
            }
            let pinned = state.settings.hotkey.as_deref();
            let unpinned = state.settings.unpinned_hotkey.as_deref();
            let (mut resident, commands, events) = if self_test {
                Resident::start_for_self_test()
            } else {
                Resident::start_with_hotkeys(pinned, unpinned, state.settings.poe_only_hotkey)
            };
            if !self_test {
                configure_startup_hotkeys(&mut state, &mut resident);
            }
            resident.set_tray_locale(state.locale);
            report_resident(&resident);
            state.active_hotkey.clone_from(&resident.hotkey);
            state.unpinned_hotkey.clone_from(&resident.unpinned_hotkey);
            state
                .main_window_hotkey
                .clone_from(&resident.main_window_hotkey);
            let model = cx.new(|_| state);
            if !self_test {
                model.update(cx, |model, cx| model.check_for_update(false, cx));
            }
            let appearance = model.read(cx).appearance();
            theme::apply(&appearance, cx);
            if let Some(updates) = updates {
                observe_worker(&model, updates, cx);
            }
            if !self_test {
                observe_trade_clipboard(&model, cx);
                let commands = commands.clone();
                let mut tray_locale = model.read(cx).locale;
                cx.observe(&model, move |model, cx| {
                    let locale = model.read(cx).locale;
                    if tray_locale != locale {
                        tray_locale = locale;
                        drop(commands.unbounded_send(Command::SetTrayLocale(locale)));
                    }
                    drop(commands.unbounded_send(Command::SyncToast));
                })
                .detach();
            }
            let desktop = Desktop {
                resident,
                commands,
                windows: [None, None],
                toast: None,
                chat_feedback: Task::ready(()),
                startup_crashes,
                last_display: [None, None],
                idle_memory: process_memory().ok(),
                memory_timer: None,
                model,
            };
            log::info!("idle: {}", memory_label(desktop.idle_memory));

            cx.spawn(async move |cx| {
                desktop
                    .run_startup(self_test, startup, events, &app_outcome, cx)
                    .await;
            })
            .detach();
        });

    // There is no watchdog receiver in a normal run.
    let _watchdog_notification = watchdog_done.send(());
    outcome.get()
}

pub(crate) fn ensure_font_names(entity: &Entity<Model>, cx: &mut App) {
    if let Some(appearance) = entity.update(cx, |model, cx| {
        if model.load_available_fonts(|| cx.text_system().all_font_names()) {
            cx.notify();
            Some(model.appearance())
        } else {
            None
        }
    }) {
        theme::apply(&appearance, cx);
    }
}

fn configure_startup_hotkeys(state: &mut Model, resident: &mut Resident) {
    if let Some(spec) = state.settings.main_window_hotkey.as_deref()
        && let Err(error) =
            resident.set_main_window_hotkey(Some(spec), chat_hotkey_specs(&state.settings))
    {
        resident
            .warnings
            .push(format!("{spec} を設定できませんでした ({error})"));
    }
    state.hotkey_status = startup_hotkey_status(&state.settings, resident);
    if state.hotkey_status.is_some() {
        log::warn!("startup hotkeys differ from saved assignments");
    }
    sync_chat_shortcuts(state, resident);
}

fn startup_hotkey_status(settings: &Settings, resident: &Resident) -> Option<Message> {
    [
        (settings.hotkey.as_deref(), &resident.hotkey),
        (
            settings.unpinned_hotkey.as_deref(),
            &resident.unpinned_hotkey,
        ),
        (
            settings.main_window_hotkey.as_deref(),
            &resident.main_window_hotkey,
        ),
    ]
    .into_iter()
    .any(|(spec, active)| {
        spec.is_some_and(|spec| {
            !validate_hotkey_spec(spec).is_ok_and(|label| active.as_ref() == Some(&label))
        })
    })
    .then(|| {
        Message::new(
            "保存済みのキーと現在の割り当てが異なります",
            "Current shortcuts differ from the saved assignments",
        )
    })
}

fn report_resident(resident: &Resident) {
    log::info!(
        "resident tray={} hotkey_pinned={} hotkey_unpinned={} hotkey_main_window={}",
        resident.tray_ready,
        resident.hotkey.is_some(),
        resident.unpinned_hotkey.is_some(),
        resident.main_window_hotkey.is_some(),
    );
    if !resident.warnings.is_empty() {
        log::warn!("resident startup warnings={}", resident.warnings.len());
    }
}

fn start_worker(
    directory: Option<std::path::PathBuf>,
    initial_game: GameVersion,
) -> (
    Option<worker::Jobs>,
    Option<futures::channel::mpsc::UnboundedReceiver<worker::Event>>,
) {
    match worker::start(directory, initial_game) {
        Ok((jobs, updates)) => {
            log::info!("core worker started");
            (Some(jobs), Some(updates))
        }
        Err(error) => {
            log::error!("ワーカーを起動できませんでした ({error})");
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
                    let previous_deadline = model.trade_retry_deadline();
                    model.receive(event);
                    cx.notify();
                    if previous_deadline != model.trade_retry_deadline()
                        && let Some(wait) = model.trade_retry_wait()
                    {
                        cx.spawn(async move |model, cx| {
                            cx.background_executor().timer(wait).await;
                            drop(model.update(cx, |_, cx| cx.notify()));
                        })
                        .detach();
                    }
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

fn observe_trade_clipboard(model: &Entity<Model>, cx: &mut App) {
    let mut watcher = model
        .read(cx)
        .watches_copied_trade_urls()
        .then(|| watch_trade_clipboard(model, cx));
    cx.observe(model, move |model, cx| {
        match (
            model.read(cx).watches_copied_trade_urls(),
            watcher.is_some(),
        ) {
            (true, false) => watcher = Some(watch_trade_clipboard(&model, cx)),
            (false, true) => watcher = None,
            _ => {}
        }
    })
    .detach();
}

fn watch_trade_clipboard(model: &Entity<Model>, cx: &mut App) -> Task<()> {
    let model = model.downgrade();
    let mut previous = clipboard_sequence_number();
    cx.spawn(async move |cx| {
        let executor = cx.background_executor().clone();
        loop {
            executor.timer(Duration::from_millis(500)).await;
            let sequence = clipboard_sequence_number();
            let mut copied = None;
            if sequence != 0 && sequence != previous {
                let ready = model.update(cx, |model, _| model.dictionary.is_some());
                if matches!(ready, Ok(true))
                    && let Some((current, text)) = executor
                        .spawn(async move { read_changed_external_clipboard_text(previous) })
                        .await
                {
                    previous = current;
                    copied = text;
                }
            }
            if model
                .update(cx, |model, cx| {
                    let expires = model.clipboard_trade.expire_feedback(Instant::now());
                    let updated = copied
                        .as_deref()
                        .is_some_and(|text| model.notice_copied_trade_url(previous, text));
                    if expires || updated {
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        }
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Surface {
    Main,
    Price,
}

struct OpenOverlay {
    window: AnyWindowHandle,
    view: Entity<Overlay>,
    native: OverlayWindow,
    previous: Option<ForegroundWindow>,
    chat_origin: Option<(ForegroundWindow, GameVersion)>,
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
    windows: [Option<OpenOverlay>; 2],
    toast: Option<OpenToast>,
    chat_feedback: Task<()>,
    startup_crashes: Vec<std::path::PathBuf>,
    last_display: [Option<DisplayId>; 2],
    idle_memory: Option<MemoryUsage>,
    memory_timer: Option<Task<()>>,
    model: Entity<Model>,
}

impl Desktop {
    async fn run_startup(
        mut self,
        self_test: bool,
        startup: Option<Surface>,
        events: futures::channel::mpsc::UnboundedReceiver<Command>,
        outcome: &Cell<ExitCode>,
        cx: &mut AsyncApp,
    ) {
        if self_test {
            let passed = run_self_test(&mut self, cx).await;
            outcome.set(if passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
            self.handle(&Command::Quit, cx);
            return;
        }
        if let Some(surface) = startup {
            self.show(surface, ForegroundWindow::capture(), true, None, cx);
        }
        if !self.startup_crashes.is_empty() {
            self.sync_toast(cx);
        }
        if self.windows.iter().all(Option::is_none)
            && !self.resident.tray_ready
            && self.resident.hotkey.is_none()
            && self.resident.main_window_hotkey.is_none()
        {
            cx.update(|cx| cx.quit());
            return;
        }
        outcome.set(ExitCode::SUCCESS);
        self.run_commands(events, cx).await;
    }

    async fn run_commands(
        &mut self,
        mut events: futures::channel::mpsc::UnboundedReceiver<Command>,
        cx: &mut AsyncApp,
    ) {
        while let Some(command) = events.next().await {
            match command {
                Command::Hotkey(press) => self.handle_hotkey(press, cx).await,
                Command::ChatHotkey(target, template) => {
                    if ForegroundWindow::capture() == Some(target) {
                        let command = cx.update(|cx| {
                            self.model
                                .read(cx)
                                .workflow
                                .resolve_chat_command(&template, target.game_version())
                        });
                        match command {
                            Ok(command) => {
                                self.handle_chat(
                                    command,
                                    Some(ChatTarget::Foreground(target)),
                                    false,
                                    false,
                                    cx,
                                )
                                .await;
                            }
                            Err(message) => self.show_chat_feedback(message, true, cx),
                        }
                    }
                }
                Command::ChatAction {
                    text,
                    game,
                    copy_only,
                    toast,
                } => {
                    self.handle_chat(text, Some(ChatTarget::Activate(game)), copy_only, toast, cx)
                        .await;
                }
                Command::PriceChatAction { text, game } => {
                    let target =
                        self.open(Surface::Price)
                            .and_then(|open| match open.chat_origin {
                                Some((window, origin_game)) if origin_game == game => {
                                    Some(ChatTarget::ActivateWindow(window))
                                }
                                Some(_) => None,
                                None => Some(ChatTarget::Activate(Some(game))),
                            });
                    self.handle_chat(text, target, false, true, cx).await;
                }
                Command::SyncToast => self.sync_toast(cx),
                _ => {
                    if self.handle(&command, cx) {
                        break;
                    }
                }
            }
        }
    }

    fn handle(&mut self, command: &Command, cx: &mut AsyncApp) -> bool {
        // Native window changes can dispatch GPUI events synchronously. Keep
        // them outside App updates, including when reading model settings below.
        match command {
            Command::Hotkey(_)
            | Command::ChatHotkey(..)
            | Command::ChatAction { .. }
            | Command::PriceChatAction { .. }
            | Command::SyncToast => {}
            Command::SyncChatShortcuts => self.model.update(cx, |model, cx| {
                sync_chat_shortcuts(model, &self.resident);
                cx.notify();
            }),
            Command::ShowOverlay => self.show_main(ForegroundWindow::capture(), cx),
            Command::ShowFromTray { previous, settings } => {
                self.show_from_tray(*previous, *settings, cx);
            }
            Command::SetTrayLocale(locale) => self.resident.set_tray_locale(*locale),
            Command::ShowPriceCheck => self.show_price_check(ForegroundWindow::capture(), None, cx),
            Command::MinimizeMain => {
                if let Some(open) = self.open(Surface::Main) {
                    let behavior = cx.update(|cx| self.model.read(cx).settings.minimize_behavior);
                    if behavior == MinimizeBehavior::Tray && self.resident.tray_ready {
                        self.hide_main_to_tray(cx);
                    } else {
                        open.native.minimize();
                    }
                }
            }
            Command::SetTopmost(native, pinned) => {
                if self.surface_for(*native) == Some(Surface::Main)
                    && let Err(error) = native.set_topmost(*pinned)
                {
                    log::warn!("メイン画面の最前面設定を変更できませんでした ({error})");
                }
            }
            Command::SetPricePinned(native, pinned) => {
                if self.open(Surface::Price).is_some_and(|open| {
                    open.native == *native
                        && cx.update(|cx| open.view.read(cx).is_pinned() == *pinned)
                }) {
                    self.sync_outside_click_watch(cx);
                }
            }
            Command::HideWindow(native) => match self.surface_for(*native) {
                Some(Surface::Main) if self.resident.tray_ready => self.hide_main_to_tray(cx),
                Some(Surface::Main) => return self.quit(cx),
                Some(Surface::Price) => self.hide(Surface::Price, true, cx),
                None => {}
            },
            Command::OverlayBlurred(native) => {
                // Focus can move to a native popup without leaving Price Check.
                if self.outside_click_target(cx) == Some(*native)
                    && (!native.can_restore_focus()
                        || self
                            .open(Surface::Main)
                            .is_some_and(|main| main.native.is_foreground()))
                {
                    self.hide(Surface::Price, false, cx);
                }
            }
            Command::OutsideClick(native) => {
                if self.outside_click_target(cx) == Some(*native) {
                    self.hide(Surface::Price, false, cx);
                }
            }
            Command::OverlayVisibilityChanged(native) => {
                if self.surface_for(*native).is_some() {
                    self.sync_memory_sampling(cx);
                }
            }
            Command::ResetOverlayPosition => self.reset_position(cx),
            Command::SetHotkey(spec) | Command::SetUnpinnedHotkey(spec) => {
                let pinned = matches!(command, Command::SetHotkey(_));
                let result = self.resident.set_hotkey(pinned, spec.as_deref());
                self.save_hotkeys(result, false, cx);
            }
            Command::SetMainWindowHotkey(spec) => {
                let result = cx.update(|cx| {
                    self.resident.set_main_window_hotkey(
                        spec.as_deref(),
                        chat_hotkey_specs(&self.model.read(cx).settings),
                    )
                });
                self.save_hotkeys(result, true, cx);
            }
            Command::SwapHotkeys => {
                let result = self.resident.swap_hotkeys();
                self.save_hotkeys(result, false, cx);
            }
            Command::SetPoeOnly(value) => self.resident.set_poe_only(*value),
            Command::Quit => return self.quit(cx),
        }
        if self.windows.iter().all(Option::is_none)
            && !self.resident.tray_ready
            && self.resident.hotkey.is_none()
            && self.resident.main_window_hotkey.is_none()
        {
            return self.quit(cx);
        }
        false
    }

    fn quit(&mut self, cx: &mut AsyncApp) -> bool {
        self.close_toast(cx);
        self.hide(Surface::Price, true, cx);
        self.hide(Surface::Main, true, cx);
        cx.update(|cx| cx.quit());
        true
    }

    fn open(&self, surface: Surface) -> Option<&OpenOverlay> {
        self.windows[surface as usize].as_ref()
    }

    fn surface_for(&self, native: OverlayWindow) -> Option<Surface> {
        [Surface::Main, Surface::Price]
            .into_iter()
            .find(|&surface| self.open(surface).is_some_and(|open| open.native == native))
    }

    fn sync_hook_windows(&self, cx: &mut AsyncApp) {
        self.resident.set_overlays(
            self.open(Surface::Main).map(|open| open.native),
            self.open(Surface::Price).map(|open| open.native),
        );
        self.sync_outside_click_watch(cx);
    }

    fn outside_click_target(&self, cx: &mut AsyncApp) -> Option<OverlayWindow> {
        let open = self.open(Surface::Price)?;
        cx.update(|cx| (!open.view.read(cx).is_pinned()).then_some(open.native))
    }

    fn sync_outside_click_watch(&self, cx: &mut AsyncApp) {
        self.resident
            .set_outside_click_watch(self.outside_click_target(cx));
    }

    fn sync_toast(&mut self, cx: &mut AsyncApp) {
        let Some((width, height, corner, border)) = cx.update(|cx| {
            let model = self.model.read(cx);
            let height = toast_height(model)?;
            let palette = model.themes.palette(model.selected_theme_id());
            Some((
                toast::width(model.resolved_font_size()),
                height,
                model.settings.toast_corner,
                palette.window_border,
            ))
        }) else {
            self.close_toast(cx);
            return;
        };
        let Some((area, dpi)) =
            OverlayWindow::toast_work_area(self.toast.as_ref().map(|open| open.native))
        else {
            return;
        };
        let bounds = toast_bounds(area, dpi, corner, width, height);
        if self.toast.is_none() {
            self.toast = self.open_toast(width, height, border, cx);
        }
        let Some(open) = &mut self.toast else { return };
        if open.border != border {
            open.native.apply_frame_appearance(border);
            open.border = border;
        }
        // Win32 can synchronously deliver move/size events to GPUI.
        if open.bounds != Some(bounds) {
            if let Err(error) = open.native.show_toast_at(bounds) {
                log::warn!("ミニ通知バーを配置できませんでした ({error})");
                self.close_toast(cx);
                return;
            }
            open.bounds = Some(bounds);
        }
        open.view.update(cx, |_, cx| cx.notify());
        if !self.startup_crashes.is_empty()
            && cx.update(|cx| self.model.read(cx).crash_notice.is_some())
        {
            let crashes = std::mem::take(&mut self.startup_crashes);
            let model = self.model.clone();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .spawn(async move { diagnostics::acknowledge(crashes) })
                    .await;
                cx.background_executor().timer(Duration::from_secs(8)).await;
                model.update(cx, |model, cx| {
                    model.crash_notice = None;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn open_toast(
        &self,
        width: u16,
        height: u16,
        border: u32,
        cx: &mut AsyncApp,
    ) -> Option<OpenToast> {
        let preferred = size(px(f32::from(width)), px(f32::from(height)));
        let bounds = cx.update(|cx| WindowBounds::centered(None, preferred, cx));
        let options = WindowOptions {
            kind: WindowKind::PopUp,
            window_bounds: Some(bounds),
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
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    native = OverlayWindow::from_window(window);
                    let close_model = model.clone();
                    window.on_window_should_close(cx, move |_, cx| {
                        close_model.update(cx, |model, cx| {
                            model.dismiss_toasts();
                            cx.notify();
                        });
                        false
                    });
                    cx.new(|_| Toast::new(model, commands))
                })
            })
            .inspect_err(|error| log::warn!("ミニ通知バーを開けませんでした ({error:#})"))
            .ok()?;
        let configured = native.and_then(|native| match native.configure_toast(border) {
            Ok(()) => Some(native),
            Err(error) => {
                log::warn!("ミニ通知バーを非アクティブにできませんでした ({error})");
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

    fn close_toast(&mut self, cx: &mut AsyncApp) {
        if let Some(open) = self.toast.take() {
            open.native.hide();
            drop(
                open.window
                    .update(cx, |_, window, _| window.remove_window()),
            );
            drop(open);
            if !self.has_visible_overlay() {
                self.sync_memory_sampling(cx);
            }
        }
    }

    async fn handle_hotkey(&mut self, mut press: HotkeyPress, cx: &mut AsyncApp) {
        let mut resume_price = None;
        if press.game.is_none()
            && let Some(open) = self.open(Surface::Price)
        {
            let Some((target, game)) = ForegroundWindow::under_cursor()
                .and_then(|window| Some((window, window.game_version()?)))
            else {
                if open.native.is_foreground() {
                    self.hide(Surface::Price, true, cx);
                } else {
                    self.show_price_check(press.previous, Some(press.pinned), cx);
                }
                return;
            };
            if open.native.is_foreground() {
                resume_price = Some(open.native);
                open.view.update(cx, |view, _| view.preserve_on_next_blur());
            }
            if !focus_for_copy(target, cx).await {
                log::warn!("item copy skipped: could not focus the game window");
                return;
            }
            press.previous = Some(target);
            press.game = Some(game);
        }
        let mode = cx.update(|cx| self.model.read(cx).settings.copy_mode);
        if let (Some(game), Some(window)) = (press.game, press.previous) {
            log::info!(
                "game detected game={game:?} exe={}",
                window.game_executable_for_log()
            );
        }
        let in_game_auto_copy = press.game.is_some() && mode != CopyMode::ManualOnly;
        let started = Instant::now();
        let result = cx
            .background_executor()
            .spawn(async move { press.copy_item(mode) })
            .await;
        log_copy_result(&result, mode, started.elapsed());
        if press.game.is_some() && ForegroundWindow::capture() != press.previous {
            log::debug!("item copy result ignored: focus changed");
            return;
        }
        let loaded = self.model.update(cx, |model, cx| {
            let loaded = model.apply_hotkey_copy(result, press.game);
            model.persist_settings();
            cx.notify();
            loaded
        });
        let current_pinned = self
            .open(Surface::Price)
            .map(|open| cx.update(|cx| open.view.read(cx).is_pinned()));
        match hotkey_action(current_pinned, loaded, in_game_auto_copy, press.pinned) {
            HotkeyAction::Show | HotkeyAction::Refresh => {
                self.show_price_check(press.previous, Some(press.pinned), cx);
            }
            HotkeyAction::SetPin => {
                if let Some(open) = &mut self.windows[Surface::Price as usize] {
                    open.previous = press.previous;
                    open.chat_origin = press.previous.zip(press.game);
                    open.view
                        .update(cx, |view, cx| view.set_pinned(press.pinned, cx));
                    let _activated = open.native.activate();
                }
                self.sync_outside_click_watch(cx);
            }
            HotkeyAction::Hide => self.hide(Surface::Price, true, cx),
            HotkeyAction::NotifyCopyFailure => self.show_timed_feedback(
                Message::new(
                    "査定用アイテムを読み取れませんでした",
                    "Could not read the item",
                ),
                cx,
            ),
            HotkeyAction::Keep => {
                if let Some(native) = resume_price {
                    let _activated = native.activate();
                }
            }
        }
    }

    async fn handle_chat(
        &mut self,
        command: String,
        target: Option<ChatTarget>,
        copy_only: bool,
        toast: bool,
        cx: &mut AsyncApp,
    ) {
        let copy = copy_only
            || cx.update(|cx| self.model.read(cx).settings.chat_mode == ChatMode::CopyOnly);
        let foreground_only = matches!(target, Some(ChatTarget::Foreground(_)));
        let (result, copied) = cx
            .background_executor()
            .spawn(async move {
                if !copy && let Some(target) = target {
                    let result = send_chat_command(&command, target);
                    match &result {
                        Ok(()) => log::info!("direct chat input succeeded"),
                        Err(error) => {
                            log::warn!("direct chat input failed: {}", chat_failure_kind(error));
                        }
                    }
                    // A missing or ambiguous destination is reported before any input.
                    if foreground_only || !matches!(result, Err(ChatError::WindowMissing)) {
                        return (result, false);
                    }
                }
                if let Some(ChatTarget::Foreground(window)) = target
                    && ForegroundWindow::capture() != Some(window)
                {
                    return (Err(ChatError::Focus), true);
                }
                (
                    write_clipboard_text(&command)
                        .map_err(|error| ChatError::Clipboard(error.to_string())),
                    true,
                )
            })
            .await;
        let notify = toast || (result.is_err() && foreground_only);
        let message = match result {
            Ok(()) if copied => Message::new(
                "コピーしました。ゲーム内チャットへ手動で貼り付けて送信してください",
                "Copied. Paste and send it manually in game chat.",
            ),
            Ok(()) => Message::new(
                "チャットの送信キーを入力しました。チャット欄が空のときに使ってください。",
                "Chat keystrokes sent. Use direct send with an empty chat box.",
            ),
            Err(error) => chat_error_message(error),
        };
        self.show_chat_feedback(message, notify, cx);
    }

    fn show_chat_feedback(&mut self, message: Message, toast: bool, cx: &mut AsyncApp) {
        self.model.update(cx, |model, cx| {
            model.status = message.clone();
            cx.notify();
        });
        if toast {
            self.show_timed_feedback(message, cx);
        }
    }

    fn show_timed_feedback(&mut self, message: Message, cx: &mut AsyncApp) {
        if self.model.update(cx, |model, cx| {
            if model.settings.toast_notifications {
                model.workflow.chat_feedback = Some(message);
                cx.notify();
                return true;
            }
            false
        }) {
            let model = self.model.clone();
            self.chat_feedback = cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                model.update(cx, |model, cx| {
                    model.workflow.chat_feedback = None;
                    cx.notify();
                });
            });
        }
    }

    fn save_hotkeys(&self, result: Result<(), String>, main_window: bool, cx: &mut AsyncApp) {
        if result.is_ok() {
            log::info!("hotkey registration changed");
        } else {
            log::warn!("hotkey registration update failed");
        }
        self.model.update(cx, |model, cx| {
            let message = match result {
                Ok(()) => {
                    if main_window {
                        model
                            .main_window_hotkey
                            .clone_from(&self.resident.main_window_hotkey);
                        model
                            .settings
                            .main_window_hotkey
                            .clone_from(&model.main_window_hotkey);
                    } else {
                        model.active_hotkey.clone_from(&self.resident.hotkey);
                        model
                            .unpinned_hotkey
                            .clone_from(&self.resident.unpinned_hotkey);
                        model.settings.hotkey.clone_from(&model.active_hotkey);
                        model
                            .settings
                            .unpinned_hotkey
                            .clone_from(&model.unpinned_hotkey);
                    }
                    sync_chat_shortcuts(model, &self.resident);
                    model.persist_settings();
                    let pinned = model.active_hotkey.as_deref().unwrap_or_default();
                    let unpinned = model.unpinned_hotkey.as_deref().unwrap_or_default();
                    if let Some(warning) = &model.settings_save_warning {
                        Message::new(
                            format!("ホットキーを変更しました · 保存に失敗しました ({warning})"),
                            format!("Hotkey changed · could not save ({warning})"),
                        )
                    } else if main_window {
                        if let Some(key) = &model.main_window_hotkey {
                            Message::new(
                                format!("メイン画面のホットキーを設定しました · {key}"),
                                format!("Main window hotkey set · {key}"),
                            )
                        } else {
                            Message::new(
                                "メイン画面のホットキーを解除しました",
                                "Main window hotkey cleared",
                            )
                        }
                    } else {
                        Message::new(
                            format!("ピン留め {pinned} · ピン留めなし {unpinned}"),
                            format!("Pinned {pinned} · Unpinned {unpinned}"),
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

    fn show_from_tray(
        &mut self,
        previous: Option<ForegroundWindow>,
        settings: bool,
        cx: &mut AsyncApp,
    ) {
        self.show_main(previous, cx);
        if settings && let Some(open) = self.open(Surface::Main) {
            drop(open.window.update(cx, |_, window, cx| {
                open.view
                    .update(cx, |view, cx| view.open_settings(window, cx));
            }));
        }
    }

    fn show_main(&mut self, previous: Option<ForegroundWindow>, cx: &mut AsyncApp) {
        if let Some(open) = self.open(Surface::Main) {
            if !open.native.is_visible() {
                let _activated = open.native.restore_and_activate();
            } else if !open.native.is_foreground() {
                let _activated = open.native.activate();
            }
        } else {
            self.show(Surface::Main, previous, true, None, cx);
        }
    }

    fn show_price_check(
        &mut self,
        previous: Option<ForegroundWindow>,
        pinned: Option<bool>,
        cx: &mut AsyncApp,
    ) {
        let game = previous.and_then(ForegroundWindow::game_version);
        if let Some(open) = &mut self.windows[Surface::Price as usize] {
            if !open.native.is_foreground() {
                open.previous = previous;
                if let Some(origin) = previous.zip(game) {
                    open.chat_origin = Some(origin);
                }
            }
            drop(open.window.update(cx, |_, window, cx| {
                open.view.update(cx, |view, cx| {
                    if let Some(pinned) = pinned {
                        view.set_pinned(pinned, cx);
                    }
                    view.show_appraisal(window, cx);
                });
            }));
            let _activated = open.native.activate();
            self.sync_outside_click_watch(cx);
        } else {
            self.show(Surface::Price, previous, true, pinned, cx);
        }
    }

    fn validate_configured_fonts(&self, cx: &mut AsyncApp) {
        cx.update(|cx| {
            if self.model.read(cx).configured_font_family().is_some() {
                ensure_font_names(&self.model, cx);
            }
        });
    }

    fn show(
        &mut self,
        surface: Surface,
        previous: Option<ForegroundWindow>,
        focus: bool,
        pinned: Option<bool>,
        cx: &mut AsyncApp,
    ) {
        self.validate_configured_fonts(cx);
        let (window_bounds, display_id, remember_position) =
            cx.update(|cx| self.placement(surface, cx));
        let is_main = surface == Surface::Main;
        let options = WindowOptions {
            kind: if is_main {
                WindowKind::Normal
            } else {
                WindowKind::PopUp
            },
            window_bounds: Some(window_bounds),
            display_id,
            titlebar: None,
            focus: false,
            is_movable: true,
            is_resizable: false,
            is_minimizable: is_main,
            ..Default::default()
        };

        let game = previous.and_then(ForegroundWindow::game_version);
        let info = self.overlay_info(surface, pinned, cx);
        let model = self.model.clone();
        if let Some(game) = game {
            model.update(cx, |model, cx| {
                model.switch_game(game);
                model.persist_settings();
                cx.notify();
            });
        }
        let commands = self.commands.clone();
        let mut native = None;
        let result = cx.update(|cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                if model.read(cx).data_dir.is_some() {
                    diagnostics::record_gpu(window);
                }
                native = OverlayWindow::from_window(window);
                let close_commands = commands.clone();
                window.on_window_should_close(cx, move |_, _| {
                    // The command receiver may already be closed during shutdown.
                    if let Some(native) = native {
                        drop(close_commands.unbounded_send(Command::HideWindow(native)));
                    }
                    false
                });
                cx.new(|cx| Overlay::new(info, model, commands, native, window, cx))
            })
        });

        match (result, native) {
            (Ok((window, view)), Some(native)) => {
                let configuration = if is_main {
                    let pinned = cx.update(|cx| view.read(cx).is_pinned());
                    native.configure_main(pinned)
                } else {
                    native.configure()
                };
                if let Err(error) = configuration {
                    log::warn!("ウィンドウを枠なしで表示できませんでした ({error})");
                    drop(window.update(cx, |_, window, _| window.remove_window()));
                    return;
                }
                if surface == Surface::Price {
                    // GPUI's initial HWND includes a non-client frame in its
                    // outer size. Apply the requested size after stripping it.
                    let dimensions = cx.update(|cx| self.model.read(cx).price_window_dimensions());
                    resize_price_overlay(native, dimensions);
                }
                let palette = cx.update(|cx| {
                    let model = self.model.read(cx);
                    model.themes.palette(model.selected_theme_id())
                });
                native.apply_frame_appearance(palette.window_border);
                if focus && !native.activate() {
                    log::warn!("Windows がオーバーレイのフォーカス移動を許可しませんでした。");
                }
                view.update(cx, Overlay::show_initial_currency_rates);
                self.windows[surface as usize] = Some(OpenOverlay {
                    window,
                    view,
                    native,
                    previous,
                    chat_origin: previous.zip(game),
                    remember_position,
                });
                self.sync_hook_windows(cx);
                self.sync_memory_sampling(cx);
            }
            (Ok((window, _)), None) => {
                log::warn!("オーバーレイの HWND を取得できませんでした。");
                drop(window.update(cx, |_, window, _| window.remove_window()));
            }
            (Err(error), _) => log::warn!("オーバーレイを開けませんでした ({error:#})"),
        }
    }

    fn overlay_info(
        &self,
        surface: Surface,
        pinned: Option<bool>,
        cx: &mut AsyncApp,
    ) -> OverlayInfo {
        OverlayInfo {
            surface,
            initial_pinned: surface == Surface::Price
                && cx.update(|cx| self.model.read(cx).settings.initial_price_pin(pinned)),
            tray_ready: self.resident.tray_ready,
            idle_memory: self.idle_memory,
        }
    }

    fn placement(&self, surface: Surface, cx: &App) -> (WindowBounds, Option<DisplayId>, bool) {
        let settings = &self.model.read(cx).settings;
        let preferred = match surface {
            Surface::Main => settings.window_size.unwrap_or_default().size(),
            Surface::Price => settings
                .price_window_size
                .unwrap_or_default()
                .size(settings.price_window_height),
        };
        let remembered = match surface {
            Surface::Main => settings.window_bounds,
            Surface::Price => settings.price_window_bounds,
        };
        let remember_position = settings.position_mode == OverlayPositionMode::Remembered;
        let restored = remember_position
            .then(|| {
                self.restored_bounds(
                    remembered,
                    (surface == Surface::Price || settings.window_size.is_some())
                        .then_some(preferred),
                    surface,
                    cx,
                )
            })
            .flatten();
        let bounds = restored.or_else(|| {
            (surface == Surface::Price || !remember_position)
                .then(|| cursor_bounds(preferred, cx))
                .flatten()
        });
        let centered_size = cx.primary_display().map_or(preferred, |display| {
            let area = display.visible_bounds().size;
            size(
                preferred.width.min(area.width),
                preferred.height.min(area.height),
            )
        });
        let (window_bounds, display_id) = bounds.map_or_else(
            || (WindowBounds::centered(None, centered_size, cx), None),
            |(bounds, display)| (WindowBounds::Windowed(bounds), Some(display)),
        );
        (window_bounds, display_id, remember_position)
    }

    fn restored_bounds(
        &self,
        remembered: Option<SavedWindowBounds>,
        preferred: Option<Size<Pixels>>,
        surface: Surface,
        cx: &App,
    ) -> Option<(Bounds<Pixels>, DisplayId)> {
        let mut bounds = remembered.and_then(SavedWindowBounds::bounds)?;
        let mut displays = cx.displays();
        // Window coordinates on Windows are scaled for the window's display.
        displays.sort_by_key(|display| Some(display.id()) != self.last_display[surface as usize]);
        displays.into_iter().find_map(|display| {
            let area = display.visible_bounds();
            let mut fitted = fit_saved_bounds(bounds, area)?;
            if let Some(preferred) = preferred {
                bounds.size = preferred;
                fitted = fit_saved_bounds(bounds, area)?;
            }
            Some((fitted, display.id()))
        })
    }

    fn hide_main_to_tray(&mut self, cx: &mut AsyncApp) {
        self.hide(Surface::Main, true, cx);
        if !self
            .model
            .update(cx, |model, _| model.begin_tray_guidance())
        {
            return;
        }
        self.sync_toast(cx);
        if self.toast.is_none() {
            self.model.update(cx, |model, _| model.tray_guidance = None);
            return;
        }
        self.model.update(cx, |model, cx| {
            model.mark_tray_guidance_shown();
            cx.notify();
        });
        let model = self.model.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            model.update(cx, |model, cx| {
                model.tray_guidance = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn hide(&mut self, surface: Surface, restore_previous: bool, cx: &mut AsyncApp) {
        let Some(open) = self.windows[surface as usize].take() else {
            return;
        };
        self.sync_hook_windows(cx);
        if restore_previous
            && open.native.is_foreground()
            && let Some(previous) = open.previous
        {
            if previous.restore() {
                log::debug!("focus restored");
            } else {
                log::warn!("直前のウィンドウにフォーカスを戻せませんでした。");
            }
        }
        let remember_position = open.remember_position && !open.native.is_minimized();
        // GPUI destroys the HWND asynchronously. Hide it before taking an idle sample.
        open.native.hide();
        // A window already removed by GPUI needs no further cleanup.
        drop(open.window.update(cx, |_, window, cx| {
            open.view.update(cx, |view, _| view.clear_listing_hover());
            if surface == Surface::Main {
                self.model.update(cx, |model, _| {
                    model.set_currency_rates_visible(false);
                });
            }
            let bounds = window.window_bounds();
            if remember_position && let WindowBounds::Windowed(bounds) = bounds {
                self.last_display[surface as usize] =
                    window.display(cx).map(|display| display.id());
                self.model.update(cx, |model, cx| {
                    match surface {
                        Surface::Main => model.settings.window_bounds = Some(bounds.into()),
                        Surface::Price => model.settings.price_window_bounds = Some(bounds.into()),
                    }
                    model.persist_settings();
                    cx.notify();
                });
            }
            window.remove_window();
        }));
        drop(open);
        self.sync_memory_sampling(cx);
    }

    fn reset_position(&mut self, cx: &mut AsyncApp) {
        let Some(open) = &self.windows[Surface::Main as usize] else {
            return;
        };
        let result = open.native.center_on_primary_work_area();
        self.model.update(cx, |model, cx| {
            model.status = match result {
                Ok(()) => {
                    self.last_display[Surface::Main as usize] = None;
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

    fn has_visible_overlay(&self) -> bool {
        self.windows
            .iter()
            .flatten()
            .any(|open| open.native.is_visible())
    }

    fn sync_memory_sampling(&mut self, cx: &mut AsyncApp) {
        self.memory_timer = None;
        if !self.has_visible_overlay() {
            if self.toast.is_none() {
                self.idle_memory = process_memory().ok();
                log::debug!("idle: {}", memory_label(self.idle_memory));
                for open in self.windows.iter().flatten() {
                    open.view.update(cx, |view, cx| {
                        view.set_idle_memory(self.idle_memory, cx);
                    });
                }
            }
            return;
        }

        let overlays = self.windows.each_ref().map(|open| {
            open.as_ref()
                .map(|open| (open.native, open.view.downgrade()))
        });
        let sample = move |cx: &mut AsyncApp| {
            if !overlays
                .iter()
                .flatten()
                .any(|(native, _)| native.is_visible())
            {
                return false;
            }
            let usage = process_memory().ok();
            cx.update(|cx| {
                for (_, view) in overlays.iter().flatten() {
                    drop(view.update(cx, |view, cx| view.set_visible_memory(usage, cx)));
                }
            });
            true
        };
        if !sample(cx) {
            return;
        }
        self.memory_timer = Some(cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                if !sample(cx) {
                    break;
                }
            }
        }));
    }
}

pub fn resize_price_overlay(native: OverlayWindow, (width, height): (u16, u16)) {
    // SetWindowPos delivers WM_SIZE synchronously. Call outside GPUI's AppCell borrow.
    if let Err(error) = native.resize_in_work_area(width, height) {
        log::warn!("査定ウィンドウのサイズを設定できませんでした ({error})");
    }
}

pub fn log_copy_result(result: &Result<Option<String>, String>, mode: CopyMode, elapsed: Duration) {
    let elapsed = elapsed.as_millis();
    match result {
        Ok(Some(text)) if !text.trim().is_empty() => {
            log::info!("item copy mode={mode:?} result=received elapsed_ms={elapsed}");
        }
        Ok(_) => log::debug!("item copy mode={mode:?} result=no_text elapsed_ms={elapsed}"),
        Err(_) => log::warn!(
            "item copy mode={mode:?} result=clipboard_or_input_failure elapsed_ms={elapsed}"
        ),
    }
}

fn chat_failure_kind(error: &ChatError) -> &'static str {
    match error {
        ChatError::InvalidCommand => "invalid command",
        ChatError::WindowMissing => "game window missing or ambiguous",
        ChatError::Focus => "game window unavailable or focus changed",
        ChatError::Busy => "another copy or chat action in progress",
        ChatError::KeysHeld => "modifier keys held",
        ChatError::Input => "key injection failed",
        ChatError::Clipboard(_) => "clipboard write failed",
        ChatError::RestoreClipboard(_) => "clipboard restore failed",
    }
}

fn toast_height(model: &Model) -> Option<u16> {
    let whispers =
        model.workflow.toast_whispers().count() + model.workflow.toast_purchase_replies().count();
    let live = model.workflow.toast_live_notices().count();
    let copied_trade = model.clipboard_trade.notice.is_some();
    (model.tray_guidance.is_some()
        || model.crash_notice.is_some()
        || (model.settings.toast_notifications
            && (whispers > 0
                || live > 0
                || copied_trade
                || model.clipboard_trade.feedback().is_some()
                || model.workflow.chat_feedback.is_some())))
    .then(|| {
        let font_size = model.resolved_font_size();
        toast::height(whispers, live, copied_trade, font_size)
            + if model.tray_guidance.is_some() {
                toast::tray_guidance_height(font_size)
            } else {
                0
            }
    })
}

fn chat_hotkey_specs(settings: &Settings) -> impl Iterator<Item = &str> {
    settings
        .chat_shortcuts
        .iter()
        .filter_map(|entry| entry.hotkey.as_deref())
}

fn sync_chat_shortcuts(model: &mut Model, resident: &Resident) {
    model.workflow.chat_shortcut_warnings = resident.set_chat_shortcuts(
        model
            .settings
            .chat_shortcuts
            .iter()
            .map(|entry| (entry.hotkey.as_deref(), entry.command.as_str())),
    );
}

fn toast_bounds(
    [left, top, right, bottom]: [i32; 4],
    dpi: u32,
    corner: ToastCorner,
    width: u16,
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
    let width = physical(width).min(space_x - 2 * gap_x);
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
    SetPin,
    Hide,
    Keep,
    NotifyCopyFailure,
}

fn hotkey_action(
    current_pinned: Option<bool>,
    loaded: ClipboardLoad,
    in_game_auto_copy: bool,
    requested_pinned: bool,
) -> HotkeyAction {
    match (current_pinned, loaded) {
        (None, ClipboardLoad::Ignored) if in_game_auto_copy => HotkeyAction::NotifyCopyFailure,
        (None, _) => HotkeyAction::Show,
        (Some(_), ClipboardLoad::New) => HotkeyAction::Refresh,
        (Some(current), ClipboardLoad::Same) if current != requested_pinned => HotkeyAction::SetPin,
        (Some(_), ClipboardLoad::Same) => HotkeyAction::Hide,
        (Some(_), ClipboardLoad::Ignored) => HotkeyAction::Keep,
    }
}

async fn focus_for_copy(target: ForegroundWindow, cx: &AsyncApp) -> bool {
    if ForegroundWindow::capture() == Some(target) {
        return true;
    }
    let _requested = target.restore();
    let started = Instant::now();
    while ForegroundWindow::capture() != Some(target) {
        if started.elapsed() >= Duration::from_millis(150) {
            return false;
        }
        cx.background_executor()
            .timer(Duration::from_millis(10))
            .await;
    }
    true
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
    resize_overlay(&desktop.model, open.native, original, cx);
    compact && checked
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
            size: size(px(760.), px(560.)),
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

async fn verify_price_window(desktop: &mut Desktop, cx: &mut AsyncApp) -> bool {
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
        && listing_hover_ok
        && destroyed
        && main_preserved
}

async fn verify_roll_slider(desktop: &Desktop, cx: &mut AsyncApp) -> bool {
    const ITEM: &str = include_str!("../../faustx-core/tests/fixtures/highwayman_ring_ja.txt");
    const CATALOG: &[u8] =
        include_bytes!("../../faustx-core/tests/fixtures/duplicate_mod_catalog.json");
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
    layouts_ok && interactions_ok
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
        passed &= viewport_matches(open, preset.size(PriceWindowHeight::Standard), cx);
        passed &= Overlay::verify_listing_hover(&open.view, open.window, preset, cx).await;
    }
    passed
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
                let height = px(f32::from(toast::height(
                    count,
                    0,
                    false,
                    theme::DEFAULT_FONT_SIZE,
                )));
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
        let height = toast::height(1, 1, false, theme::DEFAULT_FONT_SIZE);
        let width = toast::width(theme::DEFAULT_FONT_SIZE);
        assert_eq!(height, 156);
        for (corner, x, y) in [
            (ToastCorner::TopLeft, -1264, -84),
            (ToastCorner::TopRight, -376, -84),
            (ToastCorner::BottomLeft, -1264, 688),
            (ToastCorner::BottomRight, -376, 688),
        ] {
            assert_eq!(
                toast_bounds(area, 96, corner, width, height),
                [x, y, 360, 156]
            );
        }
        assert_eq!(
            toast_bounds(area, 144, ToastCorner::BottomRight, width, height),
            [-564, 602, 540, 234]
        );
        assert_eq!(
            toast_bounds(
                [10, 20, 210, 120],
                96,
                ToastCorner::BottomRight,
                width,
                height
            ),
            [26, 36, 168, 68]
        );
        assert!(toast::height(30, 30, false, theme::DEFAULT_FONT_SIZE) <= 320);
        assert_eq!(toast::width(24), 540);
    }

    #[test]
    fn tray_guidance_shows_once_even_with_trade_toasts_disabled() {
        let mut model = Model::new(None, None);
        model.settings.toast_notifications = false;
        assert!(model.begin_tray_guidance());
        assert!(!model.begin_tray_guidance());
        assert!(toast_height(&model).is_some());

        model.mark_tray_guidance_shown();
        model.dismiss_toasts();
        assert_eq!(toast_height(&model), None);
        assert!(!model.begin_tray_guidance());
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
        assert_eq!(toast_height(&model), Some(122));
        model.select_font_size(Some(theme::MAX_FONT_SIZE));
        assert_eq!(toast_height(&model), Some(183));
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
    fn clamps_price_window_size_and_position_to_the_work_area() {
        let area = rect(100., 50., 1200., 1000.);
        assert_eq!(
            near_cursor_bounds(
                point(px(1290.), px(940.)),
                PriceWindowSizePreset::Standard.size(PriceWindowHeight::Standard),
                area,
            ),
            rect(698., 150., 580., 900.)
        );
        let small = rect(-480., 40., 480., 680.);
        for preset in [
            PriceWindowSizePreset::Compact,
            PriceWindowSizePreset::Standard,
            PriceWindowSizePreset::Wide,
        ] {
            let preferred = preset.size(PriceWindowHeight::Taller);
            assert_eq!(
                near_cursor_bounds(point(px(-4.), px(700.)), preferred, small),
                small
            );
            assert_eq!(
                fit_saved_bounds(
                    Bounds {
                        origin: point(px(-450.), px(200.)),
                        size: preferred
                    },
                    small
                ),
                Some(small)
            );
        }
    }

    #[test]
    fn refreshes_open_overlay_for_a_new_item_and_toggles_for_a_duplicate() {
        assert_eq!(
            hotkey_action(None, ClipboardLoad::New, true, true),
            HotkeyAction::Show
        );
        assert_eq!(
            hotkey_action(Some(true), ClipboardLoad::New, true, false),
            HotkeyAction::Refresh
        );
        assert_eq!(
            hotkey_action(None, ClipboardLoad::Same, true, true),
            HotkeyAction::Show
        );
        for pinned in [false, true] {
            assert_eq!(
                hotkey_action(Some(pinned), ClipboardLoad::Same, true, pinned),
                HotkeyAction::Hide
            );
            assert_eq!(
                hotkey_action(Some(pinned), ClipboardLoad::Same, true, !pinned),
                HotkeyAction::SetPin
            );
        }
    }

    #[test]
    fn ignored_in_game_copy_uses_toast_when_price_window_is_closed() {
        assert_eq!(
            hotkey_action(None, ClipboardLoad::Ignored, true, true),
            HotkeyAction::NotifyCopyFailure
        );
        for current in [Some(false), Some(true)] {
            assert_eq!(
                hotkey_action(current, ClipboardLoad::Ignored, true, true),
                HotkeyAction::Keep
            );
        }
        assert_eq!(
            hotkey_action(None, ClipboardLoad::Ignored, false, true),
            HotkeyAction::Show
        );
    }
}
