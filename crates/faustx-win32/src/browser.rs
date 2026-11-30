#[cfg(any(windows, test))]
fn valid_web_url(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    valid_authority(authority) && valid_url_tail(tail)
}

#[cfg(any(windows, test))]
fn valid_authority(authority: &str) -> bool {
    let port = if let Some(address) = authority.strip_prefix('[') {
        let Some((host, port)) = address.split_once(']') else {
            return false;
        };
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        port
    } else {
        let end = authority.find(':').unwrap_or(authority.len());
        let (host, port) = authority.split_at(end);
        let normalized = host.strip_suffix('.').unwrap_or(host);
        if host.len() > 253
            || !normalized.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
            || (normalized
                .rsplit('.')
                .next()
                .is_some_and(|label| label.bytes().all(|byte| byte.is_ascii_digit()))
                && normalized.parse::<std::net::Ipv4Addr>().is_err())
        {
            return false;
        }
        port
    };
    port.is_empty()
        || port.strip_prefix(':').is_some_and(|digits| {
            digits.bytes().all(|byte| byte.is_ascii_digit()) && digits.parse::<u16>().is_ok()
        })
}

#[cfg(any(windows, test))]
fn valid_url_tail(tail: &str) -> bool {
    let mut bytes = tail.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes.next().and_then(|hex| char::from(hex).to_digit(16));
            let low = bytes.next().and_then(|hex| char::from(hex).to_digit(16));
            if !matches!((high, low), (Some(high), Some(low)) if !matches!(high * 16 + low, 0..=31 | 127))
            {
                return false;
            }
        } else if !byte.is_ascii_alphanumeric() && !b"-._~:/?[]@!$&'()*+,;=#".contains(&byte) {
            return false;
        }
    }
    true
}

#[cfg(windows)]
struct ShellApartment(std::marker::PhantomData<std::rc::Rc<()>>);

#[cfg(windows)]
impl ShellApartment {
    #[allow(unsafe_code)]
    fn initialize() -> std::io::Result<Option<Self>> {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
        };

        // SAFETY: The reserved pointer is null, and the flags request an STA.
        let result =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        Self::from_result(result)
    }

    fn from_result(result: windows::core::HRESULT) -> std::io::Result<Option<Self>> {
        if result == windows::Win32::Foundation::RPC_E_CHANGED_MODE {
            return Ok(None);
        }
        result.ok().map_err(std::io::Error::other)?;
        Ok(Some(Self(std::marker::PhantomData)))
    }
}

#[cfg(windows)]
impl Drop for ShellApartment {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: This thread-bound guard owns one successful CoInitializeEx call.
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
}

/// Opens a local directory in Explorer or selects a local file in its parent directory.
///
/// Call this off the UI thread because the shell can pump Windows messages.
///
/// # Errors
/// Returns an error if the path cannot be resolved or Explorer cannot open it.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn open_in_explorer(path: &std::path::Path, select: bool) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows::{
        Win32::{
            System::Com::{CoTaskMemFree, IBindCtx},
            UI::{
                Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteW},
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{PCWSTR, w},
    };

    let path = std::path::absolute(path)?;
    let _apartment = ShellApartment::initialize()?;
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    if select {
        let mut item = std::ptr::null_mut();
        // SAFETY: The absolute path is NUL-terminated. The returned PIDL remains live until freed.
        unsafe {
            SHParseDisplayName(
                PCWSTR(wide.as_ptr()),
                None::<&IBindCtx>,
                &raw mut item,
                0,
                None,
            )
            .map_err(std::io::Error::other)?;
            let result = SHOpenFolderAndSelectItems(item, None, 0);
            CoTaskMemFree(Some(item.cast()));
            result.map_err(std::io::Error::other)
        }
    } else {
        // SAFETY: The absolute directory is a single NUL-terminated target, with no arguments.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        let code = result.0 as isize;
        if code <= 32 {
            return Err(std::io::Error::other(format!(
                "ShellExecuteW failed ({code})"
            )));
        }
        Ok(())
    }
}

/// Opens a validated absolute HTTP(S) URL in the Windows default browser.
///
/// Call this off the UI thread because the shell can pump Windows messages.
///
/// # Errors
/// Returns an error for an invalid URL, COM initialization failure, or shell launch failure.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn open_url_in_browser(url: &str) -> std::io::Result<()> {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::{PCWSTR, w},
    };

    if !valid_web_url(url) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "expected an absolute HTTP(S) URL",
        ));
    }
    let _apartment = ShellApartment::initialize()?;
    let wide: Vec<u16> = url.encode_utf16().chain([0]).collect();
    // SAFETY: The verb and URL are NUL-terminated strings live for the call. The
    // validated URL is supplied as a single target with no parameters or directory.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code <= 32 {
        return Err(std::io::Error::other(format!(
            "ShellExecuteW failed ({code})"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::valid_web_url;

    #[cfg(windows)]
    #[test]
    fn rejects_invalid_urls_before_shell_launch() {
        let error = super::open_url_in_browser("file:///C:/test").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[cfg(windows)]
    #[test]
    fn handles_com_initialization_errors_without_owning_an_apartment() {
        use windows::Win32::Foundation::{E_OUTOFMEMORY, RPC_E_CHANGED_MODE};

        assert!(
            super::ShellApartment::from_result(RPC_E_CHANGED_MODE)
                .is_ok_and(|guard| guard.is_none())
        );
        assert!(super::ShellApartment::from_result(E_OUTOFMEMORY).is_err());
    }

    #[test]
    fn accepts_absolute_http_and_https_urls() {
        for url in [
            "https://jp.pathofexile.com/trade2/search/poe2/Standard/abc",
            "https://www.pathofexile.com/trade/search/A%20League/abc?q=1#results",
            "http://localhost:8080/",
            "http://127.0.0.1:8080/",
            "http://[::1]:8080/",
        ] {
            assert!(valid_web_url(url), "{url}");
        }
    }

    #[test]
    fn rejects_other_schemes_and_ambiguous_or_malformed_targets() {
        for url in [
            "",
            "https:",
            "https:///example.com",
            "//example.com",
            "file:///C:/test",
            "javascript:alert(1)",
            "mailto:someone@example.com",
            "ms-settings:",
            " https://example.com",
            "https://example.com\r\n",
            "https://example.com/\0",
            r"https://example.com\file",
            "https://evil@example.com/",
            "https://%65xample.com/",
            "https://example.com:invalid/",
            "https://example.com:65536",
            "https://host/a b",
            "https://example.com/%zz",
            "https://example.com/%00",
            "https://example.com/%0d%0a",
            "http://127.0.0.999/",
            "https://[:::/",
            "https://host..",
        ] {
            assert!(!valid_web_url(url), "{url:?}");
        }
    }
}
