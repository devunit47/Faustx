use std::{
    fmt,
    sync::{Arc, Mutex},
};

use super::{AgentOptions, Agents};

#[derive(Clone, Eq, PartialEq)]
pub struct SystemProxySettings {
    pub enabled: bool,
    pub server: Option<String>,
    pub override_list: Option<String>,
}

impl fmt::Debug for SystemProxySettings {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("SystemProxySettings")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

pub type SystemProxyProvider = Arc<dyn Fn() -> Option<SystemProxySettings> + Send + Sync>;

pub(super) struct SystemProxy {
    provider: SystemProxyProvider,
    environment_proxy: Option<ureq::Proxy>,
    snapshot: Mutex<Option<ProxySnapshot>>,
}

impl SystemProxy {
    pub(super) fn new(
        provider: SystemProxyProvider,
        environment_proxy: Option<ureq::Proxy>,
    ) -> Self {
        Self {
            provider,
            environment_proxy,
            snapshot: Mutex::default(),
        }
    }

    pub(super) fn agent_for(&self, options: &AgentOptions, url: &str) -> ureq::Agent {
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Read under the lock so an older read cannot replace a newer snapshot.
        let settings = (self.provider)();
        if let Some(previous) = snapshot.as_ref()
            && previous.settings == settings
        {
            return previous.agent_for(url);
        }
        let updated = ProxySnapshot::new(options, settings, self.environment_proxy.as_ref());
        let agent = updated.agent_for(url);
        *snapshot = Some(updated);
        agent
    }
}

struct ProxySnapshot {
    settings: Option<SystemProxySettings>,
    direct: Agents,
    http: Option<Agents>,
    https: Option<Agents>,
}

impl ProxySnapshot {
    fn new(
        options: &AgentOptions,
        settings: Option<SystemProxySettings>,
        environment: Option<&ureq::Proxy>,
    ) -> Self {
        let enabled = settings.as_ref().map(|settings| settings.enabled);
        let (http, https) = match environment {
            Some(proxy) => (Some(proxy.clone()), Some(proxy.clone())),
            None => settings
                .as_ref()
                .filter(|settings| settings.enabled)
                .and_then(|settings| settings.server.as_deref())
                .map_or((None, None), parse_server),
        };
        // Log routing state only. Registry values may include credentials and private hosts.
        log::info!(
            "HTTP proxy updated system_enabled={enabled:?} environment={} http_proxy={} https_proxy={}",
            environment.is_some(),
            http.is_some(),
            https.is_some()
        );
        let plain = http.as_ref().map(|proxy| Agents::new(options, Some(proxy)));
        let secure = if http == https {
            plain.clone()
        } else {
            https
                .as_ref()
                .map(|proxy| Agents::new(options, Some(proxy)))
        };
        Self {
            settings,
            direct: Agents::new(options, None),
            http: plain,
            https: secure,
        }
    }

    fn agent_for(&self, url: &str) -> ureq::Agent {
        if (self.http.is_some() || self.https.is_some())
            && let Ok(uri) = url.parse::<ureq::http::Uri>()
        {
            let proxy = match uri.scheme_str() {
                Some("http") => self.http.as_ref(),
                Some("https") => self.https.as_ref(),
                _ => None,
            };
            if let Some(proxy) = proxy
                && !self
                    .settings
                    .as_ref()
                    .filter(|settings| settings.enabled)
                    .and_then(|settings| settings.override_list.as_deref())
                    .zip(uri.host())
                    .is_some_and(|(rules, host)| bypasses_proxy(rules, host))
            {
                return proxy.for_url(url);
            }
        }
        self.direct.for_url(url)
    }
}

fn parse_server(server: &str) -> (Option<ureq::Proxy>, Option<ureq::Proxy>) {
    let mut single = None;
    let mut http = None;
    let mut https = None;
    let mut socks = None;
    for entry in server
        .split(';')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        if let Some((scheme, value)) = entry.split_once('=') {
            match scheme.trim().to_ascii_lowercase().as_str() {
                "http" => http = parse_proxy(value, "http"),
                "https" => https = parse_proxy(value, "http"),
                "socks" | "socks5" => socks = parse_proxy(value, "socks5"),
                "socks4" => socks = parse_proxy(value, "socks4"),
                _ if entry.contains("://") || entry.contains('@') => {
                    single = parse_proxy(entry, "http");
                }
                _ => {}
            }
        } else {
            single = parse_proxy(entry, "http");
        }
    }
    let fallback = socks.or(single);
    (http.or_else(|| fallback.clone()), https.or(fallback))
}

fn parse_proxy(value: &str, default_scheme: &str) -> Option<ureq::Proxy> {
    let value = value.trim();
    let proxy = if value.contains("://") {
        ureq::Proxy::new(value).ok()?
    } else {
        ureq::Proxy::new(&format!("{default_scheme}://{value}")).ok()?
    };
    let uri = proxy.uri();
    let host = uri.host()?;
    let authority = uri.authority()?.as_str().rsplit('@').next()?;
    // Only accept a proxy endpoint, with a valid port if one was supplied.
    if host.trim_matches(['[', ']']).is_empty()
        || (authority != host && uri.port_u16().is_none_or(|port| port == 0))
        || !matches!(uri.path(), "" | "/")
        || uri.query().is_some()
    {
        return None;
    }
    Some(proxy)
}

fn bypasses_proxy(rules: &str, host: &str) -> bool {
    let host = host.trim_end_matches('.');
    rules
        .split(';')
        .map(str::trim)
        .filter(|rule| !rule.is_empty())
        .any(|rule| {
            let rule = rule.trim_end_matches('.');
            if rule.eq_ignore_ascii_case("<local>") {
                !host.contains(['.', ':'])
            } else {
                wildcard_matches(
                    rule.trim_matches(['[', ']']).as_bytes(),
                    host.trim_matches(['[', ']']).as_bytes(),
                )
            }
        })
}

fn wildcard_matches(mut pattern: &[u8], mut host: &[u8]) -> bool {
    let mut star = None;
    while let Some((&character, rest)) = host.split_first() {
        match pattern.split_first() {
            Some((b'*', after)) => {
                star = Some((after, host));
                pattern = after;
            }
            Some((&literal, after))
                if literal == b'?' || literal.eq_ignore_ascii_case(&character) =>
            {
                pattern = after;
                host = rest;
            }
            _ => {
                let Some((after, [_, remaining @ ..])) = star else {
                    return false;
                };
                star = Some((after, remaining));
                pattern = after;
                host = remaining;
            }
        }
    }
    pattern.iter().all(|character| *character == b'*')
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufReader, Write as _},
        net::TcpListener,
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };

    use ureq::ProxyProtocol;

    use super::*;
    use crate::http::{HttpTransport as _, UreqTransport};

    #[test]
    fn parses_single_and_scheme_specific_proxy_servers() {
        for (server, protocol, port) in [
            ("127.0.0.1:7890", ProxyProtocol::Http, 7890),
            ("http://127.0.0.1:8080", ProxyProtocol::Http, 8080),
            ("socks5://127.0.0.1:1080", ProxyProtocol::Socks5, 1080),
            ("socks=127.0.0.1:1090", ProxyProtocol::Socks5, 1090),
            ("socks4=127.0.0.1:1100", ProxyProtocol::Socks4, 1100),
            ("socks=socks4://127.0.0.1", ProxyProtocol::Socks4, 1080),
            ("[::1]", ProxyProtocol::Http, 80),
            ("[::1]:1111", ProxyProtocol::Http, 1111),
        ] {
            let (http, https) = parse_server(server);
            assert_eq!(http, https);
            let proxy = http.unwrap();
            assert_eq!(proxy.protocol(), protocol);
            assert_eq!(proxy.port(), port);
        }
        let (http, https) = parse_server(" ; HTTP =127.0.0.1:8080; https=https://127.0.0.1:8443;");
        assert_eq!(http.unwrap().port(), 8080);
        assert_eq!(https.unwrap().protocol(), ProxyProtocol::Https);
        let (http, https) = parse_server("http=127.0.0.1:8080;socks=127.0.0.1:1080");
        assert_eq!(http.unwrap().protocol(), ProxyProtocol::Http);
        assert_eq!(https.unwrap().protocol(), ProxyProtocol::Socks5);
        assert!(parse_server("http=127.0.0.1").1.is_none());
        for invalid in [
            "",
            "invalid string",
            "http://",
            ":8080",
            "host:abc",
            "host:0",
            "host:100000",
            "ftp=127.0.0.1",
            "http://host/path",
        ] {
            assert_eq!(parse_server(invalid), (None, None), "{invalid}");
        }
    }

    #[test]
    fn matches_bypass_rules_against_the_whole_hostname() {
        let rules = " ; <local>; localhost; 127.0.0.1; [::1]; *.example.com; office-*; pc?.test;";
        for host in [
            "printer",
            "localhost",
            "127.0.0.1",
            "[::1]",
            "::1",
            "A.Example.COM.",
            "office-3.test",
            "pc1.test",
        ] {
            assert!(bypasses_proxy(rules, host), "{host}");
        }
        for host in [
            "127.0.0.2",
            "[::2]",
            "example.com",
            "host.example.com.evil",
            "pc12.test",
        ] {
            assert!(!bypasses_proxy(rules, host), "{host}");
        }
        assert!(bypasses_proxy("*", "host.example.com"));
        assert!(!bypasses_proxy("  ; ; ", "localhost"));
    }

    #[test]
    fn explicit_environment_proxy_takes_precedence_and_debug_omits_settings_values() {
        let transport = UreqTransport::default();
        let server = "private-user:private-password@127.0.0.1:8080";
        let settings = SystemProxySettings {
            enabled: true,
            server: Some(server.into()),
            override_list: Some("private-host".into()),
        };
        let debug = format!("{settings:?}");
        assert!(!debug.contains("private"));
        assert_eq!(parse_server(server).0.unwrap().port(), 8080);

        let environment = ureq::Proxy::new("http://localhost:8081").unwrap();
        let snapshot = ProxySnapshot::new(
            &transport.options,
            Some(settings.clone()),
            Some(&environment),
        );
        assert_eq!(
            snapshot.agent_for("https://example.test").config().proxy(),
            Some(&environment)
        );
        assert!(
            snapshot
                .agent_for("https://private-host")
                .config()
                .proxy()
                .is_none()
        );
        let snapshot = ProxySnapshot::new(&transport.options, Some(settings), None);
        assert!(
            snapshot
                .agent_for("https://private-host")
                .config()
                .proxy()
                .is_none()
        );
        assert_eq!(
            snapshot
                .agent_for("https://example.test")
                .config()
                .proxy()
                .unwrap()
                .port(),
            8080
        );
    }

    #[test]
    fn switches_proxy_ports_then_goes_direct_and_reuses_an_unchanged_pool() {
        let (origin, direct) = serve("GET", "direct", 1);
        let (first_proxy, first) = serve("CONNECT", "first", 2);
        let (second_proxy, second) = serve("CONNECT", "second", 1);
        let settings = Arc::new(Mutex::new(SystemProxySettings {
            enabled: true,
            server: Some(first_proxy),
            override_list: None,
        }));
        let provider = settings.clone();
        let mut transport = UreqTransport::new(Duration::from_secs(3));
        transport.system_proxy = Some(Arc::new(SystemProxy::new(
            Arc::new(move || Some(provider.lock().unwrap().clone())),
            None,
        )));
        let url = format!("http://{origin}/listings");
        assert_eq!(transport.get(&url).unwrap().body, "first");
        assert_eq!(transport.clone().get(&url).unwrap().body, "first");
        settings.lock().unwrap().server = Some(second_proxy);
        assert_eq!(
            transport.get_if_changed(&url, "test").unwrap().body,
            "second"
        );
        settings.lock().unwrap().enabled = false;
        assert_eq!(transport.get(&url).unwrap().body, "direct");
        for server in [first, second, direct] {
            server.join().unwrap();
        }
    }

    fn serve(
        first_method: &'static str,
        body: &'static str,
        requests: usize,
    ) -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let handle = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break Ok(stream),
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => break Err(error),
                }
            }
            .unwrap();
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut stream = BufReader::new(&mut stream);
            if first_method == "CONNECT" {
                read_request(&mut stream, "CONNECT");
                stream
                    .get_mut()
                    .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .unwrap();
            }
            for index in 0..requests {
                read_request(&mut stream, "GET");
                let connection = if index + 1 == requests {
                    "close"
                } else {
                    "keep-alive"
                };
                write!(stream.get_mut(), "HTTP/1.1 200 OK\r\nConnection: {connection}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (address, handle)
    }

    fn read_request(stream: &mut impl std::io::BufRead, method: &str) {
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        assert_eq!(line.split_whitespace().next(), Some(method));
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
    }
}
