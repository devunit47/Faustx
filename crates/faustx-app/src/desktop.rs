mod bounds;
mod events;
mod hotkeys;
mod self_test;
#[cfg(test)]
mod tests;
mod toast;
mod windows;

use std::{cell::Cell, process::ExitCode, rc::Rc, sync::mpsc, time::Duration};

use faustx_data::GameVersion;
use faustx_win32::{
    Command, ForegroundWindow, MemoryUsage, OverlayWindow, Resident, process_memory,
};
use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender},
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AssetSource, AsyncApp, DisplayId, Entity, QuitMode, Task,
};

use crate::{
    diagnostics,
    model::{Message, Model},
    overlay::{Overlay, toast::Toast},
    settings::Settings,
    theme, worker,
};

pub use bounds::{resize_overlay, resize_price_overlay};
pub use hotkeys::log_copy_result;

use hotkeys::configure_startup_hotkeys;

gpui_kit::assets::icon_assets!(
    OverlayIcons,
    [
        Pin,
        ArrowLeft,
        Trash,
        Bell,
        BookOpen,
        Bookmark,
        ChartLine,
        Coins,
        Cpu,
        Info,
        Keyboard,
        MessageCircle,
        Monitor,
        Palette,
        RefreshCw,
        Search,
        SearchX,
        SlidersHorizontal,
        TriangleAlert,
        Plus,
        Check,
        Minus,
        ClipboardPaste,
        BookmarkPlus,
        BookmarkCheck,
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

type Commands = (UnboundedSender<Command>, UnboundedReceiver<Command>);

pub fn run(
    startup: Option<Surface>,
    data_dir: Option<std::path::PathBuf>,
    settings: (Settings, Option<String>),
    startup_commands: Option<Commands>,
) -> ExitCode {
    let self_test = startup_commands.is_none();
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
            let (mut resident, (commands, events)) =
                start_resident(&state.settings, startup_commands);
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

fn start_resident(settings: &Settings, commands: Option<Commands>) -> (Resident, Commands) {
    if let Some((commands, events)) = commands {
        let resident = Resident::start_with_hotkeys(
            settings.hotkey.as_deref(),
            settings.unpinned_hotkey.as_deref(),
            settings.poe_only_hotkey,
            &commands,
        );
        (resident, (commands, events))
    } else {
        let (resident, commands, events) = Resident::start_for_self_test();
        (resident, (commands, events))
    }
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
    Option<UnboundedReceiver<worker::Event>>,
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
    mut updates: UnboundedReceiver<worker::Event>,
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

pub fn memory_label(usage: Option<MemoryUsage>) -> String {
    usage.map_or_else(
        || "計測できませんでした".to_owned(),
        |usage| usage.to_string(),
    )
}
