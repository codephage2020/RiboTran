//! The Open Service HTTP interface.
//!
//! Exposes RiboTran's configured translation, action, OCR, TTS, writing and wordbook services
//! over local or optional LAN HTTP (`127.0.0.1:60828` by default) while staying compatible
//! with pot-desktop callers and the browser extension. Everything runs on plain `std::net` so
//! the app gains no HTTP server dependency.

mod console;
mod discovery;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use crate::api::{HttpCredentials, MAX_BODY, Output, Tool};
use crate::state::{CredentialAccess, CredentialIssues};
use ribotran_core::Store;
use ribotran_core::config::{self, Settings};
use serde_json::{Value, json};

const MAX_HEADER: usize = 64 * 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 16;
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TEST_REPLY: usize = 512 * 1024;
const PANEL_ACCEPT_TIMEOUT: Duration = Duration::from_secs(5);

/// A queued panel request retains only the listener's cancellation flag.
/// The main thread checks it before handing text to the current settings.
pub struct PanelInput {
    text: String,
    cancelled: Arc<AtomicBool>,
    expires: Instant,
    reply: std::sync::mpsc::SyncSender<Result<(), &'static str>>,
}

impl PanelInput {
    fn new(
        text: String,
        policy: &ServerPolicy,
    ) -> (Self, std::sync::mpsc::Receiver<Result<(), &'static str>>) {
        let (reply, receiver) = std::sync::mpsc::sync_channel(1);
        (
            Self {
                text,
                cancelled: crate::api::request_cancel(policy.credentials()),
                expires: Instant::now() + PANEL_ACCEPT_TIMEOUT,
                reply,
            },
            receiver,
        )
    }

    pub fn dispatch(self, submit: impl FnOnce(String) -> bool) {
        let status = if self.cancelled.load(Ordering::Acquire) {
            Err("开放服务设置已更改，请重试。")
        } else if Instant::now() >= self.expires {
            Err("浮窗请求已超时，请重试。")
        } else if submit(self.text) {
            Ok(())
        } else {
            Err("浮窗正忙，请稍后重试。")
        };
        let _ = self.reply.try_send(status);
    }
}

/// A request for the interface to do something only the running app can do: show the panel.
pub enum UiRequest {
    Translate(PanelInput),
    #[cfg(target_os = "macos")]
    Card {
        args: Value,
        reply: std::sync::mpsc::SyncSender<Result<Output, String>>,
    },
}

static UI_SENDER: OnceLock<async_channel::Sender<UiRequest>> = OnceLock::new();

pub fn set_ui_sender(sender: async_channel::Sender<UiRequest>) {
    let _ = UI_SENDER.set(sender);
}

fn send_to_ui(request: UiRequest) -> bool {
    UI_SENDER
        .get()
        .map(|sender| sender.send_blocking(request).is_ok())
        .unwrap_or(false)
}

/// Access control and network policy enforced by the running Open Service listener.
#[derive(Clone, Default)]
pub struct ServerPolicy {
    pub lan: bool,
    pub auth_required: bool,
    pub token: Option<String>,
    pub allowed_origins: Vec<String>,
    credentials: Option<Arc<HttpCredentials>>,
}

impl ServerPolicy {
    pub fn from_settings(
        settings: &Settings,
        token: Option<String>,
        access: CredentialAccess,
        issues: &CredentialIssues,
        api_key: &str,
        secrets: &ribotran_core::keychain::ServiceSecrets,
    ) -> Self {
        let token = token
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        Self {
            lan: settings.server_lan && !settings.local_only,
            auth_required: settings.server_auth_required,
            token,
            allowed_origins: settings.server_allowed_origins.clone(),
            credentials: Some(Arc::new(HttpCredentials::new(
                access, issues, settings, api_key, secrets,
            ))),
        }
    }

    fn credentials(&self) -> Option<&HttpCredentials> {
        self.credentials.as_deref()
    }

    fn allows_normalized_origin(&self, normalized: &str) -> bool {
        self.allowed_origins
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(normalized))
    }
}

pub struct ServerHandle {
    port: u16,
    lan: bool,
    stop: Arc<AtomicBool>,
    local: SocketAddr,
    policy: Arc<RwLock<Arc<ServerPolicy>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ServerHandle {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn lan(&self) -> bool {
        self.lan
    }

    pub fn display_url(&self) -> String {
        if self.lan
            && let Some(ip) = local_lan_ip()
        {
            return format!("http://{ip}:{}", self.port);
        }
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn update_policy(&self, policy: ServerPolicy) {
        if let Ok(mut guard) = self.policy.write() {
            if let Some(previous) = guard.credentials()
                && !policy
                    .credentials()
                    .is_some_and(|new| std::ptr::eq(new, previous))
            {
                previous.revoke();
            }
            *guard = Arc::new(policy);
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(policy) = self.policy.read()
            && let Some(current) = policy.credentials()
        {
            current.revoke();
        }
        // Connect to loopback even when bound to 0.0.0.0 so both macOS and Windows wake accept().
        let wake = SocketAddr::from((Ipv4Addr::LOCALHOST, self.local.port()));
        let wake_outcome = TcpStream::connect_timeout(&wake, Duration::from_millis(50));
        let can_join = match wake_outcome {
            Ok(_) => true,
            Err(error) => error.kind() == std::io::ErrorKind::ConnectionRefused,
        };
        if can_join && let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Best-effort local LAN IPv4 address via OS routing table lookup (no packet is sent).
/// Cached briefly so UI render frames do not open a UDP socket on every paint.
pub fn local_lan_ip() -> Option<IpAddr> {
    struct CachedLanIp {
        at: Instant,
        ip: Option<IpAddr>,
    }
    const TTL: Duration = Duration::from_secs(5);
    static CACHE: OnceLock<Mutex<Option<CachedLanIp>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.as_ref()
        && cached.at.elapsed() < TTL
    {
        return cached.ip;
    }
    let ip = probe_local_lan_ip();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some(CachedLanIp {
            at: Instant::now(),
            ip,
        });
    }
    ip
}

fn probe_local_lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    if socket.connect("8.8.8.8:80").is_err() && socket.connect("1.1.1.1:80").is_err() {
        return None;
    }
    socket
        .local_addr()
        .ok()
        .map(|addr| addr.ip())
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

/// The system picks a candidate for the editable settings field. Saving
/// performs the real bind and still reports a conflict if another process wins.
pub fn available_port() -> Result<u16, String> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .map_err(|_| "暂时找不到空闲端口，请手动填写。".into())
}

/// Bind to the requested port. Changing it silently would break existing clients.
pub fn start(port: u16, policy: ServerPolicy) -> Result<ServerHandle, String> {
    if policy.lan
        && (!policy.auth_required || policy.token.as_deref().unwrap_or("").trim().is_empty())
    {
        return Err("开启局域网监听前，请先设置访问令牌。".to_string());
    }
    let bind_host = if policy.lan { "0.0.0.0" } else { "127.0.0.1" };
    let listener = TcpListener::bind((bind_host, port)).map_err(|error| match error.kind() {
        std::io::ErrorKind::AddrInUse => format!("端口 {port} 已被占用，请在设置中更换端口。"),
        _ => format!("端口 {port} 无法监听，请检查权限或更换端口。"),
    })?;
    let local = listener.local_addr().map_err(|error| error.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let lan = policy.lan;
    let shared_policy = Arc::new(RwLock::new(Arc::new(policy)));
    let worker_stop = stop.clone();
    let worker_policy = shared_policy.clone();
    let thread = std::thread::spawn(move || {
        let active = Arc::new(AtomicUsize::new(0));
        while !worker_stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, peer)) => {
                    if worker_stop.load(Ordering::Acquire) {
                        break;
                    }
                    if active.load(Ordering::Acquire) >= MAX_CONCURRENT_CONNECTIONS {
                        let _ = stream.set_nonblocking(true);
                        write_response(
                            &mut stream,
                            503,
                            &json!({"code": 503, "message": "开放服务当前请求过多，请稍后重试"}),
                            None,
                        );
                        continue;
                    }
                    let active = active.clone();
                    let policy = worker_policy.clone();
                    let stop = worker_stop.clone();
                    active.fetch_add(1, Ordering::AcqRel);
                    std::thread::spawn(move || {
                        struct Slot(Arc<AtomicUsize>);
                        impl Drop for Slot {
                            fn drop(&mut self) {
                                self.0.fetch_sub(1, Ordering::AcqRel);
                            }
                        }
                        let _slot = Slot(active);
                        handle_connection(stream, peer, &policy, &stop);
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    Ok(ServerHandle {
        port: local.port(),
        lan,
        stop,
        local,
        policy: shared_policy,
        thread: Some(thread),
    })
}

/// Run a live HTTP request against the local loopback listener (used by Settings self-test).
pub fn test_local_endpoint(
    port: u16,
    token: Option<&str>,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, u128, String), String> {
    let started = Instant::now();
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|_| format!("无法连接 127.0.0.1:{port}，请确认开放服务已开启。"))?;
    // Allow the first system OCR request to finish preparing its language models.
    let timeout = if matches!(path, "/v1/ocr_recognize" | "/v1/ocr_translate") {
        240
    } else {
        90
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(timeout)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let payload = body.unwrap_or("");
    let mut raw = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    if let Some(token) = token
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.bytes().any(|b| b.is_ascii_control()))
    {
        raw.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if !payload.is_empty() {
        raw.push_str("Content-Type: application/json\r\n");
        raw.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    raw.push_str("Connection: close\r\n\r\n");
    raw.push_str(payload);
    stream
        .write_all(raw.as_bytes())
        .map_err(|error| format!("发送测试请求失败：{error}"))?;
    let mut reply_bytes = Vec::new();
    stream
        .take(MAX_TEST_REPLY as u64)
        .read_to_end(&mut reply_bytes)
        .map_err(|error| format!("读取响应失败：{error}"))?;
    let elapsed = started.elapsed().as_millis();
    let (status, output) = format_test_reply(&reply_bytes)?;
    Ok((status, elapsed, output))
}

fn format_test_reply(reply: &[u8]) -> Result<(u16, String), String> {
    let offset = reply
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .ok_or("响应格式无效")?;
    let head = std::str::from_utf8(&reply[..offset]).map_err(|_| "响应头无效")?;
    let body = &reply[offset + 4..];
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or("HTTP 状态码无效")?;
    let header = |key: &str| {
        head.lines()
            .filter_map(|line| line.split_once(':'))
            .find_map(|(name, value)| name.eq_ignore_ascii_case(key).then(|| value.trim()))
    };
    let mime = header("content-type")
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("");
    let output = match mime {
        "audio/wav" | "audio/mpeg" | "image/png" => {
            let label = match mime {
                "audio/wav" => "WAV 音频",
                "audio/mpeg" => "MP3 音频",
                _ => "PNG 图片",
            };
            let size = header("content-length")
                .and_then(|n| n.parse().ok())
                .unwrap_or(body.len());
            if size == 0 || body.is_empty() {
                return Err("收到空文件，请检查服务设置。".into());
            }
            format!(
                "{label} · {:.1} KB，可在试用台预览或下载。",
                size as f64 / 1024.
            )
        }
        _ => serde_json::from_slice::<Value>(body)
            .and_then(|val| serde_json::to_string_pretty(&val))
            .map_err(|_| "服务响应无效或过长，请在试用台查看。")?,
    };
    Ok((status, output))
}

struct Request {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    body: Vec<u8>,
    peer_loopback: bool,
    console_call: bool,
    authenticated: bool,
    cors_origin: Option<String>,
}

fn handle_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    active: &RwLock<Arc<ServerPolicy>>,
    stop: &AtomicBool,
) {
    let Ok(policy) = active.read().map(|guard| guard.clone()) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(REQUEST_READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(REQUEST_READ_TIMEOUT));
    let request = match read_request(&stream, peer, &policy) {
        Ok(request) => request,
        Err((status, message, cors_origin)) => {
            write_response(
                &mut stream,
                status,
                &json!({"code": status, "message": message}),
                cors_origin.as_deref(),
            );
            // Deliver the complete error even when an uploading client has not
            // finished sending its body. Then close without parsing untrusted bytes.
            if stream.shutdown(std::net::Shutdown::Write).is_ok() {
                let deadline = Instant::now() + Duration::from_millis(250);
                let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
                let mut remaining = stream.take(MAX_BODY as u64);
                let mut buffer = [0u8; 8192];
                while Instant::now() < deadline {
                    if !matches!(remaining.read(&mut buffer), Ok(n) if n > 0) {
                        break;
                    }
                }
            }
            return;
        }
    };
    // A slow upload can outlive a token rotation, a change to the browser
    // allowlist or the listener itself. Require a fresh request in that case.
    if stop.load(Ordering::Acquire)
        || !active
            .read()
            .is_ok_and(|current| Arc::ptr_eq(&current, &policy))
    {
        write_response(
            &mut stream,
            503,
            &json!({"code":503,"message":"开放服务设置已更改，请重新连接。"}),
            None,
        );
        return;
    }
    if request.method == "OPTIONS" {
        write_response(
            &mut stream,
            204,
            &Value::Null,
            request.cors_origin.as_deref(),
        );
        return;
    }
    if request.method == "GET" {
        if let Some(asset) = console::asset(&request.path) {
            let _ = asset.write(&mut stream);
            return;
        }
        if request.path == "/skill.md" {
            let origin = request.cors_origin.as_deref();
            match stream.local_addr() {
                Ok(local) => write_body(
                    &mut stream,
                    200,
                    "text/markdown; charset=utf-8",
                    discovery::http_skill(local, policy.auth_required).as_bytes(),
                    origin,
                ),
                Err(_) => write_response(
                    &mut stream,
                    503,
                    &json!({"code":503, "message":"无法读取本机地址，请重试。"}),
                    origin,
                ),
            }
            return;
        }
        if request.path == "/openapi.json" {
            let (status, body) = match (stream.local_addr(), Store::new().load()) {
                (Ok(local), Ok(settings)) => (
                    200,
                    discovery::openapi(
                        local,
                        policy.auth_required,
                        settings.http_collection && !settings.local_only,
                    ),
                ),
                _ => (
                    503,
                    json!({"code":503, "message":"无法读取开放服务设置，请稍后再试。"}),
                ),
            };
            write_response(&mut stream, status, &body, request.cors_origin.as_deref());
            return;
        }
    }
    let result = route(&request, &policy);
    if stop.load(Ordering::Acquire)
        || policy
            .credentials()
            .is_some_and(|c| c.ensure_current().is_err())
    {
        write_response(
            &mut stream,
            503,
            &json!({"code":503, "message":"开放服务设置已更改，请重试。"}),
            None,
        );
        return;
    }
    match result {
        Ok(Output::Data(data)) => {
            write_response(&mut stream, 200, &ok(data), request.cors_origin.as_deref())
        }
        Ok(Output::Png(image)) => write_body(
            &mut stream,
            200,
            "image/png",
            &image,
            request.cors_origin.as_deref(),
        ),
        Ok(Output::Audio(speech)) => write_body(
            &mut stream,
            200,
            &speech.media_type,
            &speech.audio,
            request.cors_origin.as_deref(),
        ),
        Err((status, message)) => {
            let code = if status < 400 { 400 } else { status };
            write_response(
                &mut stream,
                status,
                &json!({"code": code, "message": message}),
                request.cors_origin.as_deref(),
            );
        }
    }
}

fn apply_read_deadline(
    stream: &TcpStream,
    deadline: Instant,
    cors_origin: &Option<String>,
) -> Result<(), (u16, String, Option<String>)> {
    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
        return Err((408, "请求超时".to_string(), cors_origin.clone()));
    };
    if remaining.is_zero() {
        return Err((408, "请求超时".to_string(), cors_origin.clone()));
    }
    let _ = stream.set_read_timeout(Some(remaining));
    Ok(())
}

fn map_read_error(
    error: std::io::Error,
    cors_origin: Option<String>,
) -> (u16, String, Option<String>) {
    if matches!(
        error.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) {
        (408, "请求超时".to_string(), cors_origin)
    } else {
        (400, error.to_string(), cors_origin)
    }
}

fn strip_http_eol(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

fn has_illegal_header_chars(value: &str) -> bool {
    value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
}

fn read_request(
    stream: &TcpStream,
    peer: SocketAddr,
    policy: &ServerPolicy,
) -> Result<Request, (u16, String, Option<String>)> {
    let deadline = Instant::now() + REQUEST_READ_TIMEOUT;
    let reader_stream = stream
        .try_clone()
        .map_err(|error| (500, error.to_string(), None))?;
    let mut reader = BufReader::new(reader_stream);
    let local = stream
        .local_addr()
        .map_err(|error| (500, error.to_string(), None))?;
    let peer_loopback = peer.ip().to_canonical().is_loopback();
    let mut head = Read::by_ref(&mut reader).take(MAX_HEADER as u64);
    apply_read_deadline(stream, deadline, &None)?;
    let mut line = String::new();
    head.read_line(&mut line)
        .map_err(|error| map_read_error(error, None))?;
    if line.is_empty() {
        return Err((400, "请求头不完整".into(), None));
    }
    let request_line = strip_http_eol(&line);
    if has_illegal_header_chars(request_line) {
        return Err((400, "请求行无效".into(), None));
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();
    let version = parts.next().unwrap_or_default();
    if method.is_empty()
        || !method.bytes().all(|b| b.is_ascii_uppercase())
        || !target.starts_with('/')
        || !matches!(version, "HTTP/1.0" | "HTTP/1.1")
        || parts.next().is_some()
    {
        return Err((400, "请求行无效".into(), None));
    }
    let mut headers = BTreeMap::new();
    let mut header_bytes = line.len();
    loop {
        apply_read_deadline(stream, deadline, &None)?;
        let mut header = String::new();
        head.read_line(&mut header)
            .map_err(|error| map_read_error(error, None))?;
        header_bytes += header.len();
        if header_bytes >= MAX_HEADER {
            return Err((431, "请求头太长".to_string(), None));
        }
        if header.is_empty() {
            return Err((400, "请求头不完整".into(), None));
        }
        let trimmed = strip_http_eol(&header);
        if trimmed.is_empty() {
            break;
        }
        if has_illegal_header_chars(trimmed) {
            return Err((400, "请求头包含非法字符".into(), None));
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err((400, "请求头格式无效".into(), None));
        };
        let key = name.trim().to_ascii_lowercase();
        if key.is_empty() || key.bytes().any(|b| b.is_ascii_whitespace()) {
            return Err((400, "请求头名称无效".into(), None));
        }
        if headers
            .insert(key.clone(), value.trim().to_owned())
            .is_some()
            && matches!(
                key.as_str(),
                "origin"
                    | "host"
                    | "content-length"
                    | "transfer-encoding"
                    | "sec-fetch-site"
                    | "authorization"
                    | "x-ribotran-token"
                    | "x-ribotran-console"
            )
        {
            return Err((400, "请求头重复".into(), None));
        }
    }
    let (path, query) = split_target(&target);
    let host = headers.get("host").map(String::as_str).unwrap_or_default();
    if !valid_host_header(host, local.port(), policy.lan) {
        return Err((403, "请求主机头不被允许".into(), None));
    }

    let origin = headers.get("origin").map(String::as_str);
    let same_origin = console::same_origin(&headers, host, local.port(), peer_loopback);
    let console_asset = method == "GET" && console::asset(&path).is_some();
    if console_asset
        && (!peer_loopback
            || !valid_host_header(host, local.port(), false)
            || (origin.is_some() && !same_origin))
    {
        return Err((403, "请在本机通过 127.0.0.1 打开试用台。".into(), None));
    }
    let console_call = same_origin
        && headers
            .get("x-ribotran-console")
            .is_some_and(|value| value == "1")
        && console::accepts(&method, &path);
    if headers.contains_key("x-ribotran-console") && !console_call {
        return Err((403, "试用台仅可从本机同源页面调用只读工具。".into(), None));
    }
    let normalized_origin = origin.and_then(|o| config::normalize_origin(o).ok());
    let extension = normalized_origin
        .as_deref()
        .is_some_and(|o| o.starts_with("chrome-extension://"));
    let origin_allowed = normalized_origin
        .as_deref()
        .is_some_and(|o| policy.allows_normalized_origin(o));
    let is_page_route = matches!(path.as_str(), "/page_translate" | "/v1/page_translate");
    let extension_page = extension && peer_loopback && is_page_route;
    let public_health = path == "/" && method == "GET";
    let health_preflight = path == "/" && method == "OPTIONS";
    let cors_origin = normalized_origin.filter(|_| {
        origin_allowed
            || (extension && peer_loopback && (is_page_route || path == "/"))
            || public_health
            || health_preflight
    });

    if method == "OPTIONS" {
        if origin_allowed
            || (extension && peer_loopback && (is_page_route || path == "/"))
            || health_preflight
        {
            return Ok(Request {
                method,
                path,
                query,
                body: Vec::new(),
                peer_loopback,
                console_call,
                authenticated: !policy.auth_required,
                cors_origin,
            });
        }
        return Err((
            403,
            "来源未在允许列表中，请在「设置 → 开放服务」添加允许来源".into(),
            None,
        ));
    }

    // Browser navigations and subresources may omit Origin. Native clients omit Fetch Metadata.
    let browser = headers.contains_key("sec-fetch-site") || headers.contains_key("referer");
    if !public_health
        && !console_asset
        && !console_call
        && (browser || origin.is_some())
        && !origin_allowed
        && !extension_page
    {
        return Err((
            403,
            "仅允许本机应用、网页翻译扩展或已配置的允许来源访问".into(),
            None,
        ));
    }

    // Enforce bearer/header token authentication when enabled.
    // Unauthenticated loopback browser extensions may still reach `/page_translate`
    // ONLY in local-only mode so a third-party extension cannot burn paid cloud quotas.
    let mut authenticated = !policy.auth_required;
    if policy.auth_required && !public_health && !console_asset {
        let valid_token = policy
            .token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .and_then(|expected| {
                extract_token(&headers).map(|provided| constant_time_eq(provided, expected))
            });
        match valid_token {
            Some(true) => authenticated = true,
            _ if extension_page => {
                // Defer to `route()` which restricts unauthenticated extension calls to local_only.
            }
            _ => {
                if policy
                    .token
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .is_none()
                {
                    return Err((
                        503,
                        "开放服务正在等待钥匙串中的访问令牌，请稍后重试".into(),
                        cors_origin,
                    ));
                }
                return Err((
                    401,
                    "需要有效的访问令牌，请提供 Authorization: Bearer 或 X-RiboTran-Token".into(),
                    cors_origin,
                ));
            }
        }
    }

    if headers.contains_key("transfer-encoding") {
        return Err((411, "不支持分块传输的请求体".to_string(), cors_origin));
    }
    let length = headers
        .get("content-length")
        .map(|v| v.parse::<usize>())
        .transpose()
        .map_err(|_| (400, String::from("请求长度无效"), cors_origin.clone()))?
        .unwrap_or(0);
    if length > MAX_BODY {
        return Err((413, "请求体太大".to_string(), cors_origin));
    }
    let mut body = Vec::with_capacity(length.min(64 * 1024));
    if length > 0 {
        let mut remaining = length;
        let mut buf = [0u8; 8192];
        while remaining > 0 {
            apply_read_deadline(stream, deadline, &cors_origin)?;
            let chunk = remaining.min(buf.len());
            let read = reader
                .read(&mut buf[..chunk])
                .map_err(|error| map_read_error(error, cors_origin.clone()))?;
            if read == 0 {
                return Err((400, "请求体不完整".to_string(), cors_origin));
            }
            body.extend_from_slice(&buf[..read]);
            remaining -= read;
        }
    }
    Ok(Request {
        method,
        path,
        query,
        body,
        peer_loopback,
        console_call,
        authenticated,
        cors_origin,
    })
}

fn valid_host_header(host: &str, port: u16, lan: bool) -> bool {
    if host.is_empty()
        || host
            .bytes()
            .any(|b| b.is_ascii_control() || matches!(b, b' ' | b'/' | b'?' | b'#' | b'@' | b'\\'))
    {
        return false;
    }
    if !lan {
        let with_port = host == format!("127.0.0.1:{port}")
            || host.eq_ignore_ascii_case(&format!("localhost:{port}"))
            || host == format!("[::1]:{port}");
        let default_http = port == 80
            && (host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") || host == "[::1]");
        return with_port || default_http;
    }
    // In LAN mode, allow any valid host paired with our bound port.
    if let Some(rest) = host.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if addr.parse::<Ipv6Addr>().is_err() {
            return false;
        }
        return after == format!(":{port}") || (port == 80 && after.is_empty());
    }
    if host.contains('[') || host.contains(']') {
        return false;
    }
    match host.rsplit_once(':') {
        Some((name, port_str)) if !name.is_empty() => port_str.parse::<u16>().ok() == Some(port),
        None => port == 80,
        _ => false,
    }
}

fn extract_token(headers: &BTreeMap<String, String>) -> Option<&str> {
    if let Some(auth) = headers.get("authorization") {
        let trimmed = auth.trim();
        if trimmed
            .get(..7)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer "))
        {
            let value = trimmed[7..].trim();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    headers
        .get("x-ribotran-token")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    let mut diff = a.len() ^ b.len();
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= (x ^ y) as usize;
    }
    diff == 0
}

fn split_target(target: &str) -> (String, BTreeMap<String, String>) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut values = BTreeMap::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        values.insert(decode(name), decode(value));
    }
    (path.to_string(), values)
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    None => {
                        decoded.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).to_string()
}

fn cors_headers(cors_origin: Option<&str>) -> String {
    match cors_origin {
        Some(origin) => format!(
            "Access-Control-Allow-Origin: {origin}\r\n\
             Vary: Origin\r\n\
             Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
             Access-Control-Allow-Headers: Content-Type, Authorization, X-RiboTran-Token\r\n\
             Access-Control-Max-Age: 600\r\n"
        ),
        None => String::new(),
    }
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

fn write_response(stream: &mut TcpStream, status: u16, body: &Value, cors_origin: Option<&str>) {
    let cors_headers = cors_headers(cors_origin);
    if status == 204 {
        let head = format!("HTTP/1.1 204 No Content\r\n{cors_headers}Connection: close\r\n\r\n");
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.flush();
        return;
    }
    let text = body.to_string();
    let reason = status_reason(status);
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         {cors_headers}\
         Content-Type: application/json; charset=utf-8\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        text.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(text.as_bytes());
    let _ = stream.flush();
}

fn write_body(
    stream: &mut TcpStream,
    status: u16,
    media_type: &str,
    bytes: &[u8],
    cors_origin: Option<&str>,
) {
    let reason = status_reason(status);
    let cors_headers = cors_headers(cors_origin);
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         {cors_headers}\
         Content-Type: {media_type}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(bytes);
    let _ = stream.flush();
}

fn route(request: &Request, policy: &ServerPolicy) -> Result<Output, (u16, String)> {
    // Original pot-desktop routes encode some errors as HTTP 200 + code 400.
    // Versioned calls use the actual HTTP status, including malformed requests.
    let versioned = request.path.starts_with("/v1/");
    let input_status = if versioned { 400 } else { 200 };
    let legacy = |message: String| (input_status, message);
    let path = request
        .path
        .strip_prefix("/v1")
        .filter(|path| path.starts_with('/'))
        .unwrap_or(&request.path);
    match (request.method.as_str(), path) {
        ("GET", "/") => Ok(Output::Data(json!("RiboTran"))),
        ("GET" | "POST", "/config") => {
            if !request.peer_loopback {
                return Err((403, "该接口仅限本机访问".into()));
            }
            let settings = Store::new()
                .load()
                .map_err(|_| legacy("无法读取设置。".into()))?;
            Ok(Output::Data(json!({
                "server_port": settings.server_port,
                "server_enabled": settings.server_enabled,
                "local_only": settings.local_only,
                "server_lan": settings.server_lan,
                "server_auth_required": settings.server_auth_required,
                "translate_service": settings.translate_service,
                "dictionary_service": settings.dictionary_service,
                "recognize_service": settings.recognize_service,
                "tts_service": settings.tts_service,
                "parallel_translation": settings.parallel_translation,
                "writing_service": settings.writing_service,
                "http_collection": settings.http_collection,
                "my_language": settings.my_language,
                "foreign_language": settings.foreign_language
            })))
        }
        ("GET" | "POST", "/services") => {
            let args = if request.method == "GET" {
                query_args(request, &["check", "local_only"]).map_err(legacy)?
            } else {
                parse_request_json(request).map_err(legacy)?
            };
            let mut data = Tool::Services
                .http_with_credentials(args, policy.credentials())
                .map_err(legacy)?;
            if let Output::Data(catalog) = &mut data {
                catalog["endpoints"] = discovery::endpoints(catalog["can_collect"] == true);
            }
            Ok(data)
        }
        ("GET", "/translate") => {
            let args = query_args(request, &["local_only"]).map_err(legacy)?;
            Tool::Translate
                .http_with_credentials(args, policy.credentials())
                .map_err(legacy)
        }
        ("POST", "/selection_translate") => {
            if !request.peer_loopback {
                return Err((403, "选区翻译仅限本机访问".into()));
            }
            let selection = crate::platform::app::frontmost_application()
                .and_then(|app| crate::state::read_selection(&app.pid));
            let text = selection.ok_or_else(|| legacy("没有选中文字".into()))?;
            let mut args = parse_request_json(request).map_err(legacy)?;
            if !args.is_object() {
                return Err(legacy("请传入 JSON 对象。".into()));
            }
            args["text"] = json!(text);
            Tool::Translate
                .http_with_credentials(args, policy.credentials())
                .map_err(legacy)
        }
        ("POST", "/input_translate") => {
            if !request.peer_loopback {
                return Err((403, "浮窗输入仅限本机访问".into()));
            }
            let body = parse_request_json(request).map_err(legacy)?;
            let text = string_field(&body, "text").ok_or_else(|| legacy("text 不能为空".into()))?;
            if body.get("service").is_some() || body.get("local_only").is_some() {
                return Err(legacy(
                    "面板使用应用设置。指定服务或仅限本机处理时请使用 /translate。".into(),
                ));
            }
            let (input, accepted) = PanelInput::new(text, policy);
            if send_to_ui(UiRequest::Translate(input)) {
                accepted
                    .recv_timeout(PANEL_ACCEPT_TIMEOUT)
                    .map_err(|_| (503, "浮窗暂不可用，请稍后重试。".to_string()))?
                    .map_err(|message| (503, message.to_string()))?;
                Ok(Output::Data(json!("ok")))
            } else {
                Tool::Translate
                    .http_with_credentials(body, policy.credentials())
                    .map_err(legacy)
            }
        }
        ("POST", path) => {
            let tool = Tool::ALL
                .iter()
                .copied()
                .find(|tool| *tool != Tool::Services && tool.path() == path)
                .ok_or_else(|| (404, "没有这个接口".to_string()))?;
            let mut args = parse_request_json(request).map_err(|message| {
                let status = match tool {
                    Tool::Translate | Tool::Batch | Tool::Ocr | Tool::OcrTranslate => input_status,
                    _ => 400,
                };
                (status, message)
            })?;
            let extension = request
                .cors_origin
                .as_deref()
                .is_some_and(|origin| origin.starts_with("chrome-extension://"));
            if extension && tool == Tool::Batch && args.get("service").is_some() {
                return Err((403, "网页扩展使用桌面默认翻译服务。".into()));
            }
            if policy.auth_required && extension && !request.authenticated {
                if args.get("local_only").and_then(Value::as_bool) != Some(true) {
                    return Err((
                        401,
                        "已开启访问令牌保护；未携带令牌的网页扩展仅允许勾选「仅本机处理」的请求。"
                            .into(),
                    ));
                }
                if let Some(fields) = args.as_object_mut() {
                    fields.insert("local_only".into(), json!(true));
                }
            }

            // Accept the older `image` spelling and normalize it to the
            // documented, schema-validated `image_base64` field.
            if let Some(fields) = args.as_object_mut()
                && !fields.contains_key("image_base64")
                && let Some(image) = fields.remove("image")
            {
                fields.insert("image_base64".into(), image);
            }

            let legacy_capture = !versioned
                && args
                    .as_object()
                    .is_some_and(|fields| fields.keys().all(|key| key == "to"));
            if matches!(tool, Tool::Ocr | Tool::OcrTranslate)
                && (legacy_capture || args.get("screenshot").is_some())
            {
                if request.console_call {
                    return Err((403, "请在试用台选择本机图片。".into()));
                }
                if !request.peer_loopback {
                    return Err((403, "交互截图仅限本机访问".into()));
                }
                let Some(fields) = args.as_object_mut() else {
                    return Err(legacy("请传入 JSON 对象。".into()));
                };
                if !legacy_capture
                    && (fields.get("screenshot") != Some(&Value::Bool(true))
                        || fields.contains_key("image_base64"))
                {
                    return Err(legacy(
                        "请单独传入 screenshot: true 或 image_base64。".into(),
                    ));
                }
                fields.remove("screenshot");
                return tool
                    .call_with_image(args, policy.credentials(), &|| {
                        let path = crate::platform::capture::capture_interactively()
                            .map_err(|error| error.to_string())?;
                        let image = std::fs::read(&path);
                        let _ = std::fs::remove_file(&path);
                        image.map_err(|_| "无法读取截图。".to_string())
                    })
                    .map_err(legacy);
            }

            // AppKit's text and image drawing APIs require the main thread.
            #[cfg(target_os = "macos")]
            if tool == Tool::Card {
                let (reply, receiver) = std::sync::mpsc::sync_channel(1);
                if !send_to_ui(UiRequest::Card { args, reply }) {
                    return Err((500, "绘图服务尚未就绪。".into()));
                }
                return receiver
                    .recv_timeout(Duration::from_secs(10))
                    .map_err(|_| (500, "分享卡绘制未完成，请重试。".into()))?
                    .map_err(|message| (400, message));
            }

            let status = match tool {
                Tool::Translate | Tool::Batch | Tool::Ocr | Tool::OcrTranslate => input_status,
                Tool::Collect => 403,
                _ => 400,
            };
            tool.http_with_credentials(args, policy.credentials())
                .map_err(|message| (status, message))
        }
        _ => Err((404, "没有这个接口".into())),
    }
}

fn query_args(request: &Request, flags: &[&str]) -> Result<Value, String> {
    let mut args = json!(request.query);
    for &key in flags {
        if let Some(value) = request.query.get(key) {
            args[key] = json!(
                value
                    .parse::<bool>()
                    .map_err(|_| format!("{key} 应为 true 或 false。"))?
            );
        }
    }
    Ok(args)
}

fn parse_request_json(request: &Request) -> Result<Value, String> {
    if request.body.is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    serde_json::from_slice(&request.body).map_err(|_| "请求体不是有效的 JSON".to_string())
}

fn string_field(body: &Value, key: &str) -> Option<String> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn ok(data: Value) -> Value {
    json!({"code": 200, "data": data})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_snapshots_follow_settings_and_fail_fast_during_authorization() {
        let mut settings = Settings::default();
        settings.model.endpoint = "https://example.test/v1/chat/completions".into();
        settings.model.model = "example".into();
        settings.model.auth = Some(config::ModelAuthentication::Bearer);
        let secrets = ribotran_core::keychain::ServiceSecrets::new();
        let snapshot = |access, key: &str| {
            ServerPolicy::from_settings(
                &settings,
                None,
                access,
                &CredentialIssues {
                    model: (access == CredentialAccess::Denied)
                        .then_some(ribotran_core::keychain::KeychainError::Denied),
                    ..Default::default()
                },
                key,
                &secrets,
            )
            .credentials()
            .unwrap()
            .clone()
        };
        let pending = snapshot(CredentialAccess::Pending, "");
        let denied = snapshot(CredentialAccess::Denied, "");
        let ready = snapshot(CredentialAccess::Ready, "fixture");
        let deleted = snapshot(CredentialAccess::Ready, "");
        for credentials in [&pending, &denied, &deleted] {
            assert!(credentials.model_key(&settings).is_err());
        }
        assert_eq!(
            pending.model_key(&settings).unwrap_err(),
            crate::state::CREDENTIAL_WAIT
        );
        assert!(denied.model_key(&settings).unwrap_err().contains("授权"));
        assert!(
            deleted
                .model_key(&settings)
                .unwrap_err()
                .contains("API Key")
        );
        assert_eq!(ready.model_key(&settings), Ok("fixture"));
        settings.model.endpoint = "https://another.test/v1/chat/completions".into();
        assert!(ready.model_key(&settings).is_err());
        settings.model.auth = Some(config::ModelAuthentication::None);
        for credentials in [&pending, &ready, &denied] {
            assert_eq!(credentials.model_key(&settings), Ok(""));
        }
    }

    #[test]
    fn failure_is_confined_to_the_selected_service_and_blocks_partial_secrets() {
        use ribotran_core::keychain::{KeychainError, ServiceSecrets};
        use ribotran_core::service::ServiceKind::{Recognize, Translate};
        let mut settings = Settings::default();
        settings.model.endpoint = "https://fixture.example/v1".into();
        settings.model.model = "test-model".into();
        let issues = CredentialIssues {
            services: [((Recognize, "tencent".into()), KeychainError::Denied)].into(),
            ..Default::default()
        };
        let keys = ServiceSecrets::from([
            (
                (Recognize, "tencent".into(), "secret_id".into()),
                "partial".into(),
            ),
            (
                (Translate, "tencent".into(), "secret_key".into()),
                "fixture".into(),
            ),
        ]);
        let policy = ServerPolicy::from_settings(
            &settings,
            None,
            CredentialAccess::Denied,
            &issues,
            "",
            &keys,
        );
        let snapshot = policy.credentials().unwrap();
        assert!(
            snapshot
                .model_key(&settings)
                .unwrap_err()
                .contains("API Key")
        );
        assert_eq!(
            snapshot
                .secrets_for(&settings, Translate, "tencent")
                .unwrap()
                .len(),
            1
        );
        let error = snapshot
            .secrets_for(&settings, Recognize, "tencent")
            .unwrap_err();
        assert!(error.contains("重试"));
        assert!(!error.contains("partial"));
        let pending = ServerPolicy::from_settings(
            &settings,
            None,
            CredentialAccess::Pending,
            &issues,
            "",
            &keys,
        );
        let pending = pending.credentials().unwrap();
        assert_eq!(
            pending
                .secrets_for(&settings, Translate, "tencent")
                .unwrap()
                .len(),
            1,
            "retrying OCR must leave the loaded translation provider available"
        );
        assert!(
            pending
                .secrets_for(&settings, Recognize, "system")
                .unwrap()
                .is_empty()
        );
        assert!(
            pending
                .secrets_for(&settings, Recognize, "tencent")
                .is_err()
        );
    }

    #[test]
    fn service_secrets_are_bound_to_their_configuration() {
        let kind = ribotran_core::service::ServiceKind::Translate;
        let mut settings = Settings::default();
        let mut entry = ribotran_core::service::ServiceEntry::new(kind, "deepl");
        settings.set_service_entry(entry.clone());
        let secrets = ribotran_core::keychain::ServiceSecrets::from([(
            (kind, "deepl".into(), "key".into()),
            "fixture".into(),
        )]);
        let policy = ServerPolicy::from_settings(
            &settings,
            None,
            CredentialAccess::Ready,
            &CredentialIssues::default(),
            "",
            &secrets,
        );
        let credentials = policy.credentials().unwrap();
        assert_eq!(
            credentials
                .secrets_for(&settings, kind, "deepl")
                .unwrap()
                .get(&(kind, "deepl".into(), "key".into()))
                .map(String::as_str),
            Some("fixture")
        );
        entry
            .options
            .insert("custom_url".into(), "https://example.test".into());
        settings.set_service_entry(entry);
        assert!(credentials.secrets_for(&settings, kind, "deepl").is_err());
    }

    #[test]
    fn server_answers_and_releases_its_port_on_drop() {
        let server = start(0, ServerPolicy::default()).unwrap();
        let addr = server.local;
        assert_eq!(server.port(), addr.port());
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write!(client, "GET / HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"));
        assert!(reply.contains("RiboTran"));
        drop(client);
        drop(server);
        for _ in 0..100 {
            if TcpStream::connect_timeout(&addr, Duration::from_millis(20)).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("server continued listening after drop");
    }

    #[test]
    fn dropping_server_releases_port_for_immediate_rebind() {
        let server = start(0, ServerPolicy::default()).unwrap();
        let port = server.port();
        drop(server);
        let rebound = start(port, ServerPolicy::default()).unwrap();
        assert_eq!(rebound.port(), port);
    }

    #[test]
    fn an_alternative_port_leaves_the_running_service_alone() {
        let server = start(0, ServerPolicy::default()).unwrap();
        let alternative = available_port().unwrap();
        assert_ne!(alternative, 0);
        assert_ne!(server.port(), alternative);
        let (status, _, _) = test_local_endpoint(server.port(), None, "GET", "/", None).unwrap();
        assert_eq!(status, 200);
    }

    #[test]
    fn lan_mode_requires_an_access_token() {
        let policy = ServerPolicy {
            lan: true,
            auth_required: false,
            token: None,
            ..Default::default()
        };
        assert!(start(0, policy).is_err());

        let policy_missing_token = ServerPolicy {
            lan: true,
            auth_required: true,
            token: None,
            ..Default::default()
        };
        assert!(start(0, policy_missing_token).is_err());
    }

    #[test]
    fn browser_access_is_limited_to_extension_and_allowed_origins() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let policy = ServerPolicy {
            allowed_origins: vec!["http://localhost:3000".to_string()],
            ..Default::default()
        };
        let check = |method: &str, path: &str, headers: &str| {
            let mut client = TcpStream::connect(addr).unwrap();
            let (server, peer) = listener.accept().unwrap();
            write!(
                client,
                "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{headers}\r\n"
            )
            .unwrap();
            read_request(&server, peer, &policy)
                .err()
                .map(|(status, _, _)| status)
        };
        let local = format!(
            "Origin: http://{addr}\r\nSec-Fetch-Site: same-origin\r\nX-RiboTran-Console: 1\r\n"
        );
        for tool in Tool::exposed(false) {
            assert_eq!(check("POST", &format!("/v1{}", tool.path()), &local), None);
        }
        assert_eq!(check("GET", "/openapi.json", &local), None);
        assert_eq!(
            check(
                "GET",
                "/openapi.json",
                "Sec-Fetch-Site: same-origin\r\nX-RiboTran-Console: 1\r\n"
            ),
            None
        );
        for path in [
            "/v1/collect",
            "/config",
            "/v1/config",
            "/v1/selection_translate",
            "/input_translate",
            "/lookup",
        ] {
            assert_eq!(check("POST", path, &local), Some(403));
        }
        for invalid in [
            local.replace("same-origin", "cross-site"),
            local.replace(&addr.to_string(), "localhost:3000"),
            local.replace("X-RiboTran-Console: 1\r\n", ""),
            "X-RiboTran-Console: 1\r\n".to_string(),
        ] {
            assert_eq!(check("POST", "/v1/lookup", &invalid), Some(403));
        }
        assert_eq!(check("GET", "/console", "Sec-Fetch-Site: none\r\n"), None);
        assert_eq!(
            check("GET", "/console", "Origin: http://localhost:3000\r\n"),
            Some(403)
        );
        let extension = "Origin: chrome-extension://abc\r\nSec-Fetch-Site: none\r\n";
        assert_eq!(check("POST", "/page_translate", extension), None);
        assert_eq!(check("POST", "/selection_translate", extension), Some(403));
        assert_eq!(check("POST", "/translate", ""), None);
        assert_eq!(
            check("POST", "/config", "Sec-Fetch-Site: cross-site\r\n"),
            Some(403)
        );
        assert_eq!(
            check("POST", "/page_translate", "Origin: null\r\n"),
            Some(403)
        );
        assert_eq!(
            check(
                "POST",
                "/translate",
                "Origin: http://localhost:3000\r\nSec-Fetch-Site: cross-site\r\n"
            ),
            None
        );
        assert_eq!(
            check("OPTIONS", "/translate", "Origin: http://localhost:3000\r\n"),
            None
        );
        assert_eq!(
            check("OPTIONS", "/translate", "Origin: https://evil.example\r\n"),
            Some(403)
        );
        assert_eq!(
            check(
                "OPTIONS",
                "/translate",
                "Origin: chrome-extension://abc\r\n"
            ),
            Some(403)
        );
        assert_eq!(
            check(
                "OPTIONS",
                "/page_translate",
                "Origin: chrome-extension://abc\r\n"
            ),
            None
        );
        assert_eq!(
            check("OPTIONS", "/", "Origin: https://example.org\r\n"),
            None
        );
        assert_eq!(
            check("POST", "/translate", "Content-Length: invalid\r\n"),
            Some(400)
        );
        assert_eq!(
            check("POST", "/translate", "Transfer-Encoding: gzip, chunked\r\n"),
            Some(411)
        );
    }

    #[test]
    fn malformed_request_lines_and_headers_are_rejected() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let policy = ServerPolicy::default();
        let check_raw = |raw: &str| {
            let mut client = TcpStream::connect(addr).unwrap();
            let (server, peer) = listener.accept().unwrap();
            client.write_all(raw.as_bytes()).unwrap();
            read_request(&server, peer, &policy)
                .err()
                .map(|(status, _, _)| status)
        };
        assert_eq!(
            check_raw(&format!("get / HTTP/1.1\r\nHost: {addr}\r\n\r\n")),
            Some(400)
        );
        assert_eq!(
            check_raw(&format!("GET / HTTP/2.0\r\nHost: {addr}\r\n\r\n")),
            Some(400)
        );
        assert_eq!(
            check_raw(&format!(
                "GET / HTTP/1.1\r\nHost: {addr}\r\nBadHeaderLine\r\n\r\n"
            )),
            Some(400)
        );
        assert_eq!(
            check_raw(&format!(
                "GET / HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://a.test\rX-Evil: 1\r\n\r\n"
            )),
            Some(400)
        );
    }

    #[test]
    fn host_header_handles_case_ipv6_and_lan_rules() {
        assert!(valid_host_header("LocalHost:60828", 60828, false));
        assert!(valid_host_header("[::1]:60828", 60828, false));
        assert!(!valid_host_header("evil.example:60828", 60828, false));
        assert!(valid_host_header("192.168.1.10:60828", 60828, true));
        assert!(valid_host_header("[fe80::1]:60828", 60828, true));
        assert!(!valid_host_header("[not-ipv6]:60828", 60828, true));
        assert!(!valid_host_header("user@192.168.1.10:60828", 60828, true));
    }

    #[test]
    fn token_auth_protects_endpoints_and_allows_valid_headers() {
        let policy = ServerPolicy {
            lan: false,
            auth_required: true,
            token: Some("rt_secret_token".to_string()),
            allowed_origins: vec!["http://localhost:3000".to_string()],
            ..Default::default()
        };
        let server = start(0, policy).unwrap();
        let port = server.port();

        // Public health probe stays open.
        let (status, _, body) = test_local_endpoint(port, None, "GET", "/", None).unwrap();
        assert_eq!(status, 200);
        assert!(body.contains("RiboTran"));

        // Protected endpoint without token -> 401.
        let (status, _, _) = test_local_endpoint(port, None, "GET", "/services", None).unwrap();
        assert_eq!(status, 401);

        // Wrong token -> 401.
        let (status, _, _) =
            test_local_endpoint(port, Some("wrong"), "GET", "/services", None).unwrap();
        assert_eq!(status, 401);

        // Valid Bearer token -> 200 with capability list.
        let (status, _, body) =
            test_local_endpoint(port, Some("rt_secret_token"), "GET", "/services", None).unwrap();
        assert_eq!(status, 200);
        assert!(body.contains("\"translate\""));
        assert!(body.contains("\"actions\""));
        assert!(!body.contains("rt_secret_token"));

        // Valid X-RiboTran-Token header also works.
        let mut client = TcpStream::connect(server.local).unwrap();
        write!(
            client,
            "GET /services HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-RiboTran-Token: rt_secret_token\r\n\r\n"
        )
        .unwrap();
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"));

        // Unauthenticated chrome-extension:// cannot request remote translation when auth_required=true.
        let mut client = TcpStream::connect(server.local).unwrap();
        let body = r#"{"texts":["hello"],"local_only":false}"#;
        write!(
            client,
            "POST /v1/page_translate HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: chrome-extension://rogue\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 401"), "{reply}");
    }

    #[test]
    fn invalid_json_body_returns_clear_error_on_post_endpoints() {
        let request = Request {
            method: "POST".into(),
            path: "/translate".into(),
            query: BTreeMap::new(),
            body: b"{broken".to_vec(),
            peer_loopback: true,
            console_call: false,
            authenticated: true,
            cors_origin: None,
        };
        let policy = ServerPolicy::default();
        let (status, message) = route(&request, &policy).unwrap_err();
        assert_eq!(status, 200);
        assert!(message.contains("JSON"));
        let versioned = Request {
            path: "/v1/translate".into(),
            ..request
        };
        assert_eq!(route(&versioned, &policy).unwrap_err().0, 400);
        let screenshot = Request {
            path: "/v1/ocr_recognize".into(),
            body: br#"{"screenshot":true}"#.to_vec(),
            console_call: true,
            ..versioned
        };
        assert_eq!(route(&screenshot, &policy).unwrap_err().0, 403);
    }

    #[test]
    fn console_serves_public_static_assets_and_protects_tool_data() {
        let server = start(
            0,
            ServerPolicy {
                auth_required: true,
                token: Some("private_test_token".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let request = |path: &str, headers: &str| {
            let mut client = TcpStream::connect(server.local).unwrap();
            write!(
                client,
                "GET {path} HTTP/1.1\r\nHost: {}\r\n{headers}\r\n",
                server.local
            )
            .unwrap();
            let mut reply = String::new();
            client.read_to_string(&mut reply).unwrap();
            assert!(!reply.contains("private_test_token"));
            assert!(reply.contains("Cache-Control: no-store"));
            reply
        };
        for path in [
            "/console",
            "/console/",
            "/console/app.js",
            "/console/client.js",
            "/console/style.css",
            "/console/brand.svg",
        ] {
            let response = request(path, "");
            assert!(response.starts_with("HTTP/1.1 200"));
            assert!(response.contains("frame-ancestors 'none'"));
            assert!(response.contains("connect-src 'self'"));
        }
        let headers = "Sec-Fetch-Site: same-origin\r\nX-RiboTran-Console: 1\r\n";
        assert!(request("/openapi.json", headers).starts_with("HTTP/1.1 401"));
        let auth = format!("{headers}Authorization: Bearer private_test_token\r\n");
        assert!(request("/skill.md", headers).starts_with("HTTP/1.1 401"));
        let skill = request("/skill.md", &auth);
        assert!(skill.starts_with("HTTP/1.1 200"));
        assert!(skill.contains("text/markdown; charset=utf-8"));
        assert!(skill.contains(&format!("http://{}/openapi.json", server.local)));
        assert!(skill.contains("RIBOTRAN_TOKEN"));
        assert!(!skill.contains("private_test_token"));
        assert!(!skill.contains("/collect"));
        assert!(skill.len() < 4096);
        for tool in crate::api::Tool::exposed(false) {
            assert!(skill.contains(&format!(" /v1{}`", tool.path())));
        }
        let spec = request("/openapi.json", &auth);
        assert!(spec.starts_with("HTTP/1.1 200"));
        assert!(spec.contains("bearerAuth"));
        assert!(spec.contains(&format!("http://{}/v1", server.local)));
        let headers = BTreeMap::from([("authorization".to_string(), "Bearer测试".into())]);
        assert_eq!(extract_token(&headers), None);
    }

    #[test]
    fn panel_confirms_acceptance_and_rejects_expired_or_busy_requests() {
        let policy = ServerPolicy::default();
        let (mut input, reply) = PanelInput::new("old".into(), &policy);
        input.expires = Instant::now();
        input.dispatch(|_| panic!("expired input reached the panel"));
        assert!(reply.recv().unwrap().is_err());
        for accepted in [false, true] {
            let (input, reply) = PanelInput::new("current".into(), &policy);
            input.dispatch(|text| {
                assert_eq!(text, "current");
                accepted
            });
            assert_eq!(reply.recv().unwrap().is_ok(), accepted);
        }
    }

    #[test]
    fn live_workers_lose_the_old_policy_on_change_and_shutdown() {
        let snapshot = || {
            ServerPolicy::from_settings(
                &Settings::default(),
                None,
                CredentialAccess::Ready,
                &CredentialIssues::default(),
                "",
                &Default::default(),
            )
        };
        let old = snapshot();
        let server = start(0, old.clone()).unwrap();
        let worker = old.credentials().unwrap().clone();
        let (input, reply) = PanelInput::new("queued".into(), &old);
        let current = snapshot();
        assert!(worker.ensure_current().is_ok());
        server.update_policy(current.clone());
        input.dispatch(|_| panic!("revoked input reached the panel"));
        assert!(reply.recv().unwrap().is_err());
        assert!(worker.ensure_current().is_err());
        assert!(worker.model_key(&Settings::default()).is_err());
        assert!(
            worker
                .secrets_for(
                    &Settings::default(),
                    ribotran_core::service::ServiceKind::Translate,
                    "google"
                )
                .is_err()
        );
        assert!(current.credentials().unwrap().ensure_current().is_ok());
        drop(server);
        assert!(current.credentials().unwrap().ensure_current().is_err());
    }

    #[test]
    fn in_flight_request_expires_when_access_changes() {
        let server = start(0, ServerPolicy::default()).unwrap();
        let mut client = TcpStream::connect(server.local).unwrap();
        write!(
            client,
            "POST /v1/services HTTP/1.1\r\nHost: {}\r\nContent-Length: 2\r\n\r\n",
            server.local
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Arc::strong_count(&server.policy.read().unwrap()) < 2 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        server.update_policy(ServerPolicy {
            auth_required: true,
            token: Some("new".into()),
            ..Default::default()
        });
        client.write_all(b"{}").unwrap();
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 503"));
        assert!(!reply.contains("endpoints"));
    }

    #[test]
    fn settings_preview_handles_files_and_malformed_responses() {
        let image = b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 4096\r\n\r\n\x89PNG\0\xff";
        let (status, output) = format_test_reply(image).unwrap();
        assert_eq!(status, 200);
        assert!(output.contains("PNG") && output.contains("4.0 KB"));
        assert!(format_test_reply(b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\n\r\n").is_err());
        assert!(format_test_reply(b"HTTP/1.1 200 OK\r\n\r\nnot json").is_err());
        let err = b"HTTP/1.1 400 Bad Request\r\n\r\n{\"message\":\"bad\"}";
        assert_eq!(format_test_reply(err).unwrap().0, 400);
    }

    #[test]
    fn remote_peers_cannot_access_loopback_only_endpoints() {
        let remote = Request {
            method: "GET".into(),
            path: "/config".into(),
            query: BTreeMap::new(),
            body: Vec::new(),
            peer_loopback: false,
            console_call: false,
            authenticated: true,
            cors_origin: None,
        };
        assert_eq!(route(&remote, &ServerPolicy::default()).unwrap_err().0, 403);

        let remote_selection = Request {
            method: "POST".into(),
            path: "/selection_translate".into(),
            ..remote
        };
        assert_eq!(
            route(&remote_selection, &ServerPolicy::default())
                .unwrap_err()
                .0,
            403
        );
    }
}
