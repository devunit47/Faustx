use std::{
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use windows::Win32::{
    Media::{TIMERR_NOERROR, timeBeginPeriod, timeEndPeriod},
    UI::Input::KeyboardAndMouse::{
        KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_C, VK_CONTROL, VK_LCONTROL, VK_LMENU,
        VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    },
};

use crate::{ForegroundWindow, GameVersion, clipboard_sequence_number, read_clipboard_text};

use super::keyboard::{CopyTarget, POLL, RELEASE_WAIT, inject, key_down, key_input};

const COPY_POLL: Duration = Duration::from_millis(5);
const COPY_WAIT: Duration = Duration::from_millis(300);
const CLIPBOARD_READ_WAIT: Duration = Duration::from_millis(50);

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
}

impl HotkeyPress {
    /// Reads a manual copy or performs the configured local copy on the original
    /// `PoE` window. Waits for interfering keys to be released and for clipboard updates.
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
        if target.game_version() != Some(game) {
            return Ok(None);
        }
        let Some(_target_guard) = CopyTarget::acquire(target) else {
            return Ok(None);
        };
        let _timer_period = FineTimerPeriod::request();
        let mut generation = None;
        for &advanced in mode.attempts() {
            if generation.is_some_and(|previous| clipboard_sequence_number() != previous) {
                return read_updated_copy(target);
            }
            let keys_released = wait_for_copy_keys(target, advanced);
            let current = clipboard_sequence_number();
            let generation = *generation.get_or_insert(current);
            // The advanced copy may finish while the normal copy waits for Alt.
            if current != generation {
                return read_updated_copy(target);
            }
            if !keys_released || !send_copy(target, advanced) {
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
                thread::sleep(COPY_POLL);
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
        thread::sleep(COPY_POLL);
    }
    Ok(None)
}

struct FineTimerPeriod;

impl FineTimerPeriod {
    const MILLIS: u32 = 1;

    fn request() -> Option<Self> {
        // SAFETY: A successful request is paired with timeEndPeriod by the guard.
        let result = unsafe { timeBeginPeriod(Self::MILLIS) };
        if result == TIMERR_NOERROR {
            Some(Self)
        } else {
            None
        }
    }
}

impl Drop for FineTimerPeriod {
    fn drop(&mut self) {
        // SAFETY: This guard represents one successful request for the same period.
        let _result = unsafe { timeEndPeriod(Self::MILLIS) };
    }
}

fn copy_keys_released(advanced: bool, is_down: impl Fn(VIRTUAL_KEY) -> bool) -> bool {
    ![VK_C, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter().any(&is_down) && (advanced || !is_down(VK_MENU))
}

fn wait_for_copy_keys(target: ForegroundWindow, advanced: bool) -> bool {
    let start = Instant::now();
    while ForegroundWindow::current() == Some(target) {
        if copy_keys_released(advanced, |key| key_down(key.0)) {
            return true;
        }
        if start.elapsed() >= RELEASE_WAIT {
            break;
        }
        thread::sleep(COPY_POLL);
    }
    false
}

fn copy_modifiers(advanced: bool, control_held: bool, alt_held: bool) -> [Option<VIRTUAL_KEY>; 2] {
    [
        (!control_held).then_some(VK_LCONTROL),
        (advanced && !alt_held).then_some(VK_LMENU),
    ]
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
    let mut copied = modifiers_pressed && press(VK_C);
    if copied {
        copied = release(VK_C);
        thread::sleep(POLL);
    }
    // Release our keys even if another window gained focus during the chord.
    for key in held.into_iter().rev() {
        copied &= release(key);
    }
    copied
}

#[cfg(test)]
mod tests;
