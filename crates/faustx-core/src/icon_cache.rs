use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CDN: &str = "https://web.poecdn.com";
const MAX_BYTES: u64 = 256 * 1024;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Accept only official image paths, without URL syntax that can alter the host or path.
#[must_use]
pub fn official_icon_url(icon: &str) -> Option<String> {
    let path = icon.strip_prefix(CDN).unwrap_or(icon);
    let rest = path
        .strip_prefix("/gen/image/")
        .or_else(|| path.strip_prefix("/image/"))?;
    if rest.split('/').any(|segment| {
        segment.is_empty()
            || matches!(segment, "." | "..")
            || !segment.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'=')
            })
    }) {
        return None;
    }
    Some(format!("{CDN}{path}"))
}

/// Loads a small official PNG from disk or HTTPS. Call from a background thread.
#[must_use]
pub fn load(directory: &Path, icon: &str) -> Option<Vec<u8>> {
    load_with(directory, icon, download)
}

fn load_with(
    directory: &Path,
    icon: &str,
    fetch: impl FnOnce(&str) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let url = official_icon_url(icon)?;
    // Stable FNV-1a key across runs and Rust versions.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in url.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    let directory = directory.join("icon-cache");
    let path = directory.join(format!("{hash:016x}.png"));
    if let Ok(file) = File::open(&path) {
        let mut bytes = Vec::new();
        if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_ok() && valid_png(&bytes) {
            return Some(bytes);
        }
    }
    let bytes = fetch(&url).filter(|bytes| valid_png(bytes))?;
    if fs::create_dir_all(&directory).is_ok() {
        drop(crate::atomic_file::write(&path, &bytes));
    }
    Some(bytes)
}

fn valid_png(bytes: &[u8]) -> bool {
    fn dimension(bytes: &[u8]) -> bool {
        <[u8; 4]>::try_from(bytes).is_ok_and(|bytes| (1..=512).contains(&u32::from_be_bytes(bytes)))
    }

    (33..=usize::try_from(MAX_BYTES).unwrap_or(usize::MAX)).contains(&bytes.len())
        && bytes.starts_with(PNG_SIGNATURE)
        && bytes[8..16] == *b"\0\0\0\rIHDR"
        && dimension(&bytes[16..20])
        && dimension(&bytes[20..24])
}

fn download(url: &str) -> Option<Vec<u8>> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    static RETRY_AT: Mutex<Option<Instant>> = Mutex::new(None);
    // Only one CDN miss can be in flight, so a 429 pauses the rest of the batch.
    let mut retry_at = RETRY_AT.lock().ok()?;
    if retry_at.is_some_and(|deadline| Instant::now() < deadline) {
        return None;
    }
    let agent = AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .timeout_global(Some(Duration::from_secs(3)))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent("Faustx/0.1")
            .build()
            .into()
    });
    let mut response = agent.get(url).call().ok()?;
    if response.status().as_u16() == 429 {
        let seconds = response
            .headers()
            .get("Retry-After")
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .unwrap_or(60);
        let now = Instant::now();
        *retry_at = now
            .checked_add(Duration::from_secs(seconds))
            .or_else(|| now.checked_add(Duration::from_secs(60)));
    }
    if !response.status().is_success() {
        return None;
    }
    response
        .body_mut()
        .with_config()
        .limit(MAX_BYTES)
        .read_to_vec()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_official_https_image_urls_and_safe_relative_paths() {
        for path in ["/gen/image/token/Orb.png", "/image/Art/Currency/Orb.png"] {
            let absolute = format!("{CDN}{path}");
            assert_eq!(official_icon_url(path).as_deref(), Some(absolute.as_str()));
            assert_eq!(
                official_icon_url(&absolute).as_deref(),
                Some(absolute.as_str())
            );
        }
        for url in [
            "http://web.poecdn.com/image/Orb.png",
            "https://web.poecdn.com.evil.test/image/Orb.png",
            "https://web.poecdn.com@evil.test/image/Orb.png",
            "https://web.poecdn.com:443/image/Orb.png",
            "https://evil.test/image/Orb.png",
            "//web.poecdn.com/image/Orb.png",
            "/image/../api/leagues",
            "/image/%2e%2e/Orb.png",
            "/image/Orb.png?url=https://evil.test",
            "/image/Orb.png#fragment",
            "/image/\\evil.test/Orb.png",
            "/gen/image/",
            "/api/trade",
        ] {
            assert_eq!(official_icon_url(url), None, "{url}");
        }
    }

    #[test]
    fn validates_png_and_reuses_atomic_cache() -> std::io::Result<()> {
        use std::time::{SystemTime, UNIX_EPOCH};

        const ICON: &str = "/image/Orb.png";
        struct TestDirectory(std::path::PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                drop(fs::remove_dir_all(&self.0));
            }
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("faustx-icon-{}-{stamp}", std::process::id()));
        let directory = TestDirectory(directory);
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x04\0\0\0\xb5\x1c\x0c\x02\0\0\0\x0bIDAT\x78\xda\x63\xfc\xff\x1f\0\x03\x03\x02\0\xef\xa2\x99\x62\0\0\0\0IEND\xae\x42\x60\x82";
        assert!(valid_png(png));
        assert!(!valid_png(&png[..8]));
        let mut oversized = png.to_vec();
        oversized.resize(256 * 1024 + 1, 0);
        assert!(!valid_png(&oversized));
        assert!(load_with(&directory.0, ICON, |_| Some(b"not a PNG".to_vec())).is_none());
        assert!(!directory.0.exists());
        assert_eq!(
            load_with(&directory.0, ICON, |url| {
                assert_eq!(url, format!("{CDN}{ICON}"));
                Some(png.to_vec())
            })
            .as_deref(),
            Some(png.as_slice()),
        );
        let mut network_used = false;
        let cached = load_with(&directory.0, &format!("{CDN}{ICON}"), |_| {
            network_used = true;
            None
        });
        assert_eq!(cached.as_deref(), Some(png.as_slice()));
        assert!(!network_used);
        let paths = fs::read_dir(directory.0.join("icon-cache"))?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(paths.len(), 1);
        let path = paths[0].path();
        assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("png"));
        fs::write(&path, b"corrupt cache")?;
        assert_eq!(
            load_with(&directory.0, ICON, |_| Some(png.to_vec())).as_deref(),
            Some(png.as_slice())
        );
        assert_eq!(fs::read(path)?, png);
        Ok(())
    }
}
