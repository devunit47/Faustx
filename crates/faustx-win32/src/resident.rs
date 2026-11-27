use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

use crate::ForegroundWindow;

const HOTKEYS: [&str; 2] = ["Ctrl+Alt+Space", "Ctrl+Alt+Shift+Space"];
const SELF_TEST_HOTKEY: &str = "Ctrl+Alt+Shift+F11";

#[derive(Clone, Copy, Debug)]
pub enum Command {
    Hotkey(Option<ForegroundWindow>),
    Toggle(Option<ForegroundWindow>),
    RefreshMemory,
    ResetOverlayPosition,
    Hide,
    Quit,
}

/// Owned by the GUI thread that pumps Win32 messages for both registrations.
pub struct Resident {
    _tray: Option<TrayIcon>,
    _hotkeys: Option<GlobalHotKeyManager>,
    pub tray_ready: bool,
    pub hotkey: Option<&'static str>,
    pub warnings: Vec<String>,
}

impl fmt::Debug for Resident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resident")
            .field("tray_ready", &self.tray_ready)
            .field("hotkey", &self.hotkey)
            .field("warnings", &self.warnings)
            .finish_non_exhaustive()
    }
}

impl Resident {
    #[must_use]
    pub fn start() -> (Self, UnboundedSender<Command>, UnboundedReceiver<Command>) {
        Self::start_with_hotkeys(HOTKEYS)
    }

    /// Starts a resident instance with an extra hotkey candidate for concurrent self-tests.
    #[must_use]
    pub fn start_for_self_test() -> (Self, UnboundedSender<Command>, UnboundedReceiver<Command>) {
        Self::start_with_hotkeys(HOTKEYS.into_iter().chain([SELF_TEST_HOTKEY]))
    }

    fn start_with_hotkeys(
        candidates: impl IntoIterator<Item = &'static str>,
    ) -> (Self, UnboundedSender<Command>, UnboundedReceiver<Command>) {
        let (sender, events) = unbounded();
        let mut warnings = Vec::new();
        let (hotkeys, hotkey) = register_hotkey(candidates, &sender, &mut warnings);
        let tray = match create_tray(&sender, hotkey) {
            Ok(tray) => Some(tray),
            Err(error) => {
                warnings.push(format!("タスクトレイを初期化できませんでした ({error})"));
                None
            }
        };

        (
            Self {
                tray_ready: tray.is_some(),
                _tray: tray,
                _hotkeys: hotkeys,
                hotkey,
                warnings,
            },
            sender,
            events,
        )
    }
}

fn register_hotkey(
    candidates: impl IntoIterator<Item = &'static str>,
    sender: &UnboundedSender<Command>,
    warnings: &mut Vec<String>,
) -> (Option<GlobalHotKeyManager>, Option<&'static str>) {
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(error) => {
            warnings.push(format!("ホットキーを初期化できませんでした ({error})"));
            return (None, None);
        }
    };

    for text in candidates {
        let result = text
            .parse::<HotKey>()
            .map_err(|error| error.to_string())
            .and_then(|key| {
                manager.register(key).map_err(|error| error.to_string())?;
                Ok(key)
            });
        match result {
            Ok(key) => {
                let sender = sender.clone();
                GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                    if event.id == key.id() && event.state == HotKeyState::Pressed {
                        // The receiver may already be gone during shutdown.
                        drop(sender.unbounded_send(Command::Hotkey(ForegroundWindow::capture())));
                    }
                }));
                return (Some(manager), Some(text));
            }
            Err(error) => warnings.push(format!("{text} を登録できませんでした ({error})")),
        }
    }

    (None, None)
}

fn create_tray(
    sender: &UnboundedSender<Command>,
    hotkey: Option<&str>,
) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let menu = Menu::new();
    let toggle = MenuItem::new("表示／非表示切替", true, None);
    let refresh = MenuItem::new("メモリ計測更新", true, None);
    let quit = MenuItem::new("終了", true, None);
    menu.append_items(&[&toggle, &refresh, &quit])?;

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(format!("Faustx | {}", hotkey.unwrap_or("ホットキー未登録")))
        .with_icon(make_icon()?)
        .build()?;

    // The tray takes foreground ownership as soon as its context menu opens.
    // Save the prior window in the native right-click callback.
    let menu_foreground = Arc::new(Mutex::new(None));
    let click_foreground = menu_foreground.clone();
    let click_sender = sender.clone();
    let id = tray.id().clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            id: event_id,
            button,
            button_state: MouseButtonState::Up,
            ..
        } = event
            && event_id == id
        {
            match button {
                MouseButton::Left => {
                    // The receiver may already be gone during shutdown.
                    drop(click_sender.unbounded_send(Command::Toggle(ForegroundWindow::capture())));
                }
                MouseButton::Right => {
                    *click_foreground
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = ForegroundWindow::capture();
                }
                MouseButton::Middle => {}
            }
        }
    }));
    let sender = sender.clone();
    let toggle = toggle.id().clone();
    let refresh = refresh.id().clone();
    let quit = quit.id().clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let command = if event.id == toggle {
            Command::Toggle(
                menu_foreground
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take(),
            )
        } else if event.id == refresh {
            Command::RefreshMemory
        } else if event.id == quit {
            Command::Quit
        } else {
            return;
        };
        // The receiver may already be gone during shutdown.
        drop(sender.unbounded_send(command));
    })));

    Ok(tray)
}

fn make_icon() -> Result<Icon, tray_icon::BadIcon> {
    let mut pixels = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32 {
        for x in 0..32 {
            let rgba = match (x, y) {
                (8..=12, 7..=25) | (13..=23, 7..=11) | (13..=20, 15..=19) => [245, 250, 255, 255],
                (2..=29, 2..=29) => [26, 85, 125, 255],
                _ => [0, 0, 0, 0],
            };
            pixels.extend(rgba);
        }
    }
    Icon::from_rgba(pixels, 32, 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_two_distinct_hotkeys() {
        let [primary, fallback] = HOTKEYS.map(|text| {
            text.parse::<HotKey>()
                .expect("configured hotkey should parse")
        });
        assert_ne!(primary.id(), fallback.id());
    }
}
