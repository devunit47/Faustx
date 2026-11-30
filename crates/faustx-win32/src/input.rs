use std::{
    cell::RefCell,
    io,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use futures::channel::mpsc::UnboundedSender;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use serde::{Deserialize, Serialize};
use windows::Win32::{
    Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::PtInRect,
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
            KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_ADD,
            VK_APPS, VK_BACK, VK_BROWSER_BACK, VK_BROWSER_FAVORITES, VK_BROWSER_FORWARD,
            VK_BROWSER_HOME, VK_BROWSER_REFRESH, VK_BROWSER_SEARCH, VK_BROWSER_STOP, VK_C,
            VK_CANCEL, VK_CAPITAL, VK_CLEAR, VK_CONTROL, VK_CONVERT, VK_DECIMAL, VK_DELETE,
            VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_HELP, VK_HOME, VK_INSERT, VK_KANA,
            VK_LAUNCH_APP1, VK_LAUNCH_APP2, VK_LAUNCH_MAIL, VK_LAUNCH_MEDIA_SELECT, VK_LCONTROL,
            VK_LEFT, VK_LMENU, VK_LWIN, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE,
            VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP, VK_MENU, VK_MULTIPLY, VK_NEXT, VK_NONCONVERT,
            VK_NUMLOCK, VK_NUMPAD0, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6,
            VK_OEM_7, VK_OEM_102, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_NEC_EQUAL, VK_OEM_PERIOD,
            VK_OEM_PLUS, VK_PAUSE, VK_PLAY, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_RWIN, VK_SCROLL,
            VK_SEPARATOR, VK_SHIFT, VK_SLEEP, VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
            VK_V, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
        },
        WindowsAndMessaging::{
            CallNextHookEx, GA_ROOT, GA_ROOTOWNER, GetAncestor, GetCursorPos, GetMessageW,
            GetWindowRect, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG,
            MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
            UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_LBUTTONDOWN,
            WM_MBUTTONDOWN, WM_QUIT, WM_RBUTTONDOWN, WindowFromPoint,
        },
    },
};

use crate::{
    Command, ForegroundWindow, GameVersion, OverlayWindow,
    clipboard::TemporaryClipboard,
    clipboard_sequence_number, read_clipboard_text,
    window::{current_process_id, window_process_id},
};

const POLL: Duration = Duration::from_millis(10);
const COPY_WAIT: Duration = Duration::from_millis(300);
const CLIPBOARD_READ_WAIT: Duration = Duration::from_millis(50);
const RELEASE_WAIT: Duration = Duration::from_millis(250);
const COPY_MARKER: usize = 0x4658_4350;
const SYNC_MOUSE_HOOK: u32 = WM_APP + 1;
static COPY_TARGET: AtomicIsize = AtomicIsize::new(0);

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyMode {
    #[default]
    AdvancedWithFallback,
    Normal,
    ManualOnly,
}

impl CopyMode {
    fn attempts(self) -> &'static [bool] {
        match self {
            Self::AdvancedWithFallback => &[true, false],
            Self::Normal => &[false],
            Self::ManualOnly => &[],
        }
    }
}

/// A physical hotkey press captured by the resident keyboard hook.
#[derive(Clone, Copy, Debug)]
pub struct HotkeyPress {
    pub previous: Option<ForegroundWindow>,
    pub game: Option<GameVersion>,
    pub pinned: bool,
    trigger: u16,
}

impl HotkeyPress {
    /// Reads a manual copy or performs the configured local copy on the original
    /// `PoE` window. Waits for physical key release and clipboard updates.
    ///
    /// # Errors
    /// Returns an error if the clipboard could not be read.
    pub fn copy_item(self, mode: CopyMode) -> Result<Option<String>, String> {
        // Global hotkeys can still read a manual copy outside the game.
        let (Some(target), Some(game)) = (self.previous, self.game) else {
            return read_copy();
        };
        if mode == CopyMode::ManualOnly {
            return read_copy();
        }
        if !wait_for_release(target, self.trigger) || target.game_version() != Some(game) {
            return Ok(None);
        }
        let Some(_target_guard) = CopyTarget::acquire(target) else {
            return Ok(None);
        };
        let generation = clipboard_sequence_number();
        for (attempt, &advanced) in mode.attempts().iter().enumerate() {
            if attempt > 0 && clipboard_sequence_number() != generation {
                return read_updated_copy(target);
            }
            if !send_copy(target, advanced) {
                return Ok(None);
            }
            let started = Instant::now();
            loop {
                if ForegroundWindow::current() != Some(target) {
                    return Ok(None);
                }
                if clipboard_sequence_number() != generation {
                    return read_updated_copy(target);
                }
                if started.elapsed() >= COPY_WAIT {
                    break;
                }
                thread::sleep(POLL);
            }
        }
        Ok(None)
    }
}

fn read_copy() -> Result<Option<String>, String> {
    read_clipboard_text().map_err(|error| error.to_string())
}

fn read_updated_copy(target: ForegroundWindow) -> Result<Option<String>, String> {
    let started = Instant::now();
    while ForegroundWindow::current() == Some(target) {
        // The writer may still hold the clipboard when its sequence changes.
        let result = read_copy();
        if matches!(result, Ok(Some(_))) || started.elapsed() >= CLIPBOARD_READ_WAIT {
            return result;
        }
        thread::sleep(POLL);
    }
    Ok(None)
}

struct CopyTarget;

impl CopyTarget {
    fn acquire(target: ForegroundWindow) -> Option<Self> {
        COPY_TARGET
            .compare_exchange(0, target.id(), Relaxed, Relaxed)
            .ok()?;
        Some(Self)
    }
}

impl Drop for CopyTarget {
    fn drop(&mut self) {
        COPY_TARGET.store(0, Relaxed);
    }
}

#[must_use]
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: The pointer refers to a writable POINT for the duration of the call.
    unsafe { GetCursorPos(&raw mut point) }.ok()?;
    Some((point.x, point.y))
}

fn key_down(vk: u16) -> bool {
    // SAFETY: This query accepts a virtual-key code and returns the key state by value.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

const MODIFIER_KEYS: [(VIRTUAL_KEY, Modifiers); 5] = [
    (VK_CONTROL, Modifiers::CONTROL),
    (VK_MENU, Modifiers::ALT),
    (VK_SHIFT, Modifiers::SHIFT),
    (VK_LWIN, Modifiers::META),
    (VK_RWIN, Modifiers::META),
];

fn modifiers() -> Modifiers {
    MODIFIER_KEYS
        .into_iter()
        .filter_map(|(vk, modifier)| key_down(vk.0).then_some(modifier))
        .fold(Modifiers::empty(), std::ops::BitOr::bitor)
}

fn copy_keys_released(trigger: u16) -> bool {
    (!has_keyup(trigger) || !key_down(trigger)) && !key_down(VK_C.0) && modifiers().is_empty()
}

fn has_keyup(trigger: u16) -> bool {
    trigger != VK_PAUSE.0 && trigger != VK_CANCEL.0
}

fn wait_for_release(target: ForegroundWindow, trigger: u16) -> bool {
    let start = Instant::now();
    while ForegroundWindow::current() == Some(target) {
        if copy_keys_released(trigger) || start.elapsed() >= RELEASE_WAIT {
            return true;
        }
        thread::sleep(POLL);
    }
    false
}

fn copy_modifiers(advanced: bool, control_held: bool, alt_held: bool) -> [Option<VIRTUAL_KEY>; 2] {
    [
        (!control_held).then_some(VK_LCONTROL),
        (advanced && !alt_held).then_some(VK_LMENU),
    ]
}

fn key_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    // SAFETY: MapVirtualKeyW takes a virtual-key code and a mapping mode by value.
    let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC) };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: u16::try_from(scan).unwrap_or_default(),
                dwFlags: flags,
                dwExtraInfo: copy_marker(),
                ..Default::default()
            },
        },
    }
}

fn copy_marker() -> usize {
    // Other Faustx instances on this desktop should ignore our dispatch marker.
    COPY_MARKER ^ usize::try_from(std::process::id()).unwrap_or(0)
}

fn inject(inputs: &[INPUT]) -> usize {
    let Ok(size) = i32::try_from(size_of::<INPUT>()) else {
        return 0;
    };
    // SAFETY: The initialized INPUTs contain only keyboard events. The binding
    // supplies the slice length, and size is the ABI size of one INPUT.
    usize::try_from(unsafe { SendInput(inputs, size) }).unwrap_or(0)
}

fn send_copy(target: ForegroundWindow, advanced: bool) -> bool {
    let press = |key| {
        ForegroundWindow::current() == Some(target)
            && inject(&[key_input(key, KEYBD_EVENT_FLAGS::default())]) == 1
    };
    let release = |key| {
        let input = [key_input(key, KEYEVENTF_KEYUP)];
        inject(&input) == 1 || inject(&input) == 1
    };
    let mut held = Vec::with_capacity(2);
    let modifiers_pressed = copy_modifiers(advanced, key_down(VK_CONTROL.0), key_down(VK_MENU.0))
        .into_iter()
        .flatten()
        .all(|key| {
            if press(key) {
                held.push(key);
                true
            } else {
                false
            }
        });
    let mut copied = false;
    if modifiers_pressed {
        thread::sleep(POLL);
        if press(VK_C) {
            thread::sleep(Duration::from_millis(20));
            copied = release(VK_C);
            thread::sleep(POLL);
        }
    }
    // Release our keys even if another window gained focus during the chord.
    for key in held.into_iter().rev() {
        copied &= release(key);
    }
    copied
}

#[derive(Clone, Copy, Debug)]
pub enum ChatTarget {
    Foreground(ForegroundWindow),
    Activate(Option<GameVersion>),
    ActivateWindow(ForegroundWindow),
}

#[derive(Debug)]
pub enum ChatError {
    InvalidCommand,
    WindowMissing,
    Focus,
    Busy,
    KeysHeld,
    Input,
    Clipboard(String),
    RestoreClipboard(String),
}

/// Checks that chat input contains exactly one nonempty line.
#[must_use]
pub fn is_single_chat_command(command: &str) -> bool {
    !command.trim().is_empty()
        && !command
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
}

/// Sends one chat command in response to an explicit user action.
///
/// # Errors
/// Returns an error if the text is invalid, the game cannot be focused,
/// another input operation is active, or input or clipboard access fails.
pub fn send_chat_command(command: &str, destination: ChatTarget) -> Result<(), ChatError> {
    if !is_single_chat_command(command) {
        return Err(ChatError::InvalidCommand);
    }
    let target = match destination {
        ChatTarget::Foreground(window) | ChatTarget::ActivateWindow(window) => {
            window.game_version().ok_or(ChatError::WindowMissing)?;
            window
        }
        ChatTarget::Activate(game) => {
            ForegroundWindow::find_game(game).ok_or(ChatError::WindowMissing)?
        }
    };
    let _target_guard = CopyTarget::acquire(target).ok_or(ChatError::Busy)?;
    if ForegroundWindow::current() != Some(target)
        && !matches!(destination, ChatTarget::Foreground(_))
        && target.activate_game()
    {
        let started = Instant::now();
        while ForegroundWindow::current() != Some(target) && started.elapsed() < RELEASE_WAIT {
            thread::sleep(POLL);
        }
    }
    check_chat_focus(target)?;
    let started = Instant::now();
    while !chat_keys_released() {
        check_chat_focus(target)?;
        if started.elapsed() >= RELEASE_WAIT {
            return Err(ChatError::KeysHeld);
        }
        thread::sleep(POLL);
    }
    let [open, paste, submit] = chat_keys();
    let clipboard = TemporaryClipboard::replace(command, ChatError::Clipboard, || {
        send_chat_chord(target, open)
    })?;
    let result = (|| {
        check_chat_clipboard(&clipboard)?;
        send_chat_chord(target, paste)?;
        // Let the game's UI consume the clipboard before ending the transaction.
        thread::sleep(Duration::from_millis(35));
        check_chat_clipboard(&clipboard)?;
        send_chat_chord(target, submit)
    })();
    clipboard
        .restore()
        .map_err(|error| ChatError::RestoreClipboard(error.to_string()))?;
    result
}

fn check_chat_focus(target: ForegroundWindow) -> Result<(), ChatError> {
    (ForegroundWindow::current() == Some(target))
        .then_some(())
        .ok_or(ChatError::Focus)
}

fn check_chat_clipboard(clipboard: &TemporaryClipboard) -> Result<(), ChatError> {
    if !clipboard.still_owns() {
        return Err(ChatError::Clipboard(
            "Clipboard changed before submit".into(),
        ));
    }
    Ok(())
}

fn chat_keys_released() -> bool {
    modifiers().is_empty() && !key_down(VK_RETURN.0) && !key_down(VK_V.0)
}

const fn chat_keys() -> [&'static [VIRTUAL_KEY]; 3] {
    [&[VK_RETURN], &[VK_LCONTROL, VK_V], &[VK_RETURN]]
}

fn send_chat_chord(target: ForegroundWindow, keys: &[VIRTUAL_KEY]) -> Result<(), ChatError> {
    check_chat_focus(target)?;
    if !chat_keys_released() {
        return Err(ChatError::KeysHeld);
    }
    let mut held = 0;
    let result = keys.iter().try_for_each(|&key| {
        check_chat_focus(target)?;
        if inject(&[key_input(key, KEYBD_EVENT_FLAGS::default())]) != 1 {
            return Err(ChatError::Input);
        }
        held += 1;
        thread::sleep(POLL);
        Ok(())
    });
    let mut released = true;
    for &key in keys[..held].iter().rev() {
        let input = [key_input(key, KEYEVENTF_KEYUP)];
        released &= inject(&input) == 1 || inject(&input) == 1;
    }
    thread::sleep(POLL);
    result?;
    if !released {
        return Err(ChatError::Input);
    }
    check_chat_focus(target)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HookShortcut {
    vk: u16,
    modifiers: Modifiers,
}

impl HookShortcut {
    fn encode(vk: u16, modifiers: Modifiers) -> u64 {
        (u64::from(vk) << 16) | u64::from(modifiers.bits())
    }

    pub(crate) fn supports_chat(self) -> bool {
        has_keyup(self.vk)
    }
}

impl TryFrom<HotKey> for HookShortcut {
    type Error = String;

    fn try_from(key: HotKey) -> Result<Self, Self::Error> {
        let modifiers = key.mods;
        let vk = virtual_key(key.key, modifiers)
            .ok_or_else(|| format!("Windows で使えないキーです (unsupported key: {})", key.key))?;
        Ok(Self { vk, modifiers })
    }
}

fn numbered_virtual_key(name: &str) -> Option<u16> {
    if let Some(&[letter]) = name
        .strip_prefix("Key")
        .map(str::as_bytes)
        .filter(|bytes| bytes.len() == 1)
    {
        return Some(u16::from(letter));
    }
    if let Some(&[digit]) = name
        .strip_prefix("Digit")
        .map(str::as_bytes)
        .filter(|bytes| bytes.len() == 1)
    {
        return Some(u16::from(digit));
    }
    if let Some(index) = name
        .strip_prefix('F')
        .and_then(|n| n.parse::<u16>().ok())
        .filter(|n| (1..=24).contains(n))
    {
        return Some(VK_F1.0 + index - 1);
    }
    if let Some(index) = name
        .strip_prefix("Numpad")
        .and_then(|n| n.parse::<u16>().ok())
        .filter(|n| *n < 10)
    {
        return Some(VK_NUMPAD0.0 + index);
    }
    None
}

fn virtual_key(code: Code, modifiers: Modifiers) -> Option<u16> {
    if let Some(vk) = numbered_virtual_key(&code.to_string()) {
        return Some(vk);
    }
    Some(
        match code {
            Code::Space => VK_SPACE,
            Code::Enter | Code::NumpadEnter => VK_RETURN,
            Code::Tab => VK_TAB,
            Code::Escape => VK_ESCAPE,
            Code::Backspace => VK_BACK,
            Code::Insert => VK_INSERT,
            Code::Delete => VK_DELETE,
            Code::Home => VK_HOME,
            Code::End => VK_END,
            Code::PageUp => VK_PRIOR,
            Code::PageDown => VK_NEXT,
            Code::ArrowLeft => VK_LEFT,
            Code::ArrowRight => VK_RIGHT,
            Code::ArrowUp => VK_UP,
            Code::ArrowDown => VK_DOWN,
            Code::PrintScreen => VK_SNAPSHOT,
            Code::Pause if modifiers.contains(Modifiers::CONTROL) => VK_CANCEL,
            Code::Pause | Code::MediaPause => VK_PAUSE,
            Code::CapsLock => VK_CAPITAL,
            Code::ScrollLock => VK_SCROLL,
            Code::NumLock => VK_NUMLOCK,
            Code::ContextMenu => VK_APPS,
            Code::Help => VK_HELP,
            Code::Equal => VK_OEM_PLUS,
            Code::Minus => VK_OEM_MINUS,
            Code::Comma => VK_OEM_COMMA,
            Code::Period => VK_OEM_PERIOD,
            Code::Semicolon => VK_OEM_1,
            Code::Slash => VK_OEM_2,
            Code::Backquote => VK_OEM_3,
            Code::BracketLeft => VK_OEM_4,
            Code::Backslash | Code::IntlYen => VK_OEM_5,
            Code::BracketRight => VK_OEM_6,
            Code::Quote => VK_OEM_7,
            Code::IntlBackslash | Code::IntlRo => VK_OEM_102,
            Code::Convert => VK_CONVERT,
            Code::NonConvert => VK_NONCONVERT,
            Code::KanaMode => VK_KANA,
            Code::NumpadAdd => VK_ADD,
            Code::NumpadSubtract => VK_SUBTRACT,
            Code::NumpadMultiply => VK_MULTIPLY,
            Code::NumpadDivide => VK_DIVIDE,
            Code::NumpadDecimal => VK_DECIMAL,
            Code::NumpadClear => VK_CLEAR,
            Code::NumpadComma => VK_SEPARATOR,
            Code::NumpadEqual => VK_OEM_NEC_EQUAL,
            Code::BrowserBack => VK_BROWSER_BACK,
            Code::BrowserFavorites => VK_BROWSER_FAVORITES,
            Code::BrowserForward => VK_BROWSER_FORWARD,
            Code::BrowserHome => VK_BROWSER_HOME,
            Code::BrowserRefresh => VK_BROWSER_REFRESH,
            Code::BrowserSearch => VK_BROWSER_SEARCH,
            Code::BrowserStop => VK_BROWSER_STOP,
            Code::LaunchApp1 => VK_LAUNCH_APP1,
            Code::LaunchApp2 => VK_LAUNCH_APP2,
            Code::LaunchMail => VK_LAUNCH_MAIL,
            Code::MediaSelect => VK_LAUNCH_MEDIA_SELECT,
            Code::Sleep => VK_SLEEP,
            Code::AudioVolumeDown => VK_VOLUME_DOWN,
            Code::AudioVolumeUp => VK_VOLUME_UP,
            Code::AudioVolumeMute => VK_VOLUME_MUTE,
            Code::MediaPlay => VK_PLAY,
            Code::MediaPlayPause => VK_MEDIA_PLAY_PAUSE,
            Code::MediaStop => VK_MEDIA_STOP,
            Code::MediaTrackNext => VK_MEDIA_NEXT_TRACK,
            Code::MediaTrackPrevious => VK_MEDIA_PREV_TRACK,
            _ => return None,
        }
        .0,
    )
}

#[derive(Default)]
struct HookConfig {
    // Publish both shortcuts together so reconfiguration cannot mix the old and new pair.
    shortcuts: AtomicU64,
    main_window_shortcut: AtomicU64,
    chat_shortcuts: RwLock<Vec<(HookShortcut, Arc<str>)>>,
    poe_only: AtomicBool,
    overlays: [AtomicIsize; 2],
    outside_click_target: AtomicIsize,
    mouse_hook_active: AtomicBool,
}

impl HookConfig {
    fn set_shortcuts(&self, shortcut: HookShortcut, unpinned_shortcut: Option<HookShortcut>) {
        let primary = HookShortcut::encode(shortcut.vk, shortcut.modifiers);
        let companion =
            unpinned_shortcut.map_or(0, |key| HookShortcut::encode(key.vk, key.modifiers));
        self.shortcuts.store(primary | (companion << 32), Relaxed);
    }

    fn match_pin_mode(&self, vk: u16, modifiers: Modifiers) -> Option<bool> {
        let shortcuts = self.shortcuts.load(Relaxed);
        let input = HookShortcut::encode(vk, modifiers);
        if input == 0 {
            return None;
        }
        if input == shortcuts & u64::from(u32::MAX) {
            Some(true)
        } else if input == shortcuts >> 32 {
            Some(false)
        } else {
            None
        }
    }
}

pub(crate) struct KeyboardHook {
    config: Arc<HookConfig>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl KeyboardHook {
    pub(crate) fn start(sender: UnboundedSender<Command>, poe_only: bool) -> io::Result<Self> {
        let config = Arc::new(HookConfig::default());
        config.poe_only.store(poe_only, Relaxed);
        let (ready, result) = mpsc::sync_channel(1);
        let thread_config = config.clone();
        let thread = thread::Builder::new()
            .name("faustx-hotkey".into())
            .spawn(move || {
                run_hook(&thread_config, sender, &ready);
            })?;
        let thread_id = result.recv().map_err(io::Error::other)??;
        Ok(Self {
            config,
            thread_id,
            thread: Some(thread),
        })
    }

    pub(crate) fn set_shortcuts(
        &self,
        shortcut: HookShortcut,
        unpinned_shortcut: Option<HookShortcut>,
    ) {
        self.config.set_shortcuts(shortcut, unpinned_shortcut);
    }

    pub(crate) fn set_poe_only(&self, value: bool) {
        self.config.poe_only.store(value, Relaxed);
    }

    pub(crate) fn set_main_window_shortcut(&self, shortcut: Option<HookShortcut>) {
        self.config.main_window_shortcut.store(
            shortcut.map_or(0, |key| HookShortcut::encode(key.vk, key.modifiers)),
            Relaxed,
        );
    }

    pub(crate) fn set_chat_shortcuts(&self, shortcuts: Vec<(HookShortcut, Arc<str>)>) {
        *self
            .config
            .chat_shortcuts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = shortcuts;
    }

    pub(crate) fn set_overlays(&self, windows: [isize; 2]) {
        for (slot, hwnd) in self.config.overlays.iter().zip(windows) {
            slot.store(hwnd, Relaxed);
        }
    }

    pub(crate) fn set_outside_click_watch(&self, target: Option<OverlayWindow>) {
        let target = target.map_or(0, OverlayWindow::id);
        if self.config.outside_click_target.swap(target, Relaxed) != target {
            // SAFETY: The thread created its message queue before publishing its ID.
            let posted = unsafe {
                PostThreadMessageW(self.thread_id, SYNC_MOUSE_HOOK, WPARAM(0), LPARAM(0))
            };
            if let Err(error) = posted {
                eprintln!("外側クリック監視を更新できませんでした ({error})");
            }
        }
    }

    pub(crate) fn is_outside_click_watch_active(&self) -> bool {
        self.config.mouse_hook_active.load(Relaxed)
    }
}

impl Drop for KeyboardHook {
    fn drop(&mut self) {
        // SAFETY: The thread created its message queue before publishing its ID.
        if unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
            && let Some(thread) = self.thread.take()
        {
            drop(thread.join());
        }
    }
}

struct HookState {
    config: Arc<HookConfig>,
    sender: UnboundedSender<Command>,
    captured: Option<(u16, Command)>,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

fn run_hook(
    config: &Arc<HookConfig>,
    sender: UnboundedSender<Command>,
    ready: &mpsc::SyncSender<io::Result<u32>>,
) {
    HOOK_STATE.with_borrow_mut(|state| {
        *state = Some(HookState {
            config: Arc::clone(config),
            sender,
            captured: None,
        });
    });
    let mut message = MSG::default();
    // SAFETY: PeekMessage creates this thread's queue. The static hook procedure
    // is installed for low-level keyboard input in this thread's desktop.
    let hook = unsafe {
        let _pending = PeekMessageW(&raw mut message, None, 0, 0, PM_NOREMOVE);
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0)
    };
    match hook {
        Ok(hook) => {
            let mut mouse_hook = None;
            // SAFETY: This query takes no arguments and returns this thread's ID.
            if ready.send(Ok(unsafe { GetCurrentThreadId() })).is_ok() {
                // SAFETY: GetMessage receives a writable MSG and services low-level callbacks.
                while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 > 0 {
                    if message.message == SYNC_MOUSE_HOOK {
                        sync_mouse_hook(config, &mut mouse_hook);
                    }
                }
            }
            config.outside_click_target.store(0, Relaxed);
            sync_mouse_hook(config, &mut mouse_hook);
            // SAFETY: This handle was installed on this thread above.
            drop(unsafe { UnhookWindowsHookEx(hook) });
        }
        Err(error) => drop(ready.send(Err(io::Error::other(error)))),
    }
}

fn sync_mouse_hook(config: &HookConfig, hook: &mut Option<HHOOK>) {
    match (config.outside_click_target.load(Relaxed) != 0, *hook) {
        (true, None) => {
            // SAFETY: Install a static low-level callback on this thread's desktop.
            match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) } {
                Ok(installed) => *hook = Some(installed),
                Err(error) => eprintln!("外側クリック監視を開始できませんでした ({error})"),
            }
        }
        (false, Some(installed)) => {
            // SAFETY: This handle was installed on this thread by the branch above.
            match unsafe { UnhookWindowsHookEx(installed) } {
                Ok(()) => *hook = None,
                Err(error) => eprintln!("外側クリック監視を解除できませんでした ({error})"),
            }
        }
        _ => {}
    }
    config.mouse_hook_active.store(hook.is_some(), Relaxed);
}

unsafe extern "system" fn mouse_proc(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == 0
        && matches!(
            u32::try_from(message.0),
            Ok(WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN)
        )
    {
        // SAFETY: HC_ACTION supplies a valid MSLLHOOKSTRUCT for this callback.
        let event = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
        if event.flags & LLMHF_INJECTED == 0 {
            HOOK_STATE.with(|state| {
                if let Ok(state) = state.try_borrow()
                    && let Some(state) = state.as_ref()
                    && let Some(target) =
                        OverlayWindow::from_id(state.config.outside_click_target.load(Relaxed))
                    && is_outside_click(target, event.pt, state.config.overlays[0].load(Relaxed))
                {
                    drop(state.sender.unbounded_send(Command::OutsideClick(target)));
                }
            });
        }
    }
    // SAFETY: Forward every mouse event unchanged so the clicked window receives it.
    unsafe { CallNextHookEx(None, code, message, data) }
}

fn is_outside_click(target: OverlayWindow, point: POINT, main: isize) -> bool {
    let mut rect = RECT::default();
    // SAFETY: Win32 validates the HWND and receives a writable RECT.
    if unsafe { GetWindowRect(target.hwnd(), &raw mut rect) }.is_err() {
        return false;
    }
    is_outside_click_point(rect, point, || {
        // SAFETY: The point is passed by value. Win32 accepts a possibly null hit HWND.
        let (hit, root, owner) = unsafe {
            let hit = WindowFromPoint(point);
            (
                hit,
                GetAncestor(hit, GA_ROOT),
                GetAncestor(hit, GA_ROOTOWNER),
            )
        };
        // Main is another surface, even though it belongs to the same process.
        let current_process = current_process_id();
        (main == 0 || main != root.0 as isize)
            && [hit, owner]
                .into_iter()
                .any(|hwnd| window_process_id(hwnd) == Some(current_process))
    })
}

fn is_outside_click_point(rect: RECT, point: POINT, hits_popup: impl FnOnce() -> bool) -> bool {
    // SAFETY: PtInRect receives a valid rectangle and the point by value.
    !(unsafe { PtInRect(&raw const rect, point) }.as_bool() || hits_popup())
}

unsafe extern "system" fn keyboard_proc(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == 0 {
        // SAFETY: HC_ACTION supplies a valid KBDLLHOOKSTRUCT for this callback.
        let event = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        let up = event.flags.contains(LLKHF_UP);
        let suppress = if event.flags.contains(LLKHF_INJECTED) {
            // Injected events never trigger shortcuts. Also drop our copy key
            // downs if focus moved since SendInput queued the event, allowing
            // releases through so no injected key can remain held.
            !up && event.dwExtraInfo == copy_marker()
                && ForegroundWindow::current()
                    .is_none_or(|current| current.id() != COPY_TARGET.load(Relaxed))
        } else {
            HOOK_STATE.with(|state| {
                state.try_borrow_mut().is_ok_and(|mut state| {
                    state
                        .as_mut()
                        .is_some_and(|state| state.handle(event.vkCode, up))
                })
            })
        };
        if suppress {
            return LRESULT(1);
        }
    }
    // SAFETY: Forward the original callback parameters unchanged to the next hook.
    unsafe { CallNextHookEx(None, code, message, data) }
}

fn allowed_foreground(poe_only: bool, game: Option<GameVersion>, own_overlay: bool) -> bool {
    !poe_only || game.is_some() || own_overlay
}

impl HookState {
    fn handle(&mut self, vk: u32, up: bool) -> bool {
        if self
            .captured
            .as_ref()
            .is_some_and(|(trigger, _)| u32::from(*trigger) == vk)
        {
            if up && let Some((_, command)) = self.captured.take() {
                drop(self.sender.unbounded_send(command));
            }
            return true;
        }
        if up || self.captured.is_some() {
            return false;
        }
        let Ok(trigger) = u16::try_from(vk) else {
            return false;
        };
        // The callback sees the async state preceding this event, which lets
        // modifiers match exactly and lets passed-through repeats keep passing.
        if has_keyup(trigger) && key_down(trigger) {
            return false;
        }
        self.capture_press(trigger, modifiers())
    }

    fn capture_press(&mut self, trigger: u16, modifiers: Modifiers) -> bool {
        let main_window = self.config.main_window_shortcut.load(Relaxed);
        if main_window != 0 && main_window == HookShortcut::encode(trigger, modifiers) {
            self.capture_command(trigger, Command::ShowOverlay);
            return true;
        }
        let Some(pinned) = self.config.match_pin_mode(trigger, modifiers) else {
            return self.capture_chat(trigger, modifiers);
        };
        let foreground = ForegroundWindow::current();
        let previous = foreground.filter(|window| !window.is_current_process());
        let game = previous.and_then(ForegroundWindow::game_version);
        let own_overlay = foreground.is_some_and(|current| {
            self.config
                .overlays
                .iter()
                .any(|slot| slot.load(Relaxed) == current.id())
        });
        if !allowed_foreground(self.config.poe_only.load(Relaxed), game, own_overlay) {
            return false;
        }
        let press = HotkeyPress {
            previous,
            game,
            pinned,
            trigger,
        };
        self.capture_command(trigger, Command::Hotkey(press));
        true
    }

    fn capture_command(&mut self, trigger: u16, command: Command) {
        if has_keyup(trigger) {
            self.captured = Some((trigger, command));
        } else {
            // Pause/Break can arrive without a separate release event.
            drop(self.sender.unbounded_send(command));
        }
    }

    fn capture_chat(&mut self, trigger: u16, modifiers: Modifiers) -> bool {
        let key = HookShortcut {
            vk: trigger,
            modifiers,
        };
        let shortcuts = self.config.chat_shortcuts.try_read();
        let Some(template) = shortcuts.as_ref().ok().and_then(|shortcuts| {
            shortcuts
                .iter()
                .find(|(shortcut, _)| *shortcut == key)
                .map(|(_, template)| Arc::clone(template))
        }) else {
            return false;
        };
        drop(shortcuts);
        let Some(target) =
            ForegroundWindow::capture().filter(|window| window.game_version().is_some())
        else {
            return false;
        };
        self.captured = Some((trigger, Command::ChatHotkey(target, template)));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_sequence_opens_pastes_and_submits_once() {
        assert_eq!(
            chat_keys(),
            [&[VK_RETURN][..], &[VK_LCONTROL, VK_V], &[VK_RETURN]]
        );
        assert!(is_single_chat_command("@Player ありがとうございました！"));
        for command in [
            "",
            "  ",
            "/hideout\n/exit",
            "/hideout\r/exit",
            "/hideout\0",
            "/hideout\u{2028}/exit",
        ] {
            assert!(!is_single_chat_command(command));
        }
    }

    #[test]
    fn captured_hotkey_emits_one_command_on_release() {
        let (sender, mut commands) = futures::channel::mpsc::unbounded();
        let mut state = HookState {
            config: Arc::default(),
            sender,
            captured: None,
        };
        let trigger = VK_F1.0 + 4;
        state.captured = Some((trigger, Command::SyncChatShortcuts));
        for _ in 0..3 {
            assert!(state.handle(u32::from(trigger), false));
        }
        assert!(commands.try_recv().is_err());
        assert!(state.handle(u32::from(trigger), true));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::SyncChatShortcuts)
        ));
        assert!(!state.handle(u32::from(trigger), true));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn detects_clicks_outside_price_window_and_its_popups() {
        let rect = RECT {
            left: -100,
            top: 20,
            right: 100,
            bottom: 400,
        };
        let inside = POINT { x: -100, y: 20 };
        let outside = POINT { x: 100, y: 20 };
        assert!(!is_outside_click_point(rect, inside, || false));
        assert!(is_outside_click_point(rect, outside, || false));
        assert!(!is_outside_click_point(rect, outside, || true));
    }

    #[test]
    fn emits_the_pin_mode_for_the_exact_shortcut() -> Result<(), String> {
        let (sender, mut commands) = futures::channel::mpsc::unbounded();
        let mut state = HookState {
            config: Arc::new(HookConfig::default()),
            sender,
            captured: None,
        };
        let alt = Modifiers::ALT;
        let ctrl_alt = Modifiers::CONTROL | alt;
        let shortcut = |modifiers| HookShortcut::try_from(HotKey::new(Some(modifiers), Code::KeyD));
        state
            .config
            .set_shortcuts(shortcut(alt)?, Some(shortcut(ctrl_alt)?));
        let trigger = u16::from(b'D');
        assert!(!state.capture_press(trigger, ctrl_alt | Modifiers::SHIFT));
        assert!(!state.capture_press(u16::from(b'E'), alt));
        for (modifiers, pinned) in [(alt, true), (ctrl_alt, false)] {
            assert!(state.capture_press(trigger, modifiers));
            assert!(state.handle(u32::from(trigger), true));
            assert!(
                matches!(commands.try_recv(), Ok(Command::Hotkey(press)) if press.pinned == pinned)
            );
        }
        state.config.set_shortcuts(shortcut(alt)?, None);
        assert!(!state.capture_press(trigger, ctrl_alt));
        Ok(())
    }

    #[test]
    fn conditional_capture_accepts_both_games_and_overlay_only() {
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            assert!(allowed_foreground(true, Some(game), false));
        }
        assert!(allowed_foreground(true, None, true));
        assert!(!allowed_foreground(true, None, false));
        assert!(allowed_foreground(false, None, false));
    }

    #[test]
    fn captures_only_the_assigned_main_window_key_with_poe_only_enabled() {
        let (sender, mut commands) = futures::channel::mpsc::unbounded();
        let mut state = HookState {
            config: Arc::new(HookConfig::default()),
            sender,
            captured: None,
        };
        state.config.poe_only.store(true, Relaxed);
        let trigger = u16::from(b'F');
        let modifiers = Modifiers::CONTROL;
        assert!(!state.capture_press(trigger, modifiers));
        state
            .config
            .main_window_shortcut
            .store(HookShortcut::encode(trigger, modifiers), Relaxed);
        assert!(!state.capture_press(trigger, modifiers | Modifiers::SHIFT));
        assert!(state.capture_press(trigger, modifiers));
        assert!(commands.try_recv().is_err());
        assert!(state.handle(u32::from(trigger), true));
        assert!(matches!(commands.try_recv(), Ok(Command::ShowOverlay)));
    }

    #[test]
    fn copy_modes_choose_the_correct_chords_in_order() {
        assert_eq!(CopyMode::AdvancedWithFallback.attempts(), [true, false]);
        assert_eq!(CopyMode::Normal.attempts(), [false]);
        assert!(CopyMode::ManualOnly.attempts().is_empty());
        assert_eq!(
            copy_modifiers(true, false, false),
            [Some(VK_LCONTROL), Some(VK_LMENU)]
        );
        assert_eq!(copy_modifiers(true, false, true), [Some(VK_LCONTROL), None]);
        assert_eq!(copy_modifiers(true, true, false), [None, Some(VK_LMENU)]);
        assert_eq!(copy_modifiers(true, true, true), [None, None]);
        assert_eq!(
            copy_modifiers(false, false, false),
            [Some(VK_LCONTROL), None]
        );
        assert_eq!(copy_modifiers(false, true, true), [None, None]);
    }
}
