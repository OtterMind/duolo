//! 手机上打开电脑本机的网页（Agent 起的开发服务器，`http://localhost:3000` 这种）。约定见 docs/mobile.md「打开电脑上的网页」，
//! 样例在 mobile/contract/localhost.json。
//!
//! 手机的网页视图把每个请求经端到端加密的通道发来（`http_request`），这里代为请求本机的这个端口，
//! 响应分段发回（`http_response`）。服务器只转发密文，看不到网页的内容。
//!
//! 安全上：
//! - 只连 127.0.0.1 / ::1：手机只给端口和路径，给不了主机，借不到局域网里别的机器；
//! - 不跟随重定向（交给手机，手机也只跟到本机地址）、不用系统代理；
//! - 只有配好对的手机（能解开消息的）才到得了这里；电脑设置 → 手机里可以关掉；
//! - 请求、响应的大小，同时进行的请求数，等待的时间都有上限；
//! - 防重放：服务器看不懂内容，但能把截下的密文再发一遍（再提交一次表单、再删一次）。请求带着手机发出的时间
//!   `at`，太旧、太新的不发；窗口内同一个编号只发一次（[`Recent`]）。
//!
//! 不支持 WebSocket（开发服务器的热更新），手机上点刷新即可。

use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::wire::{Packet, VERSION};
use serde::{Deserialize, Serialize};

use crate::crypto;

/// 响应正文每段多少字节（加密前）。base64 后加上头部，一条消息不超过 [`crate::desk::MAX_PLAIN`]。
pub const CHUNK: usize = 96 * 1024;
/// 一个响应最多多大。
pub const MAX_RESPONSE: usize = 8 * 1024 * 1024;
/// 请求正文最多多大（一条消息装得下）。
pub const MAX_REQUEST_BODY: usize = 96 * 1024;
/// 同时在请求本机的个数。
pub const RUNNING: usize = 6;
/// 在排队的最多几个，再多的直接回 `localhostBusy`。
pub const WAITING: usize = 32;
/// 等本机的服务最多多久（连接、发请求、读完响应）。
pub const TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// 请求、响应的头加起来最多多大，多出来的丢掉。
const MAX_HEADERS: usize = 32 * 1024;
const MAX_PATH: usize = 8 * 1024;
/// 请求的 `at` 和电脑的时间最多差多久（毫秒）。留够手机、电脑时钟的偏差。
pub const WINDOW_MS: u64 = 10 * 60 * 1000;
/// 记住多少个处理过的请求编号；再多时说明来得太快，回 `localhostBusy`。
const MAX_RECENT: usize = 50_000;

/// 错误码（文案是 `error.<code>`）。
pub mod code {
    /// 电脑设置里关掉了。
    pub const OFF: &str = "localhostOff";
    pub const BAD_REQUEST: &str = "localhostBadRequest";
    /// 这个端口上没有服务。
    pub const UNREACHABLE: &str = "localhostUnreachable";
    pub const TIMEOUT: &str = "localhostTimeout";
    pub const TOO_LARGE: &str = "localhostTooLarge";
    pub const BUSY: &str = "localhostBusy";
}

/// 手机发来的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PhoneLocal {
    HttpRequest(HttpRequest),
}

/// 发给手机的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DesktopLocal {
    HttpResponse(HttpResponse),
}

/// 网页视图里的一个请求。`path` 带着查询串；`body` 是 base64。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpRequest {
    pub id: String,
    /// 手机发出的时间（Unix 毫秒），用来拒绝重放。旧版本的手机不带。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    pub port: u16,
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: String,
}

/// 响应的一段。第 0 段带状态码和头（或者错误码），`last` 是最后一段的序号，手机凑齐了才交给网页。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpResponse {
    pub id: String,
    pub part: u32,
    pub last: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<Vec<(String, String)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub body: String,
}

/// 解出手机发来的请求。别的消息、更新的版本返回空。
pub fn decode(plaintext: &[u8]) -> Option<HttpRequest> {
    let packet: Packet<PhoneLocal> = serde_json::from_slice(plaintext).ok()?;
    let PhoneLocal::HttpRequest(request) = packet.message;
    (packet.v == VERSION).then_some(request)
}

pub fn encode(response: HttpResponse) -> Vec<u8> {
    serde_json::to_vec(&Packet::new(DesktopLocal::HttpResponse(response))).expect("messages serialize")
}

/// 核对过、可以发给本机的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub port: u16,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// 本机回的响应。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

const METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// 请求里不往本机转的头：逐跳的、长度和压缩（重新算）、代理相关的。
const DROP_REQUEST: [&str; 12] = [
    "host",
    "connection",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "accept-encoding",
    "expect",
];

/// 响应里不往手机转的头：逐跳的、长度和压缩（已经解开了）、只对真的 https 网站有意义的。
const DROP_RESPONSE: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "content-encoding",
    "alt-svc",
    "strict-transport-security",
];

/// 核对手机发来的请求：只要端口和路径，路径必须以 `/` 开头（不然 `@evil.com` 这种会被当成主机）。
pub fn check(request: &HttpRequest) -> Result<Checked, &'static str> {
    let method = request.method.to_ascii_uppercase();
    let path_ok = request.path.starts_with('/')
        && request.path.len() <= MAX_PATH
        && request.path.bytes().all(|b| b.is_ascii_graphic());
    if request.port == 0 || !METHODS.contains(&method.as_str()) || !path_ok {
        return Err(code::BAD_REQUEST);
    }
    let body = if request.body.is_empty() {
        Vec::new()
    } else {
        crypto::from_base64(&request.body).map_err(|_| code::BAD_REQUEST)?
    };
    if body.len() > MAX_REQUEST_BODY {
        return Err(code::TOO_LARGE);
    }
    Ok(Checked {
        port: request.port,
        method,
        path: request.path.clone(),
        headers: request_headers(&request.headers, request.port),
        body,
    })
}

/// 转给本机的头。网页在手机上的地址不是 `http://localhost`，`Origin`、`Referer` 换回本机的，
/// 开发服务器的同源检查（Vite 的 allowedHosts、Next.js 的 Server Actions）才认。
fn request_headers(headers: &[(String, String)], port: u16) -> Vec<(String, String)> {
    let origin = format!("http://localhost:{port}");
    let mut out = Vec::new();
    let mut size = 0;
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        if !valid_header(&name, value) || DROP_REQUEST.contains(&name.as_str()) || name.starts_with("proxy-") {
            continue;
        }
        let value = match name.as_str() {
            "origin" => origin.clone(),
            "referer" => format!("{origin}{}", path_of(value)),
            _ => value.clone(),
        };
        size += name.len() + value.len();
        if size > MAX_HEADERS {
            break;
        }
        out.push((name, value));
    }
    out
}

/// 地址里主机后面的部分（`duolo-local://localhost:3000/a?b` → `/a?b`）。
fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.find('/').map_or("/", |at| &rest[at..])
}

fn valid_header(name: &str, value: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        && !value.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
}

/// 发回手机的头。
fn response_headers<'a>(headers: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut size = 0;
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        if DROP_RESPONSE.contains(&name.as_str()) || name.starts_with("proxy-") {
            continue;
        }
        size += name.len() + value.len();
        if size > MAX_HEADERS {
            break;
        }
        out.push((name, value.to_string()));
    }
    out
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            // 不走系统代理：代理那边的 localhost 不是这台电脑。
            .proxy(None)
            // 重定向交给手机：跟着跳就可能跳出本机。
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .user_agent(ureq::config::AutoHeaderValue::None)
            .build()
            .into()
    })
}

/// 请求本机的这个端口。先试 127.0.0.1，没有人听再试 ::1（Vite 等只听 `localhost` 时常常是 IPv6）。
pub fn fetch(request: &Checked) -> Result<Fetched, &'static str> {
    match send(request, "127.0.0.1") {
        Err(err) if refused(&err) => send(request, "[::1]"),
        result => result,
    }
    .map_err(|err| error_code(&err))
}

fn send(request: &Checked, host: &str) -> Result<Fetched, ureq::Error> {
    let port = request.port;
    let mut builder = ureq::http::Request::builder()
        .method(request.method.as_str())
        .uri(format!("http://{host}:{port}{}", request.path))
        // 开发服务器只认 localhost 这个名字（Vite、webpack 的主机检查）。
        .header("host", format!("localhost:{port}"));
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    let needs_body = !request.body.is_empty() || matches!(request.method.as_str(), "POST" | "PUT" | "PATCH");
    let mut response =
        if needs_body { agent().run(builder.body(request.body.clone())?)? } else { agent().run(builder.body(())?)? };
    let status = response.status().as_u16();
    let headers = response_headers(
        response.headers().iter().filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?))),
    );
    let body = if request.method == "HEAD" {
        Vec::new()
    } else {
        response.body_mut().with_config().limit(MAX_RESPONSE as u64).read_to_vec()?
    };
    Ok(Fetched { status, headers, body })
}

/// 没连上（没有人听这个端口），还没发出请求，换个地址再试不会重复执行。
fn refused(err: &ureq::Error) -> bool {
    match err {
        ureq::Error::ConnectionFailed => true,
        ureq::Error::Io(e) => matches!(
            e.kind(),
            std::io::ErrorKind::ConnectionRefused
                | std::io::ErrorKind::AddrNotAvailable
                | std::io::ErrorKind::NetworkUnreachable
        ),
        _ => false,
    }
}

fn error_code(err: &ureq::Error) -> &'static str {
    match err {
        ureq::Error::Timeout(_) => code::TIMEOUT,
        ureq::Error::BodyExceedsLimit(_) => code::TOO_LARGE,
        ureq::Error::Http(_) | ureq::Error::BadUri(_) => code::BAD_REQUEST,
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => code::TIMEOUT,
        _ => code::UNREACHABLE,
    }
}

/// 把结果分成几段发回。
pub fn frames(id: &str, result: Result<Fetched, &str>) -> Vec<HttpResponse> {
    let fetched = match result {
        Ok(fetched) => fetched,
        Err(error) => {
            return vec![HttpResponse {
                id: id.to_string(),
                part: 0,
                last: 0,
                status: None,
                headers: None,
                error: Some(error.to_string()),
                body: String::new(),
            }]
        }
    };
    let chunks: Vec<&[u8]> = if fetched.body.is_empty() { vec![&[]] } else { fetched.body.chunks(CHUNK).collect() };
    let last = (chunks.len() - 1) as u32;
    let mut head = Some((fetched.status, fetched.headers));
    chunks
        .into_iter()
        .enumerate()
        .map(|(part, chunk)| {
            let head = head.take();
            HttpResponse {
                id: id.to_string(),
                part: part as u32,
                last,
                status: head.as_ref().map(|h| h.0),
                headers: head.map(|h| h.1),
                error: None,
                body: crypto::base64(chunk),
            }
        })
        .collect()
}

/// 同时进行的请求数。排队的在后台线程里等，不挡住收发。
#[derive(Debug, Default)]
pub struct Gate {
    state: Mutex<(usize, usize)>,
    freed: Condvar,
}

/// 排上队了；[`Ticket::wait`] 等到轮到自己。
#[derive(Debug)]
pub struct Ticket {
    gate: Arc<Gate>,
    running: bool,
}

impl Gate {
    /// 排队。人太多时返回空。
    pub fn admit(self: &Arc<Self>) -> Option<Ticket> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (running, waiting) = *state;
        if running + waiting >= RUNNING + WAITING {
            return None;
        }
        state.1 += 1;
        Some(Ticket { gate: Arc::clone(self), running: false })
    }
}

impl Ticket {
    /// 等到轮到自己（等太久返回 false）。
    pub fn wait(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.gate.state.lock().unwrap_or_else(|e| e.into_inner());
        while state.0 >= RUNNING {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            state = self.gate.freed.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        state.0 += 1;
        state.1 -= 1;
        self.running = true;
        true
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut state = self.gate.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.running {
            state.0 -= 1;
        } else {
            state.1 -= 1;
        }
        drop(state);
        self.gate.freed.notify_one();
    }
}

/// 窗口内处理过的请求编号（手机 + 编号 → 收到的时间）。只要记 2 个窗口：比这更早收到的，
/// 重放时 `at` 一定已经超出窗口。
#[derive(Debug, Default)]
pub struct Recent {
    seen: Mutex<std::collections::HashMap<(String, String), u64>>,
}

/// 收到一个请求时怎么处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    New,
    /// 同一个编号来过：是重放，不回。
    Repeated,
    /// 时间不在窗口内。
    Stale,
    Full,
}

impl Recent {
    pub fn admit(&self, phone: &str, request: &HttpRequest, now: u64) -> Admit {
        if request.at.is_some_and(|at| at.saturating_add(WINDOW_MS) < now || at > now.saturating_add(WINDOW_MS)) {
            return Admit::Stale;
        }
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let key = (phone.to_string(), request.id.clone());
        if seen.contains_key(&key) {
            return Admit::Repeated;
        }
        if seen.len() >= MAX_RECENT {
            seen.retain(|_, at| at.saturating_add(2 * WINDOW_MS) >= now);
            if seen.len() >= MAX_RECENT {
                return Admit::Full;
            }
        }
        seen.insert(key, now);
        Admit::New
    }
}

/// 处理手机发来的一个请求：核对、排队，在后台线程里请求本机，结果分段发回。
pub(crate) fn serve(link: &crate::Link, phone: &str, request: HttpRequest) {
    let reply = |link: &crate::Link, phone: &str, id: &str, result: Result<Fetched, &str>| {
        for frame in frames(id, result) {
            link.send_transient(phone, encode(frame));
        }
    };
    if !link.inner.host.localhost_enabled() {
        return reply(link, phone, &request.id, Err(code::OFF));
    }
    match link.inner.recent.admit(phone, &request, crate::now_ms()) {
        Admit::New => {}
        Admit::Repeated => return,
        Admit::Stale => return reply(link, phone, &request.id, Err(code::TIMEOUT)),
        Admit::Full => return reply(link, phone, &request.id, Err(code::BUSY)),
    }
    let checked = match check(&request) {
        Ok(checked) => checked,
        Err(error) => return reply(link, phone, &request.id, Err(error)),
    };
    let Some(mut ticket) = link.inner.localhost.admit() else {
        return reply(link, phone, &request.id, Err(code::BUSY));
    };
    let link = link.clone();
    let phone = phone.to_string();
    thread::spawn(move || {
        let result = if ticket.wait(TIMEOUT) { fetch(&checked) } else { Err(code::BUSY) };
        drop(ticket);
        reply(&link, &phone, &request.id, result);
    });
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use serde_json::Value;

    use super::*;

    fn contract() -> Value {
        serde_json::from_str(include_str!("../../../mobile/contract/localhost.json")).unwrap()
    }

    #[test]
    fn contract_round_trips() {
        let c = contract();
        for case in c["wire"]["phone"].as_array().unwrap() {
            let packet: Packet<PhoneLocal> = serde_json::from_value(case["json"].clone()).unwrap();
            assert_eq!(serde_json::to_value(&packet).unwrap(), case["json"], "{}", case["name"]);
            assert!(decode(case["json"].to_string().as_bytes()).is_some());
        }
        for case in c["wire"]["desktop"].as_array().unwrap() {
            let packet: Packet<DesktopLocal> = serde_json::from_value(case["json"].clone()).unwrap();
            assert_eq!(serde_json::to_value(&packet).unwrap(), case["json"], "{}", case["name"]);
        }
        // 别的消息不是这里的。
        assert_eq!(decode(br#"{"v":1,"type":"sync"}"#), None);
        assert_eq!(decode(br#"{"v":2,"type":"http_request","id":"a","port":1,"method":"GET","path":"/"}"#), None);
    }

    #[test]
    fn refuses_replayed_and_stale_requests() {
        let recent = Recent::default();
        let now = 100 * WINDOW_MS;
        let fresh = HttpRequest { at: Some(now - 1000), ..request("/") };
        assert_eq!(recent.admit("p", &fresh, now), Admit::New);
        assert_eq!(recent.admit("p", &fresh, now + 5), Admit::Repeated, "服务器重放同一条");
        assert_eq!(recent.admit("q", &fresh, now), Admit::New, "别的手机的编号互不影响");
        let old = HttpRequest { id: "old".into(), at: Some(now - WINDOW_MS - 1), ..request("/") };
        assert_eq!(recent.admit("p", &old, now), Admit::Stale);
        let ahead = HttpRequest { id: "ahead".into(), at: Some(now + WINDOW_MS + 1), ..request("/") };
        assert_eq!(recent.admit("p", &ahead, now), Admit::Stale);
        // 旧版本的手机不带时间：只按编号去重。
        let legacy = HttpRequest { id: "legacy".into(), ..request("/") };
        assert_eq!(recent.admit("p", &legacy, now), Admit::New);
        assert_eq!(recent.admit("p", &legacy, now), Admit::Repeated);
    }

    #[test]
    fn limits_match_the_contract() {
        let l = &contract()["limits"];
        assert_eq!(l["chunk"], CHUNK);
        assert_eq!(l["maxResponse"], MAX_RESPONSE);
        assert_eq!(l["maxRequestBody"], MAX_REQUEST_BODY);
        assert_eq!(l["running"], RUNNING);
        assert_eq!(l["waiting"], WAITING);
        assert_eq!(l["timeoutMs"], TIMEOUT.as_millis() as u64);
    }

    fn request(path: &str) -> HttpRequest {
        HttpRequest {
            id: "h".into(),
            at: None,
            port: 3000,
            method: "get".into(),
            path: path.into(),
            headers: vec![],
            body: String::new(),
        }
    }

    #[test]
    fn only_takes_a_port_and_a_path() {
        assert_eq!(check(&request("/a?b=1")).unwrap().method, "GET");
        // 路径不以 / 开头，拼出来的地址可能指向别的主机（`http://127.0.0.1:3000@evil.com`）。
        for bad in ["@evil.com/", "evil.com", "", "/a b", "/a\r\nHost: x", "/é"] {
            assert_eq!(check(&request(bad)), Err(code::BAD_REQUEST), "{bad:?}");
        }
        assert_eq!(check(&HttpRequest { port: 0, ..request("/") }), Err(code::BAD_REQUEST));
        assert_eq!(check(&HttpRequest { method: "CONNECT".into(), ..request("/") }), Err(code::BAD_REQUEST));
        assert_eq!(check(&HttpRequest { body: "%%%".into(), ..request("/") }), Err(code::BAD_REQUEST));
        let big = crypto::base64(&vec![0; MAX_REQUEST_BODY + 1]);
        assert_eq!(check(&HttpRequest { body: big, ..request("/") }), Err(code::TOO_LARGE));
    }

    #[test]
    fn rewrites_headers_for_the_dev_server() {
        let headers = vec![
            ("Host".into(), "evil.com".into()),
            ("Accept".into(), "*/*".into()),
            ("Origin".into(), "duolo-local://localhost:3000".into()),
            ("Referer".into(), "duolo-local://localhost:3000/a/b?c=1".into()),
            ("Accept-Encoding".into(), "br".into()),
            ("Proxy-Authorization".into(), "x".into()),
            ("X-Bad".into(), "a\r\nb".into()),
            ("bad name".into(), "x".into()),
        ];
        let checked = check(&HttpRequest { headers, ..request("/") }).unwrap();
        assert_eq!(
            checked.headers,
            vec![
                ("accept".to_string(), "*/*".to_string()),
                ("origin".into(), "http://localhost:3000".into()),
                ("referer".into(), "http://localhost:3000/a/b?c=1".into()),
            ]
        );
        let back = response_headers(
            [("Content-Type", "text/html"), ("Content-Length", "3"), ("Set-Cookie", "a=1"), ("Set-Cookie", "b=2")]
                .into_iter(),
        );
        assert_eq!(
            back,
            vec![
                ("content-type".to_string(), "text/html".to_string()),
                ("set-cookie".into(), "a=1".into()),
                ("set-cookie".into(), "b=2".into())
            ]
        );
    }

    #[test]
    fn splits_responses_into_parts_that_fit_a_message() {
        let body: Vec<u8> = (0..CHUNK * 2 + 10).map(|n| n as u8).collect();
        let headers = vec![("content-type".to_string(), "x".repeat(MAX_HEADERS))];
        let parts = frames("h", Ok(Fetched { status: 200, headers, body: body.clone() }));
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.last == 2));
        assert_eq!((parts[0].status, parts[1].status), (Some(200), None));
        let mut joined = Vec::new();
        for part in &parts {
            assert!(encode(part.clone()).len() <= crate::desk::MAX_PLAIN);
            joined.extend(crypto::from_base64(&part.body).unwrap());
        }
        assert_eq!(joined, body);

        let empty = frames("h", Ok(Fetched { status: 204, headers: vec![], body: vec![] }));
        assert_eq!((empty.len(), empty[0].status), (1, Some(204)));
        let failed = frames("h", Err(code::OFF));
        assert_eq!((failed.len(), failed[0].error.as_deref()), (1, Some(code::OFF)));
    }

    #[test]
    fn limits_how_many_run_at_once() {
        let gate = Arc::new(Gate::default());
        let mut tickets: Vec<Ticket> = (0..RUNNING + WAITING).map(|_| gate.admit().unwrap()).collect();
        assert!(gate.admit().is_none(), "队排满了");
        for ticket in tickets.iter_mut().take(RUNNING) {
            assert!(ticket.wait(Duration::from_millis(10)));
        }
        assert!(!tickets[RUNNING].wait(Duration::from_millis(10)), "前面的还没做完");
        tickets.remove(0);
        assert!(tickets[RUNNING - 1].wait(Duration::from_millis(10)));
        drop(tickets);
        assert_eq!(*gate.state.lock().unwrap(), (0, 0));
    }

    /// 本机起一个只回一次的 HTTP 服务，返回端口和它收到的请求。
    fn serve_once(response: &'static [u8]) -> (u16, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut buf = [0; 4096];
            // 读完请求头和请求体再回：没读完就关掉连接，Windows 会发 RST，客户端可能读不到响应。
            let complete = |seen: &[u8]| {
                let Some(end) = seen.windows(4).position(|w| w == b"\r\n\r\n") else { return false };
                let head = String::from_utf8_lossy(&seen[..end]).to_ascii_lowercase();
                let length = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .map_or(0, |v| v.trim().parse::<usize>().unwrap());
                seen.len() >= end + 4 + length
            };
            while !complete(&seen) {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                seen.extend_from_slice(&buf[..n]);
            }
            stream.write_all(response).unwrap();
            String::from_utf8_lossy(&seen).into_owned()
        });
        (port, handle)
    }

    #[test]
    fn fetches_from_this_computer() {
        let (port, server) = serve_once(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 11\r\nConnection: close\r\n\r\n<h1>Hi</h1>",
        );
        let mut req = request("/index.html?x=1");
        req.port = port;
        req.headers = vec![("accept".into(), "text/html".into())];
        let fetched = fetch(&check(&req).unwrap()).unwrap();
        assert_eq!((fetched.status, fetched.body.as_slice()), (200, &b"<h1>Hi</h1>"[..]));
        assert!(fetched.headers.contains(&("content-type".into(), "text/html".into())));
        assert!(!fetched.headers.iter().any(|(n, _)| n == "content-length" || n == "connection"));
        let seen = server.join().unwrap().to_ascii_lowercase();
        assert!(seen.starts_with("get /index.html?x=1 http/1.1\r\n"), "{seen}");
        assert!(seen.contains(&format!("host: localhost:{port}\r\n")), "{seen}");
    }

    #[test]
    fn hands_redirects_to_the_phone() {
        let (port, server) = serve_once(
            b"HTTP/1.1 302 Found\r\nLocation: http://192.168.1.1/admin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let fetched = fetch(&Checked { port, ..check(&request("/")).unwrap() }).unwrap();
        assert_eq!(fetched.status, 302);
        assert!(fetched.headers.contains(&("location".into(), "http://192.168.1.1/admin".into())));
        server.join().unwrap();
    }

    #[test]
    fn posts_a_body() {
        let (port, server) = serve_once(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let req = HttpRequest {
            port,
            method: "POST".into(),
            body: crypto::base64(b"{}"),
            headers: vec![("content-type".into(), "application/json".into())],
            ..request("/api")
        };
        assert_eq!(fetch(&check(&req).unwrap()).unwrap().status, 201);
        let seen = server.join().unwrap().to_ascii_lowercase();
        assert!(seen.starts_with("post /api http/1.1\r\n") && seen.contains("content-length: 2"), "{seen}");
        assert!(seen.ends_with("\r\n\r\n{}"), "{seen}");
    }

    #[test]
    fn nothing_listening_is_unreachable() {
        // 先占一个端口再放开，基本可以确定没有人在听。
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(fetch(&Checked { port, ..check(&request("/")).unwrap() }), Err(code::UNREACHABLE));
    }
}
