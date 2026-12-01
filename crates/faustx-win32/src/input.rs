use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

mod chat;
mod copy;
mod hook;
mod keyboard;

pub use chat::{ChatError, ChatTarget, is_single_chat_command, send_chat_command};
pub use copy::{CopyMode, HotkeyPress};
pub(crate) use hook::{HookShortcut, KeyboardHook};

#[must_use]
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: The pointer refers to a writable POINT for the duration of the call.
    unsafe { GetCursorPos(&raw mut point) }.ok()?;
    Some((point.x, point.y))
}
