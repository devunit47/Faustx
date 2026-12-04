use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::rate_limit::RateLimitHeaders;

mod system_proxy;
use system_proxy::SystemProxy;
pub use system_proxy::{SystemProxyProvider, SystemProxySettings};

#[cfg(test)]
mod properties;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    /// Header names are lower case. Repeated fields are comma-separated.
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl HttpResponse {
    #[must_use]
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HttpError {
    Transport(String),
    Timeout,
    Decode(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(message) => write!(out, "HTTP transport: {message}"),
            Self::Timeout => out.write_str("HTTP request timed out"),
            Self::Decode(message) => write!(out, "HTTP response decoding: {message}"),
        }
    }
}

impl std::error::Error for HttpError {}

pub trait HttpTransport: Send + Sync {
    /// # Errors
    /// Returns transport or decoding errors. HTTP error statuses are responses.
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError>;

    /// # Errors
    /// Returns transport or decoding errors. Transports without `ETag` support may perform a GET.
    fn get_if_changed(&self, url: &str, _etag: &str) -> Result<HttpResponse, HttpError> {
        self.get(url)
    }

    /// # Errors
    /// Returns encoding, transport or decoding errors. HTTP error statuses are responses.
    fn post_json(&self, url: &str, body: &Value) -> Result<HttpResponse, HttpError>;
}

#[derive(Clone)]
pub struct UreqTransport {
    options: Arc<AgentOptions>,
    agents: Agents,
    system_proxy: Option<Arc<SystemProxy>>,
}

struct AgentOptions {
    timeout: Duration,
    user_agent: String,
    ggg_user_agent: Option<String>,
}

#[derive(Clone)]
struct Agents {
    agent: ureq::Agent,
    ggg_agent: Option<ureq::Agent>,
}

const FAUSTX_USER_AGENT: &str = concat!("Faustx/", env!("CARGO_PKG_VERSION"));

impl UreqTransport {
    #[must_use]
    pub fn new(timeout: Duration) -> Self {
        Self::from_options(AgentOptions {
            timeout,
            user_agent: FAUSTX_USER_AGENT.into(),
            ggg_user_agent: std::env::var("FAUSTX_GGG_CONTACT")
                .ok()
                .and_then(|contact| ggg_user_agent(&contact)),
        })
    }

    #[must_use]
    pub fn with_user_agent(timeout: Duration, user_agent: &str) -> Self {
        Self::from_options(AgentOptions {
            timeout,
            user_agent: user_agent.into(),
            ggg_user_agent: None,
        })
    }

    /// Refreshes platform proxy settings before each request. Explicit environment proxies
    /// keep precedence for the proxy server and retain ureq's handling of `NO_PROXY`.
    #[must_use]
    pub fn with_system_proxy(mut self, provider: SystemProxyProvider) -> Self {
        self.system_proxy = Some(Arc::new(SystemProxy::new(
            provider,
            self.agents.agent.config().proxy().cloned(),
        )));
        self
    }

    fn from_options(options: AgentOptions) -> Self {
        Self {
            agents: Agents::new(&options, ureq::Proxy::try_from_env().as_ref()),
            options: Arc::new(options),
            system_proxy: None,
        }
    }

    fn agent_for(&self, url: &str) -> ureq::Agent {
        self.system_proxy.as_ref().map_or_else(
            || self.agents.for_url(url),
            |proxy| proxy.agent_for(&self.options, url),
        )
    }
}

impl fmt::Debug for UreqTransport {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("UreqTransport").finish_non_exhaustive()
    }
}

impl Agents {
    fn new(options: &AgentOptions, proxy: Option<&ureq::Proxy>) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let build = |user_agent: &str| {
            ureq::Agent::config_builder()
                .tls_config(tls.clone())
                .timeout_global(Some(options.timeout))
                .http_status_as_error(false)
                .user_agent(user_agent)
                .proxy(proxy.cloned())
                .build()
                .into()
        };
        Self {
            agent: build(&options.user_agent),
            ggg_agent: options.ggg_user_agent.as_deref().map(build),
        }
    }

    fn for_url(&self, url: &str) -> ureq::Agent {
        if let Some(agent) = &self.ggg_agent
            && is_ggg_url(url)
        {
            return agent.clone();
        }
        self.agent.clone()
    }
}

fn ggg_user_agent(contact: &str) -> Option<String> {
    let contact = contact.trim();
    (!contact.is_empty()
        && contact.bytes().all(|byte| (b' '..=b'~').contains(&byte))
        && !contact.contains(['(', ')']))
    .then(|| format!("{FAUSTX_USER_AGENT} (contact: {contact})"))
}

fn is_ggg_url(url: &str) -> bool {
    matches!(
        url.strip_prefix("https://")
            .and_then(|url| url.split('/').next()),
        Some(
            "www.pathofexile.com" | "jp.pathofexile.com" | "api.pathofexile.com" | "web.poecdn.com"
        )
    )
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new(Duration::from_secs(15))
    }
}

impl HttpTransport for UreqTransport {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        perform("GET", url, || self.get_request(url).call())
    }

    fn get_if_changed(&self, url: &str, etag: &str) -> Result<HttpResponse, HttpError> {
        perform("GET", url, || {
            self.get_request(url).header("If-None-Match", etag).call()
        })
    }

    fn post_json(&self, url: &str, body: &Value) -> Result<HttpResponse, HttpError> {
        perform("POST", url, || {
            self.agent_for(url).post(url).send_json(body)
        })
    }
}

fn perform(
    method: &str,
    url: &str,
    request: impl FnOnce() -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<HttpResponse, HttpError> {
    let started = Instant::now();
    let mut status = None;
    let result = request().map_err(request_error).and_then(|response| {
        status = Some(response.status().as_u16());
        read_response(response)
    });
    if log::log_enabled!(log::Level::Warn) {
        let elapsed = started.elapsed().as_millis();
        let (host, path) = diagnostic_route(url);
        match &result {
            Ok(response) if log::log_enabled!(log::Level::Info) => {
                let rate = RateLimitHeaders::parse(&response.headers);
                let remaining = response
                    .headers
                    .get("x-ratelimit-remaining")
                    .and_then(|value| value.parse::<u64>().ok());
                log::info!(
                    "HTTP {method} host={host} path={path} status={} elapsed_ms={elapsed} rate_windows={:?} remaining={remaining:?} retry_after_s={:?}",
                    response.status,
                    rate.windows,
                    rate.retry_after.map(|wait| wait.as_secs()),
                );
            }
            Ok(_) => {}
            Err(error) => {
                let reason = match error {
                    HttpError::Transport(_) => "transport",
                    HttpError::Timeout => "timeout",
                    HttpError::Decode(_) => "decode",
                };
                log::warn!(
                    "HTTP {method} host={host} path={path} status={status:?} elapsed_ms={elapsed} failed={reason}"
                );
            }
        }
    }
    result
}

fn diagnostic_route(url: &str) -> (&str, String) {
    // Only established hosts and endpoint segments may enter the log. Leagues, account and
    // repository names, resource IDs, credentials, queries and fragments are omitted.
    let Some((_, rest)) = url.split_once("://") else {
        return ("[unknown]", "[redacted]".into());
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let segments = path.split('/').collect::<Vec<_>>();
    let route = match (host, segments.as_slice()) {
        ("api.github.com", ["repos", _, _, "releases", "latest"]) => {
            "/repos/:owner/:repo/releases/latest".into()
        }
        (
            "www.pathofexile.com" | "jp.pathofexile.com" | "api.pathofexile.com",
            [
                "api",
                trade @ ("trade" | "trade2"),
                endpoint @ ("search" | "fetch" | "exchange"),
                ..,
            ],
        ) => {
            format!("/api/{trade}/{endpoint}/:id")
        }
        (
            "www.pathofexile.com" | "jp.pathofexile.com" | "api.pathofexile.com",
            [
                "api",
                trade @ ("trade" | "trade2"),
                "data",
                data @ ("items" | "stats" | "static" | "leagues"),
            ],
        ) => {
            format!("/api/{trade}/data/{data}")
        }
        (
            "www.pathofexile.com" | "jp.pathofexile.com" | "api.pathofexile.com",
            ["api", "leagues"],
        )
        | (
            "poe.ninja",
            ["api", "data", "currencyoverview" | "itemoverview"]
            | [
                "poe1" | "poe2",
                "api",
                "economy",
                "stash" | "exchange",
                "overview",
            ],
        ) => format!("/{path}"),
        (
            "web.poecdn.com",
            ["api", "currency-exchange", hour] | ["api", "currency-exchange", "poe2", hour],
        ) if !hour.is_empty() && hour.bytes().all(|byte| byte.is_ascii_digit()) => {
            format!("/{path}")
        }
        _ => "/[redacted]".into(),
    };
    let host = match host {
        "api.github.com"
        | "www.pathofexile.com"
        | "jp.pathofexile.com"
        | "api.pathofexile.com"
        | "web.poecdn.com"
        | "poe.ninja" => host,
        _ => "[redacted]",
    };
    (host, route)
}

impl UreqTransport {
    fn get_request(&self, url: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        let request = self.agent_for(url).get(url);
        if is_official_dictionary_url(url) {
            without_redirects(request)
        } else {
            request
        }
    }
}

fn is_official_dictionary_url(url: &str) -> bool {
    [
        "https://www.pathofexile.com/",
        "https://jp.pathofexile.com/",
    ]
    .into_iter()
    .find_map(|host| url.strip_prefix(host))
    .and_then(|path| {
        path.strip_prefix("api/trade/data/")
            .or_else(|| path.strip_prefix("api/trade2/data/"))
    })
    .is_some_and(|endpoint| matches!(endpoint, "items" | "stats" | "static"))
}

fn without_redirects(
    request: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
    request.config().max_redirects(0).build()
}

fn request_error(error: ureq::Error) -> HttpError {
    match error {
        ureq::Error::Timeout(_) => HttpError::Timeout,
        ureq::Error::Io(error) if error.kind() == std::io::ErrorKind::TimedOut => {
            HttpError::Timeout
        }
        ureq::Error::BodyExceedsLimit(_) | ureq::Error::Decompress(..) | ureq::Error::Json(_) => {
            HttpError::Decode(error.to_string())
        }
        _ => HttpError::Transport(error.to_string()),
    }
}

fn read_response(
    mut response: ureq::http::Response<ureq::Body>,
) -> Result<HttpResponse, HttpError> {
    let mut headers = BTreeMap::<String, String>::new();
    for (name, value) in response.headers() {
        let value = String::from_utf8_lossy(value.as_bytes());
        headers
            .entry(name.as_str().to_ascii_lowercase())
            .and_modify(|previous| {
                previous.push_str(", ");
                previous.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_to_vec()
        .map_err(request_error)?;
    let body = String::from_utf8(bytes).map_err(|error| HttpError::Decode(error.to_string()))?;
    Ok(HttpResponse {
        status: response.status().as_u16(),
        headers,
        body,
    })
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;

    #[test]
    fn diagnostic_routes_omit_user_controlled_url_parts() {
        assert_eq!(
            diagnostic_route(
                "https://www.pathofexile.com/api/trade/search/PrivateCharacter?q=secret#fragment"
            ),
            ("www.pathofexile.com", "/api/trade/search/:id".into()),
        );
        assert_eq!(
            diagnostic_route("https://api.github.com/repos/private/secret/releases/latest"),
            (
                "api.github.com",
                "/repos/:owner/:repo/releases/latest".into()
            ),
        );
        assert_eq!(
            diagnostic_route("https://secret@www.pathofexile.com/private"),
            ("[redacted]", "/[redacted]".into()),
        );
    }

    use super::*;

    #[test]
    fn redirect_policy_covers_both_official_dictionary_hosts_and_games() {
        for host in ["www.pathofexile.com", "jp.pathofexile.com"] {
            for game in ["trade", "trade2"] {
                for endpoint in ["items", "stats", "static"] {
                    assert!(is_official_dictionary_url(&format!(
                        "https://{host}/api/{game}/data/{endpoint}"
                    )));
                }
            }
        }
        assert!(!is_official_dictionary_url(
            "https://www.pathofexile.com/api/trade/data/leagues"
        ));
        assert!(!is_official_dictionary_url(
            "https://www.pathofexile.com.example.org/api/trade/data/items"
        ));
    }

    #[test]
    fn returns_redirect_response_without_contacting_destination() {
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let destination = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", origin.local_addr().unwrap());
        let location = format!("http://{}", destination.local_addr().unwrap());
        destination.set_nonblocking(true).unwrap();
        let respond = std::thread::spawn(move || {
            let (mut stream, _) = origin.accept().unwrap();
            for line in BufReader::new(&stream).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(stream, "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(2)))
            .http_status_as_error(false)
            .build()
            .into();
        let response = read_response(without_redirects(agent.get(&url)).call().unwrap()).unwrap();
        respond.join().unwrap();
        assert_eq!(response.status, 302);
        assert_eq!(
            destination.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn ggg_contact_is_optional_and_limited_to_valid_header_text_and_ggg_urls() {
        assert_eq!(
            FAUSTX_USER_AGENT,
            format!("Faustx/{}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(
            ggg_user_agent("  https://example.invalid/contact  "),
            Some(format!(
                "{FAUSTX_USER_AGENT} (contact: https://example.invalid/contact)"
            ))
        );
        assert_eq!(ggg_user_agent(" "), None);
        assert_eq!(ggg_user_agent("value\r\nInjected: value"), None);
        assert!(is_ggg_url(
            "https://web.poecdn.com/api/currency-exchange/123"
        ));
        assert!(!is_ggg_url("https://poe.ninja/api/data"));
        assert!(!is_ggg_url("https://www.pathofexile.com.invalid/api"));
    }
}
