use std::{
    cell::RefCell,
    io,
    sync::{
        Arc, RwLock,
        atomic::{
            AtomicBool, AtomicIsize, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
        mpsc,
    },
    thread::{self, JoinHandle},
};

use futures::channel::mpsc::UnboundedSender;
use global_hotkey::hotkey::Modifiers;
use windows::Win32::{
    Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::PtInRect,
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{
        CallNextHookEx, GA_ROOT, GA_ROOTOWNER, GetAncestor, GetMessageW, GetWindowRect, HHOOK,
        KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT,
        PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
        WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_QUIT,
        WM_RBUTTONDOWN, WindowFromPoint,
    },
};

use crate::{
    Command, ForegroundWindow, GameVersion, OverlayWindow,
    window::{current_process_id, window_process_id},
};

use super::{
    copy::HotkeyPress,
    keyboard::{COPY_TARGET, copy_marker, key_down, modifiers},
};

mod shortcut;

pub(crate) use shortcut::HookShortcut;
use shortcut::has_keyup;

const SYNC_MOUSE_HOOK: u32 = WM_APP + 1;

#[derive(Default)]
struct HookConfig {
    // Publish both shortcuts together so reconfiguration cannot mix the old and new pair.
    shortcuts: AtomicU64,
    main_window_shortcut: AtomicU64,
    chat_shortcuts: RwLock<Vec<(HookShortcut, Arc<str>)>>,
    registered_vks: [AtomicU64; 4],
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
        self.update_shortcuts(|_| self.shortcuts.store(primary | (companion << 32), Relaxed));
    }

    fn set_main_window_shortcut(&self, shortcut: Option<HookShortcut>) {
        let shortcut = shortcut.map_or(0, |key| HookShortcut::encode(key.vk, key.modifiers));
        self.update_shortcuts(|_| self.main_window_shortcut.store(shortcut, Relaxed));
    }

    fn set_chat_shortcuts(&self, shortcuts: Vec<(HookShortcut, Arc<str>)>) {
        self.update_shortcuts(|chat| *chat = shortcuts);
    }

    fn update_shortcuts(&self, update: impl FnOnce(&mut Vec<(HookShortcut, Arc<str>)>)) {
        // Serialize writes so every mask rebuild uses the same shortcut snapshot.
        let mut chat = self
            .chat_shortcuts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        update(&mut chat);
        let appraisal = self.shortcuts.load(Relaxed);
        let main = self.main_window_shortcut.load(Relaxed);
        let mut mask = [0; 4];
        let standalone = [appraisal & u64::from(u32::MAX), appraisal >> 32, main]
            .into_iter()
            .filter_map(|encoded| u16::try_from(encoded >> 16).ok().filter(|vk| *vk != 0));
        for vk in standalone.chain(chat.iter().map(|(key, _)| key.vk)) {
            let (word, bit) = Self::vk_bit(vk);
            if let Some(slot) = mask.get_mut(word) {
                *slot |= bit;
            }
        }
        for (slot, bits) in self.registered_vks.iter().zip(mask) {
            slot.store(bits, Release);
        }
    }

    fn vk_bit(vk: u16) -> (usize, u64) {
        (usize::from(vk / 64), 1 << (vk % 64))
    }

    fn is_registered(&self, vk: u16) -> bool {
        let (word, bit) = Self::vk_bit(vk);
        self.registered_vks
            .get(word)
            .is_some_and(|slot| slot.load(Acquire) & bit != 0)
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
        self.config.set_main_window_shortcut(shortcut);
    }

    pub(crate) fn set_chat_shortcuts(&self, shortcuts: Vec<(HookShortcut, Arc<str>)>) {
        self.config.set_chat_shortcuts(shortcuts);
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

struct CapturedKey {
    trigger: u16,
    release_command: Option<Command>,
}

struct HookState {
    config: Arc<HookConfig>,
    sender: UnboundedSender<Command>,
    captured: Option<CapturedKey>,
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
                        .is_some_and(|state| state.handle(event.vkCode, up, key_press_modifiers))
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
    fn handle(
        &mut self,
        vk: u32,
        up: bool,
        press_modifiers: impl FnOnce(u16) -> Option<Modifiers>,
    ) -> bool {
        if self
            .captured
            .as_ref()
            .is_some_and(|key| u32::from(key.trigger) == vk)
        {
            if up && let Some(command) = self.captured.take().and_then(|key| key.release_command) {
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
        if !self.config.is_registered(trigger) {
            return false;
        }
        press_modifiers(trigger).is_some_and(|modifiers| self.capture_press(trigger, modifiers))
    }

    fn capture_press(&mut self, trigger: u16, modifiers: Modifiers) -> bool {
        let main_window = self.config.main_window_shortcut.load(Relaxed);
        if main_window != 0 && main_window == HookShortcut::encode(trigger, modifiers) {
            self.capture_on_release(trigger, Command::ShowOverlay);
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
        };
        if has_keyup(trigger) {
            self.captured = Some(CapturedKey {
                trigger,
                release_command: None,
            });
        }
        drop(self.sender.unbounded_send(Command::Hotkey(press)));
        true
    }

    fn capture_on_release(&mut self, trigger: u16, command: Command) {
        if has_keyup(trigger) {
            self.captured = Some(CapturedKey {
                trigger,
                release_command: Some(command),
            });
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
        self.capture_on_release(trigger, Command::ChatHotkey(target, template));
        true
    }
}

fn key_press_modifiers(trigger: u16) -> Option<Modifiers> {
    // The hook sees the async key state before the current event. A trigger
    // passed through on keydown must keep passing through on repeat.
    if has_keyup(trigger) && key_down(trigger) {
        return None;
    }
    Some(modifiers())
}

#[cfg(test)]
mod tests;
