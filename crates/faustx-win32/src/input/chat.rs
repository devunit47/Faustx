use std::{
    thread,
    time::{Duration, Instant},
};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_LCONTROL, VK_RETURN, VK_V,
};

use crate::{ForegroundWindow, GameVersion, clipboard::TemporaryClipboard};

use super::keyboard::{CopyTarget, POLL, RELEASE_WAIT, inject, key_down, key_input, modifiers};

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

#[cfg(test)]
mod tests;
