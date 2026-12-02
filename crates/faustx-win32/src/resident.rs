use std::{
    fmt, io,
    sync::{Arc, Mutex, PoisonError},
};

use faustx_data::Locale;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use global_hotkey::{
    GlobalHotKeyManager,
    hotkey::{HotKey, Modifiers},
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::{
    ForegroundWindow, HotkeyPress, OverlayWindow, icon,
    input::{HookShortcut, KeyboardHook},
    window::small_icon_width,
};

pub const DEFAULT_PINNED_HOTKEY: &str = "Alt+D";
pub const DEFAULT_UNPINNED_HOTKEY: &str = "Ctrl+Alt+D";
const DEFAULT_HOTKEYS: [&str; 2] = [DEFAULT_PINNED_HOTKEY, DEFAULT_UNPINNED_HOTKEY];
const SELF_TEST_HOTKEY: &str = "Ctrl+Alt+Shift+F11";

#[derive(Clone, Debug)]
pub enum Command {
    Hotkey(HotkeyPress),
    ChatHotkey(ForegroundWindow, Arc<str>),
    ChatAction {
        text: String,
        game: Option<crate::GameVersion>,
        copy_only: bool,
        toast: bool,
    },
    PriceChatAction {
        text: String,
        game: crate::GameVersion,
    },
    SyncChatShortcuts,
    OverlayBlurred(OverlayWindow),
    OverlayVisibilityChanged(OverlayWindow),
    OutsideClick(OverlayWindow),
    ShowOverlay,
    ShowFromTray {
        previous: Option<ForegroundWindow>,
        settings: bool,
    },
    SetTrayLocale(Locale),
    ShowPriceCheck,
    SyncToast,
    ResetOverlayPosition,
    SetHotkey(Option<String>),
    SetUnpinnedHotkey(Option<String>),
    SetMainWindowHotkey(Option<String>),
    SwapHotkeys,
    SetPoeOnly(bool),
    SetTopmost(OverlayWindow, bool),
    SetPricePinned(OverlayWindow, bool),
    MinimizeMain,
    HideWindow(OverlayWindow),
    Quit,
}

#[derive(Debug, Eq, PartialEq)]
pub enum ChatShortcutIssue {
    Invalid(String),
    AppraisalConflict,
    MainWindowConflict,
    ChatConflict,
}

/// Owns the tray on the GUI thread and the hooks on their input thread.
pub struct Resident {
    tray: Option<ResidentTray>,
    hook: Option<KeyboardHook>,
    _self_test_hotkeys: Option<GlobalHotKeyManager>,
    shortcuts: Option<[Shortcut; 2]>,
    main_window_shortcut: Option<Shortcut>,
    pub tray_ready: bool,
    pub hotkey: Option<String>,
    pub unpinned_hotkey: Option<String>,
    pub main_window_hotkey: Option<String>,
    pub warnings: Vec<String>,
}

impl fmt::Debug for Resident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resident")
            .field("tray_ready", &self.tray_ready)
            .field("hotkey", &self.hotkey)
            .field("unpinned_hotkey", &self.unpinned_hotkey)
            .field("main_window_hotkey", &self.main_window_hotkey)
            .field("warnings", &self.warnings)
            .finish_non_exhaustive()
    }
}

impl Resident {
    pub fn set_tray_locale(&self, locale: Locale) {
        if let Some(tray) = &self.tray {
            let labels = match locale {
                Locale::Ja => ["Faustx を表示", "設定", "終了"],
                Locale::En => ["Show Faustx", "Settings", "Quit"],
            };
            for (item, label) in tray.items.iter().zip(labels) {
                item.set_text(label);
            }
        }
    }

    /// Applies chat shortcuts and returns the index and reason for each skipped entry.
    /// Appraisal and main-window shortcuts take precedence over chat shortcuts.
    pub fn set_chat_shortcuts<'a>(
        &self,
        entries: impl IntoIterator<Item = (Option<&'a str>, &'a str)>,
    ) -> Vec<(usize, ChatShortcutIssue)> {
        let appraisal = self
            .shortcuts
            .map(|pair| pair.map(|shortcut| shortcut.hook));
        let main_window = self.main_window_shortcut.map(|shortcut| shortcut.hook);
        let (shortcuts, issues) = chat_shortcuts(appraisal, main_window, entries);
        if let Some(hook) = &self.hook {
            hook.set_chat_shortcuts(shortcuts);
        }
        issues
    }

    #[must_use]
    pub fn start_with_hotkeys(
        pinned: Option<&str>,
        unpinned: Option<&str>,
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
        let shortcuts = hook.as_ref().and_then(|hook| {
            match startup_shortcuts(pinned, unpinned, &mut warnings) {
                Ok(pair) => {
                    hook.set_shortcuts(pair[0].hook, Some(pair[1].hook));
                    Some(pair)
                }
                Err(error) => {
                    warnings.push(error);
                    None
                }
            }
        });
        let labels =
            shortcuts.map(|pair| (hotkey_label(pair[0].key), Some(hotkey_label(pair[1].key))));
        let mut resident = Self::with_tray(&sender, hook, None, labels, warnings);
        resident.shortcuts = shortcuts;
        (resident, sender, events)
    }

    /// Checks native registration with a dedicated test key and leaves the
    /// input thread's appraisal shortcuts unset.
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
        let hook = KeyboardHook::start(sender.clone(), true)
            .map_err(|error| warnings.push(format!("入力フックを初期化できませんでした ({error})")))
            .ok();
        let resident = Self::with_tray(
            &sender,
            hook,
            manager,
            hotkey.map(|label| (label, None)),
            warnings,
        );
        (resident, sender, events)
    }

    fn with_tray(
        sender: &UnboundedSender<Command>,
        hook: Option<KeyboardHook>,
        test_hotkeys: Option<GlobalHotKeyManager>,
        hotkeys: Option<(String, Option<String>)>,
        mut warnings: Vec<String>,
    ) -> Self {
        let (hotkey, unpinned_hotkey) = hotkeys.map_or((None, None), |(primary, companion)| {
            (Some(primary), companion)
        });
        let tooltip = tray_tooltip(hotkey.as_deref(), unpinned_hotkey.as_deref());
        let tray = match create_tray(sender, tooltip) {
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
            shortcuts: None,
            main_window_shortcut: None,
            hotkey,
            unpinned_hotkey,
            main_window_hotkey: None,
            warnings,
        }
    }

    pub fn set_poe_only(&self, value: bool) {
        if let Some(hook) = &self.hook {
            hook.set_poe_only(value);
        }
    }

    pub fn set_overlays(&self, main: Option<OverlayWindow>, price: Option<OverlayWindow>) {
        if let Some(hook) = &self.hook {
            hook.set_overlays([main, price].map(|window| window.map_or(0, OverlayWindow::id)));
        }
    }

    pub fn set_outside_click_watch(&self, target: Option<OverlayWindow>) {
        if let Some(hook) = &self.hook {
            hook.set_outside_click_watch(target);
        }
    }

    #[must_use]
    pub fn is_outside_click_watch_active(&self) -> bool {
        self.hook
            .as_ref()
            .is_some_and(KeyboardHook::is_outside_click_watch_active)
    }

    /// # Errors
    /// Returns an error if the shortcut is invalid or the hook is unavailable.
    pub fn set_hotkey(&mut self, pinned: bool, spec: Option<&str>) -> Result<(), String> {
        let mut shortcuts = self.shortcuts.ok_or("Keyboard shortcuts unavailable")?;
        let slot = usize::from(!pinned);
        let other = 1 - slot;
        let shortcut = Shortcut::parse(spec.unwrap_or(DEFAULT_HOTKEYS[slot]))?;
        if self
            .main_window_shortcut
            .is_some_and(|main| main.hook == shortcut.hook)
        {
            return Err(
                "メイン画面のホットキーと重複しています (main window hotkey conflict)".into(),
            );
        }
        if shortcut.hook == shortcuts[other].hook {
            shortcuts.swap(slot, other);
        }
        shortcuts[slot] = shortcut;
        self.apply_shortcuts(shortcuts)
    }

    /// # Errors
    /// Returns an error if the key is invalid, conflicts, or the hook is unavailable.
    pub fn set_main_window_hotkey<'a>(
        &mut self,
        spec: Option<&str>,
        chat_keys: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), String> {
        let shortcut = spec
            .map(|spec| main_window_shortcut(spec, self.shortcuts, chat_keys))
            .transpose()?;
        let hook = self.hook.as_ref().ok_or("Keyboard hook unavailable")?;
        hook.set_main_window_shortcut(shortcut.map(|shortcut| shortcut.hook));
        self.main_window_shortcut = shortcut;
        self.main_window_hotkey = shortcut.map(|shortcut| hotkey_label(shortcut.key));
        Ok(())
    }

    /// # Errors
    /// Returns an error if the shortcut pair or keyboard hook is unavailable.
    pub fn swap_hotkeys(&mut self) -> Result<(), String> {
        let [pinned, unpinned] = self.shortcuts.ok_or("Keyboard shortcuts unavailable")?;
        self.apply_shortcuts([unpinned, pinned])
    }

    fn apply_shortcuts(&mut self, shortcuts: [Shortcut; 2]) -> Result<(), String> {
        let hook = self.hook.as_ref().ok_or("Keyboard hook unavailable")?;
        let [pinned, unpinned] = shortcuts;
        hook.set_shortcuts(pinned.hook, Some(unpinned.hook));
        self.shortcuts = Some(shortcuts);
        self.hotkey = Some(hotkey_label(pinned.key));
        self.unpinned_hotkey = Some(hotkey_label(unpinned.key));
        if let Some(tray) = &self.tray
            && let Err(error) = tray.icon.set_tooltip(Some(tray_tooltip(
                self.hotkey.as_deref(),
                self.unpinned_hotkey.as_deref(),
            )))
        {
            let warning = format!("トレイのツールチップを更新できませんでした ({error})");
            eprintln!("{warning}");
            self.warnings.push(warning);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Shortcut {
    key: HotKey,
    hook: HookShortcut,
}

impl Shortcut {
    fn parse(spec: &str) -> Result<Self, String> {
        let key = parse_hotkey(spec)?;
        Ok(Self {
            key,
            hook: HookShortcut::try_from(key)?,
        })
    }

    fn parse_chat(spec: &str) -> Result<Self, String> {
        let key = spec
            .trim()
            .parse::<HotKey>()
            .map_err(|error| error.to_string())?;
        let hook = HookShortcut::try_from(key)?;
        if !hook.supports_chat() {
            return Err(
                "Pause / Break はチャットに使えません (Pause / Break is unsupported)".into(),
            );
        }
        Ok(Self { key, hook })
    }
}

type ChatBindings = Vec<(HookShortcut, Arc<str>)>;
type ChatIssues = Vec<(usize, ChatShortcutIssue)>;

fn chat_shortcuts<'a>(
    appraisal: Option<[HookShortcut; 2]>,
    main_window: Option<HookShortcut>,
    entries: impl IntoIterator<Item = (Option<&'a str>, &'a str)>,
) -> (ChatBindings, ChatIssues) {
    let mut bindings = Vec::new();
    let mut issues = Vec::new();
    for (index, (spec, template)) in entries.into_iter().enumerate() {
        let Some(spec) = spec else { continue };
        let issue = match Shortcut::parse_chat(spec) {
            Ok(shortcut) if appraisal.is_some_and(|keys| keys.contains(&shortcut.hook)) => {
                ChatShortcutIssue::AppraisalConflict
            }
            Ok(shortcut) if main_window == Some(shortcut.hook) => {
                ChatShortcutIssue::MainWindowConflict
            }
            Ok(shortcut) if bindings.iter().any(|(key, _)| *key == shortcut.hook) => {
                ChatShortcutIssue::ChatConflict
            }
            Ok(shortcut) => {
                bindings.push((shortcut.hook, Arc::<str>::from(template)));
                continue;
            }
            Err(error) => ChatShortcutIssue::Invalid(error),
        };
        issues.push((index, issue));
    }
    (bindings, issues)
}

fn main_window_shortcut<'a>(
    spec: &str,
    appraisal: Option<[Shortcut; 2]>,
    chat_keys: impl IntoIterator<Item = &'a str>,
) -> Result<Shortcut, String> {
    let shortcut = Shortcut::parse(spec)?;
    if appraisal.is_some_and(|keys| keys.iter().any(|key| key.hook == shortcut.hook)) {
        return Err("価格チェックのホットキーと重複しています (appraisal hotkey conflict)".into());
    }
    if chat_keys
        .into_iter()
        .any(|spec| Shortcut::parse_chat(spec).is_ok_and(|key| key.hook == shortcut.hook))
    {
        return Err("チャットホットキーと重複しています (chat hotkey conflict)".into());
    }
    Ok(shortcut)
}

/// Validates and normalizes a chat shortcut, including unmodified keys.
///
/// # Errors
/// Returns an error if the key is unsupported or the syntax is invalid.
pub fn validate_chat_hotkey_spec(spec: &str) -> Result<String, String> {
    Ok(hotkey_label(Shortcut::parse_chat(spec)?.key))
}

fn startup_shortcuts(
    pinned: Option<&str>,
    unpinned: Option<&str>,
    warnings: &mut Vec<String>,
) -> Result<[Shortcut; 2], String> {
    let defaults = [
        Shortcut::parse(DEFAULT_HOTKEYS[0])?,
        Shortcut::parse(DEFAULT_HOTKEYS[1])?,
    ];
    let configured = [pinned, unpinned].map(|spec| {
        spec.and_then(|spec| match Shortcut::parse(spec) {
            Ok(shortcut) => Some(shortcut),
            Err(error) => {
                warnings.push(format!("{spec} を設定できませんでした ({error})"));
                None
            }
        })
    });
    let mut pair = [
        configured[0].unwrap_or(defaults[0]),
        configured[1].unwrap_or(defaults[1]),
    ];
    if pair[0].hook == pair[1].hook {
        let kept = usize::from(configured[0].is_none());
        let other = 1 - kept;
        pair[other] = if pair[kept].hook == defaults[other].hook {
            defaults[kept]
        } else {
            defaults[other]
        };
    }
    Ok(pair)
}

/// Validates and normalizes a shortcut for display and persistence.
///
/// # Errors
/// Returns an error for invalid syntax or a shortcut without modifiers.
pub fn validate_hotkey_spec(spec: &str) -> Result<String, String> {
    Ok(hotkey_label(Shortcut::parse(spec)?.key))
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

fn tray_tooltip(hotkey: Option<&str>, unpinned_hotkey: Option<&str>) -> String {
    let Some(hotkey) = hotkey else {
        return "Faustx | ホットキー未登録".into();
    };
    let unpinned = unpinned_hotkey.unwrap_or("無効");
    format!("Faustx\nピン留め起動: {hotkey}\nピン留めなし起動: {unpinned}")
}

struct ResidentTray {
    icon: TrayIcon,
    items: [MenuItem; 3],
}

fn create_tray(
    sender: &UnboundedSender<Command>,
    tooltip: String,
) -> Result<ResidentTray, Box<dyn std::error::Error>> {
    let menu = Menu::new();
    let show = MenuItem::new("Faustx を表示", true, None);
    let settings = MenuItem::new("設定", true, None);
    let quit = MenuItem::new("終了", true, None);
    menu.append_items(&[&show, &settings, &PredefinedMenuItem::separator(), &quit])?;

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(tooltip)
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
                    drop(click_sender.unbounded_send(Command::ShowOverlay));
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
    let show_id = show.id().clone();
    let settings_id = settings.id().clone();
    let quit_id = quit.id().clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let previous = menu_foreground
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let command = if event.id == show_id || event.id == settings_id {
            Command::ShowFromTray {
                previous,
                settings: event.id == settings_id,
            }
        } else if event.id == quit_id {
            Command::Quit
        } else {
            return;
        };
        // The receiver may already be gone during shutdown.
        drop(sender.unbounded_send(command));
    })));

    Ok(ResidentTray {
        icon: tray,
        items: [show, settings, quit],
    })
}

fn make_icon() -> Result<Icon, Box<dyn std::error::Error>> {
    let (size, rgba) = icon::tray_rgba(small_icon_width())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing tray icon"))?;
    Ok(Icon::from_rgba(rgba, size, size)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disables_conflicts_by_windows_key_identity() -> Result<(), String> {
        let appraisal =
            startup_shortcuts(None, None, &mut Vec::new())?.map(|shortcut| shortcut.hook);
        let (bindings, issues) = chat_shortcuts(
            Some(appraisal),
            Some(Shortcut::parse("Ctrl+F6")?.hook),
            [
                (Some("F5"), "/hideout"),
                (Some("f5"), "/exit"),
                (Some("option+keyD"), "/oos"),
                (None, "@{last_whisper} thanks"),
                (Some("Ctrl+"), "/exit"),
                (Some("control+f6"), "/hideout"),
            ],
        );
        assert_eq!(validate_chat_hotkey_spec("f5")?, "F5");
        assert_eq!(bindings.len(), 1);
        assert_eq!(&*bindings[0].1, "/hideout");
        assert!(matches!(
            &issues[..],
            [
                (1, ChatShortcutIssue::ChatConflict),
                (2, ChatShortcutIssue::AppraisalConflict),
                (4, ChatShortcutIssue::Invalid(_)),
                (5, ChatShortcutIssue::MainWindowConflict),
            ]
        ));
        Ok(())
    }

    #[test]
    fn main_window_shortcut_rejects_both_appraisal_keys_and_chat_keys() -> Result<(), String> {
        let appraisal = startup_shortcuts(None, None, &mut Vec::new())?;
        for spec in ["option+keyD", "control+option+D", "ctrl+f6"] {
            assert!(main_window_shortcut(spec, Some(appraisal), ["Ctrl+F6"]).is_err());
        }
        assert!(main_window_shortcut("Ctrl+F7", Some(appraisal), ["Ctrl+F6"]).is_ok());
        Ok(())
    }

    #[test]
    fn resolves_startup_shortcuts_independently() -> Result<(), String> {
        for (pinned, unpinned, expected) in [
            (None, None, DEFAULT_HOTKEYS),
            (Some("Ctrl+Alt+D"), None, ["Ctrl+Alt+D", "Alt+D"]),
            (None, Some("Alt+D"), ["Ctrl+Alt+D", "Alt+D"]),
            (Some("Ctrl+F8"), Some("Alt+F9"), ["Ctrl+F8", "Alt+F9"]),
            (Some("Alt+D"), Some("option+keyD"), DEFAULT_HOTKEYS),
        ] {
            let pair = startup_shortcuts(pinned, unpinned, &mut Vec::new())?;
            assert_eq!(pair.map(|shortcut| hotkey_label(shortcut.key)), expected);
            assert_ne!(pair[0].hook, pair[1].hook);
        }
        Ok(())
    }

    #[test]
    fn parses_two_distinct_hotkeys() -> Result<(), String> {
        let primary = parse_hotkey(DEFAULT_HOTKEYS[0])?;
        let fallback = parse_hotkey(DEFAULT_HOTKEYS[1])?;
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
    fn reconfigures_and_swaps_resident_shortcuts() -> Result<(), String> {
        let first = "Ctrl+Alt+Shift+F18";
        let second = "Alt+F19";
        let (mut resident, _, _) = Resident::start_with_hotkeys(Some(first), Some(second), true);
        assert_eq!(resident.hotkey.as_deref(), Some(first));
        assert_eq!(resident.unpinned_hotkey.as_deref(), Some(second));
        assert!(resident.set_hotkey(true, Some("Ctrl+")).is_err());
        resident.set_main_window_hotkey(Some("Ctrl+F7"), [])?;
        assert!(resident.set_hotkey(true, Some("control+f7")).is_err());
        assert_eq!(resident.hotkey.as_deref(), Some(first));
        resident.set_hotkey(true, Some("option+f19"))?;
        assert_eq!(resident.hotkey.as_deref(), Some(second));
        assert_eq!(resident.unpinned_hotkey.as_deref(), Some(first));
        resident.set_hotkey(false, Some(second))?;
        assert_eq!(resident.hotkey.as_deref(), Some(first));
        assert_eq!(resident.unpinned_hotkey.as_deref(), Some(second));
        resident.swap_hotkeys()?;
        assert_eq!(resident.main_window_hotkey.as_deref(), Some("Ctrl+F7"));
        assert_eq!(resident.hotkey.as_deref(), Some(second));
        assert_eq!(resident.unpinned_hotkey.as_deref(), Some(first));
        resident.set_hotkey(true, None)?;
        assert_eq!(resident.hotkey.as_deref(), Some(DEFAULT_PINNED_HOTKEY));
        assert_eq!(resident.unpinned_hotkey.as_deref(), Some(first));
        resident.set_hotkey(false, None)?;
        assert_eq!(
            resident.unpinned_hotkey.as_deref(),
            Some(DEFAULT_UNPINNED_HOTKEY)
        );
        Ok(())
    }
}
