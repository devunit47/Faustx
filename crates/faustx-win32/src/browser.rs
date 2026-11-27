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

/// Opens a validated absolute HTTP(S) URL in the Windows default browser.
///
/// # Errors
/// Returns an error for a malformed or unsupported URL or a shell launch failure.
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
