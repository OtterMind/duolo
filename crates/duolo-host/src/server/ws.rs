//! Full-duplex WebSocket server listener and client connector for [`crate::server::Server`].
//!
//! - On plain TCP (`ws://`), the underlying `TcpStream` is cloned after handshake so reads block natively in the OS
//!   kernel with zero idle CPU while outbound frames (`Message::Text`, `Pong`, `Close`) serialize atomically through a
//!   shared frame lock without head-of-line blocking or mid-frame interleaving.
//! - On TLS client connections (`wss://`), a dedicated pump thread multiplexes inbound and outbound frames over the
//!   single `rustls` session using built-in `webpki` root certificates.
//! - The server port also answers plain HTTP `GET /healthz` probes with `200 OK`.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::{Role, WebSocketConfig};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector, Message, WebSocket};

use crate::server::auth::{constant_time_eq, UserConfig};
use crate::server::daemon::{connectable_ws_url, loopback_addr, now_unix_secs, DaemonStatus};
use crate::server::transport::{TransportRead, TransportWrite};
use crate::server::Server;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const SOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const TLS_POLL_BUSY: Duration = Duration::from_millis(15);
const TLS_POLL_IDLE: Duration = Duration::from_millis(200);
const TLS_BUSY_FOR: Duration = Duration::from_secs(5);
const MAX_WS_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_WS_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_HTTP_HEAD_BYTES: usize = 8192;

fn ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_WS_MESSAGE_BYTES);
    cfg.max_frame_size = Some(MAX_WS_FRAME_BYTES);
    cfg
}

type SharedTcp = Arc<Mutex<TcpStream>>;

/// Stream half given to the reading [`WebSocket`]: reads directly from `reader` without holding `writer`, and flushes
/// any outbound control frames (`101 Switching Protocols`, `Pong`, `Close`) atomically under `writer`.
struct ReadHalf {
    reader: TcpStream,
    writer: SharedTcp,
    out_buf: Vec<u8>,
}

impl Read for ReadHalf {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl Write for ReadHalf {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.out_buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.out_buf.is_empty() {
            return Ok(());
        }
        let mut guard = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        let res = guard.write_all(&self.out_buf).and_then(|()| guard.flush());
        self.out_buf.clear();
        res
    }
}

/// Write-only stream given to the outbound [`WebSocket`]: buffers each complete frame and writes it atomically under
/// `writer` on `flush()`. Dropping this half shuts down the underlying TCP socket so a blocked reader wakes at once.
struct AtomicFrameWriter {
    writer: SharedTcp,
    out_buf: Vec<u8>,
}

impl Read for AtomicFrameWriter {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::Unsupported, "write-only WebSocket half"))
    }
}

impl Write for AtomicFrameWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.out_buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.out_buf.is_empty() {
            return Ok(());
        }
        let mut guard = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        let res = guard.write_all(&self.out_buf).and_then(|()| guard.flush());
        self.out_buf.clear();
        res
    }
}

impl Drop for AtomicFrameWriter {
    fn drop(&mut self) {
        if let Ok(guard) = self.writer.lock() {
            let _ = guard.shutdown(Shutdown::Both);
        }
    }
}

struct SplitWsReader {
    ws: WebSocket<ReadHalf>,
}

impl TransportRead for SplitWsReader {
    fn recv(&mut self) -> io::Result<Option<String>> {
        loop {
            match self.ws.read() {
                Ok(Message::Text(text)) => return Ok(Some(text.to_string())),
                Ok(Message::Binary(bytes)) => {
                    if let Ok(text) = String::from_utf8(bytes.to_vec()) {
                        return Ok(Some(text));
                    }
                }
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {
                    let _ = self.ws.flush();
                }
                Ok(Message::Close(frame)) => {
                    let _ = self.ws.flush();
                    if let Some(f) = frame.filter(|f| u16::from(f.code) >= 4000) {
                        return Err(io::Error::other(format!(
                            "WebSocket closed ({}): {}",
                            u16::from(f.code),
                            f.reason
                        )));
                    }
                    return Ok(None);
                }
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    return Ok(None);
                }
                Err(tungstenite::Error::Io(err))
                    if matches!(
                        err.kind(),
                        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::BrokenPipe
                    ) =>
                {
                    return Ok(None);
                }
                Err(err) => return Err(io::Error::other(err.to_string())),
            }
        }
    }

    fn finish_handshake(&mut self) -> io::Result<()> {
        self.ws.get_ref().reader.set_read_timeout(None)
    }
}

struct SplitWsWriter {
    ws: WebSocket<AtomicFrameWriter>,
}

impl TransportWrite for SplitWsWriter {
    fn send(&mut self, message: &str) -> io::Result<()> {
        self.ws
            .send(Message::Text(message.to_string().into()))
            .map_err(|err| io::Error::new(ErrorKind::BrokenPipe, err.to_string()))
    }
}

/// Normalizes a user-supplied server address or URL into a canonical `ws://` or `wss://` URL.
pub fn normalize_ws_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("server URL cannot be empty");
    }
    let url = if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if trimmed.starts_with("ws://") || trimmed.starts_with("wss://") {
        trimmed.to_string()
    } else if trimmed.contains("://") {
        bail!("unsupported server URL scheme in {trimmed:?}; expected ws:// or wss://");
    } else {
        format!("ws://{trimmed}")
    };
    let req = url.as_str().into_client_request().map_err(|e| anyhow!("invalid server URL {trimmed:?}: {e}"))?;
    let uri = req.uri();
    if uri.host().is_none_or(str::is_empty) {
        bail!("server URL {trimmed:?} has no host");
    }
    Ok(url)
}

/// Connects to a remote Duolo server over `ws://` or `wss://`, returning a full-duplex `(reader, writer)` transport
/// pair. When `token` is provided, it is sent in the `Authorization: Bearer` upgrade header as well.
pub fn connect(raw_url: &str, token: Option<&str>) -> Result<(Box<dyn TransportRead + Send>, Box<dyn TransportWrite>)> {
    let url = normalize_ws_url(raw_url)?;
    let mut req = url.as_str().into_client_request().context("invalid WebSocket URL")?;
    if let Some(tok) = token.map(str::trim).filter(|t| !t.is_empty()) {
        if let Ok(header) = format!("Bearer {tok}").parse() {
            req.headers_mut().insert("Authorization", header);
        }
    }
    let uri = req.uri().clone();
    let tls = uri.scheme_str() == Some("wss");
    let host = uri.host().ok_or_else(|| anyhow!("server URL has no host"))?;
    let port = uri.port_u16().unwrap_or(if tls { 443 } else { 80 });

    let stream = dial_tcp(host, port)?;
    stream.set_nodelay(true)?;

    if !tls {
        stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
        stream.set_write_timeout(Some(SOCKET_WRITE_TIMEOUT))?;
        let write_clone = stream.try_clone()?;
        let shared = Arc::new(Mutex::new(write_clone));
        let read_half = ReadHalf { reader: stream, writer: shared.clone(), out_buf: Vec::new() };
        let (ws_read, _) = tungstenite::client::client_with_config(req, read_half, Some(ws_config()))
            .map_err(map_client_handshake_err)?;
        // Clear the handshake read timeout so the idle reader blocks cleanly in the OS kernel.
        ws_read.get_ref().reader.set_read_timeout(None)?;
        let ws_write = WebSocket::from_raw_socket(
            AtomicFrameWriter { writer: shared, out_buf: Vec::new() },
            Role::Client,
            Some(ws_config()),
        );
        return Ok((Box::new(SplitWsReader { ws: ws_read }), Box::new(SplitWsWriter { ws: ws_write })));
    }

    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(SOCKET_WRITE_TIMEOUT))?;
    let (socket, _) =
        tungstenite::client_tls_with_config(req, stream, Some(ws_config()), Some(Connector::Rustls(tls_config())))
            .map_err(map_client_handshake_err)?;
    Ok(spawn_tls_pump(socket))
}

fn map_client_handshake_err<M: tungstenite::handshake::HandshakeRole>(
    err: tungstenite::HandshakeError<M>,
) -> anyhow::Error {
    match err {
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(resp))
            if resp.status().as_u16() == 401 || resp.status().as_u16() == 403 =>
        {
            anyhow::Error::new(crate::Error::unauthorized("authentication rejected by remote server"))
        }
        tungstenite::HandshakeError::Failure(inner) => anyhow!("cannot connect to server: {inner}"),
        tungstenite::HandshakeError::Interrupted(_) => anyhow!("WebSocket handshake interrupted"),
    }
}

fn dial_tcp(host: &str, port: u16) -> Result<TcpStream> {
    let mut last_err = None;
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    match last_err {
        Some(err) => Err(err.into()),
        None => bail!("cannot resolve server address {host}:{port}"),
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

/// Multiplexes a `wss://` TLS WebSocket on a dedicated pump thread when the underlying stream is encrypted.
fn spawn_tls_pump(
    mut socket: WebSocket<MaybeTlsStream<TcpStream>>,
) -> (Box<dyn TransportRead + Send>, Box<dyn TransportWrite>) {
    let mut current_poll = TLS_POLL_BUSY;
    if let MaybeTlsStream::Rustls(tls) = socket.get_ref() {
        let _ = tls.sock.set_read_timeout(Some(current_poll));
    }
    let (in_tx, in_rx) = mpsc::channel::<io::Result<String>>();
    let (out_tx, out_rx) = mpsc::channel::<String>();

    thread::spawn(move || {
        let mut last_active = Instant::now();
        loop {
            let mut disconnected = false;
            let mut wrote = false;
            loop {
                match out_rx.try_recv() {
                    Ok(msg) => {
                        if socket.send(Message::Text(msg.into())).is_err() {
                            return;
                        }
                        wrote = true;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if wrote {
                last_active = Instant::now();
            }
            if disconnected {
                let _ = socket.close(None);
                let _ = socket.flush();
                return;
            }

            let wanted = if last_active.elapsed() < TLS_BUSY_FOR { TLS_POLL_BUSY } else { TLS_POLL_IDLE };
            if wanted != current_poll {
                current_poll = wanted;
                if let MaybeTlsStream::Rustls(tls) = socket.get_ref() {
                    let _ = tls.sock.set_read_timeout(Some(current_poll));
                }
            }

            match socket.read() {
                Ok(Message::Text(text)) => {
                    last_active = Instant::now();
                    if in_tx.send(Ok(text.to_string())).is_err() {
                        return;
                    }
                }
                Ok(Message::Binary(bytes)) => {
                    last_active = Instant::now();
                    if let Ok(text) = String::from_utf8(bytes.to_vec()) {
                        if in_tx.send(Ok(text)).is_err() {
                            return;
                        }
                    }
                }
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {
                    let _ = socket.flush();
                }
                Ok(Message::Close(frame)) => {
                    let _ = socket.flush();
                    if let Some(f) = frame.filter(|f| u16::from(f.code) >= 4000) {
                        let _ = in_tx.send(Err(io::Error::other(format!(
                            "WebSocket closed ({}): {}",
                            u16::from(f.code),
                            f.reason
                        ))));
                    }
                    return;
                }
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => return,
            }
        }
    });

    struct PumpReader(mpsc::Receiver<io::Result<String>>);
    impl TransportRead for PumpReader {
        fn recv(&mut self) -> io::Result<Option<String>> {
            match self.0.recv() {
                Ok(Ok(msg)) => Ok(Some(msg)),
                Ok(Err(err)) => Err(err),
                Err(_) => Ok(None),
            }
        }
    }

    struct PumpWriter(mpsc::Sender<String>);
    impl TransportWrite for PumpWriter {
        fn send(&mut self, message: &str) -> io::Result<()> {
            self.0.send(message.to_string()).map_err(|_| io::Error::new(ErrorKind::BrokenPipe, "TLS WebSocket closed"))
        }
    }

    (Box::new(PumpReader(in_rx)), Box::new(PumpWriter(out_tx)))
}

/// Listening WebSocket server backed by a multi-user [`Server`].
pub struct WsServer {
    listener: TcpListener,
    addr: SocketAddr,
    server: Arc<Server>,
    stop: Arc<AtomicBool>,
    started_at: u64,
    control_token: Option<Arc<String>>,
    log_file: Option<Arc<PathBuf>>,
}

impl std::fmt::Debug for WsServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WsServer").field("addr", &self.addr).finish()
    }
}

/// Handle to a background [`WsServer`] started via [`WsServer::spawn`].
pub struct WsServerHandle {
    addr: SocketAddr,
    server: Arc<Server>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for WsServerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WsServerHandle").field("addr", &self.addr).finish()
    }
}

#[derive(Clone)]
struct ConnCtx {
    server: Arc<Server>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    started_at: u64,
    control_token: Option<Arc<String>>,
    log_file: Option<Arc<PathBuf>>,
}

impl WsServer {
    /// Binds a TCP listener on `addr` ready to accept WebSocket JSON-RPC clients for `server`.
    pub fn bind(addr: impl ToSocketAddrs, server: Arc<Server>) -> Result<Self> {
        let listener = TcpListener::bind(addr).context("cannot bind server listen socket")?;
        let local = listener.local_addr().context("cannot read bound socket address")?;
        Ok(Self {
            listener,
            addr: local,
            server,
            stop: Arc::new(AtomicBool::new(false)),
            started_at: now_unix_secs(),
            control_token: None,
            log_file: None,
        })
    }

    /// Enables authenticated local `/admin/status` and `/admin/shutdown` HTTP endpoints for daemon management.
    pub fn with_control(mut self, control_token: impl Into<String>, log_file: Option<PathBuf>) -> Self {
        let token = control_token.into();
        if !token.is_empty() {
            self.control_token = Some(Arc::new(token));
        }
        self.log_file = log_file.map(Arc::new);
        self
    }

    /// Bound socket address (useful when binding port `0` in tests).
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Unix epoch timestamp when this server was bound.
    pub fn started_at(&self) -> u64 {
        self.started_at
    }

    /// Underlying multi-user [`Server`].
    pub fn server(&self) -> &Arc<Server> {
        &self.server
    }

    /// Requests the accept loop to stop and wakes any blocked `accept()` call.
    pub fn request_shutdown(&self) {
        trigger_shutdown(&self.stop, self.addr);
    }

    /// Runs the accept loop on the current thread until stopped, then shuts down all active user tenants.
    pub fn run(&self) {
        let ctx = ConnCtx {
            server: self.server.clone(),
            addr: self.addr,
            stop: self.stop.clone(),
            started_at: self.started_at,
            control_token: self.control_token.clone(),
            log_file: self.log_file.clone(),
        };
        for incoming in self.listener.incoming() {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            let Ok(stream) = incoming else { continue };
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            let conn_ctx = ctx.clone();
            thread::spawn(move || handle_tcp_connection(stream, conn_ctx));
        }
        self.server.shutdown();
    }

    /// Runs the accept loop on a background thread and returns a [`WsServerHandle`] that stops the listener and all
    /// tenants cleanly on [`WsServerHandle::shutdown`] or drop.
    pub fn spawn(self) -> WsServerHandle {
        let addr = self.addr;
        let server = self.server.clone();
        let stop = self.stop.clone();
        let accept_thread = thread::spawn(move || self.run());
        WsServerHandle { addr, server, stop, accept_thread: Some(accept_thread) }
    }
}

impl WsServerHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn url(&self) -> String {
        format!("ws://{}", self.addr)
    }

    pub fn server(&self) -> &Arc<Server> {
        &self.server
    }

    /// Stops accepting new connections and shuts down every running user tenant.
    pub fn shutdown(&mut self) {
        trigger_shutdown(&self.stop, self.addr);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        self.server.shutdown();
    }
}

impl Drop for WsServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn trigger_shutdown(stop: &AtomicBool, addr: SocketAddr) {
    if !stop.swap(true, Ordering::AcqRel) {
        let _ = TcpStream::connect_timeout(&loopback_addr(addr), Duration::from_millis(200));
    }
}

#[allow(clippy::result_large_err)]
fn handle_tcp_connection(mut stream: TcpStream, ctx: ConnCtx) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SOCKET_WRITE_TIMEOUT));

    // Answer plain HTTP `/healthz` and `/admin/*` requests on the same port without starting a WebSocket handshake.
    let mut peek = [0u8; 64];
    if let Some(n) = peek_request_prefix(&stream, &mut peek) {
        let head = &peek[..n];
        if head.starts_with(b"GET /healthz ") {
            if read_http_head(&mut stream).is_ok() {
                write_http_json(&mut stream, "200 OK", b"{\"status\":\"ok\"}\n");
            }
            return;
        }
        if head.starts_with(b"GET /admin/status ") {
            handle_admin_request(&mut stream, &ctx, false);
            return;
        }
        if head.starts_with(b"POST /admin/shutdown ") {
            handle_admin_request(&mut stream, &ctx, true);
            return;
        }
    }

    let server = ctx.server;
    let Ok(write_clone) = stream.try_clone() else { return };
    let shared = Arc::new(Mutex::new(write_clone));
    let read_half = ReadHalf { reader: stream, writer: shared.clone(), out_buf: Vec::new() };

    let mut pre_auth: Option<UserConfig> = None;
    let auth_server = server.clone();
    let accepted = tungstenite::accept_hdr_with_config(
        read_half,
        |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            // Reject browser-originated WebSocket upgrades to prevent Cross-Site WebSocket Hijacking (CSWSH) against
            // local loopback servers; native Duolo clients never send an `Origin` header.
            if req.headers().contains_key("origin") {
                let mut denied =
                    tungstenite::http::Response::new(Some("browser Origin connections are not permitted".to_string()));
                *denied.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
                return Err(denied);
            }
            let bearer = req
                .headers()
                .get("authorization")
                .and_then(|h| h.to_str().ok())
                .and_then(|h| {
                    let (scheme, rest) = h.split_once(' ')?;
                    scheme.eq_ignore_ascii_case("bearer").then_some(rest.trim())
                })
                .filter(|t| !t.is_empty());
            if let Some(token) = bearer {
                match auth_server.authenticate(Some(token)) {
                    Ok(user) => pre_auth = Some(user),
                    Err(err) => {
                        let mut denied = tungstenite::http::Response::new(Some(err.to_string()));
                        *denied.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
                        return Err(denied);
                    }
                }
            }
            Ok(resp)
        },
        Some(ws_config()),
    );

    let Ok(ws_read) = accepted else { return };
    let ws_write = WebSocket::from_raw_socket(
        AtomicFrameWriter { writer: shared, out_buf: Vec::new() },
        Role::Server,
        Some(ws_config()),
    );

    // Note: `HANDSHAKE_TIMEOUT` stays active on `ws_read` until authentication finishes (`finish_handshake()`), so an
    // unauthenticated client that upgrades to WebSocket and never sends `hello` is dropped automatically.
    let reader = SplitWsReader { ws: ws_read };
    let writer = SplitWsWriter { ws: ws_write };

    match pre_auth {
        Some(user) => {
            let _ = server.serve_authenticated(&user, reader, writer);
        }
        None => server.serve_connection(reader, writer),
    }
}

/// Peeks up to `buf.len()` bytes of the opening request line, waiting briefly if the initial TCP segment was shorter
/// than the longest HTTP route prefix (`22` bytes) and hasn't delivered `\n` yet.
fn peek_request_prefix(stream: &TcpStream, buf: &mut [u8; 64]) -> Option<usize> {
    let deadline = Instant::now() + Duration::from_millis(250);
    let mut last_n = 0usize;
    loop {
        let n = stream.peek(buf).ok()?;
        if n == 0 {
            return None;
        }
        if n >= 32 || buf[..n].contains(&b'\n') || Instant::now() >= deadline {
            return Some(n);
        }
        if n == last_n {
            thread::sleep(Duration::from_millis(2));
        }
        last_n = n;
    }
}

fn read_http_head(stream: &mut TcpStream) -> std::result::Result<String, &'static str> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    while buf.len() < MAX_HTTP_HEAD_BYTES {
        let Ok(n) = stream.read(&mut chunk) else {
            return Err("400 Bad Request");
        };
        if n == 0 {
            break;
        }
        let room = MAX_HTTP_HEAD_BYTES - buf.len();
        buf.extend_from_slice(&chunk[..n.min(room)]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&buf).into_owned());
        }
        if n > room {
            return Err("431 Request Header Fields Too Large");
        }
    }
    if buf.len() >= MAX_HTTP_HEAD_BYTES {
        Err("431 Request Header Fields Too Large")
    } else {
        Err("400 Bad Request")
    }
}

fn write_http_json(stream: &mut TcpStream, status: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn has_header(head: &str, target: &str) -> bool {
    head.lines()
        .skip(1)
        .take_while(|l| !l.is_empty())
        .any(|line| line.split_once(':').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case(target)))
}

fn bearer_from_head(head: &str) -> Option<&str> {
    head.lines().skip(1).take_while(|l| !l.is_empty()).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if !name.trim().eq_ignore_ascii_case("authorization") {
            return None;
        }
        let (scheme, token) = value.trim().split_once(' ')?;
        scheme.eq_ignore_ascii_case("bearer").then_some(token.trim()).filter(|t| !t.is_empty())
    })
}

fn handle_admin_request(stream: &mut TcpStream, ctx: &ConnCtx, shutdown: bool) {
    if !stream.peer_addr().is_ok_and(|addr| addr.ip().is_loopback()) {
        write_http_json(stream, "403 Forbidden", b"{\"error\":\"loopback_only\"}\n");
        return;
    }
    let head = match read_http_head(stream) {
        Ok(head) => head,
        Err(status) => {
            write_http_json(stream, status, b"{\"error\":\"bad_request\"}\n");
            return;
        }
    };
    if has_header(&head, "origin") {
        write_http_json(stream, "403 Forbidden", b"{\"error\":\"origin_forbidden\"}\n");
        return;
    }
    let authorized = ctx
        .control_token
        .as_deref()
        .zip(bearer_from_head(&head))
        .is_some_and(|(expected, got)| constant_time_eq(expected.as_bytes(), got.as_bytes()));
    if !authorized {
        write_http_json(stream, "401 Unauthorized", b"{\"error\":\"unauthorized\"}\n");
        return;
    }

    if shutdown {
        write_http_json(stream, "200 OK", b"{\"stopping\":true}\n");
        let _ = stream.shutdown(Shutdown::Both);
        trigger_shutdown(&ctx.stop, ctx.addr);
        return;
    }

    let status = DaemonStatus {
        pid: std::process::id(),
        addr: ctx.addr.to_string(),
        url: connectable_ws_url(ctx.addr),
        uptime_secs: now_unix_secs().saturating_sub(ctx.started_at),
        active_users: ctx.server.active_users(),
        live_agents: ctx.server.live_agent_count(),
        log_file: ctx.log_file.as_ref().map(|p| p.display().to_string()),
    };
    match serde_json::to_vec(&status) {
        Ok(body) => write_http_json(stream, "200 OK", &body),
        Err(_) => write_http_json(stream, "500 Internal Server Error", b"{\"error\":\"serialize\"}\n"),
    }
}
