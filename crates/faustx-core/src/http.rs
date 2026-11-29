use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde_json::Value;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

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

#[derive(Clone, Debug)]
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    #[must_use]
    pub fn new(timeout: Duration) -> Self {
        Self::with_user_agent(timeout, "Faustx/0.1")
    }

    #[must_use]
    pub fn with_user_agent(timeout: Duration, user_agent: &'static str) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .user_agent(user_agent)
            .build();
        Self {
            agent: config.into(),
        }
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new(Duration::from_secs(15))
    }
}

impl HttpTransport for UreqTransport {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        read_response(self.agent.get(url).call().map_err(request_error)?)
    }

    fn get_if_changed(&self, url: &str, etag: &str) -> Result<HttpResponse, HttpError> {
        read_response(
            self.agent
                .get(url)
                .header("If-None-Match", etag)
                .call()
                .map_err(request_error)?,
        )
    }

    fn post_json(&self, url: &str, body: &Value) -> Result<HttpResponse, HttpError> {
        read_response(
            self.agent
                .post(url)
                .send_json(body)
                .map_err(request_error)?,
        )
    }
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
