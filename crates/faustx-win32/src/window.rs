use std::{num::NonZeroIsize, sync::OnceLock, time::Duration};

use faustx_data::GameVersion;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_SUCCESS, FILETIME, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT,
            SetLastError, WPARAM,
        },
        Graphics::{
            Dwm::{
                DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
                DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
            },
            Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
                MonitorFromPoint, MonitorFromWindow,
            },
        },
        System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{
                GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, OpenProcess,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
        UI::{
            Controls::MARGINS,
            HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                CreateIconFromResourceEx, EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE,
                GetAncestor, GetForegroundWindow, GetSystemMetrics, GetWindow, GetWindowLongPtrW,
                GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST,
                HWND_TOPMOST, ICON_BIG, ICON_SMALL, IsIconic, IsWindow, IsWindowVisible,
                LR_DEFAULTCOLOR, MA_NOACTIVATE, SM_CXSMICON, SPI_GETWORKAREA, SW_HIDE, SW_MINIMIZE,
                SW_RESTORE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
                SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW,
                SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
                ShowWindowAsync, SystemParametersInfoW, WINDOW_LONG_PTR_INDEX, WM_MOUSEACTIVATE,
                WM_NCDESTROY, WM_SETICON, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
                WS_THICKFRAME, WindowFromPoint,
            },
        },
    },
    core::{BOOL, Result, w},
};

use crate::{MemoryUsage, cursor_position, icon};

// These extended style flags fit in a signed pointer even on 32-bit Windows.
#[allow(clippy::cast_possible_wrap)]
const TOAST_EX_STYLE: isize = (WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize;

const WINDOW_FRAME: u32 = WS_CAPTION.0 | WS_THICKFRAME.0;
const MAIN_STYLE: u32 = WS_POPUP.0 | WS_MINIMIZEBOX.0 | WS_SYSMENU.0;

pub(crate) fn small_icon_width() -> i32 {
    // SAFETY: The metric is a scalar constant and requires no pointers.
    unsafe { GetSystemMetrics(SM_CXSMICON) }
}

fn app_icon(size: u16, cache: &OnceLock<Result<isize>>) -> Result<isize> {
    // Keep the handles valid for all windows until process exit.
    cache
        .get_or_init(|| {
            let image = icon::image(size)
                .filter(|image| image.as_ptr().addr().is_multiple_of(4))
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            let width = i32::from(size);
            // SAFETY: This is a DWORD-aligned ICO image payload with static storage.
            unsafe {
                CreateIconFromResourceEx(image, true, 0x0003_0000, width, width, LR_DEFAULTCOLOR)
            }
            .map(|handle| handle.0 as isize)
        })
        .clone()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForegroundWindow {
    handle: NonZeroIsize,
    process_id: u32,
}

impl ForegroundWindow {
    #[must_use]
    pub fn capture() -> Option<Self> {
        Self::current().filter(|window| !window.is_current_process())
    }

    #[must_use]
    pub fn under_cursor() -> Option<Self> {
        let (x, y) = cursor_position()?;
        // SAFETY: The screen point is passed by value. GetAncestor accepts the
        // HWND returned by Win32, which may be null or become invalid.
        let root = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
        Self::from_hwnd(root).filter(|window| !window.is_current_process())
    }

    pub(crate) fn current() -> Option<Self> {
        // SAFETY: This query takes no arguments and can return a null HWND.
        let hwnd = unsafe { GetForegroundWindow() };
        Self::from_hwnd(hwnd)
    }

    fn from_hwnd(hwnd: HWND) -> Option<Self> {
        let handle = NonZeroIsize::new(hwnd.0 as isize)?;
        let process_id = window_process_id(hwnd)?;
        Some(Self { handle, process_id })
    }

    pub(crate) fn id(self) -> isize {
        self.handle.get()
    }

    pub(crate) fn is_current_process(self) -> bool {
        self.process_id == current_process_id()
    }

    pub(crate) fn find_game(game: Option<GameVersion>) -> Option<Self> {
        let mut search = GameWindowSearch { game, target: None };
        // SAFETY: EnumWindows invokes the callback synchronously with this live search state.
        unsafe { EnumWindows(Some(find_game_window), LPARAM((&raw mut search) as isize)) }.ok()?;
        search.target
    }

    pub(crate) fn activate_game(self) -> bool {
        let hwnd = HWND(self.id() as _);
        if window_process_id(hwnd) != Some(self.process_id) {
            return false;
        }
        // SAFETY: The query and asynchronous restore accept this captured HWND.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _shown = ShowWindowAsync(hwnd, SW_RESTORE);
            }
        }
        self.restore()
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
        let executable_game = game_from_process(self.process_id)?;
        if executable_game == GameVersion::Poe2 {
            return Some(executable_game);
        }

        let mut title = [0; 256];
        // SAFETY: The slice provides writable UTF-16 storage and its length to Win32.
        let len = unsafe { GetWindowTextW(hwnd, &mut title) };
        let title = title
            .get(..usize::try_from(len).unwrap_or_default())
            .unwrap_or_default();
        // Some clients use an unversioned executable name for a PoE 2 window.
        Some(game_from_title(&String::from_utf16_lossy(title)).unwrap_or(executable_game))
    }

    /// Returns a recognized stock client executable basename for diagnostics.
    #[must_use]
    pub fn game_executable_for_log(self) -> String {
        process_image_name(self.process_id)
            .filter(|name| {
                let lower = name.to_ascii_lowercase();
                let variant = lower
                    .strip_prefix("pathofexile")
                    .and_then(|name| name.strip_suffix(".exe"))
                    .map(|name| name.strip_prefix('2').unwrap_or(name));
                matches!(
                    variant,
                    Some(
                        "" | "_x64"
                            | "steam"
                            | "_x64steam"
                            | "epic"
                            | "_x64epic"
                            | "kakao"
                            | "_x64kakao"
                    )
                )
            })
            .unwrap_or_else(|| "unavailable".into())
    }
}

struct GameWindowSearch {
    game: Option<GameVersion>,
    target: Option<ForegroundWindow>,
}

impl GameWindowSearch {
    fn record(&mut self, window: ForegroundWindow, game: GameVersion) -> bool {
        if self.game.is_some_and(|expected| expected != game) {
            return true;
        }
        if self.target.is_some() {
            // Stop enumerating as soon as a second matching HWND makes the target ambiguous.
            self.target = None;
            return false;
        }
        self.target = Some(window);
        true
    }
}

unsafe extern "system" fn find_game_window(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: The caller supplies a live search state until enumeration returns.
    let search = unsafe { &mut *(data.0 as *mut GameWindowSearch) };
    // SAFETY: These queries accept any top-level HWND from EnumWindows.
    if unsafe { !IsWindowVisible(hwnd).as_bool() || GetWindow(hwnd, GW_OWNER).is_ok() } {
        return true.into();
    }
    if let Some(window) = ForegroundWindow::from_hwnd(hwnd)
        && let Some(game) = window.game_version()
    {
        return search.record(window, game).into();
    }
    true.into()
}

fn game_from_process(process_id: u32) -> Option<GameVersion> {
    game_executable_name(&process_image_name(process_id)?)
}

fn process_image_name(process_id: u32) -> Option<String> {
    // SAFETY: The query opens a process handle with limited metadata access.
    let process =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    let mut path = [0; 1024];
    let mut units = 1024;
    // SAFETY: The handle is live and units describes the writable UTF-16 buffer.
    let result = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path.as_mut_ptr()),
            &raw mut units,
        )
    };
    // SAFETY: Close our successfully opened handle exactly once.
    drop(unsafe { CloseHandle(process) });
    result.ok()?;
    let path = path.get(..usize::try_from(units).ok()?)?;
    let path = String::from_utf16_lossy(path);
    std::path::Path::new(&path)
        .file_name()?
        .to_str()
        .map(str::to_owned)
}

fn game_executable_name(path: &str) -> Option<GameVersion> {
    let name = std::path::Path::new(path)
        .file_name()?
        .to_str()?
        .to_ascii_lowercase();
    let variant = name.strip_suffix(".exe")?.strip_prefix("pathofexile")?;
    if ["crash", "update", "install", "patch", "launcher", "helper"]
        .iter()
        .any(|helper| variant.contains(helper))
    {
        return None;
    }
    Some(if variant.starts_with('2') {
        GameVersion::Poe2
    } else {
        GameVersion::Poe1
    })
}

/// Returns the monitor handle as a display ID and its effective DPI.
#[must_use]
pub fn cursor_monitor((x, y): (i32, i32)) -> Option<(u64, u32)> {
    let (mut dpi_x, mut dpi_y) = (0, 0);
    // SAFETY: The point is passed by value and the DPI query receives the
    // monitor from Win32 and two writable output values.
    let monitor = unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y).ok()?;
        monitor
    };
    (dpi_x != 0).then_some((monitor.0 as u64, dpi_x))
}

fn game_from_title(title: &str) -> Option<GameVersion> {
    match title.trim() {
        title if title.eq_ignore_ascii_case("Path of Exile 2") => Some(GameVersion::Poe2),
        title if title.eq_ignore_ascii_case("Path of Exile") => Some(GameVersion::Poe1),
        _ => None,
    }
}

pub(crate) fn window_process_id(hwnd: HWND) -> Option<u32> {
    let mut process_id = 0;
    // SAFETY: The output pointer refers to a writable u32. Win32 checks the HWND.
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut process_id)) };
    (thread_id != 0 && process_id != 0).then_some(process_id)
}

pub(crate) fn current_process_id() -> u32 {
    // SAFETY: This query takes no arguments.
    unsafe { GetCurrentProcessId() }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverlayWindow(NonZeroIsize);

impl OverlayWindow {
    pub fn from_window(window: &impl HasWindowHandle) -> Option<Self> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(Self(handle.hwnd)),
            _ => None,
        }
    }

    pub(crate) fn from_id(id: isize) -> Option<Self> {
        NonZeroIsize::new(id).map(Self)
    }

    pub(crate) fn hwnd(self) -> HWND {
        HWND(self.0.get() as _)
    }

    pub(crate) fn id(self) -> isize {
        self.0.get()
    }

    /// Applies the overlay's borderless, topmost style and sets its title.
    ///
    /// # Errors
    /// Returns a Win32 error if icon creation or a style, title, or position update fails.
    pub fn configure(self) -> Result<()> {
        self.set_app_icons()?;
        self.configure_borderless(WS_POPUP.0, true)
    }

    /// Configures the borderless main window as a switchable taskbar application.
    ///
    /// # Errors
    /// Returns a Win32 error if icon creation or a style, title, or position update fails.
    pub fn configure_main(self, pinned: bool) -> Result<()> {
        self.set_app_icons()?;
        let extended = self.style(GWL_EXSTYLE);
        self.write_style(
            GWL_EXSTYLE,
            (extended & !WS_EX_TOOLWINDOW.0) | WS_EX_APPWINDOW.0,
        )?;
        self.configure_borderless(MAIN_STYLE, pinned)
    }

    fn set_app_icons(self) -> Result<()> {
        static SMALL: OnceLock<Result<isize>> = OnceLock::new();
        static BIG: OnceLock<Result<isize>> = OnceLock::new();
        let small = app_icon(16, &SMALL)?;
        let big = app_icon(32, &BIG)?;
        // SAFETY: The HWND is being configured on its UI thread and both icon
        // handles remain valid for the life of the process.
        unsafe {
            SendMessageW(
                self.hwnd(),
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small)),
            );
            SendMessageW(
                self.hwnd(),
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big)),
            );
        }
        Ok(())
    }

    fn style(self, index: WINDOW_LONG_PTR_INDEX) -> u32 {
        // SAFETY: Win32 validates the HWND. The index selects a window style.
        // Only the low 32 bits represent style flags.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        unsafe {
            GetWindowLongPtrW(self.hwnd(), index) as u32
        }
    }

    fn write_style(self, index: WINDOW_LONG_PTR_INDEX, style: u32) -> Result<()> {
        // Preserve all 32 flag bits, including the high bit on 32-bit Windows.
        #[allow(clippy::cast_possible_wrap)]
        let style = style as isize;
        // SAFETY: Win32 validates the HWND. The index selects a window style.
        unsafe {
            SetLastError(ERROR_SUCCESS);
            if SetWindowLongPtrW(self.hwnd(), index, style) == 0 && GetLastError() != ERROR_SUCCESS
            {
                return Err(windows::core::Error::from_thread());
            }
        }
        Ok(())
    }

    fn configure_borderless(self, borderless_style: u32, topmost: bool) -> Result<()> {
        let hwnd = self.hwnd();
        self.write_style(
            GWL_STYLE,
            (self.style(GWL_STYLE) & !WINDOW_FRAME) | borderless_style,
        )?;
        // SAFETY: The calls use HWND values checked by Win32, and
        // the title is a static, NUL-terminated UTF-16 string.
        unsafe {
            SetWindowTextW(hwnd, w!("Faustx"))?;
            SetWindowPos(
                hwnd,
                Some(topmost_order(topmost)),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            )?;
        }
        // Give DWM a frame to draw a shadow around, even for a captionless popup.
        let margins = MARGINS {
            cyTopHeight: 1,
            ..Default::default()
        };
        // SAFETY: The pointer refers to an initialized MARGINS for the duration of the call.
        // DWM validates the HWND.
        drop(unsafe { DwmExtendFrameIntoClientArea(hwnd, &raw const margins) });
        Ok(())
    }

    /// Configures the hidden notification popup on its owning UI thread.
    ///
    /// # Errors
    /// Returns a Win32 error if styling or installing the mouse-activation handler fails.
    pub fn configure_toast(self, border_rgb: u32) -> Result<()> {
        self.configure_borderless(WS_POPUP.0, true)?;
        let hwnd = self.hwnd();
        // SAFETY: The HWND belongs to the calling UI thread. The static subclass
        // callback has no borrowed state and is removed when the HWND is destroyed.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) | TOAST_EX_STYLE;
            SetLastError(ERROR_SUCCESS);
            if SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style) == 0 && GetLastError() != ERROR_SUCCESS {
                return Err(windows::core::Error::from_thread());
            }
            SetWindowSubclass(hwnd, Some(toast_subclass), 0, 0).ok()?;
        }
        self.apply_frame_appearance(border_rgb);
        Ok(())
    }

    /// Returns the work area in physical pixels and the effective monitor DPI.
    /// An unopened toast uses the foreground window's monitor.
    #[must_use]
    pub fn toast_work_area(anchor: Option<Self>) -> Option<([i32; 4], u32)> {
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).ok()?,
            ..Default::default()
        };
        let (mut dpi, mut dpi_y) = (0, 0);
        // SAFETY: Win32 validates the HWND and monitor. The output buffers are writable.
        unsafe {
            let hwnd = anchor.map_or_else(|| GetForegroundWindow(), Self::hwnd);
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
            GetMonitorInfoW(monitor, &raw mut info).ok().ok()?;
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut dpi_y).ok()?;
        }
        let area = info.rcWork;
        (dpi != 0).then_some(([area.left, area.top, area.right, area.bottom], dpi))
    }

    /// Positions and shows the toast using physical pixels without changing foreground focus.
    ///
    /// # Errors
    /// Returns a Win32 error if the window could not be positioned or shown.
    pub fn show_toast_at(self, [x, y, width, height]: [i32; 4]) -> Result<()> {
        // SAFETY: Win32 validates the HWND and receives position and size by value.
        unsafe {
            SetWindowPos(
                self.hwnd(),
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        }
    }

    #[must_use]
    pub fn is_no_activate_topmost(self) -> bool {
        // SAFETY: The style index is valid and Win32 checks the HWND.
        let style = unsafe { GetWindowLongPtrW(self.hwnd(), GWL_EXSTYLE) };
        style & TOAST_EX_STYLE == TOAST_EX_STYLE
    }

    /// Checks the popup's response to Windows' mouse-activation query.
    #[must_use]
    pub fn declines_mouse_activation(self) -> bool {
        // SAFETY: Query our HWND on the owning thread. This message carries scalar
        // values only and does not generate any mouse or keyboard input.
        let response = unsafe { SendMessageW(self.hwnd(), WM_MOUSEACTIVATE, None, None) };
        response.0 == isize::try_from(MA_NOACTIVATE).unwrap_or_default()
    }

    /// Requests the native dark frame, rounded corners, and theme-colored border.
    pub fn apply_frame_appearance(self, border_rgb: u32) {
        // All three DWM attributes take four-byte values (BOOL, enum, and COLORREF).
        const SIZE: u32 = 4;
        let hwnd = self.hwnd();
        let dark = BOOL(1);
        let corners = DWMWCP_ROUND;
        let border = rgb_to_colorref(border_rgb);
        // SAFETY: Each attribute pointer refers to an initialized value of its required
        // type and size for the duration of the call. DWM validates the HWND.
        unsafe {
            // Older Windows versions can reject individual attributes.
            drop(DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                SIZE,
            ));
            drop(DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corners).cast(),
                SIZE,
            ));
            drop(DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&raw const border).cast(),
                SIZE,
            ));
        }
    }

    #[must_use]
    pub fn activate(self) -> bool {
        // SAFETY: Win32 validates the HWND when attempting to activate it.
        unsafe { SetForegroundWindow(self.hwnd()).as_bool() }
    }

    #[must_use]
    pub fn is_minimized(self) -> bool {
        // SAFETY: IsIconic validates the HWND.
        unsafe { IsIconic(self.hwnd()).as_bool() }
    }

    #[must_use]
    pub fn is_visible(self) -> bool {
        // SAFETY: IsWindowVisible validates the HWND.
        (unsafe { IsWindowVisible(self.hwnd()).as_bool() }) && !self.is_minimized()
    }

    pub fn minimize(self) {
        // SAFETY: ShowWindow validates the HWND. Its return value is prior visibility.
        let _was_visible = unsafe { ShowWindow(self.hwnd(), SW_MINIMIZE) };
    }

    pub fn hide(self) {
        // SAFETY: ShowWindow validates the HWND. Its return value is prior visibility.
        let _was_visible = unsafe { ShowWindow(self.hwnd(), SW_HIDE) };
    }

    #[must_use]
    pub fn restore_and_activate(self) -> bool {
        // SAFETY: ShowWindow validates the HWND. Its return value is prior visibility.
        let _was_visible = unsafe { ShowWindow(self.hwnd(), SW_RESTORE) };
        self.activate()
    }

    /// Updates the topmost state without activating the window.
    ///
    /// # Errors
    /// Returns a Win32 error if the Z-order update fails.
    pub fn set_topmost(self, topmost: bool) -> Result<()> {
        // SAFETY: Win32 validates the HWND and the Z-order constant.
        unsafe {
            SetWindowPos(
                self.hwnd(),
                Some(topmost_order(topmost)),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            )
        }
    }

    /// Centers the existing HWND on the primary work area in physical pixels.
    ///
    /// # Errors
    /// Returns a Win32 error if the bounds query or move fails.
    pub fn center_on_primary_work_area(self) -> Result<()> {
        let mut area = RECT::default();
        let mut bounds = RECT::default();
        // SAFETY: Both queries receive valid writable RECTs. SetWindowPos validates the HWND.
        unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&raw mut area).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
            )?;
            GetWindowRect(self.hwnd(), &raw mut bounds)?;
            SetWindowPos(
                self.hwnd(),
                None,
                area.left + ((area.right - area.left) - (bounds.right - bounds.left)).max(0) / 2,
                area.top + ((area.bottom - area.top) - (bounds.bottom - bounds.top)).max(0) / 2,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
            )
        }
    }

    /// Resizes the popup in logical pixels, keeping it within its monitor's work area.
    ///
    /// # Errors
    /// Returns a Win32 error if a geometry query or the resize fails.
    pub fn resize_in_work_area(self, width: u16, height: u16) -> Result<()> {
        let hwnd = self.hwnd();
        let mut bounds = RECT::default();
        let mut monitor_info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or_default(),
            ..Default::default()
        };
        // SAFETY: The HWND and monitor are validated by Win32. Both output pointers
        // refer to writable Win32 structures.
        unsafe {
            GetWindowRect(hwnd, &raw mut bounds)?;
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &raw mut monitor_info).ok()?;
            let dpi = i64::from(GetDpiForWindow(hwnd)).max(96);
            let area = monitor_info.rcWork;
            let physical = |logical, available| {
                let pixels = (i64::from(logical) * dpi + 48) / 96;
                i32::try_from(pixels).unwrap_or(i32::MAX).min(available)
            };
            let width = physical(width, area.right - area.left);
            let height = physical(height, area.bottom - area.top);
            SetWindowPos(
                hwnd,
                None,
                bounds.left.clamp(area.left, area.right - width),
                bounds.top.clamp(area.top, area.bottom - height),
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
    }

    #[must_use]
    pub fn is_foreground(self) -> bool {
        // SAFETY: This query takes no arguments.
        (unsafe { GetForegroundWindow() }) == self.hwnd()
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
        self.is_visible_borderless(WS_POPUP.0) && self.is_topmost()
    }

    #[must_use]
    pub fn is_visible_borderless_app_window(self) -> bool {
        let extended = self.style(GWL_EXSTYLE);
        self.is_visible_borderless(MAIN_STYLE)
            && extended & (WS_EX_APPWINDOW.0 | WS_EX_TOOLWINDOW.0) == WS_EX_APPWINDOW.0
    }

    #[must_use]
    pub fn is_topmost(self) -> bool {
        self.style(GWL_EXSTYLE) & WS_EX_TOPMOST.0 != 0
    }

    fn is_visible_borderless(self, required: u32) -> bool {
        let style = self.style(GWL_STYLE);
        // SAFETY: IsWindowVisible validates the HWND.
        (unsafe { IsWindowVisible(self.hwnd()).as_bool() })
            && style & (WINDOW_FRAME | required) == required
    }

    #[must_use]
    pub fn exists(self) -> bool {
        // SAFETY: IsWindow checks the HWND value without dereferencing it as a pointer.
        unsafe { IsWindow(Some(self.hwnd())).as_bool() }
    }
}

fn topmost_order(topmost: bool) -> HWND {
    if topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    }
}

unsafe extern "system" fn toast_subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass_id: usize,
    _reference: usize,
) -> LRESULT {
    // GPUI handles this message by returning MA_ACTIVATE even on a no-activate HWND.
    if message == WM_MOUSEACTIVATE {
        return LRESULT(isize::try_from(MA_NOACTIVATE).unwrap_or_default());
    }
    // SAFETY: Comctl32 calls this on the owning thread with the active subclass
    // arguments. Remove our handler on teardown and forward the original message.
    unsafe {
        if message == WM_NCDESTROY {
            let _removed = RemoveWindowSubclass(hwnd, Some(toast_subclass), subclass_id);
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

fn rgb_to_colorref(rgb: u32) -> u32 {
    let [blue, green, red, _] = rgb.to_le_bytes();
    u32::from_le_bytes([red, green, blue, 0])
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
        peak_working_set_bytes: counters.PeakWorkingSetSize,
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
    fn only_a_unique_game_window_is_eligible_without_a_captured_origin() {
        let target = ForegroundWindow {
            handle: NonZeroIsize::new(1).unwrap(),
            process_id: 11,
        };
        let other = ForegroundWindow {
            handle: NonZeroIsize::new(2).unwrap(),
            process_id: 12,
        };
        let mut search = GameWindowSearch {
            game: Some(GameVersion::Poe2),
            target: None,
        };
        assert!(search.record(other, GameVersion::Poe1));
        assert_eq!(search.target, None);
        assert!(search.record(target, GameVersion::Poe2));
        assert_eq!(search.target, Some(target));
        assert!(!search.record(other, GameVersion::Poe2));
        assert_eq!(search.target, None);
    }

    #[test]
    fn creates_and_caches_native_icons_from_embedded_data() -> Result<()> {
        for size in [16, 32] {
            let cache = OnceLock::new();
            let handle = app_icon(size, &cache)?;
            let cached_handle = app_icon(size, &cache);
            // SAFETY: This test owns the HICON and never associates it with an HWND.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::DestroyIcon(
                    windows::Win32::UI::WindowsAndMessaging::HICON(handle as _),
                )?;
            }
            assert_ne!(handle, 0);
            assert_eq!(cached_handle?, handle);
        }
        Ok(())
    }

    #[test]
    fn main_window_replaces_tool_style_and_preserves_app_style_when_pinned() -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
        };

        // SAFETY: STATIC is a built-in window class and both strings are static UTF-16
        // constants. The window is created and destroyed on this test thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Faustx test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )?
        };
        let result: Result<_> = (|| {
            let native = OverlayWindow(
                NonZeroIsize::new(hwnd.0 as isize).ok_or_else(windows::core::Error::from_thread)?,
            );
            native.configure_main(false)?;
            let configured = native.is_visible_borderless_app_window() && !native.is_topmost();
            native.set_topmost(true)?;
            let pinned = native.is_visible_borderless_app_window() && native.is_topmost();
            native.set_topmost(false)?;
            let unpinned = native.is_visible_borderless_app_window() && !native.is_topmost();
            Ok((configured, pinned, unpinned))
        })();
        // SAFETY: The HWND was created by this thread and is still owned by it.
        unsafe { DestroyWindow(hwnd)? };
        assert_eq!(result?, (true, true, true));
        Ok(())
    }

    #[test]
    fn converts_rgb_to_colorref_byte_order() {
        assert_eq!(rgb_to_colorref(0x12_34_56), 0x56_34_12);
        assert_eq!(rgb_to_colorref(0xff_00_00), 0x00_00_ff);
        assert_eq!(rgb_to_colorref(0x00_00_ff), 0xff_00_00);
        assert_eq!(rgb_to_colorref(0xff_12_34_56), 0x56_34_12);
    }

    #[test]
    fn matches_only_known_game_window_titles() {
        assert_eq!(game_from_title("Path of Exile"), Some(GameVersion::Poe1));
        assert_eq!(game_from_title("Path of Exile 2"), Some(GameVersion::Poe2));
        assert_eq!(game_from_title("Path of Exile 2 - Microsoft Edge"), None);
    }

    #[test]
    fn recognizes_official_client_variants_and_excludes_helpers() {
        for name in [
            "PathOfExile.exe",
            "PathOfExile_x64Steam.exe",
            "PATHOFEXILE_KG.EXE",
        ] {
            assert_eq!(game_executable_name(name), Some(GameVersion::Poe1));
        }
        for name in [
            r"C:\Games\Path of Exile 2\PathOfExile2Steam.exe",
            "PathOfExile2_x64Steam.exe",
            "PathOfExile2_x64.exe",
            "PathOfExile2Epic.exe",
        ] {
            assert_eq!(game_executable_name(name), Some(GameVersion::Poe2));
        }
        for name in [
            "PathOfExile2CrashReporter.exe",
            "PathOfExileUpdater.exe",
            "PathOfExile_Uninstaller.exe",
            "PathOfExile2.dll",
            "msedge.exe",
        ] {
            assert_eq!(game_executable_name(name), None);
        }
    }
}
