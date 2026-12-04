use std::{
    cmp::Ordering,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    http::{HttpTransport, SystemProxyProvider, UreqTransport},
    rate_limit::{RateLimitHeaders, RateLimiter},
};

const ENDPOINT: &str = "github-releases";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Release {
    pub tag_name: String,
    pub html_url: String,
}

impl Release {
    #[must_use]
    pub fn newer_than(&self, current: &str) -> bool {
        version_order(&self.tag_name, current) == Some(Ordering::Greater)
            && self
                .html_url
                .strip_prefix("https://github.com/")
                .and_then(|url| url.split_once("/releases/tag/"))
                .is_some_and(|(repository, tag)| valid_repository(repository) && !tag.is_empty())
            && !self
                .html_url
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct ReleaseCache {
    pub latest: Option<Release>,
    etag: Option<String>,
}

#[derive(Debug)]
pub struct ReleaseClient {
    transport: UreqTransport,
    limiter: Mutex<RateLimiter>,
    started: Instant,
}

impl Default for ReleaseClient {
    fn default() -> Self {
        Self {
            transport: UreqTransport::with_user_agent(
                Duration::from_secs(15),
                concat!("Faustx/", env!("CARGO_PKG_VERSION")),
            ),
            limiter: Mutex::default(),
            started: Instant::now(),
        }
    }
}

impl ReleaseClient {
    #[must_use]
    pub fn with_system_proxy(mut self, provider: SystemProxyProvider) -> Self {
        self.transport = self.transport.with_system_proxy(provider);
        self
    }

    /// # Errors
    /// Returns rate limits, HTTP failures and malformed responses.
    pub fn check(&self, repository: &str, cached: ReleaseCache) -> Result<ReleaseCache, String> {
        check(
            &self.transport,
            &self.limiter,
            self.started,
            repository,
            cached,
        )
    }
}

#[must_use]
pub fn valid_repository(repository: &str) -> bool {
    repository.split_once('/').is_some_and(|(owner, name)| {
        !owner.is_empty()
            && owner
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
            && !matches!(name, "" | "." | "..")
            && name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || b"._-".contains(&ch))
    })
}

fn check(
    transport: &dyn HttpTransport,
    limiter: &Mutex<RateLimiter>,
    started: Instant,
    repository: &str,
    cached: ReleaseCache,
) -> Result<ReleaseCache, String> {
    if !valid_repository(repository) {
        return Err("Invalid GitHub repository".into());
    }
    let mut limiter = limiter.lock().map_err(|error| error.to_string())?;
    let wait = limiter.wait_time(ENDPOINT, started.elapsed());
    if !wait.is_zero() {
        return Err(format!("HTTP 429 · {} s", wait.as_secs().max(1)));
    }
    let url = format!("https://api.github.com/repos/{repository}/releases/latest");
    let response = match cached.etag.as_deref() {
        Some(etag) => transport.get_if_changed(&url, etag),
        None => transport.get(&url),
    }
    .map_err(|error| error.to_string())?;
    let mut headers = RateLimitHeaders::parse(&response.headers);
    if response
        .headers
        .get("x-ratelimit-remaining")
        .is_some_and(|value| value == "0")
        && let Some(reset) = response
            .headers
            .get("x-ratelimit-reset")
            .and_then(|value| value.parse::<u64>().ok())
        && let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH)
    {
        let until_reset = Duration::from_secs(reset.saturating_sub(now.as_secs()));
        headers.retry_after = Some(until_reset.max(headers.retry_after.unwrap_or_default()));
    }
    let limit_status = if response.status == 403
        && (headers.retry_after.is_some()
            || response.body.to_ascii_lowercase().contains("rate limit"))
    {
        429
    } else {
        response.status
    };
    limiter.observe(ENDPOINT, started.elapsed(), limit_status, headers);
    match response.status {
        304 => Ok(cached),
        404 => Ok(ReleaseCache::default()),
        200 => Ok(ReleaseCache {
            latest: Some(serde_json::from_str(&response.body).map_err(|error| error.to_string())?),
            etag: response.headers.get("etag").cloned(),
        }),
        status => Err(format!("HTTP {status}")),
    }
}

struct Version<'a> {
    core: [&'a str; 3],
    pre: Option<&'a str>,
}

fn numeric(identifier: &str) -> bool {
    identifier.bytes().all(|ch| ch.is_ascii_digit())
}

fn plain_number(identifier: &str) -> bool {
    !identifier.is_empty()
        && numeric(identifier)
        && (identifier.len() == 1 || !identifier.starts_with('0'))
}

fn identifiers(text: &str, prerelease: bool) -> bool {
    text.split('.').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
            && (!prerelease || !numeric(part) || plain_number(part))
    })
}

fn version(text: &str) -> Option<Version<'_>> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let (text, build) = text
        .split_once('+')
        .map_or((text, None), |(text, build)| (text, Some(build)));
    let (core, pre) = text
        .split_once('-')
        .map_or((text, None), |(core, pre)| (core, Some(pre)));
    let mut fields = core.split('.');
    let core = [fields.next()?, fields.next()?, fields.next()?];
    (fields.next().is_none()
        && core.into_iter().all(plain_number)
        && pre.is_none_or(|value| identifiers(value, true))
        && build.is_none_or(|value| identifiers(value, false)))
    .then_some(Version { core, pre })
}

fn compare_numbers(left: &str, right: &str) -> Ordering {
    left.len().cmp(&right.len()).then_with(|| left.cmp(right))
}

fn compare_identifiers(left: &str, right: &str) -> Ordering {
    match (numeric(left), numeric(right)) {
        (true, true) => compare_numbers(left, right),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => left.cmp(right),
    }
}

fn version_order(left: &str, right: &str) -> Option<Ordering> {
    let (left, right) = (version(left)?, version(right)?);
    for (left, right) in left.core.into_iter().zip(right.core) {
        let order = compare_numbers(left, right);
        if order != Ordering::Equal {
            return Some(order);
        }
    }
    Some(match (left.pre, right.pre) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(left), Some(right)) => {
            let (left, right) = (left.split('.'), right.split('.'));
            for (left, right) in left.clone().zip(right.clone()) {
                let order = compare_identifiers(left, right);
                if order != Ordering::Equal {
                    return Some(order);
                }
            }
            left.count().cmp(&right.count())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpError, HttpResponse};
    use std::collections::BTreeMap;

    struct FakeHttp {
        expected_etag: Option<&'static str>,
        response: HttpResponse,
    }

    impl HttpTransport for FakeHttp {
        fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
            assert!(self.expected_etag.is_none());
            assert_eq!(
                url,
                "https://api.github.com/repos/owner/repo/releases/latest"
            );
            Ok(self.response.clone())
        }

        fn get_if_changed(&self, url: &str, etag: &str) -> Result<HttpResponse, HttpError> {
            assert_eq!(self.expected_etag, Some(etag));
            assert_eq!(
                url,
                "https://api.github.com/repos/owner/repo/releases/latest"
            );
            Ok(self.response.clone())
        }

        fn post_json(&self, _: &str, _: &serde_json::Value) -> Result<HttpResponse, HttpError> {
            Err(HttpError::Transport("Unexpected POST".into()))
        }
    }

    #[test]
    fn revalidates_cached_release_and_honors_github_cooldown() {
        let now = Instant::now();
        let limiter = Mutex::default();
        let mut http = FakeHttp {
            expected_etag: None,
            response: HttpResponse {
                status: 200,
                headers: BTreeMap::from([("etag".into(), "example".into())]),
                body: r#"{"tag_name":"v2.0.0","html_url":"https://github.com/owner/repo/releases/tag/v2.0.0"}"#.into(),
            },
        };
        let cached = check(&http, &limiter, now, "owner/repo", ReleaseCache::default()).unwrap();
        assert!(cached.latest.as_ref().unwrap().newer_than("1.0.0"));
        http.expected_etag = Some("example");
        http.response.status = 304;
        assert_eq!(
            check(&http, &limiter, now, "owner/repo", cached.clone()).unwrap(),
            cached
        );
        http.response.status = 403;
        http.response
            .headers
            .insert("retry-after".into(), "60".into());
        assert_eq!(
            check(&http, &limiter, now, "owner/repo", cached).unwrap_err(),
            "HTTP 403"
        );
        http.expected_etag = Some("never requested");
        assert!(
            check(&http, &limiter, now, "owner/repo", ReleaseCache::default())
                .unwrap_err()
                .starts_with("HTTP 429")
        );
    }

    #[test]
    fn compares_release_numbers_and_prereleases_and_ignores_builds() {
        let order = [
            "0.9.10",
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "v1.0.0",
            "1.0.10",
            "1.10.0",
            "2.0.0",
        ];
        for (index, left) in order.iter().enumerate() {
            for (other, right) in order.iter().enumerate() {
                assert_eq!(version_order(left, right), Some(index.cmp(&other)));
            }
        }
        assert_eq!(
            version_order("v1.2.3+12", "1.2.3+other"),
            Some(Ordering::Equal)
        );
        for invalid in [
            "release",
            "1.2",
            "1.2.3.4",
            "1.02.3",
            "1.2.3-01",
            "1.2.3-",
            "1.2.3+",
            "1.2.3+foo+bar",
        ] {
            assert_eq!(version_order(invalid, "1.0.0"), None, "{invalid}");
        }
    }

    #[test]
    fn validates_repository_and_release_links() {
        assert!(valid_repository("owner-name/a_b.c"));
        for invalid in [
            "",
            "/repo",
            "owner/..",
            "/a/b",
            "owner/repo?q=1",
            "owner@host/repo",
        ] {
            assert!(!valid_repository(invalid), "{invalid}");
        }
        let release = |url: &str| Release {
            tag_name: "v2.0.0".into(),
            html_url: url.into(),
        };
        assert!(release("https://github.com/owner/repo/releases/tag/v2.0.0").newer_than("1.0.0"));
        assert!(
            !release("https://github.com.example/owner/repo/releases/tag/v2.0.0")
                .newer_than("1.0.0")
        );
        assert!(!release("https://github.com/owner/repo/releases/tag/v2.0.0").newer_than("2.0.0"));
    }
}
