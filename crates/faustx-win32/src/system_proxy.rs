use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
    },
    core::{PCWSTR, w},
};

const INTERNET_SETTINGS: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");

pub struct SystemProxyConfig {
    pub enabled: bool,
    pub server: Option<String>,
    pub override_list: Option<String>,
}

impl std::fmt::Debug for SystemProxyConfig {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("SystemProxyConfig")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

/// Reads the current user's manual system proxy settings without modifying the registry.
#[must_use]
pub fn read_system_proxy() -> Option<SystemProxyConfig> {
    let mut enabled = 0_u32;
    let mut size = 4;
    // SAFETY: The static registry names are NUL-terminated and `enabled` has four writable bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            INTERNET_SETTINGS,
            w!("ProxyEnable"),
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut enabled).cast()),
            Some(&raw mut size),
        )
    };
    let enabled = match status {
        ERROR_SUCCESS if size == 4 => enabled != 0,
        ERROR_FILE_NOT_FOUND => false,
        _ => return None,
    };
    Some(SystemProxyConfig {
        enabled,
        server: read_string(w!("ProxyServer")),
        override_list: read_string(w!("ProxyOverride")),
    })
}

fn read_string(name: PCWSTR) -> Option<String> {
    let mut size = 0;
    // SAFETY: Both names point to static NUL-terminated strings. Only `size` is written.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            INTERNET_SETTINGS,
            name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&raw mut size),
        )
    };
    if !matches!(status, ERROR_SUCCESS | ERROR_MORE_DATA) {
        return None;
    }
    size = size.max(2);
    loop {
        let units = usize::try_from(size).ok()?.div_ceil(size_of::<u16>());
        let mut buffer = Vec::<u16>::new();
        buffer.try_reserve_exact(units).ok()?;
        buffer.resize(units, 0);
        let capacity = size;
        // SAFETY: `buffer` is aligned for UTF-16 and has at least `size` writable bytes.
        // Both registry names remain NUL-terminated for the duration of the call.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                INTERNET_SETTINGS,
                name,
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&raw mut size),
            )
        };
        match status {
            ERROR_MORE_DATA if size > capacity => {}
            ERROR_SUCCESS if size <= capacity && size.is_multiple_of(2) => {
                let units = usize::try_from(size / 2).ok()?;
                let written = &buffer[..units];
                let end = written.iter().position(|unit| *unit == 0).unwrap_or(units);
                return String::from_utf16(&written[..end]).ok();
            }
            _ => return None,
        }
    }
}
