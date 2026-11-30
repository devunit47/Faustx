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
        read_response(self.get_request(url).call().map_err(request_error)?)
    }

    fn get_if_changed(&self, url: &str, etag: &str) -> Result<HttpResponse, HttpError> {
        read_response(
            self.get_request(url)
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

impl UreqTransport {
    fn get_request(&self, url: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        let request = self.agent.get(url);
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
}
