use std::{
    fmt,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{HotKey, Modifiers},
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

use crate::ForegroundWindow;

const HOTKEYS: [&str; 2] = ["Ctrl+Alt+Space", "Ctrl+Alt+Shift+Space"];
const SELF_TEST_HOTKEY: &str = "Ctrl+Alt+Shift+F11";

#[derive(Clone, Debug)]
pub enum Command {
    Hotkey(Option<ForegroundWindow>),
    Toggle(Option<ForegroundWindow>),
    RefreshMemory,
    ResetOverlayPosition,
    SetHotkey(Option<String>),
    Hide,
    Quit,
}

/// Owned by the GUI thread that pumps Win32 messages for both registrations.
pub struct Resident {
    tray: Option<TrayIcon>,
    hotkeys: Option<GlobalHotKeyManager>,
    registered_key: Option<HotKey>,
    active_id: Arc<AtomicU32>,
    pub tray_ready: bool,
    pub hotkey: Option<String>,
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
        Self::start_with_hotkey(None)
    }

    #[must_use]
    pub fn start_with_hotkey(
        preferred: Option<&str>,
    ) -> (Self, UnboundedSender<Command>, UnboundedReceiver<Command>) {
        Self::start_with_hotkeys(preferred.into_iter().chain(HOTKEYS))
    }

    /// Starts a resident instance with an extra hotkey candidate for concurrent self-tests.
    #[must_use]
    pub fn start_for_self_test() -> (Self, UnboundedSender<Command>, UnboundedReceiver<Command>) {
        Self::start_with_hotkeys(HOTKEYS.into_iter().chain([SELF_TEST_HOTKEY]))
    }

    fn start_with_hotkeys<'a>(
        candidates: impl IntoIterator<Item = &'a str>,
    ) -> (Self, UnboundedSender<Command>, UnboundedReceiver<Command>) {
        let (sender, events) = unbounded();
        let mut warnings = Vec::new();
        let hotkeys = GlobalHotKeyManager::new()
            .map_err(|error| {
                warnings.push(format!("ホットキーを初期化できませんでした ({error})"));
            })
            .ok();
        let registered_key = hotkeys.as_ref().and_then(|manager| {
            candidates.into_iter().find_map(|spec| {
                match parse_hotkey(spec).and_then(|key| {
                    manager.register(key).map_err(|error| error.to_string())?;
                    Ok(key)
                }) {
                    Ok(key) => Some(key),
                    Err(error) => {
                        warnings.push(format!("{spec} を登録できませんでした ({error})"));
                        None
                    }
                }
            })
        });
        let active_id = Arc::new(AtomicU32::new(registered_key.map_or(0, |key| key.id())));
        let event_id = active_id.clone();
        let event_sender = sender.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed && event.id == event_id.load(Ordering::Relaxed) {
                drop(event_sender.unbounded_send(Command::Hotkey(ForegroundWindow::capture())));
            }
        }));
        let hotkey = registered_key.map(hotkey_label);
        let tray = match create_tray(&sender, hotkey.as_deref()) {
            Ok(tray) => Some(tray),
            Err(error) => {
                warnings.push(format!("タスクトレイを初期化できませんでした ({error})"));
                None
            }
        };

        (
            Self {
                tray_ready: tray.is_some(),
                tray,
                hotkeys,
                registered_key,
                active_id,
                hotkey,
                warnings,
            },
            sender,
            events,
        )
    }
    /// Registers the new key before releasing the current one.
    ///
    /// # Errors
    /// Returns an error for invalid shortcuts or when Windows cannot change the registration.
    pub fn set_hotkey(&mut self, spec: &str) -> Result<String, String> {
        let key = parse_hotkey(spec)?;
        let label = hotkey_label(key);
        if self.registered_key == Some(key) {
            return Ok(label);
        }
        let manager = self.hotkeys.as_ref().ok_or("Hotkey manager unavailable")?;
        manager.register(key).map_err(|error| error.to_string())?;

        let old_id = self.active_id.swap(key.id(), Ordering::Relaxed);
        if let Some(old_key) = self.registered_key
            && let Err(error) = manager.unregister(old_key)
        {
            self.active_id.store(old_id, Ordering::Relaxed);
            return match manager.unregister(key) {
                Ok(()) => Err(error.to_string()),
                Err(rollback) => Err(format!("{error}; {rollback}")),
            };
        }

        self.registered_key = Some(key);
        self.hotkey = Some(label.clone());
        if let Some(tray) = &self.tray
            && let Err(error) = tray.set_tooltip(Some(tray_tooltip(Some(&label))))
        {
            let warning = format!("トレイのツールチップを更新できませんでした ({error})");
            eprintln!("{warning}");
            self.warnings.push(warning);
        }
        Ok(label)
    }

    /// # Errors
    /// Returns the registration errors if neither default candidate is available.
    pub fn reset_hotkey(&mut self) -> Result<String, String> {
        match self.set_hotkey(HOTKEYS[0]) {
            Ok(label) => Ok(label),
            Err(primary) => self.set_hotkey(HOTKEYS[1]).map_err(|fallback| {
                format!("{}: {primary} / {}: {fallback}", HOTKEYS[0], HOTKEYS[1])
            }),
        }
    }
}

/// Validates and normalizes a shortcut for display and persistence.
///
/// # Errors
/// Returns an error for invalid syntax or a shortcut without modifiers.
pub fn validate_hotkey_spec(spec: &str) -> Result<String, String> {
    parse_hotkey(spec).map(hotkey_label)
}

fn parse_hotkey(spec: &str) -> Result<HotKey, String> {
    let key = spec
        .trim()
        .parse::<HotKey>()
        .map_err(|error| error.to_string())?;
    if key.mods.is_empty() {
        return Err("Ctrl / Alt / Shift / Super のいずれかが必要です (modifier required)".into());
    }
    Ok(key)
}

fn hotkey_label(key: HotKey) -> String {
    let mut label = String::new();
    for (modifier, text) in [
        (Modifiers::CONTROL, "Ctrl+"),
        (Modifiers::ALT, "Alt+"),
        (Modifiers::SHIFT, "Shift+"),
        (Modifiers::META, "Super+"),
    ] {
        if key.mods.contains(modifier) {
            label.push_str(text);
        }
    }
    let code = key.key.to_string();
    label.push_str(
        code.strip_prefix("Key")
            .or_else(|| code.strip_prefix("Digit"))
            .unwrap_or(&code),
    );
    label
}

fn tray_tooltip(hotkey: Option<&str>) -> String {
    format!("Faustx | {}", hotkey.unwrap_or("ホットキー未登録"))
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
        .with_tooltip(tray_tooltip(hotkey))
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
    fn parses_two_distinct_hotkeys() -> Result<(), String> {
        let primary = parse_hotkey(HOTKEYS[0])?;
        let fallback = parse_hotkey(HOTKEYS[1])?;
        assert_ne!(primary.id(), fallback.id());
        Ok(())
    }

    #[test]
    fn rejects_unmodified_and_malformed_keys() {
        for spec in ["Space", "A", "Ctrl+", "Ctrl+D+A"] {
            assert!(validate_hotkey_spec(spec).is_err(), "{spec}");
        }
    }

    #[test]
    fn normalizes_modifier_order_aliases_and_duplicates() -> Result<(), String> {
        for (spec, canonical) in [
            (
                " shift + option + control + CTRL + keyD ",
                "Ctrl+Alt+Shift+D",
            ),
            ("meta+digit1", "Super+1"),
            ("Alt+Space", "Alt+Space"),
        ] {
            assert_eq!(validate_hotkey_spec(spec)?, canonical);
            assert_eq!(parse_hotkey(spec)?, parse_hotkey(canonical)?);
        }
        Ok(())
    }

    #[test]
    fn keeps_the_active_registration_on_conflict_and_releases_it_on_success() -> Result<(), String>
    {
        let first = "Ctrl+Alt+Shift+F18";
        let next = "Ctrl+Alt+Shift+F19";
        let competitor = GlobalHotKeyManager::new().map_err(|error| error.to_string())?;
        let next_key = parse_hotkey(next)?;
        competitor
            .register(next_key)
            .map_err(|error| error.to_string())?;

        let (mut resident, _, _) = Resident::start_with_hotkey(Some(first));
        assert_eq!(resident.hotkey.as_deref(), Some(first));
        assert_eq!(resident.set_hotkey("shift+alt+control+f18")?, first);
        assert!(resident.set_hotkey(next).is_err());
        assert_eq!(resident.hotkey.as_deref(), Some(first));
        let first_key = parse_hotkey(first)?;
        assert!(competitor.register(first_key).is_err());
        assert_eq!(resident.active_id.load(Ordering::Relaxed), first_key.id());

        competitor
            .unregister(next_key)
            .map_err(|error| error.to_string())?;
        assert_eq!(resident.set_hotkey(next)?, next);
        assert_eq!(resident.hotkey.as_deref(), Some(next));
        assert_eq!(resident.active_id.load(Ordering::Relaxed), next_key.id());
        competitor
            .register(first_key)
            .map_err(|error| error.to_string())?;
        competitor
            .unregister(first_key)
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}
