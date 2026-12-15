//! Shared request policy. Keep error bodies for provider retries and diagnostics.
use std::time::Duration;
use ureq::{Body, ResponseExt, http};

#[derive(Clone)]
pub struct Client(ureq::Agent);
impl Client {
    pub fn new(config: ureq::config::Config) -> Self {
        Self(ureq::Agent::new_with_config(config))
    }
    pub fn request(&self, method: &str, url: &str) -> Request {
        let url = url.split('#').next().unwrap_or(url);
        Request {
            client: self.clone(),
            builder: http::Request::builder().method(method).uri(url),
            timeout: None,
            headers_within: None,
        }
    }
    pub fn get(&self, url: &str) -> Request {
        self.request("GET", url)
    }
    pub fn post(&self, url: &str) -> Request {
        self.request("POST", url)
    }
    pub fn head(&self, url: &str) -> Request {
        self.request("HEAD", url)
    }
}
pub struct Request {
    client: Client,
    builder: http::request::Builder,
    timeout: Option<Duration>,
    headers_within: Option<Duration>,
}
impl Request {
    pub fn set(mut self, key: &str, value: &str) -> Self {
        if let Some(h) = self.builder.headers_mut() {
            h.remove(key);
        }
        self.builder = self.builder.header(key, value);
        self
    }
    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = Some(d);
        self
    }
    /// Give up when no response headers arrived within `d` (the body may take longer).
    pub fn headers_within(mut self, d: Duration) -> Self {
        self.headers_within = Some(d);
        self
    }
    pub fn call(self) -> Result<Response, Error> {
        self.execute(())
    }
    pub fn send_string(self, body: &str) -> Result<Response, Error> {
        self.execute(body)
    }
    fn execute(self, body: impl ureq::AsSendBody) -> Result<Response, Error> {
        let req = self.builder.body(body).map_err(ureq::Error::Http)?;
        let agent = &self.client.0;
        // A proxy can't reach this machine's own servers (Ollama, dev servers, MCP).
        let direct = agent.config().proxy().is_some() && req.uri().host().is_some_and(is_loopback);
        let req = match (self.timeout, self.headers_within) {
            (None, None) if !direct => req,
            (global, headers) => {
                let mut c = agent.configure_request(req);
                if direct {
                    c = c.proxy(None);
                }
                if global.is_some() {
                    c = c.timeout_global(global);
                }
                if headers.is_some() {
                    c = c.timeout_recv_response(headers);
                }
                c.build()
            }
        };
        let r = Response(agent.run(req)?);
        if r.status() >= 400 {
            Err(Error::Status(r.status(), r))
        } else {
            Ok(r)
        }
    }
}
/// TLS roots: on Windows and macOS the OS store, so roots a company adds for TLS
/// inspection work. Elsewhere the bundled Mozilla roots: a static musl binary may run
/// where there's no system store at all (SSL_CERT_FILE isn't read either way).
pub fn tls() -> ureq::tls::TlsConfig {
    #[cfg(any(windows, target_os = "macos"))]
    let roots = ureq::tls::RootCerts::PlatformVerifier;
    #[cfg(not(any(windows, target_os = "macos")))]
    let roots = ureq::tls::RootCerts::WebPki;
    ureq::tls::TlsConfig::builder().root_certs(roots).build()
}

/// ALL_PROXY / HTTPS_PROXY / HTTP_PROXY (and lowercase) with NO_PROXY, as curl reads
/// them. SOCKS needs a ureq feature (and winapi) we don't build: such a proxy is skipped,
/// connecting directly as before.
pub fn env_proxy() -> Option<ureq::Proxy> {
    use ureq::ProxyProtocol;
    ureq::Proxy::try_from_env().filter(|p| matches!(p.protocol(), ProxyProtocol::Http | ProxyProtocol::Https))
}

fn is_loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost") || h.to_ascii_lowercase().ends_with(".localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[derive(Debug)]
pub struct Response(http::Response<Body>);
impl Response {
    pub fn status(&self) -> u16 {
        self.0.status().as_u16()
    }
    pub fn get_url(&self) -> &http::Uri {
        self.0.get_uri()
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.0.headers().get(name)?.to_str().ok()
    }
    pub fn content_type(&self) -> &str {
        self.header("content-type")
            .unwrap_or("text/plain")
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
    }
    pub fn into_reader(self) -> impl std::io::Read + Send + 'static {
        self.0.into_body().into_reader()
    }
    pub fn into_string(self) -> Result<String, ureq::Error> {
        self.0
            .into_body()
            .into_with_config()
            .limit(10 << 20)
            .read_to_string()
    }
}
#[derive(Debug)]
pub enum Error {
    Status(u16, Response),
    Transport(ureq::Error),
}
impl From<ureq::Error> for Error {
    fn from(e: ureq::Error) -> Self {
        Self::Transport(e)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "{e}"),
            Self::Status(code, _) => write!(f, "HTTP {code}"),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn loopback_skips_the_proxy() {
        assert!(super::is_loopback("localhost") && super::is_loopback("127.0.0.1") && super::is_loopback("[::1]") && super::is_loopback("app.localhost"));
        assert!(!super::is_loopback("example.com") && !super::is_loopback("10.0.0.1"));
        // A proxy that doesn't exist: loopback requests must not go through it.
        let c = super::Client::new(ureq::Agent::config_builder().proxy(ureq::Proxy::new("http://127.0.0.1:9").ok()).http_status_as_error(false).build());
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 1024];
            let _ = s.read(&mut b);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok");
        });
        assert_eq!(c.get(&url).call().unwrap().into_string().unwrap(), "ok");
    }

    #[test]
    #[ignore = "hits the network"]
    fn tls_with_the_platform_roots() {
        let r = crate::api::shared_http().get("https://www.google.com/generate_204").call().unwrap();
        assert_eq!(r.status(), 204);
    }

    #[test]
    fn silent_server_times_out_waiting_for_headers() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        // Accepts and reads, never answers: a dead pooled connection looks like this.
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            std::thread::sleep(std::time::Duration::from_secs(10));
            drop(s);
        });
        let t = std::time::Instant::now();
        let r = crate::api::shared_http().post(&url).headers_within(std::time::Duration::from_millis(300)).send_string("{}");
        assert!(matches!(r, Err(super::Error::Transport(ureq::Error::Timeout(_)))), "{r:?}");
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
    }
}
