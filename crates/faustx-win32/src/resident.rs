use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use global_hotkey::{
    GlobalHotKeyManager,
    hotkey::{HotKey, Modifiers},
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

use crate::{
    ForegroundWindow, HotkeyPress, OverlayWindow,
    input::{HookShortcut, KeyboardHook},
};

const HOTKEYS: [&str; 3] = ["Alt+D", "Ctrl+Alt+Space", "Ctrl+Alt+Shift+Space"];
const SELF_TEST_HOTKEY: &str = "Ctrl+Alt+Shift+F11";

#[derive(Clone, Debug)]
pub enum Command {
    Hotkey(HotkeyPress),
    OverlayBlurred(OverlayWindow),
    Toggle(Option<ForegroundWindow>),
    ShowOverlay,
    SyncToast,
    RefreshMemory,
    ResetOverlayPosition,
    SetHotkey(Option<String>),
    SetPoeOnly(bool),
    Hide,
    Quit,
}

/// Owns the tray on the GUI thread and the keyboard hook on its input thread.
pub struct Resident {
    tray: Option<TrayIcon>,
    hook: Option<KeyboardHook>,
    _self_test_hotkeys: Option<GlobalHotKeyManager>,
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
    pub fn start_with_hotkey(
        preferred: Option<&str>,
        poe_only: bool,
    ) -> (Self, UnboundedSender<Command>, UnboundedReceiver<Command>) {
        let (sender, events) = unbounded();
        let mut warnings = Vec::new();
        let hook = KeyboardHook::start(sender.clone(), poe_only)
            .map_err(|error| {
                warnings.push(format!(
                    "キーボードフックを初期化できませんでした ({error})"
                ));
            })
            .ok();
        let hotkey = hook.as_ref().and_then(|hook| {
            preferred.into_iter().chain(HOTKEYS).find_map(|spec| {
                match parse_hotkey(spec)
                    .and_then(|key| Ok((HookShortcut::try_from(key)?, hotkey_label(key))))
                {
                    Ok((shortcut, label)) => {
                        hook.set_shortcut(shortcut);
                        Some(label)
                    }
                    Err(error) => {
                        warnings.push(format!("{spec} を設定できませんでした ({error})"));
                        None
                    }
                }
            })
        });
        let resident = Self::with_tray(&sender, hook, None, hotkey, warnings);
        (resident, sender, events)
    }

    /// Checks native registration using a dedicated test key and no input hook.
    #[must_use]
    pub fn start_for_self_test() -> (Self, UnboundedSender<Command>, UnboundedReceiver<Command>) {
        let (sender, events) = unbounded();
        let mut warnings = Vec::new();
        let (manager, hotkey) = match GlobalHotKeyManager::new()
            .map_err(|error| error.to_string())
            .and_then(|manager| {
                let key = parse_hotkey(SELF_TEST_HOTKEY)?;
                manager.register(key).map_err(|error| error.to_string())?;
                Ok((manager, hotkey_label(key)))
            }) {
            Ok((manager, label)) => (Some(manager), Some(label)),
            Err(error) => {
                warnings.push(format!(
                    "テスト用ホットキーを登録できませんでした ({error})"
                ));
                (None, None)
            }
        };
        let resident = Self::with_tray(&sender, None, manager, hotkey, warnings);
        (resident, sender, events)
    }

    fn with_tray(
        sender: &UnboundedSender<Command>,
        hook: Option<KeyboardHook>,
        test_hotkeys: Option<GlobalHotKeyManager>,
        hotkey: Option<String>,
        mut warnings: Vec<String>,
    ) -> Self {
        let tray = match create_tray(sender, hotkey.as_deref()) {
            Ok(tray) => Some(tray),
            Err(error) => {
                warnings.push(format!("タスクトレイを初期化できませんでした ({error})"));
                None
            }
        };

        Self {
            tray_ready: tray.is_some(),
            tray,
            hook,
            _self_test_hotkeys: test_hotkeys,
            hotkey,
            warnings,
        }
    }

    pub fn set_poe_only(&self, value: bool) {
        if let Some(hook) = &self.hook {
            hook.set_poe_only(value);
        }
    }

    pub fn set_overlay(&self, overlay: Option<OverlayWindow>) {
        if let Some(hook) = &self.hook {
            hook.set_overlay(overlay.map_or(0, OverlayWindow::id));
        }
    }

    /// # Errors
    /// Returns an error if the shortcut is invalid or the hook is unavailable.
    pub fn set_hotkey(&mut self, spec: &str) -> Result<String, String> {
        let key = parse_hotkey(spec)?;
        let shortcut = HookShortcut::try_from(key)?;
        let label = hotkey_label(key);
        let hook = self.hook.as_ref().ok_or("Keyboard hook unavailable")?;
        hook.set_shortcut(shortcut);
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
    /// Returns an error if the default shortcut could not be configured.
    pub fn reset_hotkey(&mut self) -> Result<String, String> {
        self.set_hotkey(HOTKEYS[0])
    }
}

/// Validates and normalizes a shortcut for display and persistence.
///
/// # Errors
/// Returns an error for invalid syntax or a shortcut without modifiers.
pub fn validate_hotkey_spec(spec: &str) -> Result<String, String> {
    let key = parse_hotkey(spec)?;
    HookShortcut::try_from(key)?;
    Ok(hotkey_label(key))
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
    fn keeps_the_active_shortcut_on_invalid_input() -> Result<(), String> {
        let first = "Ctrl+Alt+Shift+F18";
        let (mut resident, _, _) = Resident::start_with_hotkey(Some(first), true);
        assert_eq!(resident.hotkey.as_deref(), Some(first));
        assert_eq!(resident.set_hotkey("shift+alt+control+f18")?, first);
        assert!(resident.set_hotkey("Ctrl+").is_err());
        assert_eq!(resident.hotkey.as_deref(), Some(first));
        assert_eq!(resident.set_hotkey("Ctrl+D")?, "Ctrl+D");
        assert_eq!(resident.reset_hotkey()?, "Alt+D");
        Ok(())
    }
}
