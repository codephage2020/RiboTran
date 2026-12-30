//! Connection pools, request validation, cancellation and response handling.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use super::ServiceError;

const HTTP_TIMEOUT: Duration = Duration::from_secs(45);
const BODY_LIMIT: u64 = 8 * 1024 * 1024;
pub(crate) const SERVICE_CONCURRENCY: usize = 4;
pub(crate) const REDIRECT_MESSAGE: &str = "服务地址发生了重定向，请在设置中填写最终地址。";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
}

#[derive(Clone)]
pub(crate) struct HttpRequest {
    pub(crate) method: Method,
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Option<Vec<u8>>,
    pub(crate) secrets: Vec<String>,
}

impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Some engines include the full input in the path or query.
        let origin = url::Url::parse(&self.url)
            .ok()
            .map(|url| url.origin().ascii_serialization());
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("origin", &origin)
            .finish_non_exhaustive()
    }
}

impl HttpRequest {
    pub(crate) fn get(url: impl Into<String>) -> Self {
        Self {
            method: Method::Get,
            url: url.into(),
            headers: Vec::new(),
            body: None,
            secrets: Vec::new(),
        }
    }

    pub(crate) fn post(url: impl Into<String>) -> Self {
        Self {
            method: Method::Post,
            url: url.into(),
            headers: Vec::new(),
            body: None,
            secrets: Vec::new(),
        }
    }

    pub(crate) fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        let value = value.into();
        if crate::provider::is_credential(name) {
            self.secrets.push(value.clone());
            if let Some((_, rest)) = value.trim().split_once(' ') {
                self.secrets.push(rest.to_string());
            }
        }
        self.headers.push((name.to_string(), value));
        self
    }

    pub(crate) fn redact(mut self, secret: impl Into<String>) -> Self {
        let secret = secret.into();
        if !secret.trim().is_empty() {
            self.secrets.push(secret);
        }
        self
    }

    fn redactor(&self) -> crate::provider::SecretRedactor {
        let mut redactor = crate::provider::SecretRedactor::default();
        for secret in &self.secrets {
            redactor.add(secret);
        }
        redactor
    }

    pub(crate) fn json(mut self, value: &Value) -> Self {
        self.headers
            .push(("Content-Type".to_string(), "application/json".to_string()));
        self.body = Some(compact(value).into_bytes());
        self
    }

    pub(crate) fn body(mut self, body: Vec<u8>) -> Self {
        self.body = Some(body);
        self
    }

    pub(crate) fn raw(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.headers
            .push(("Content-Type".to_string(), content_type.to_string()));
        self.body = Some(body);
        self
    }
}

pub(super) fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn is_loopback(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Keep text, images and credentials on the selected endpoint, including
/// when a server requests a POST replay (307/308). Keep loopback direct.
pub(crate) fn content_agent(endpoint: &str) -> &'static ureq::Agent {
    fn build(local: bool) -> ureq::Agent {
        let mut config = ureq::Agent::config_builder()
            .timeout_global(Some(HTTP_TIMEOUT))
            .max_idle_connections_per_host(SERVICE_CONCURRENCY)
            .max_redirects(0)
            .http_status_as_error(false);
        if local {
            config = config.proxy(None);
        }
        config.build().new_agent()
    }
    static LOCAL: LazyLock<ureq::Agent> = LazyLock::new(|| build(true));
    static REMOTE: LazyLock<ureq::Agent> = LazyLock::new(|| build(false));
    if url::Url::parse(endpoint).is_ok_and(|url| is_loopback(&url)) {
        &LOCAL
    } else {
        &REMOTE
    }
}

pub(crate) fn send(request: &HttpRequest) -> Result<String, ServiceError> {
    let bytes = send_bytes(request, content_agent(&request.url))?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

/// Model mirrors can redirect static downloads to a CDN. Only issue a
/// plain GET, without user payloads or authentication headers.
pub(crate) fn download_model(url: &str, timeout: Duration) -> Result<Vec<u8>, ServiceError> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .new_agent();
    send_bytes(&HttpRequest::get(url), &agent)
}

fn send_bytes(request: &HttpRequest, agent: &ureq::Agent) -> Result<Vec<u8>, ServiceError> {
    let redactor = request.redactor();
    for (name, value) in &request.headers {
        if !crate::config::is_valid_header_name(name)
            || !crate::config::is_valid_header_value(value)
        {
            return Err(ServiceError::Unsupported(
                "服务配置包含无效的请求头或换行符，请检查密钥和配置。".to_string(),
            ));
        }
    }
    let mut response = match request.method {
        Method::Get => {
            let mut prepared = agent.get(&request.url);
            for (name, value) in &request.headers {
                prepared = prepared.header(name.as_str(), value.as_str());
            }
            prepared.call()
        }
        Method::Post => {
            let mut prepared = agent.post(&request.url);
            for (name, value) in &request.headers {
                prepared = prepared.header(name.as_str(), value.as_str());
            }
            prepared.send(request.body.as_deref().unwrap_or_default())
        }
    }
    .map_err(|error| ServiceError::Transport(redactor.redact(&error.to_string())))?;
    let status = response.status().as_u16();
    if response.status().is_redirection() {
        // Redirect pages can echo the full URL, including signed query strings.
        return Err(ServiceError::Http {
            status,
            body: String::new(),
        });
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(BODY_LIMIT)
        .read_to_vec()
        .map_err(|error| ServiceError::Transport(redactor.redact(&error.to_string())))?;
    if !(200..300).contains(&status) {
        return Err(ServiceError::Http {
            status,
            body: redactor.redact(&String::from_utf8_lossy(&bytes)),
        });
    }
    Ok(bytes)
}

fn send_json(request: &HttpRequest) -> Result<Value, ServiceError> {
    let redactor = request.redactor();
    let text = send(request)?;
    serde_json::from_str(&text).map_err(|_| {
        ServiceError::Provider(format!(
            "服务返回的不是 JSON：{}",
            redactor.redact(&text.chars().take(160).collect::<String>())
        ))
    })
}

/// A policy can change while a service is fetching credentials, preparing
/// an upload or waiting to retry. Check at each dispatch boundary.
pub(crate) fn check_active(cancel: &AtomicBool) -> Result<(), ServiceError> {
    if cancel.load(Ordering::Acquire) {
        return Err(ServiceError::Decode("请求已停止。".into()));
    }
    Ok(())
}

pub(crate) struct JsonRequests<'a> {
    pub(crate) cancel: &'a AtomicBool,
    pub(crate) send: &'a dyn Fn(&HttpRequest) -> Result<Value, ServiceError>,
}

impl<'a> JsonRequests<'a> {
    pub(crate) fn new(cancel: &'a AtomicBool) -> Self {
        Self {
            cancel,
            send: &send_json,
        }
    }

    pub(crate) fn json(&self, request: &HttpRequest) -> Result<Value, ServiceError> {
        check_active(self.cancel)?;
        let response = (self.send)(request);
        // A policy change or stop can arrive while the transport is blocked.
        check_active(self.cancel)?;
        response
    }
}

/// Custom front ends receive the source text. Keep it on TLS outside localhost
/// and reject URLs that could append it to an unrelated query or fragment.
pub(crate) fn translation_endpoint(raw: &str) -> Result<&str, ServiceError> {
    validate_endpoint(raw, false)
}

pub(crate) fn validate_endpoint(raw: &str, allow_query: bool) -> Result<&str, ServiceError> {
    let raw = raw.trim();
    if !raw.is_empty()
        && !crate::config::has_forbidden_url_chars(raw)
        && let Ok(url) = url::Url::parse(raw)
        && url.username().is_empty()
        && url.password().is_none()
        && (allow_query || url.query().is_none())
        && url.fragment().is_none()
        && url.has_host()
        && (url.scheme() == "https" || (url.scheme() == "http" && is_loopback(&url)))
    {
        return Ok(raw);
    }
    Err(ServiceError::Unsupported(
        "请填写完整的 HTTPS 服务地址，本机可用 http://127.0.0.1 加端口。".into(),
    ))
}

pub(crate) fn percent_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::{Lang, NoSecrets, ServiceEntry, definition_for, translate};

    #[test]
    fn cancellation_during_dispatch_discards_a_late_success() {
        let cancel = AtomicBool::new(false);
        let requests = JsonRequests {
            cancel: &cancel,
            send: &|_| {
                cancel.store(true, Ordering::Release);
                Ok(serde_json::json!({"text": "late answer"}))
            },
        };
        let result = requests.json(&HttpRequest::get("https://example.org"));
        assert!(result.unwrap_err().explanation().contains("已停止"));
    }

    #[test]
    fn content_endpoints_keep_loopback_direct_and_reject_redirects() {
        let local = content_agent("http://127.0.0.1:11434");
        let mirror = content_agent("https://api.example.com/v1");
        assert!(!std::ptr::eq(local, mirror));
        for url in [
            "http://localhost:10001",
            "http://[::1]:8080",
            "http://127.0.0.2",
        ] {
            assert!(std::ptr::eq(content_agent(url), local));
        }
        assert!(std::ptr::eq(
            content_agent("https://localhost.example.com"),
            mirror
        ));
        assert!(local.config().proxy().is_none());
        for agent in [local, mirror] {
            assert_eq!(agent.config().max_redirects(), 0);
            assert!(!agent.config().http_status_as_error());
        }
    }

    #[test]
    fn custom_endpoints_reject_control_characters_and_unsafe_schemes() {
        assert!(translation_endpoint("https://example.org/\r\nX: 1").is_err());
        assert!(translation_endpoint("http://example.org").is_err());
        assert!(translation_endpoint("http://LOCALHOST:1188/translate").is_ok());
        assert!(validate_endpoint("https://example.org/hook?token=abc", true).is_ok());
        assert!(validate_endpoint("https://example.org/hook?token=abc", false).is_err());

        let def = definition_for("google");
        let mut entry = ServiceEntry::new(def.kind, def.id);
        entry
            .options
            .insert("custom_url".into(), "http://insecure.example.com".into());
        assert!(translate(def, &entry, &NoSecrets, "hello", Lang::En, Lang::ZhCn).is_err());
    }

    #[test]
    fn transport_errors_distinguish_timeout_and_tls() {
        assert!(
            ServiceError::Transport("request timed out".into())
                .explanation()
                .contains("超时")
        );
        assert!(
            ServiceError::Transport("TLS certificate invalid".into())
                .explanation()
                .contains("安全连接")
        );
    }

    #[test]
    fn http_request_rejects_crlf_headers_and_redacts_secrets_in_errors() {
        let request = HttpRequest::get("http://127.0.0.1:1/test")
            .header("Authorization", "Bearer my-super-secret\r\nX-Injected: 1");
        let error = send(&request).unwrap_err();
        assert!(matches!(error, ServiceError::Unsupported(_)));
        assert!(!error.to_string().contains("my-super-secret"));
    }
}
