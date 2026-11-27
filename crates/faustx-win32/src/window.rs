use std::{num::NonZeroIsize, time::Duration};

use faustx_data::GameVersion;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, FILETIME, GetLastError, HWND, SetLastError},
        System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{GetCurrentProcess, GetCurrentProcessId, GetProcessTimes},
        },
        UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowTextW,
            GetWindowThreadProcessId, HWND_TOPMOST, IsWindow, IsWindowVisible, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowLongPtrW,
            SetWindowPos, SetWindowTextW, WS_CAPTION, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
        },
    },
    core::{Result, w},
};

use crate::MemoryUsage;

#[derive(Clone, Copy, Debug)]
pub struct ForegroundWindow {
    handle: NonZeroIsize,
    process_id: u32,
}

impl ForegroundWindow {
    #[must_use]
    pub fn capture() -> Option<Self> {
        // SAFETY: This query takes no arguments and can return a null HWND.
        let hwnd = unsafe { GetForegroundWindow() };
        let handle = NonZeroIsize::new(hwnd.0 as isize)?;
        let process_id = window_process_id(hwnd)?;
        (process_id != current_process_id()).then_some(Self { handle, process_id })
    }

    #[must_use]
    pub fn restore(self) -> bool {
        let hwnd = HWND(self.handle.get() as _);
        // HWNDs may become invalid or be reused while the overlay is open.
        window_process_id(hwnd) == Some(self.process_id)
            // SAFETY: These APIs validate the HWND if the window has since closed.
            && unsafe { IsWindowVisible(hwnd).as_bool() && SetForegroundWindow(hwnd).as_bool() }
    }

    #[must_use]
    pub fn game_version(self) -> Option<GameVersion> {
        let hwnd = HWND(self.handle.get() as _);
        if window_process_id(hwnd) != Some(self.process_id) {
            return None;
        }

        let mut title = [0; 256];
        // SAFETY: The slice provides writable UTF-16 storage and its length to Win32.
        let len = unsafe { GetWindowTextW(hwnd, &mut title) };
        game_from_title(&String::from_utf16_lossy(
            title.get(..usize::try_from(len).ok()?)?,
        ))
    }
}

fn game_from_title(title: &str) -> Option<GameVersion> {
    match title.trim() {
        title if title.eq_ignore_ascii_case("Path of Exile 2") => Some(GameVersion::Poe2),
        title if title.eq_ignore_ascii_case("Path of Exile") => Some(GameVersion::Poe1),
        _ => None,
    }
}

fn window_process_id(hwnd: HWND) -> Option<u32> {
    let mut process_id = 0;
    // SAFETY: The output pointer refers to a writable u32. Win32 checks the HWND.
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut process_id)) };
    (thread_id != 0 && process_id != 0).then_some(process_id)
}

fn current_process_id() -> u32 {
    // SAFETY: This query takes no arguments.
    unsafe { GetCurrentProcessId() }
}

#[derive(Clone, Copy, Debug)]
pub struct OverlayWindow(NonZeroIsize);

impl OverlayWindow {
    pub fn from_window(window: &impl HasWindowHandle) -> Option<Self> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(Self(handle.hwnd)),
            _ => None,
        }
    }

    fn hwnd(self) -> HWND {
        HWND(self.0.get() as _)
    }

    /// Applies the overlay's borderless, topmost style and sets its title.
    ///
    /// # Errors
    /// Returns a Win32 error if a style, title, or position update fails.
    pub fn configure(self) -> Result<()> {
        let hwnd = self.hwnd();
        // SAFETY: The calls use HWND values checked by Win32 and valid style indices;
        // the title is a static, NUL-terminated UTF-16 string.
        unsafe {
            // Windows adds a caption to a top-level window created with style 0.
            // GWL_STYLE holds 32 flag bits in a signed pointer-sized return value.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let style = (style & !(WS_CAPTION.0 | WS_THICKFRAME.0)) | WS_POPUP.0;
            // Preserve all 32 flag bits, including the high bit on 32-bit Windows.
            #[allow(clippy::cast_possible_wrap)]
            let style = style as isize;
            SetLastError(ERROR_SUCCESS);
            if SetWindowLongPtrW(hwnd, GWL_STYLE, style) == 0 && GetLastError() != ERROR_SUCCESS {
                return Err(windows::core::Error::from_thread());
            }
            SetWindowTextW(hwnd, w!("Faustx"))?;
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            )
        }
    }

    #[must_use]
    pub fn activate(self) -> bool {
        // SAFETY: Win32 validates the HWND when attempting to activate it.
        unsafe { SetForegroundWindow(self.hwnd()).as_bool() }
    }

    #[must_use]
    pub fn can_restore_focus(self) -> bool {
        // SAFETY: This query takes no arguments and can return a null HWND.
        let current = unsafe { GetForegroundWindow() };
        current == self.hwnd()
            || window_process_id(current).is_none_or(|id| id == current_process_id())
    }

    #[must_use]
    pub fn is_visible_borderless_topmost(self) -> bool {
        let hwnd = self.hwnd();
        // SAFETY: These queries use valid style indices and Win32 checks the HWND.
        unsafe {
            // Win32 stores the 32 style flag bits in a signed pointer-sized return value.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let extended = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            IsWindowVisible(hwnd).as_bool()
                && style & (WS_CAPTION.0 | WS_THICKFRAME.0) == 0
                && extended & WS_EX_TOPMOST.0 != 0
        }
    }

    #[must_use]
    pub fn exists(self) -> bool {
        // SAFETY: IsWindow checks the HWND value without dereferencing it as a pointer.
        unsafe { IsWindow(Some(self.hwnd())).as_bool() }
    }
}

/// Reads the current process's working set and private bytes.
///
/// # Errors
/// Returns a Win32 error if the memory counters could not be queried.
pub fn process_memory() -> Result<MemoryUsage> {
    const SIZE: u32 = {
        assert!(size_of::<PROCESS_MEMORY_COUNTERS_EX>() <= u32::MAX as usize);
        // The assertion above guarantees the structure size fits the Win32 DWORD.
        #[allow(clippy::cast_possible_truncation)]
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        size
    };
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: SIZE,
        ..Default::default()
    };
    // SAFETY: The pseudo-handle is valid for this process and the writable EX buffer
    // has the C layout and byte count required by GetProcessMemoryInfo.
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), SIZE)? };
    Ok(MemoryUsage {
        working_set_bytes: counters.WorkingSetSize,
        private_bytes: counters.PrivateUsage,
    })
}

/// Reads the current process's cumulative kernel and user CPU time.
///
/// # Errors
/// Returns a Win32 error if the process times could not be queried.
pub fn process_cpu_time() -> Result<Duration> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: The pseudo-handle is valid for this process. Each output pointer
    // refers to a separate writable FILETIME.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )?;
    }
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Ok(Duration::from_nanos((ticks(kernel) + ticks(user)) * 100))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_known_game_window_titles() {
        assert_eq!(game_from_title("Path of Exile"), Some(GameVersion::Poe1));
        assert_eq!(game_from_title("Path of Exile 2"), Some(GameVersion::Poe2));
        assert_eq!(game_from_title("Path of Exile 2 - Microsoft Edge"), None);
    }
}
