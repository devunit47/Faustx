use std::{mem::size_of, path::Path};

use windows::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Foundation::{FILETIME, HMODULE, LPARAM, RECT, SYSTEMTIME},
        Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
        System::{
            Console::{ATTACH_PARENT_PROCESS, AttachConsole},
            Diagnostics::Debug::RtlCaptureStackBackTrace,
            LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
                GetModuleHandleExW, GetModuleHandleW,
            },
            SystemInformation::OSVERSIONINFOW,
            Time::FileTimeToSystemTime,
        },
        UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
    },
    core::{BOOL, PCWSTR},
};

/// Enables stdio for a GUI-subsystem process launched from a console.
pub fn attach_parent_console() {
    // SAFETY: The constant requests attachment to the existing parent console.
    drop(unsafe { AttachConsole(ATTACH_PARENT_PROCESS) });
}

#[must_use]
pub fn windows_version() -> Option<[u32; 3]> {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: u32::try_from(size_of::<OSVERSIONINFOW>()).ok()?,
        ..Default::default()
    };
    // SAFETY: version is a writable OSVERSIONINFOW with its size initialized.
    unsafe { RtlGetVersion(&raw mut version) }.ok().ok()?;
    Some([
        version.dwMajorVersion,
        version.dwMinorVersion,
        version.dwBuildNumber,
    ])
}

#[must_use]
pub fn monitor_dpis() -> Vec<Option<u32>> {
    let mut monitors = Vec::new();
    // SAFETY: Enumeration is synchronous and the callback's data points to this live vector.
    let _enumerated = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(record_monitor),
            LPARAM((&raw mut monitors) as isize),
        )
    };
    monitors
}

unsafe extern "system" fn record_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: The caller provided a live Vec<Option<u32>> for this synchronous callback.
    let monitors = unsafe { &mut *(data.0 as *mut Vec<Option<u32>>) };
    let (mut x, mut y) = (0, 0);
    // SAFETY: The monitor is from EnumDisplayMonitors and the DPI pointers are writable.
    monitors.push(
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut x, &raw mut y) }
            .is_ok()
            .then_some(x),
    );
    true.into()
}

/// Converts Unix milliseconds into UTC year, month, day, hour, minute, second and millisecond.
#[must_use]
pub fn utc_components(unix_millis: u64) -> Option<[u16; 7]> {
    let ticks = unix_millis
        .checked_mul(10_000)?
        .checked_add(116_444_736_000_000_000)?;
    let file_time = FILETIME {
        dwLowDateTime: u32::try_from(ticks & u64::from(u32::MAX)).ok()?,
        dwHighDateTime: u32::try_from(ticks >> 32).ok()?,
    };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: Both structures are live and the SYSTEMTIME output is writable.
    unsafe { FileTimeToSystemTime(&raw const file_time, &raw mut utc) }.ok()?;
    Some([
        utc.wYear,
        utc.wMonth,
        utc.wDay,
        utc.wHour,
        utc.wMinute,
        utc.wSecond,
        utc.wMilliseconds,
    ])
}

#[derive(Debug)]
pub struct NativeStack {
    pub image_base: usize,
    pub frames: Vec<NativeFrame>,
}

#[derive(Debug)]
pub struct NativeFrame {
    pub address: usize,
    pub module: Option<String>,
    pub offset: Option<usize>,
}

#[must_use]
pub fn capture_native_stack() -> NativeStack {
    // SAFETY: Null requests a borrowed handle to the process executable.
    let image_base =
        unsafe { GetModuleHandleW(PCWSTR::null()) }.map_or(0, |module| module.0.addr());
    let mut addresses = [std::ptr::null_mut(); 64];
    // SAFETY: addresses is a writable array sized by the generated binding.
    let length = unsafe { RtlCaptureStackBackTrace(1, &mut addresses, None) };
    let frames = addresses[..usize::from(length)]
        .iter()
        .map(|address| {
            let mut module = HMODULE::default();
            // SAFETY: FROM_ADDRESS interprets the pointer as a code address without dereferencing
            // it as a string. UNCHANGED_REFCOUNT means there is no owned handle to release.
            let found = unsafe {
                GetModuleHandleExW(
                    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                        | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                    PCWSTR(address.cast()),
                    &raw mut module,
                )
            }
            .is_ok();
            NativeFrame {
                address: address.addr(),
                module: found.then(|| module_name(module)).flatten(),
                offset: found.then(|| address.addr().saturating_sub(module.0.addr())),
            }
        })
        .collect();
    NativeStack { image_base, frames }
}

fn module_name(module: HMODULE) -> Option<String> {
    let mut path = [0_u16; 1024];
    // SAFETY: The borrowed module handle and writable counted buffer are passed to Win32.
    let length = usize::try_from(unsafe { GetModuleFileNameW(Some(module), &mut path) }).ok()?;
    if length == 0 || length == path.len() {
        return None;
    }
    let path = String::from_utf16_lossy(&path[..length]);
    Path::new(&path).file_name()?.to_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::capture_native_stack;

    #[test]
    fn native_capture_resolves_an_executable_relative_offset() {
        let stack = capture_native_stack();
        assert_ne!(stack.image_base, 0);
        assert!(stack.frames.iter().any(|frame| {
            frame.module.as_ref().is_some_and(|name| {
                std::path::Path::new(name)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
            }) && frame
                .offset
                .is_some_and(|offset| frame.address == stack.image_base + offset)
        }));
    }
}
