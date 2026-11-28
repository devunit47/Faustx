use std::{
    cell::RefCell,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use futures::channel::mpsc::UnboundedSender;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use serde::{Deserialize, Serialize};
use windows::Win32::{
    Foundation::{LPARAM, LRESULT, POINT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
            KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_ADD, VK_APPS, VK_BACK, VK_BROWSER_BACK,
            VK_BROWSER_FAVORITES, VK_BROWSER_FORWARD, VK_BROWSER_HOME, VK_BROWSER_REFRESH,
            VK_BROWSER_SEARCH, VK_BROWSER_STOP, VK_C, VK_CANCEL, VK_CAPITAL, VK_CLEAR, VK_CONTROL,
            VK_CONVERT, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
            VK_HELP, VK_HOME, VK_INSERT, VK_KANA, VK_LAUNCH_APP1, VK_LAUNCH_APP2, VK_LAUNCH_MAIL,
            VK_LAUNCH_MEDIA_SELECT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LWIN, VK_MEDIA_NEXT_TRACK,
            VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP, VK_MENU, VK_MULTIPLY, VK_NEXT,
            VK_NONCONVERT, VK_NUMLOCK, VK_NUMPAD0, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4,
            VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_102, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_NEC_EQUAL,
            VK_OEM_PERIOD, VK_OEM_PLUS, VK_PAUSE, VK_PLAY, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_RWIN,
            VK_SCROLL, VK_SEPARATOR, VK_SHIFT, VK_SLEEP, VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT,
            VK_TAB, VK_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
        },
        WindowsAndMessaging::{
            CallNextHookEx, GetCursorPos, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP,
            MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
            UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_QUIT,
        },
    },
};

use crate::{
    Command, ForegroundWindow, GameVersion, clipboard_sequence_number, read_clipboard_text,
};

const POLL: Duration = Duration::from_millis(15);
const COPY_WAIT: Duration = Duration::from_millis(150);
const RELEASE_WAIT: Duration = Duration::from_millis(600);
const COPY_MARKER: usize = 0x4658_4350;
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
    trigger: u16,
}

impl HotkeyPress {
    /// Reads a manual copy or performs the configured local copy on the original
    /// `PoE` window. Waits for physical key release and clipboard updates.
    ///
    /// # Errors
    /// Returns an error if the clipboard could not be read.
    pub fn copy_item(self, mode: CopyMode) -> Result<Option<String>, String> {
        fn read() -> Result<Option<String>, String> {
            read_clipboard_text().map_err(|error| error.to_string())
        }

        // Global hotkeys can still read a manual copy outside the game.
        let (Some(target), Some(game)) = (self.previous, self.game) else {
            return read();
        };
        if mode == CopyMode::ManualOnly {
            return read();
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
                return read();
            }
            if !copy_keys_released(self.trigger) || !send_copy(target, advanced) {
                return Ok(None);
            }
            let started = Instant::now();
            loop {
                if clipboard_sequence_number() != generation {
                    // The writer may still hold the clipboard when the sequence first changes.
                    match read() {
                        Ok(Some(text)) => return Ok(Some(text)),
                        result if started.elapsed() >= COPY_WAIT => return result,
                        _ => {}
                    }
                } else if started.elapsed() >= COPY_WAIT {
                    break;
                }
                if ForegroundWindow::current() != Some(target) {
                    return Ok(None);
                }
                thread::sleep(POLL);
            }
        }
        Ok(None)
    }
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
        if copy_keys_released(trigger) {
            return true;
        }
        if start.elapsed() >= RELEASE_WAIT {
            break;
        }
        thread::sleep(POLL);
    }
    false
}

fn copy_chord(advanced: bool) -> &'static [VIRTUAL_KEY] {
    if advanced {
        &[VK_LCONTROL, VK_LMENU, VK_C]
    } else {
        &[VK_LCONTROL, VK_C]
    }
}

fn key_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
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
    let chord = copy_chord(advanced);
    let inputs: Vec<_> = chord
        .iter()
        .copied()
        .map(|vk| key_input(vk, KEYBD_EVENT_FLAGS::default()))
        .chain(
            chord
                .iter()
                .rev()
                .copied()
                .map(|vk| key_input(vk, KEYEVENTF_KEYUP)),
        )
        .collect();
    if ForegroundWindow::current() != Some(target) {
        return false;
    }
    let inserted = inject(&inputs);
    if inserted == inputs.len() {
        return true;
    }
    // The batch queues downs followed by ups in reverse order. Release only
    // the keys whose downs were queued without their corresponding ups.
    let held = inserted.min(inputs.len().saturating_sub(inserted));
    for &key in chord[..held].iter().rev() {
        let release = [key_input(key, KEYEVENTF_KEYUP)];
        if inject(&release) == 0 {
            let _retried = inject(&release);
        }
    }
    false
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct HookShortcut {
    vk: u16,
    modifiers: Modifiers,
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
    shortcut: AtomicU32,
    poe_only: AtomicBool,
    overlay: AtomicIsize,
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
                run_hook(thread_config, sender, &ready);
            })?;
        let thread_id = result.recv().map_err(io::Error::other)??;
        Ok(Self {
            config,
            thread_id,
            thread: Some(thread),
        })
    }

    pub(crate) fn set_shortcut(&self, key: HookShortcut) {
        self.config
            .shortcut
            .store((u32::from(key.vk) << 16) | key.modifiers.bits(), Relaxed);
    }

    pub(crate) fn set_poe_only(&self, value: bool) {
        self.config.poe_only.store(value, Relaxed);
    }

    pub(crate) fn set_overlay(&self, hwnd: isize) {
        self.config.overlay.store(hwnd, Relaxed);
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
    captured: Option<HotkeyPress>,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

fn run_hook(
    config: Arc<HookConfig>,
    sender: UnboundedSender<Command>,
    ready: &mpsc::SyncSender<io::Result<u32>>,
) {
    HOOK_STATE.with_borrow_mut(|state| {
        *state = Some(HookState {
            config,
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
            // SAFETY: The ID is that of this thread. GetMessage receives a
            // writable MSG and services low-level callbacks until WM_QUIT.
            unsafe {
                if ready.send(Ok(GetCurrentThreadId())).is_ok() {
                    while GetMessageW(&raw mut message, None, 0, 0).0 > 0 {}
                }
                drop(UnhookWindowsHookEx(hook));
            }
        }
        Err(error) => drop(ready.send(Err(io::Error::other(error)))),
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == 0 {
        // SAFETY: HC_ACTION supplies a valid KBDLLHOOKSTRUCT for this callback.
        let event = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        let up = event.flags.contains(LLKHF_UP);
        let suppress = if event.flags.contains(LLKHF_INJECTED) {
            // Injected events never trigger appraisal. Also drop our copy key
            // downs if focus moved since SendInput queued the batch, allowing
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
        if let Some(press) = self.captured
            && u32::from(press.trigger) == vk
        {
            if up {
                self.captured = None;
                drop(self.sender.unbounded_send(Command::Hotkey(press)));
            }
            return true;
        }
        let shortcut = self.config.shortcut.load(Relaxed);
        if up || self.captured.is_some() || vk != shortcut >> 16 {
            return false;
        }
        let Ok(trigger) = u16::try_from(vk) else {
            return false;
        };
        // The callback sees the async state preceding this event, which lets
        // modifiers match exactly and lets passed-through repeats keep passing.
        if (has_keyup(trigger) && key_down(trigger)) || modifiers().bits() != shortcut & 0xffff {
            return false;
        }
        let foreground = ForegroundWindow::current();
        let previous = foreground.filter(|window| !window.is_current_process());
        let game = previous.and_then(ForegroundWindow::game_version);
        let own_overlay =
            foreground.is_some_and(|current| current.id() == self.config.overlay.load(Relaxed));
        if !allowed_foreground(self.config.poe_only.load(Relaxed), game, own_overlay) {
            return false;
        }
        let press = HotkeyPress {
            previous,
            game,
            trigger,
        };
        if has_keyup(trigger) {
            self.captured = Some(press);
        } else {
            // Pause/Break can arrive without a separate release event.
            drop(self.sender.unbounded_send(Command::Hotkey(press)));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn copy_modes_choose_the_correct_chords_in_order() {
        assert_eq!(CopyMode::AdvancedWithFallback.attempts(), [true, false]);
        assert_eq!(CopyMode::Normal.attempts(), [false]);
        assert!(CopyMode::ManualOnly.attempts().is_empty());
        assert_eq!(copy_chord(true), [VK_LCONTROL, VK_LMENU, VK_C]);
        assert_eq!(copy_chord(false), [VK_LCONTROL, VK_C]);
    }
}
