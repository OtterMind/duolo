//! Full-duplex WebSocket server listener and client connector for [`crate::server::Server`].
//!
//! - On both plain TCP (`ws://`) and TLS (`wss://`), the underlying `TcpStream` is cloned after handshake so reads
//!   block natively in the OS kernel with zero idle CPU while outbound frames (`Message::Text`, `Pong`, `Close`)
//!   serialize atomically through a shared frame lock (and shared in-memory `rustls::ClientConnection` on `wss://`)
//!   with zero polling latency and direct TCP backpressure.
//! - The server port also answers plain HTTP `GET /healthz` probes (`200 OK`) and loopback-authenticated `/admin/*`
//!   daemon control requests.

use std::io::{self, Cursor, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::{Role, WebSocketConfig};
use tungstenite::{Message, WebSocket};

use crate::server::auth::{constant_time_eq, UserConfig};
use crate::server::daemon::{connectable_ws_url, loopback_addr, now_unix_secs, DaemonStatus};
use crate::server::relay::RelayBridge;
use crate::server::transport::{TransportAbort, TransportRead, TransportWrite};
use crate::server::Server;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const SOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_HANDSHAKE_WS_BYTES: usize = 16 * 1024;
const MAX_WS_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_WS_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_HTTP_HEAD_BYTES: usize = 8192;
const MAX_ACTIVE_CONNECTIONS: usize = 256;

fn ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_WS_MESSAGE_BYTES);
    cfg.max_frame_size = Some(MAX_WS_FRAME_BYTES);
    cfg
}

fn handshake_ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_HANDSHAKE_WS_BYTES);
    cfg.max_frame_size = Some(MAX_HANDSHAKE_WS_BYTES);
    cfg
}

type SharedTcp = Arc<Mutex<TcpStream>>;
type SharedTls = Arc<Mutex<rustls::ClientConnection>>;

fn make_tcp_abort(stream: &TcpStream) -> Option<TransportAbort> {
    let clone = stream.try_clone().ok()?;
    Some(Arc::new(move || {
        let _ = clone.shutdown(Shutdown::Both);
    }))
}

fn write_tcp_atomic(writer: &SharedTcp, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    let mut guard = writer.lock().unwrap_or_else(|p| p.into_inner());
    let res = guard.write_all(bytes).and_then(|()| guard.flush());
    if res.is_err() {
        // Shut down the socket immediately on any partial write failure so no subsequent frame can interleave into a
        // half-written WebSocket or TLS record.
        let _ = guard.shutdown(Shutdown::Both);
    }
    res
}

/// Stream half given to the reading [`WebSocket`] on plain `ws://`: reads directly from `reader` without holding
/// `writer`, and flushes any outbound control frames (`101 Switching Protocols`, `Pong`, `Close`) atomically under
/// `writer`.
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
        let res = write_tcp_atomic(&self.writer, &self.out_buf);
        self.out_buf.clear();
        res
    }
}

/// Write-only stream given to the outbound [`WebSocket`] on plain `ws://`: buffers each complete frame and writes it
/// atomically under `writer` on `flush()`. Dropping this half shuts down the underlying TCP socket so a blocked reader
/// wakes at once.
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
        let res = write_tcp_atomic(&self.writer, &self.out_buf);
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

fn drain_tls_writes(tls: &mut rustls::ClientConnection) -> io::Result<Vec<u8>> {
    let mut cipher = Vec::new();
    while tls.wants_write() {
        tls.write_tls(&mut cipher)?;
    }
    Ok(cipher)
}

/// Full-duplex reading half for `wss://` TLS WebSockets: blocks natively in `reader.read` without holding any mutex,
/// decrypts records through `tls` in memory, and flushes any TLS control / WebSocket `Pong` writes via `writer`.
/// Lock order is strictly `tls` (pure memory) -> `writer` (socket I/O), never the reverse.
struct TlsReadHalf {
    reader: TcpStream,
    writer: SharedTcp,
    tls: SharedTls,
    out_buf: Vec<u8>,
}

impl Read for TlsReadHalf {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let pending_cipher = {
                let mut tls = self.tls.lock().unwrap_or_else(|p| p.into_inner());
                match tls.reader().read(buf) {
                    Ok(n) => return Ok(n),
                    Err(err) if err.kind() == ErrorKind::WouldBlock => drain_tls_writes(&mut tls)?,
                    Err(err) => return Err(err),
                }
            };
            if !pending_cipher.is_empty() {
                write_tcp_atomic(&self.writer, &pending_cipher)?;
            }

            let mut cipher_in = [0u8; 16 * 1024];
            let n = self.reader.read(&mut cipher_in)?;
            if n == 0 {
                return Ok(0);
            }

            let (read_res, pending_after) = {
                let mut tls = self.tls.lock().unwrap_or_else(|p| p.into_inner());
                let mut cursor = Cursor::new(&cipher_in[..n]);
                while (cursor.position() as usize) < n {
                    let consumed = tls.read_tls(&mut cursor)?;
                    tls.process_new_packets().map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
                    if consumed == 0 {
                        break;
                    }
                }
                let out_cipher = drain_tls_writes(&mut tls)?;
                let res = tls.reader().read(buf);
                (res, out_cipher)
            };
            if !pending_after.is_empty() {
                write_tcp_atomic(&self.writer, &pending_after)?;
            }
            match read_res {
                Ok(k) => return Ok(k),
                // A post-handshake TLS 1.3 control record (e.g. `NewSessionTicket`) carries zero application bytes;
                // loop to read the next record.
                Err(err) if err.kind() == ErrorKind::WouldBlock => continue,
                Err(err) => return Err(err),
            }
        }
    }
}

impl Write for TlsReadHalf {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.out_buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.out_buf.is_empty() {
            return Ok(());
        }
        let cipher = {
            let mut tls = self.tls.lock().unwrap_or_else(|p| p.into_inner());
            tls.writer().write_all(&self.out_buf)?;
            self.out_buf.clear();
            drain_tls_writes(&mut tls)?
        };
        write_tcp_atomic(&self.writer, &cipher)
    }
}

/// Full-duplex write-only half for `wss://` TLS WebSockets: encrypts each complete WebSocket frame in memory under
/// `tls` and writes the resulting TLS record(s) atomically to `writer` with zero polling delay.
struct AtomicTlsFrameWriter {
    tls: SharedTls,
    writer: SharedTcp,
    out_buf: Vec<u8>,
}

impl Read for AtomicTlsFrameWriter {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::Unsupported, "write-only TLS WebSocket half"))
    }
}

impl Write for AtomicTlsFrameWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.out_buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.out_buf.is_empty() {
            return Ok(());
        }
        let cipher = {
            let mut tls = self.tls.lock().unwrap_or_else(|p| p.into_inner());
            tls.writer().write_all(&self.out_buf)?;
            self.out_buf.clear();
            drain_tls_writes(&mut tls)?
        };
        write_tcp_atomic(&self.writer, &cipher)
    }
}

impl Drop for AtomicTlsFrameWriter {
    fn drop(&mut self) {
        if let Ok(guard) = self.writer.lock() {
            let _ = guard.shutdown(Shutdown::Both);
        }
    }
}

fn read_ws_text<S: Read + Write>(
    ws: &mut WebSocket<S>,
    handshake_deadline: Option<Instant>,
) -> io::Result<Option<String>> {
    loop {
        if let Some(deadline) = handshake_deadline {
            if Instant::now() >= deadline {
                return Err(io::Error::new(ErrorKind::TimedOut, "WebSocket authentication handshake timed out"));
            }
        }
        match ws.read() {
            Ok(Message::Text(text)) => return Ok(Some(text.to_string())),
            Ok(Message::Binary(bytes)) => {
                if let Ok(text) = String::from_utf8(bytes.to_vec()) {
                    return Ok(Some(text));
                }
            }
            Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {
                ws.flush().map_err(|e| io::Error::new(ErrorKind::BrokenPipe, e.to_string()))?;
            }
            Ok(Message::Close(frame)) => {
                let _ = ws.flush();
                if let Some(f) = frame.filter(|f| u16::from(f.code) >= 4000) {
                    return Err(io::Error::other(format!("WebSocket closed ({}): {}", u16::from(f.code), f.reason)));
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

struct SplitWsReader {
    ws: WebSocket<ReadHalf>,
    handshake_deadline: Option<Instant>,
    abort: Option<TransportAbort>,
}

impl TransportRead for SplitWsReader {
    fn recv(&mut self) -> io::Result<Option<String>> {
        read_ws_text(&mut self.ws, self.handshake_deadline)
    }

    fn finish_handshake(&mut self) -> io::Result<()> {
        self.handshake_deadline = None;
        self.ws.set_config(|c| *c = ws_config());
        self.ws.get_ref().reader.set_read_timeout(None)
    }

    fn abort_handle(&self) -> Option<TransportAbort> {
        self.abort.clone()
    }
}

struct SplitWsWriter {
    ws: WebSocket<AtomicFrameWriter>,
    abort: Option<TransportAbort>,
}

impl TransportWrite for SplitWsWriter {
    fn send(&mut self, message: &str) -> io::Result<()> {
        self.ws
            .send(Message::Text(message.to_string().into()))
            .map_err(|err| io::Error::new(ErrorKind::BrokenPipe, err.to_string()))
    }

    fn abort_handle(&self) -> Option<TransportAbort> {
        self.abort.clone()
    }
}

struct SplitTlsWsReader {
    ws: WebSocket<TlsReadHalf>,
    handshake_deadline: Option<Instant>,
    abort: Option<TransportAbort>,
}

impl TransportRead for SplitTlsWsReader {
    fn recv(&mut self) -> io::Result<Option<String>> {
        read_ws_text(&mut self.ws, self.handshake_deadline)
    }

    fn finish_handshake(&mut self) -> io::Result<()> {
        self.handshake_deadline = None;
        self.ws.set_config(|c| *c = ws_config());
        self.ws.get_ref().reader.set_read_timeout(None)
    }

    fn abort_handle(&self) -> Option<TransportAbort> {
        self.abort.clone()
    }
}

struct SplitTlsWsWriter {
    ws: WebSocket<AtomicTlsFrameWriter>,
    abort: Option<TransportAbort>,
}

impl TransportWrite for SplitTlsWsWriter {
    fn send(&mut self, message: &str) -> io::Result<()> {
        self.ws
            .send(Message::Text(message.to_string().into()))
            .map_err(|err| io::Error::new(ErrorKind::BrokenPipe, err.to_string()))
    }

    fn abort_handle(&self) -> Option<TransportAbort> {
        self.abort.clone()
    }
}

/// Normalizes a user-supplied server address or URL into a canonical `ws://` or `wss://` URL (case-insensitive on
/// URL schemes, supporting IPv4, DNS hostnames, and bracketed IPv6 literals such as `[::1]:7500`).
pub fn normalize_ws_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("server URL cannot be empty");
    }
    let url = if let Some((scheme, rest)) = trimmed.split_once("://") {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("ws") {
            format!("ws://{rest}")
        } else if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("wss") {
            format!("wss://{rest}")
        } else {
            bail!("unsupported server URL scheme in {trimmed:?}; expected ws:// or wss://");
        }
    } else {
        format!("ws://{trimmed}")
    };
    let req = url.as_str().into_client_request().map_err(|e| anyhow!("invalid server URL {trimmed:?}: {e}"))?;
    let uri = req.uri();
    let host = uri.host().map(|h| h.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(h));
    if host.is_none_or(str::is_empty) {
        bail!("server URL {trimmed:?} has no host");
    }
    Ok(url)
}

/// Connects to a remote Duolo server over `ws://` or `wss://`, returning a full-duplex `(reader, writer)` transport
/// pair. `HANDSHAKE_TIMEOUT` remains active on the returned reader until [`TransportRead::finish_handshake`] is called
/// by the higher-level protocol handshake (`Remote::hello_with_token` or `connect_relay`).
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
    let raw_host = uri.host().ok_or_else(|| anyhow!("server URL has no host"))?;
    let host = raw_host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(raw_host);
    let port = uri.port_u16().unwrap_or(if tls { 443 } else { 80 });

    let mut stream = dial_tcp(host, port)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(SOCKET_WRITE_TIMEOUT))?;
    let abort = make_tcp_abort(&stream);
    let deadline = Some(Instant::now() + HANDSHAKE_TIMEOUT);

    if !tls {
        let write_clone = stream.try_clone()?;
        let shared = Arc::new(Mutex::new(write_clone));
        let read_half = ReadHalf { reader: stream, writer: shared.clone(), out_buf: Vec::new() };
        let (ws_read, _) = tungstenite::client::client_with_config(req, read_half, Some(ws_config()))
            .map_err(map_client_handshake_err)?;
        let ws_write = WebSocket::from_raw_socket(
            AtomicFrameWriter { writer: shared, out_buf: Vec::new() },
            Role::Client,
            Some(ws_config()),
        );
        return Ok((
            Box::new(SplitWsReader { ws: ws_read, handshake_deadline: deadline, abort: abort.clone() }),
            Box::new(SplitWsWriter { ws: ws_write, abort }),
        ));
    }

    let server_name = rustls::pki_types::ServerName::try_from(host)
        .map_err(|e| anyhow!("invalid TLS server name {host:?}: {e}"))?
        .to_owned();
    let mut tls_conn =
        rustls::ClientConnection::new(tls_config(), server_name).context("cannot initialize TLS client session")?;
    while tls_conn.is_handshaking() {
        tls_conn.complete_io(&mut stream).context("TLS handshake with server failed")?;
    }
    let write_clone = stream.try_clone()?;
    let shared_tcp = Arc::new(Mutex::new(write_clone));
    let shared_tls = Arc::new(Mutex::new(tls_conn));
    let read_half =
        TlsReadHalf { reader: stream, writer: shared_tcp.clone(), tls: shared_tls.clone(), out_buf: Vec::new() };
    let (ws_read, _) =
        tungstenite::client::client_with_config(req, read_half, Some(ws_config())).map_err(map_client_handshake_err)?;
    let ws_write = WebSocket::from_raw_socket(
        AtomicTlsFrameWriter { tls: shared_tls, writer: shared_tcp, out_buf: Vec::new() },
        Role::Client,
        Some(ws_config()),
    );
    Ok((
        Box::new(SplitTlsWsReader { ws: ws_read, handshake_deadline: deadline, abort: abort.clone() }),
        Box::new(SplitTlsWsWriter { ws: ws_write, abort }),
    ))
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

/// Listening WebSocket server backed by a multi-user [`Server`].
pub struct WsServer {
    listener: TcpListener,
    addr: SocketAddr,
    server: Arc<Server>,
    stop: Arc<AtomicBool>,
    started_at: u64,
    control_token: Option<Arc<String>>,
    log_file: Option<Arc<PathBuf>>,
    relay: Option<Arc<RelayBridge>>,
    default_user: Arc<UserConfig>,
    configured_users: Arc<Vec<UserConfig>>,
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
    relay: Option<Arc<RelayBridge>>,
    default_user: Arc<UserConfig>,
    configured_users: Arc<Vec<UserConfig>>,
}

impl WsServer {
    /// Binds a TCP listener on `addr` ready to accept WebSocket JSON-RPC clients for `server`.
    pub fn bind(addr: impl ToSocketAddrs, server: Arc<Server>) -> Result<Self> {
        let listener = TcpListener::bind(addr).context("cannot bind server listen socket")?;
        let local = listener.local_addr().context("cannot read bound socket address")?;
        let default_user = UserConfig::new("default");
        Ok(Self {
            listener,
            addr: local,
            server,
            stop: Arc::new(AtomicBool::new(false)),
            started_at: now_unix_secs(),
            control_token: None,
            log_file: None,
            relay: None,
            default_user: Arc::new(default_user),
            configured_users: Arc::new(Vec::new()),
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

    /// Attaches an outbound [`RelayBridge`] and user defaults so `/admin/relay-*` endpoints can issue invite links.
    pub fn with_relay(
        mut self,
        relay: Arc<RelayBridge>,
        default_user: UserConfig,
        configured_users: Vec<UserConfig>,
    ) -> Self {
        self.relay = Some(relay);
        self.default_user = Arc::new(default_user);
        self.configured_users = Arc::new(configured_users);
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
            relay: self.relay.clone(),
            default_user: self.default_user.clone(),
            configured_users: self.configured_users.clone(),
        };
        let active_conns = Arc::new(AtomicUsize::new(0));
        for incoming in self.listener.incoming() {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            let stream = match incoming {
                Ok(stream) => stream,
                Err(err) => {
                    if !matches!(err.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock)
                        && !self.stop.load(Ordering::Acquire)
                    {
                        thread::sleep(Duration::from_millis(50));
                    }
                    continue;
                }
            };
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            if active_conns.fetch_add(1, Ordering::AcqRel) >= MAX_ACTIVE_CONNECTIONS {
                active_conns.fetch_sub(1, Ordering::AcqRel);
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            }
            let conn_ctx = ctx.clone();
            let counter = active_conns.clone();
            if thread::Builder::new()
                .name("duolo-ws-conn".into())
                .spawn(move || {
                    struct ConnGuard(Arc<AtomicUsize>);
                    impl Drop for ConnGuard {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::AcqRel);
                        }
                    }
                    let _guard = ConnGuard(counter);
                    handle_tcp_connection(stream, conn_ctx);
                })
                .is_err()
            {
                active_conns.fetch_sub(1, Ordering::AcqRel);
            }
        }
        if let Some(relay) = &self.relay {
            relay.shutdown();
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
        connectable_ws_url(self.addr)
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
            if read_http_head_and_excess(&mut stream).is_ok() {
                write_http_json(&mut stream, "200 OK", b"{\"status\":\"ok\"}\n");
            }
            return;
        }
        if head.starts_with(b"GET /admin/status ") {
            handle_admin_request(&mut stream, &ctx, AdminEndpoint::Status);
            return;
        }
        if head.starts_with(b"POST /admin/shutdown ") {
            handle_admin_request(&mut stream, &ctx, AdminEndpoint::Shutdown);
            return;
        }
        if head.starts_with(b"POST /admin/relay-link ") {
            handle_admin_request(&mut stream, &ctx, AdminEndpoint::RelayLink);
            return;
        }
        if head.starts_with(b"GET /admin/relay-clients ") {
            handle_admin_request(&mut stream, &ctx, AdminEndpoint::RelayClients);
            return;
        }
        if head.starts_with(b"POST /admin/relay-revoke ") {
            handle_admin_request(&mut stream, &ctx, AdminEndpoint::RelayRevoke);
            return;
        }
    }

    let server = ctx.server;
    let abort = make_tcp_abort(&stream);
    let Ok(write_clone) = stream.try_clone() else { return };
    let shared = Arc::new(Mutex::new(write_clone));
    let read_half = ReadHalf { reader: stream, writer: shared.clone(), out_buf: Vec::new() };

    let mut pre_auth: Option<UserConfig> = None;
    let auth_server = server.clone();
    // Start with the tight `16 KiB` pre-authentication frame limit (`handshake_ws_config()`) so unauthenticated peers
    // cannot send multi-megabyte JSON payloads before `hello` authentication completes; `finish_handshake()` lifts the
    // limit to `ws_config()` (`32 MiB`) once authenticated.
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
        Some(handshake_ws_config()),
    );

    let Ok(ws_read) = accepted else { return };
    let ws_write = WebSocket::from_raw_socket(
        AtomicFrameWriter { writer: shared, out_buf: Vec::new() },
        Role::Server,
        Some(ws_config()),
    );

    let reader = SplitWsReader {
        ws: ws_read,
        handshake_deadline: Some(Instant::now() + HANDSHAKE_TIMEOUT),
        abort: abort.clone(),
    };
    let writer = SplitWsWriter { ws: ws_write, abort };

    match pre_auth {
        Some(user) => {
            let _ = server.serve_authenticated(&user, reader, writer);
        }
        None => server.serve_connection(reader, writer),
    }
}

#[derive(Clone, Copy)]
enum AdminEndpoint {
    Status,
    Shutdown,
    RelayLink,
    RelayClients,
    RelayRevoke,
}

const MAX_HTTP_BODY_BYTES: usize = 64 * 1024;

/// Peeks up to `buf.len()` bytes of the opening request line, waiting briefly if the initial TCP segment was shorter
/// than the longest HTTP route prefix (`26` bytes) and hasn't delivered `\n` yet.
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

/// Reads the HTTP request head (`\r\n\r\n`) up to [`MAX_HTTP_HEAD_BYTES`], returning `(head, already_read_body_bytes)`
/// so callers can authenticate headers *before* reading any request body.
fn read_http_head_and_excess(stream: &mut TcpStream) -> std::result::Result<(String, Vec<u8>), &'static str> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    loop {
        let Ok(n) = stream.read(&mut chunk) else {
            return Err("400 Bad Request");
        };
        if n == 0 {
            return Err("400 Bad Request");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
            let excess = buf[pos + 4..].to_vec();
            return Ok((head, excess));
        }
        if buf.len() >= MAX_HTTP_HEAD_BYTES {
            return Err("431 Request Header Fields Too Large");
        }
    }
}

fn read_http_body(stream: &mut TcpStream, head: &str, mut body: Vec<u8>) -> std::result::Result<String, &'static str> {
    let content_len = match head.lines().skip(1).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim().eq_ignore_ascii_case("content-length").then_some(value.trim())
    }) {
        Some(raw) => raw.parse::<usize>().map_err(|_| "400 Bad Request")?,
        None => 0,
    };
    if content_len > MAX_HTTP_BODY_BYTES {
        return Err("413 Payload Too Large");
    }
    let mut chunk = [0u8; 512];
    while body.len() < content_len {
        let Ok(n) = stream.read(&mut chunk) else {
            return Err("400 Bad Request");
        };
        if n == 0 {
            return Err("400 Bad Request");
        }
        let take = n.min(content_len - body.len());
        body.extend_from_slice(&chunk[..take]);
    }
    body.truncate(content_len);
    String::from_utf8(body).map_err(|_| "400 Bad Request")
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

fn write_http_error(stream: &mut TcpStream, status: &str, message: &str) {
    let body = serde_json::json!({ "error": message }).to_string();
    write_http_json(stream, status, body.as_bytes());
}

fn write_http_host_error(stream: &mut TcpStream, status: &str, err: crate::Error) {
    let body = serde_json::json!({ "error": err.to_string(), "hostError": err }).to_string();
    write_http_json(stream, status, body.as_bytes());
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

fn handle_admin_request(stream: &mut TcpStream, ctx: &ConnCtx, endpoint: AdminEndpoint) {
    if !stream.peer_addr().is_ok_and(|addr| addr.ip().to_canonical().is_loopback()) {
        write_http_json(stream, "403 Forbidden", b"{\"error\":\"loopback_only\"}\n");
        return;
    }
    let (head, excess) = match read_http_head_and_excess(stream) {
        Ok(res) => res,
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
    let body = match read_http_body(stream, &head, excess) {
        Ok(body) => body,
        Err(status) => {
            write_http_json(stream, status, b"{\"error\":\"bad_request\"}\n");
            return;
        }
    };

    match endpoint {
        AdminEndpoint::Shutdown => {
            write_http_json(stream, "200 OK", b"{\"stopping\":true}\n");
            let _ = stream.shutdown(Shutdown::Both);
            trigger_shutdown(&ctx.stop, ctx.addr);
        }
        AdminEndpoint::Status => {
            let status = DaemonStatus {
                pid: std::process::id(),
                addr: ctx.addr.to_string(),
                url: connectable_ws_url(ctx.addr),
                uptime_secs: now_unix_secs().saturating_sub(ctx.started_at),
                active_users: ctx.server.active_users(),
                live_agents: ctx.server.live_agent_count(),
                data_dir: Some(ctx.server.root().display().to_string()),
                log_file: ctx.log_file.as_ref().map(|p| p.display().to_string()),
                relay: ctx.relay.as_ref().map(|r| r.status()),
            };
            match serde_json::to_vec(&status) {
                Ok(json) => write_http_json(stream, "200 OK", &json),
                Err(_) => write_http_error(stream, "500 Internal Server Error", "serialize failed"),
            }
        }
        AdminEndpoint::RelayLink => {
            let Some(relay) = &ctx.relay else {
                write_http_error(stream, "400 Bad Request", "relay is not enabled on this server");
                return;
            };
            let parsed: serde_json::Value = if body.trim().is_empty() {
                serde_json::Value::Null
            } else {
                match serde_json::from_str(&body) {
                    Ok(v) => v,
                    Err(err) => {
                        write_http_error(stream, "400 Bad Request", &format!("invalid JSON body: {err}"));
                        return;
                    }
                }
            };
            let req_user = parsed["userId"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let req_ws = parsed["workspace"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let mut matched_configured_ws: Option<PathBuf> = None;
            let mut user = match req_user {
                Some(id) => {
                    if let Some(found) = ctx.configured_users.iter().find(|u| u.id.eq_ignore_ascii_case(id)) {
                        matched_configured_ws = found.workspace.clone();
                        found.clone()
                    } else if !ctx.configured_users.is_empty() {
                        write_http_error(
                            stream,
                            "400 Bad Request",
                            &format!("user {id:?} is not declared in server.toml"),
                        );
                        return;
                    } else {
                        UserConfig::new(id)
                    }
                }
                None => {
                    matched_configured_ws = ctx.default_user.workspace.clone();
                    (*ctx.default_user).clone()
                }
            };
            if let Err(err) = user.validate() {
                write_http_host_error(stream, "400 Bad Request", err);
                return;
            }
            if let Some(ws) = req_ws {
                let cwd = std::env::current_dir().unwrap_or_default();
                let requested = crate::server::config::normalize_config_path(PathBuf::from(ws), &cwd);
                if let Some(cfg_ws) = &matched_configured_ws {
                    if !duolo_core::paths::same_folder(cfg_ws, &requested) {
                        write_http_error(
                            stream,
                            "409 Conflict",
                            &format!(
                                "user {:?} is configured with workspace {} in server.toml",
                                user.id,
                                cfg_ws.display()
                            ),
                        );
                        return;
                    }
                }
                user.workspace = Some(requested);
            }
            if let Some(active) = ctx.server.active_tenant(&user.id) {
                let active_ws = active.state().workspace();
                let same_ws = match (active_ws, user.workspace.as_deref()) {
                    (Some(a), Some(b)) => duolo_core::paths::same_folder(a, b),
                    (None, None) => true,
                    _ => false,
                };
                if !same_ws {
                    let desc = active_ws
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "unrestricted workspace".to_string());
                    write_http_error(
                        stream,
                        "409 Conflict",
                        &format!("tenant {:?} is already running with {desc}", user.id),
                    );
                    return;
                }
            }
            match relay.create_invite(user) {
                Ok(invite) => match serde_json::to_vec(&invite) {
                    Ok(json) => write_http_json(stream, "200 OK", &json),
                    Err(_) => write_http_error(stream, "500 Internal Server Error", "serialize failed"),
                },
                Err(err) => write_http_host_error(stream, "502 Bad Gateway", crate::Error::from(err)),
            }
        }
        AdminEndpoint::RelayClients => {
            let Some(relay) = &ctx.relay else {
                write_http_json(stream, "200 OK", b"[]");
                return;
            };
            match serde_json::to_vec(&relay.clients()) {
                Ok(json) => write_http_json(stream, "200 OK", &json),
                Err(_) => write_http_error(stream, "500 Internal Server Error", "serialize failed"),
            }
        }
        AdminEndpoint::RelayRevoke => {
            let Some(relay) = &ctx.relay else {
                write_http_error(stream, "400 Bad Request", "relay is not enabled on this server");
                return;
            };
            let parsed: serde_json::Value = match serde_json::from_str(&body) {
                Ok(v) => v,
                Err(err) => {
                    write_http_error(stream, "400 Bad Request", &format!("invalid JSON body: {err}"));
                    return;
                }
            };
            let Some(device_id) = parsed["deviceId"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                write_http_error(stream, "400 Bad Request", "missing deviceId");
                return;
            };
            match relay.revoke_client(device_id) {
                Ok(revoked) => {
                    let resp = serde_json::json!({ "revoked": revoked }).to_string();
                    write_http_json(stream, "200 OK", resp.as_bytes());
                }
                Err(err) => write_http_error(stream, "500 Internal Server Error", &err.to_string()),
            }
        }
    }
}
