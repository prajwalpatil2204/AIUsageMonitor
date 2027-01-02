//! Minimal HTTP abstraction.
//!
//! Collectors that talk to a provider API depend on the [`HttpClient`] trait,
//! never on a concrete HTTP library. Production code uses [`UreqClient`];
//! tests inject [`MockHttpClient`] with canned responses, so the entire test
//! suite runs offline and deterministically.

use crate::error::{AimError, Result};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    pub headers: HashMap<String, String>,
}

impl HttpResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

pub trait HttpClient: Send + Sync {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse>;
    fn post_json(&self, url: &str, headers: &[(&str, &str)], body: &str) -> Result<HttpResponse>;
    /// The raw body of a file, for downloads. Bodies larger than `limit` are refused.
    fn get_bytes(&self, url: &str, _headers: &[(&str, &str)], _limit: u64) -> Result<Vec<u8>> {
        Err(AimError::UnsupportedPlatform(format!(
            "downloads are only available in the Windows build: {}",
            redact_url(url)
        )))
    }
    fn name(&self) -> &'static str;
}

/// Real network client used in production (Windows).
///
/// Uses the operating system's TLS stack (Schannel) through `ureq`, so no
/// separate crypto provider is compiled into the installer. Credentials are
/// only ever placed in request headers, never in URLs (see [`redact_url`]).
pub struct UreqClient {
    timeout_secs: u64,
}

impl Default for UreqClient {
    fn default() -> Self {
        UreqClient { timeout_secs: 15 }
    }
}

impl UreqClient {
    pub fn new(timeout_secs: u64) -> Self {
        UreqClient { timeout_secs: timeout_secs.clamp(2, 120) }
    }

    #[cfg(any(windows, unix))]
    fn agent(&self) -> ureq::Agent {
        use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
        #[cfg(unix)]
        install_tls_provider();
        // Windows uses Schannel; Linux uses rustls with the system's certificates.
        // Without the matching provider `ureq` panics on every https request.
        #[cfg(windows)]
        let provider = TlsProvider::NativeTls;
        #[cfg(unix)]
        let provider = TlsProvider::Rustls;
        let tls = TlsConfig::builder()
            .provider(provider)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(std::time::Duration::from_secs(self.timeout_secs)))
            .http_status_as_error(false)
            .build()
            .new_agent()
    }
}

#[cfg(any(windows, unix))]
fn map_ureq_error(url: &str, err: ureq::Error) -> AimError {
    match err {
        ureq::Error::StatusCode(code) => AimError::HttpStatus { status: code, url: redact_url(url) },
        other => AimError::Http(format!("{} ({})", other, redact_url(url))),
    }
}

/// Removes query strings from URLs before they end up in logs or error
/// messages — provider APIs sometimes carry credentials in the query.
pub fn redact_url(url: &str) -> String {
    match url.split_once('?') {
        Some((base, _)) => format!("{base}?…"),
        None => url.to_string(),
    }
}

#[cfg(any(windows, unix))]
impl HttpClient for UreqClient {
    fn get_bytes(&self, url: &str, headers: &[(&str, &str)], limit: u64) -> Result<Vec<u8>> {
        let mut req = self.agent().get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        match req.call() {
            Ok(mut resp) => resp
                .body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .map_err(|e| AimError::Http(format!("reading {}: {e}", redact_url(url)))),
            Err(e) => Err(map_ureq_error(url, e)),
        }
    }

    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        let mut req = self.agent().get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        match req.call() {
            Ok(mut resp) => {
                let status = resp.status().as_u16();
                let headers_out = collect_headers(&resp);
                let body = resp
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| AimError::Http(format!("reading body of {}: {e}", redact_url(url))))?;
                Ok(HttpResponse { status, body, headers: headers_out })
            }
            Err(e) => Err(map_ureq_error(url, e)),
        }
    }

    fn post_json(&self, url: &str, headers: &[(&str, &str)], body: &str) -> Result<HttpResponse> {
        let mut req = self.agent().post(url).header("Content-Type", "application/json");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        match req.send(body) {
            Ok(mut resp) => {
                let status = resp.status().as_u16();
                let headers_out = collect_headers(&resp);
                let body = resp
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| AimError::Http(format!("reading body of {}: {e}", redact_url(url))))?;
                Ok(HttpResponse { status, body, headers: headers_out })
            }
            Err(e) => Err(map_ureq_error(url, e)),
        }
    }

    fn name(&self) -> &'static str {
        "winhttp/ureq (Schannel TLS)"
    }
}

#[cfg(any(windows, unix))]
fn collect_headers(resp: &ureq::http::Response<ureq::Body>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (name, value) in resp.headers().iter() {
        if let Ok(v) = value.to_str() {
            out.insert(name.as_str().to_lowercase(), v.to_string());
        }
    }
    out
}

/// Non-Windows hosts (development / CI): no TLS stack is compiled in. The
/// desktop product ships on Windows, where the implementation above is used.
/// Returning a typed error keeps behaviour explicit instead of silently
/// pretending a request succeeded.
#[cfg(not(any(windows, unix)))]
impl HttpClient for UreqClient {
    fn get(&self, url: &str, _headers: &[(&str, &str)]) -> Result<HttpResponse> {
        Err(AimError::UnsupportedPlatform(format!(
            "network collection of {} is only available in the Windows build",
            redact_url(url)
        )))
    }

    fn post_json(&self, url: &str, _headers: &[(&str, &str)], _body: &str) -> Result<HttpResponse> {
        Err(AimError::UnsupportedPlatform(format!(
            "network collection of {} is only available in the Windows build",
            redact_url(url)
        )))
    }

    fn name(&self) -> &'static str {
        "disabled on this host"
    }
}

/// Deterministic offline client for tests.
#[derive(Default)]
pub struct MockHttpClient {
    pub responses: HashMap<String, HttpResponse>,
    pub requests: std::sync::Mutex<Vec<(String, String)>>,
}

impl MockHttpClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_json(mut self, url_prefix: &str, status: u16, body: &str) -> Self {
        self.responses.insert(
            url_prefix.to_string(),
            HttpResponse { status, body: body.to_string(), headers: HashMap::new() },
        );
        self
    }

    pub fn request_count(&self) -> usize {
        self.requests.lock().map(|r| r.len()).unwrap_or(0)
    }
}

impl HttpClient for MockHttpClient {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        let _ = headers;
        if let Ok(mut r) = self.requests.lock() {
            r.push(("GET".into(), url.to_string()));
        }
        for (prefix, resp) in &self.responses {
            if url.starts_with(prefix.as_str()) {
                return Ok(resp.clone());
            }
        }
        Err(AimError::Http(format!("no mock response registered for {}", redact_url(url))))
    }

    fn post_json(&self, url: &str, headers: &[(&str, &str)], body: &str) -> Result<HttpResponse> {
        let _ = (headers, body);
        if let Ok(mut r) = self.requests.lock() {
            r.push(("POST".into(), url.to_string()));
        }
        for (prefix, resp) in &self.responses {
            if url.starts_with(prefix.as_str()) {
                return Ok(resp.clone());
            }
        }
        Err(AimError::Http(format!("no mock response registered for {}", redact_url(url))))
    }

    fn name(&self) -> &'static str {
        "mock"
    }
}

/// Standard `Authorization: Bearer …` header value, without ever logging it.
pub fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

/// HTTP Basic auth header value (used by the Cursor Admin API, where the API
/// key is the username and the password is empty).
pub fn basic_auth(username: &str, password: &str) -> String {
    format!("Basic {}", base64_encode(format!("{username}:{password}").as_bytes()))
}

/// Tiny dependency-free base64 encoder (RFC 4648, with padding).
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | (b[2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_query_strings() {
        assert_eq!(redact_url("https://api.example.com/v1/key?api_key=secret"), "https://api.example.com/v1/key?…");
        assert_eq!(redact_url("https://api.example.com/v1/key"), "https://api.example.com/v1/key");
    }

    #[test]
    fn base64_matches_reference_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"user:"), "dXNlcjo=");
    }

    #[test]
    fn basic_auth_header_shape() {
        assert_eq!(basic_auth("key123", ""), "Basic a2V5MTIzOg==");
    }

    /// The mock cannot show whether real requests are encrypted, so this looks
    /// at the first byte that reaches a local server.
    #[cfg(any(windows, unix))]
    #[test]
    fn https_requests_start_a_tls_handshake() {
        use std::io::Read;
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://127.0.0.1:{}/", server.local_addr().unwrap().port());
        let first_byte = std::thread::spawn(move || {
            let mut byte = [0];
            server.accept().unwrap().0.read_exact(&mut byte).unwrap();
            byte[0]
        });
        assert!(UreqClient::new(5).get(&url, &[]).is_err(), "the server hangs up");
        assert_eq!(first_byte.join().unwrap(), 0x16, "a TLS handshake record");
    }

    #[test]
    fn mock_client_returns_registered_responses() {
        let client = MockHttpClient::new().with_json("https://openrouter.ai/api/v1/key", 200, "{\"data\":{}}");
        let resp = client.get("https://openrouter.ai/api/v1/key", &[]).unwrap();
        assert!(resp.is_success());
        assert_eq!(client.request_count(), 1);
        assert!(client.get("https://unknown.example/", &[]).is_err());
    }
}

/// Linux: TLS uses ring, which is installed as the process default once. Another
/// install (for example by a test) is harmless and ignored.
#[cfg(unix)]
fn install_tls_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // The post-quantum note on this function does not apply: the app only talks
        // to the providers' own servers, which use ordinary key exchange.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}
