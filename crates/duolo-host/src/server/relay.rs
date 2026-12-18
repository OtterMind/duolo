//! End-to-end encrypted relay pairing and transport for `duolo serve` and remote desktop clients.
//!
//! Enables NAT-traversal remote access without exposing inbound ports or knowing server IP addresses:
//! - The `duolo serve` host connects outbound to a Duolo relay server (`/v1/connect`) using an anonymous device
//!   session and generates one-time invite links (`duolo://server?v=1&relay=...&code=...&key=...&secret=...&name=...`)
//!   bound to a specific [`UserConfig`] (such as `userA` with `/data/userA`).
//! - A remote desktop client pastes the link, claims the one-time code at `POST /v1/pairings/claim-client`, verifies
//!   the host's X25519 public key against the link, and exchanges ChaCha20-Poly1305 encrypted, optionally compressed
//!   and chunked JSON-RPC frames over `transient: true` relay envelopes.
//! - Each connection completes a 2-way authenticated E2E handshake (`WireFrame::Open` + `WireFrame::Accept`) combining
//!   fresh 128-bit client and host nonces into a joint `session_id` (`<client_nonce>:<host_nonce>`), paired with a
//!   64-frame sliding sequence window so a compromised or multi-instance relay cannot replay old commands across
//!   sessions or daemon restarts, while slight cross-instance frame reordering is resequenced losslessly.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use duolo_core::UserError;
use duolo_link::crypto::{self, Channel, KeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::server::auth::UserConfig;
use crate::server::transport::{TransportAbort, TransportRead, TransportWrite};
use crate::server::ws;
use crate::server::Server;

const RELAY_FILE: &str = "relay.json";
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const PAIRING_TTL_MS: u64 = 10 * 60 * 1000;
const PING_EVERY: Duration = Duration::from_secs(25);
const SILENCE_MS: u64 = 60_000;
const BACKOFF_MIN: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(60);
const DEFLATE_THRESHOLD: usize = 4 * 1024;
/// Raw chunk size before base64 + encryption so every frame fits comfortably under the 256 KiB relay limit.
const CHUNK_SIZE: usize = 100 * 1024;
/// Maximum decrypted plaintext bytes accepted for a single encrypted relay wire frame.
const MAX_FRAME_PLAIN_BYTES: u64 = 256 * 1024;
const MAX_PARTIAL_MESSAGES: usize = 32;
const MAX_REASSEMBLED_BYTES: usize = 32 * 1024 * 1024;
const MAX_INBOUND_QUEUE_BYTES: usize = 40 * 1024 * 1024;
const MAX_PARTS: usize = (MAX_REASSEMBLED_BYTES / CHUNK_SIZE) + 16;
const PARTIAL_TTL: Duration = Duration::from_secs(60);
const SEEN_OPEN_HISTORY: usize = 1024;
const REORDER_WINDOW: usize = 64;
const UNKNOWN_SENDER_COOLDOWN: Duration = Duration::from_secs(2);

/// Parsed fields of a `duolo://server?v=1&...` invite link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRelayLink {
    pub relay: String,
    pub code: String,
    pub server_public_key: [u8; 32],
    pub secret: Vec<u8>,
    pub name: Option<String>,
}

/// Generated invite link and QR code returned by [`RelayBridge::create_invite`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayInvite {
    pub link: String,
    pub svg: String,
    pub code: String,
    pub relay: String,
    pub user_id: String,
    #[serde(default)]
    pub workspace: Option<String>,
    pub expires_at: u64,
}

/// Paired remote client entry exposed to server operators (never includes secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayClientView {
    pub device_id: String,
    pub name: String,
    pub user_id: String,
    #[serde(default)]
    pub workspace: Option<String>,
    pub online: bool,
    pub paired_at: u64,
}

/// Runtime status of a server's outbound relay connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayBridgeStatus {
    pub relay: String,
    pub connected: bool,
    #[serde(default)]
    pub device_id: Option<String>,
    pub clients: usize,
    #[serde(default)]
    pub error: Option<String>,
}

/// Persisted credentials held by a desktop client in `hosts.json` for a relay-paired server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayCredentials {
    pub relay: String,
    pub token: String,
    pub device_id: String,
    pub peer_device_id: String,
    pub peer_public_key: String,
    pub key_secret: String,
    pub pairing_secret: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RelaySaved {
    relay: String,
    key_secret: String,
    auth_token: Option<String>,
    device_id: Option<String>,
    clients: Vec<PairedClient>,
    pending: Vec<PendingPairing>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PairedClient {
    device_id: String,
    name: String,
    public_key: String,
    secret: String,
    user: Option<UserConfig>,
    paired_at: u64,
}

impl PairedClient {
    fn resolved_user(&self) -> UserConfig {
        self.user.clone().unwrap_or_else(|| UserConfig::new("default"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingPairing {
    secret: String,
    user: UserConfig,
    expires_at: u64,
}

/// Encrypted payload frame exchanged inside each relay `transient: true` message.
///
/// Every session begins with `Open { s: client_nonce }` answered by `Accept { s: client_nonce, h: host_nonce }`; all
/// subsequent frames in both directions carry the joint `s = "{client_nonce}:{host_nonce}"` and a per-direction
/// sequence number `q` starting at `1`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum WireFrame {
    Open { s: String },
    Accept { s: String, h: String },
    Msg { s: String, q: u64, d: String },
    Part { s: String, q: u64, m: String, i: usize, n: usize, d: String },
    Bye { s: String, q: u64 },
}

enum SequencedPayload {
    Msg(String),
    Part { m: String, i: usize, n: usize, d: String },
    Bye,
}

enum WindowPush<T> {
    Ready(Vec<T>),
    DuplicateOrBuffered,
    Overflow,
}

/// Bounded sliding sequence window that resequences slightly reordered transient frames while rejecting duplicates and
/// unbounded sequence gaps.
struct SeqWindow<T> {
    next_seq: u64,
    buffered: BTreeMap<u64, T>,
}

impl<T> Default for SeqWindow<T> {
    fn default() -> Self {
        Self { next_seq: 1, buffered: BTreeMap::new() }
    }
}

impl<T> SeqWindow<T> {
    fn push(&mut self, seq: u64, item: T) -> WindowPush<T> {
        if seq < self.next_seq || self.buffered.contains_key(&seq) {
            return WindowPush::DuplicateOrBuffered;
        }
        if seq == self.next_seq {
            let mut ready = vec![item];
            self.next_seq = self.next_seq.saturating_add(1);
            while let Some(next_item) = self.buffered.remove(&self.next_seq) {
                ready.push(next_item);
                self.next_seq = self.next_seq.saturating_add(1);
            }
            return WindowPush::Ready(ready);
        }
        if seq - self.next_seq > REORDER_WINDOW as u64 || self.buffered.len() >= REORDER_WINDOW {
            return WindowPush::Overflow;
        }
        self.buffered.insert(seq, item);
        WindowPush::DuplicateOrBuffered
    }
}

struct BoundedQueueState {
    queue: VecDeque<String>,
    bytes: usize,
    senders: usize,
    closed: bool,
}

struct BoundedQueueShared {
    state: Mutex<BoundedQueueState>,
    cvar: Condvar,
}

struct BoundedTx {
    shared: Arc<BoundedQueueShared>,
}

impl Clone for BoundedTx {
    fn clone(&self) -> Self {
        let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.senders = guard.senders.saturating_add(1);
        drop(guard);
        Self { shared: self.shared.clone() }
    }
}

impl BoundedTx {
    fn send(&self, msg: String) -> Result<(), ()> {
        let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed {
            return Err(());
        }
        if guard.bytes > 0 && guard.bytes.saturating_add(msg.len()) > MAX_INBOUND_QUEUE_BYTES {
            guard.closed = true;
            guard.queue.clear();
            guard.bytes = 0;
            self.shared.cvar.notify_all();
            return Err(());
        }
        guard.bytes = guard.bytes.saturating_add(msg.len());
        guard.queue.push_back(msg);
        self.shared.cvar.notify_one();
        Ok(())
    }

    fn close(&self) {
        let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.closed {
            guard.closed = true;
            self.shared.cvar.notify_all();
        }
    }
}

impl Drop for BoundedTx {
    fn drop(&mut self) {
        let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.senders = guard.senders.saturating_sub(1);
        if guard.senders == 0 && !guard.closed {
            guard.closed = true;
            self.shared.cvar.notify_all();
        }
    }
}

struct BoundedRx {
    shared: Arc<BoundedQueueShared>,
    abort: Option<TransportAbort>,
}

impl TransportRead for BoundedRx {
    fn recv(&mut self) -> io::Result<Option<String>> {
        let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(msg) = guard.queue.pop_front() {
                guard.bytes = guard.bytes.saturating_sub(msg.len());
                return Ok(Some(msg));
            }
            if guard.closed {
                return Ok(None);
            }
            guard = self.shared.cvar.wait(guard).unwrap_or_else(|p| p.into_inner());
        }
    }

    fn abort_handle(&self) -> Option<TransportAbort> {
        self.abort.clone()
    }
}

impl Drop for BoundedRx {
    fn drop(&mut self) {
        let mut guard = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.closed = true;
        guard.queue.clear();
        guard.bytes = 0;
        self.shared.cvar.notify_all();
    }
}

fn bounded_channel(abort: Option<TransportAbort>) -> (BoundedTx, BoundedRx) {
    let shared = Arc::new(BoundedQueueShared {
        state: Mutex::new(BoundedQueueState { queue: VecDeque::new(), bytes: 0, senders: 1, closed: false }),
        cvar: Condvar::new(),
    });
    let close_shared = shared.clone();
    let wrapped_abort: Option<TransportAbort> = Some(Arc::new(move || {
        {
            let mut guard = close_shared.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.closed = true;
            close_shared.cvar.notify_all();
        }
        if let Some(inner) = &abort {
            inner();
        }
    }));
    (BoundedTx { shared: shared.clone() }, BoundedRx { shared, abort: wrapped_abort })
}

struct MonotonicClock {
    origin: Instant,
    last_heard_ms: AtomicU64,
}

impl MonotonicClock {
    fn new() -> Arc<Self> {
        Arc::new(Self { origin: Instant::now(), last_heard_ms: AtomicU64::new(0) })
    }

    fn mark_heard(&self) {
        let ms = self.origin.elapsed().as_millis().min(u64::MAX as u128) as u64;
        self.last_heard_ms.store(ms, Ordering::Release);
    }

    fn silence_ms(&self) -> u64 {
        let now = self.origin.elapsed().as_millis().min(u64::MAX as u128) as u64;
        now.saturating_sub(self.last_heard_ms.load(Ordering::Acquire))
    }
}

enum UnpackedChunk {
    Msg(String),
    Part { m: String, i: usize, n: usize, d: String },
}

/// Shared outbound relay WebSocket writer that aborts the underlying OS socket first (so a stalled write never
/// deadlocks shutdown), drops the writer, and wakes its keepalive thread immediately on [`SharedRelayOut::close`].
struct SharedRelayOut {
    writer: Mutex<Option<Box<dyn TransportWrite>>>,
    abort: Option<TransportAbort>,
    closed: AtomicBool,
    stop_cvar: Condvar,
}

impl SharedRelayOut {
    fn new(writer: Box<dyn TransportWrite>) -> Arc<Self> {
        let abort = writer.abort_handle();
        Arc::new(Self {
            writer: Mutex::new(Some(writer)),
            abort,
            closed: AtomicBool::new(false),
            stop_cvar: Condvar::new(),
        })
    }

    fn send(&self, message: &str) -> io::Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(io::Error::new(ErrorKind::BrokenPipe, "relay WebSocket closed"));
        }
        let mut guard = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        let Some(writer) = guard.as_mut() else {
            return Err(io::Error::new(ErrorKind::BrokenPipe, "relay WebSocket closed"));
        };
        let res = writer.send(message);
        if res.is_err() {
            self.closed.store(true, Ordering::Release);
            *guard = None;
            self.stop_cvar.notify_all();
        }
        res
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            if let Some(abort) = &self.abort {
                abort();
            }
        }
        let taken = self.writer.lock().unwrap_or_else(|p| p.into_inner()).take();
        drop(taken);
        self.stop_cvar.notify_all();
    }

    fn spawn_keepalive(self: &Arc<Self>, clock: Arc<MonotonicClock>) {
        let out = self.clone();
        thread::spawn(move || loop {
            {
                let guard = out.writer.lock().unwrap_or_else(|p| p.into_inner());
                if guard.is_none() || out.closed.load(Ordering::Acquire) {
                    break;
                }
                let (after_wait, _) = out.stop_cvar.wait_timeout(guard, PING_EVERY).unwrap_or_else(|p| p.into_inner());
                if after_wait.is_none() || out.closed.load(Ordering::Acquire) {
                    break;
                }
            }
            if clock.silence_ms() > SILENCE_MS {
                out.close();
                break;
            }
            if out.send(r#"{"type":"ping"}"#).is_err() {
                break;
            }
        });
    }
}

/// Formats a `duolo://server?v=1&...` invite link for a desktop client.
pub fn format_relay_link(relay: &str, code: &str, pubkey: &[u8; 32], secret: &[u8], name: &str) -> String {
    let mut link = format!(
        "duolo://server?v=1&relay={}&code={}&key={}&secret={}",
        percent_encode(relay.trim_end_matches('/')),
        percent_encode(code),
        crypto::base64url(pubkey),
        crypto::base64url(secret),
    );
    let trimmed = name.trim();
    if !trimmed.is_empty() {
        link.push_str("&name=");
        link.push_str(&percent_encode(trimmed));
    }
    link
}

/// Parses and validates a `duolo://server?v=1&...` invite link.
pub fn parse_relay_link(raw: &str) -> Result<ParsedRelayLink> {
    parse_relay_link_inner(raw).map_err(|_| UserError::InvalidInviteLink.into())
}

fn parse_relay_link_inner(raw: &str) -> Result<ParsedRelayLink> {
    let without_fragment = raw.trim().split('#').next().unwrap_or_default().trim();
    const PREFIX: &str = "duolo://server?";
    if without_fragment.len() < PREFIX.len() || !without_fragment[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) {
        bail!("invalid invite link; expected duolo://server?...");
    }
    let query = &without_fragment[PREFIX.len()..];
    let mut version = None;
    let mut relay = None;
    let mut code = None;
    let mut key = None;
    let mut secret = None;
    let mut name = None;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').ok_or_else(|| anyhow!("malformed invite link query parameter"))?;
        let val = percent_decode(v)?;
        match k {
            "v" => version = Some(val),
            "relay" => relay = Some(val),
            "code" => code = Some(val),
            "key" => key = Some(val),
            "secret" => secret = Some(val),
            "name" => name = Some(val),
            _ => {}
        }
    }
    ensure!(version.as_deref() == Some("1"), "unsupported invite link version");
    let raw_relay = relay.ok_or_else(|| anyhow!("invite link is missing relay URL"))?;
    let has_http_scheme = raw_relay.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://"))
        || raw_relay.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"));
    ensure!(has_http_scheme, "invite link has invalid relay URL scheme");
    let relay = normalize_relay_url(&raw_relay)?;
    let code = code.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("missing code"))?;
    let key_raw = key.ok_or_else(|| anyhow!("missing server public key"))?;
    let key_bytes = decode_b64_any(&key_raw).context("invalid server public key")?;
    let server_public_key: [u8; 32] =
        key_bytes.try_into().map_err(|_| anyhow!("server public key must be 32 bytes"))?;
    let secret_raw = secret.ok_or_else(|| anyhow!("missing pairing secret"))?;
    let secret = decode_b64_any(&secret_raw).context("invalid pairing secret")?;
    ensure!(secret.len() == 32, "pairing secret must be 32 bytes");
    let name = name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(ParsedRelayLink { relay, code, server_public_key, secret, name })
}

/// Renders an SVG QR code for `link`.
pub fn qr_svg(link: &str) -> Result<String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(link.as_bytes()).context("cannot generate QR code")?;
    Ok(code.render::<svg::Color<'_>>().min_dimensions(220, 220).quiet_zone(true).build())
}

/// Normalizes a relay HTTP(S) base URL into a canonical `http://` or `https://` URL without trailing slash.
pub fn normalize_relay_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.contains(['?', '#', '@']) {
        return Err(UserError::InvalidServerUrl { url: raw.trim().to_string() }.into());
    }
    let with_scheme = if let Some((scheme, rest)) = trimmed.split_once("://") {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("ws") {
            format!("http://{rest}")
        } else if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("wss") {
            format!("https://{rest}")
        } else {
            return Err(UserError::InvalidServerUrl { url: raw.trim().to_string() }.into());
        }
    } else {
        format!("https://{trimmed}")
    };
    let normalized = with_scheme.strip_suffix("/v1/connect").unwrap_or(&with_scheme).trim_end_matches('/').to_string();
    let ws = relay_ws_url(&normalized)?;
    ws::normalize_ws_url(&ws).map_err(|_| UserError::InvalidServerUrl { url: raw.trim().to_string() })?;
    Ok(normalized)
}

fn relay_ws_url(relay_http: &str) -> Result<String> {
    let base = relay_http.trim_end_matches('/');
    if let Some(rest) = base.strip_prefix("https://") {
        Ok(format!("wss://{rest}/v1/connect"))
    } else if let Some(rest) = base.strip_prefix("http://") {
        Ok(format!("ws://{rest}/v1/connect"))
    } else {
        Err(UserError::InvalidServerUrl { url: relay_http.to_string() }.into())
    }
}

/// Claims a `duolo://server?v=1&...` invite link on behalf of a desktop client, verifying the host's public key
/// against the link to prevent MITM substitution by the relay.
pub fn claim_relay_link(raw_link: &str, client_name: &str) -> Result<(String, RelayCredentials)> {
    let parsed = parse_relay_link(raw_link)?;
    let key = KeyPair::generate();
    let api = RelayApi::new(&parsed.relay);
    let clean_name = client_name.trim();
    let register_name = if clean_name.is_empty() { "Duolo Client" } else { clean_name };
    let claimed = api.claim_client(&parsed.code, register_name, &key.public_base64())?;

    let remote_key = crypto::key32(&claimed.desktop.public_key).map_err(|_| {
        eprintln!("relay pairing: relay returned malformed host public key");
        UserError::LinkRefused
    })?;
    if remote_key != parsed.server_public_key {
        eprintln!("relay pairing: host public key from relay does not match the invite link");
        return Err(UserError::LinkRefused.into());
    }
    if key.channel_as_peer(&remote_key, &parsed.secret).is_none() {
        eprintln!("relay pairing: non-contributory X25519 key or invalid secret length");
        return Err(UserError::LinkRefused.into());
    }

    let display_name = parsed
        .name
        .or_else(|| (!claimed.desktop.name.trim().is_empty()).then(|| claimed.desktop.name.clone()))
        .unwrap_or_else(|| "Relay Server".to_string());

    let creds = RelayCredentials {
        relay: parsed.relay,
        token: claimed.token,
        device_id: claimed.device.id,
        peer_device_id: claimed.desktop.id,
        peer_public_key: claimed.desktop.public_key,
        key_secret: key.secret_base64(),
        pairing_secret: crypto::base64(&parsed.secret),
    };
    Ok((display_name, creds))
}

/// Connects a desktop client to a previously paired remote `duolo serve` over the relay, returning a full-duplex
/// E2E-encrypted `(TransportRead, TransportWrite)` pair.
pub fn connect_relay(creds: &RelayCredentials) -> Result<(Box<dyn TransportRead + Send>, Box<dyn TransportWrite>)> {
    let key = KeyPair::from_base64(&creds.key_secret).context("invalid stored client key")?;
    let peer_pub = crypto::key32(&creds.peer_public_key).context("invalid stored host public key")?;
    let secret = crypto::from_base64(&creds.pairing_secret).context("invalid stored pairing secret")?;
    let channel = key
        .channel_as_peer(&peer_pub, &secret)
        .ok_or_else(|| anyhow!("invalid or non-contributory stored relay channel"))?;

    let ws_url = relay_ws_url(&creds.relay)?;
    let (mut ws_read, ws_write) = ws::connect(&ws_url, Some(&creds.token))?;

    // Wait for the opening relay `hello` envelope so we verify the session and confirm whether the host is online.
    let hello_line = match ws_read.recv() {
        Ok(Some(line)) => line,
        Ok(None) => bail!("relay closed connection before hello"),
        Err(err) => {
            if err.to_string().contains("(4401)") {
                return Err(anyhow::Error::new(crate::Error::unauthorized("relay client session was revoked")));
            }
            return Err(err).context("relay closed before hello");
        }
    };
    let hello: Value = serde_json::from_str(&hello_line).context("invalid relay hello")?;
    if hello["type"].as_str() != Some("hello") {
        bail!("unexpected opening relay frame: {}", hello["type"]);
    }
    let host_online = hello["peers"].as_array().is_some_and(|peers| {
        peers.iter().any(|p| p["id"].as_str() == Some(&creds.peer_device_id) && p["online"] == true)
    });
    if !host_online {
        bail!("remote server is offline on relay");
    }

    let shared_ws_write = SharedRelayOut::new(ws_write);
    let clock = MonotonicClock::new();

    let client_nonce = Uuid::new_v4().simple().to_string();
    let alive = Arc::new(AtomicBool::new(true));

    let mut writer = RelayPeerWriter {
        ws: shared_ws_write.clone(),
        alive: alive.clone(),
        session_id: String::new(),
        from_device: creds.device_id.clone(),
        to_device: creds.peer_device_id.clone(),
        send_key: channel.from_phone,
        seq: AtomicU64::new(1),
    };
    // Complete the 2-way E2E session handshake (`Open` -> `Accept`) while `ws_read` still enforces `HANDSHAKE_TIMEOUT`
    // so replay across sessions or daemon restarts is cryptographically impossible.
    if let Err(err) = writer.send_frame(&WireFrame::Open { s: client_nonce.clone() }) {
        shared_ws_write.close();
        return Err(err).context("cannot send E2E relay open frame");
    }

    let recv_key = channel.to_phone;
    let host_nonce = loop {
        let line = match ws_read.recv() {
            Ok(Some(line)) => line,
            Ok(None) => {
                shared_ws_write.close();
                bail!("relay closed connection during E2E handshake");
            }
            Err(err) => {
                shared_ws_write.close();
                if err.to_string().contains("(4401)") {
                    return Err(anyhow::Error::new(crate::Error::unauthorized("relay client session was revoked")));
                }
                return Err(err).context("timed out waiting for remote server E2E relay handshake");
            }
        };
        clock.mark_heard();
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        match msg["type"].as_str() {
            Some("message") => {
                let Some(from) = msg["from"].as_str().filter(|f| *f == creds.peer_device_id) else { continue };
                let Some(id) = msg["id"].as_str() else { continue };
                let Some(body) = msg["body"].as_str() else { continue };
                let aad = crypto::header(id, from, &creds.device_id);
                let Ok(plain) = crypto::open_limited(&recv_key, body, &aad, MAX_FRAME_PLAIN_BYTES) else { continue };
                if let Ok(WireFrame::Accept { s, h }) = serde_json::from_slice::<WireFrame>(&plain) {
                    if s == client_nonce && (16..=64).contains(&h.len()) {
                        break h;
                    }
                }
            }
            Some("presence") if msg["device"].as_str() == Some(&creds.peer_device_id) && msg["online"] == false => {
                shared_ws_write.close();
                bail!("remote server went offline on relay");
            }
            Some("removed")
                if msg["device"].as_str() == Some(&creds.peer_device_id)
                    || msg["device"].as_str() == Some(&creds.device_id) =>
            {
                shared_ws_write.close();
                return Err(anyhow::Error::new(crate::Error::unauthorized("relay client session was revoked")));
            }
            Some("error") if msg["code"].as_str() == Some("offline") => {
                shared_ws_write.close();
                bail!("remote server is offline on relay");
            }
            _ => {}
        }
    };

    if let Err(err) = ws_read.finish_handshake() {
        shared_ws_write.close();
        return Err(err).context("cannot finalize relay WebSocket handshake");
    }

    let session_id = format!("{client_nonce}:{host_nonce}");
    writer.session_id = session_id.clone();
    shared_ws_write.spawn_keepalive(clock.clone());

    let abort_out = shared_ws_write.clone();
    let abort_handle: TransportAbort = Arc::new(move || abort_out.close());
    let (in_tx, in_rx) = bounded_channel(Some(abort_handle));

    // Inbound decrypt + session/sequence window verification + reassembly loop.
    let peer_id = creds.peer_device_id.clone();
    let my_id = creds.device_id.clone();
    let reader_alive = alive;
    let reader_out = shared_ws_write;
    thread::spawn(move || {
        let mut reassembler = Reassembler::default();
        let mut seq_window = SeqWindow::<SequencedPayload>::default();
        'outer: while let Ok(Some(line)) = ws_read.recv() {
            clock.mark_heard();
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            match msg["type"].as_str() {
                Some("message") => {
                    let Some(from) = msg["from"].as_str() else { continue };
                    if from != peer_id {
                        continue;
                    }
                    let Some(id) = msg["id"].as_str() else { continue };
                    let Some(body) = msg["body"].as_str() else { continue };
                    let aad = crypto::header(id, from, &my_id);
                    let Ok(plain) = crypto::open_limited(&recv_key, body, &aad, MAX_FRAME_PLAIN_BYTES) else {
                        continue;
                    };
                    let Ok(frame) = serde_json::from_slice::<WireFrame>(&plain) else { continue };
                    let (q, payload) = match frame {
                        WireFrame::Open { .. } | WireFrame::Accept { .. } => continue,
                        WireFrame::Msg { s, q, d } if s == session_id => (q, SequencedPayload::Msg(d)),
                        WireFrame::Part { s, q, m, i, n, d } if s == session_id => {
                            (q, SequencedPayload::Part { m, i, n, d })
                        }
                        WireFrame::Bye { s, q } if s == session_id => (q, SequencedPayload::Bye),
                        _ => continue,
                    };
                    let ready = match seq_window.push(q, payload) {
                        WindowPush::Ready(items) => items,
                        WindowPush::DuplicateOrBuffered => continue,
                        WindowPush::Overflow => break 'outer,
                    };
                    for item in ready {
                        match item {
                            SequencedPayload::Msg(d) => {
                                if in_tx.send(d).is_err() {
                                    break 'outer;
                                }
                            }
                            SequencedPayload::Part { m, i, n, d } => {
                                if let Some(full) = reassembler.push(m, i, n, &d) {
                                    if in_tx.send(full).is_err() {
                                        break 'outer;
                                    }
                                }
                            }
                            SequencedPayload::Bye => break 'outer,
                        }
                    }
                }
                Some("presence") => {
                    if msg["device"].as_str() == Some(&peer_id) && msg["online"] == false {
                        break;
                    }
                }
                Some("removed") => {
                    if msg["device"].as_str() == Some(&peer_id) || msg["device"].as_str() == Some(&my_id) {
                        break;
                    }
                }
                Some("error") if msg["code"].as_str() == Some("offline") => {
                    break;
                }
                _ => {}
            }
        }
        in_tx.close();
        reader_alive.store(false, Ordering::Release);
        reader_out.close();
    });

    Ok((Box::new(in_rx), Box::new(writer)))
}

/// Best-effort unregistration of a paired client device from its relay server when the client removes the server from
/// `hosts.json`.
pub fn unpair_relay_client(creds: &RelayCredentials) {
    let _ = RelayApi::new(&creds.relay).remove_device(&creds.token, &creds.device_id);
}

struct RelayPeerWriter {
    ws: Arc<SharedRelayOut>,
    alive: Arc<AtomicBool>,
    session_id: String,
    from_device: String,
    to_device: String,
    send_key: [u8; 32],
    seq: AtomicU64,
}

impl RelayPeerWriter {
    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn send_frame(&self, frame: &WireFrame) -> io::Result<()> {
        let plain = serde_json::to_vec(frame).map_err(|e| io::Error::other(e.to_string()))?;
        let msg_id = format!("r-{}", Uuid::new_v4().simple());
        let aad = crypto::header(&msg_id, &self.from_device, &self.to_device);
        let body = seal_auto(&self.send_key, &plain, &aad);
        let envelope = json!({
            "type": "send",
            "to": self.to_device,
            "id": msg_id,
            "body": body,
            "transient": true,
        })
        .to_string();
        self.ws.send(&envelope)
    }
}

impl TransportWrite for RelayPeerWriter {
    fn send(&mut self, message: &str) -> io::Result<()> {
        if !self.alive.load(Ordering::Acquire) {
            return Err(io::Error::new(ErrorKind::BrokenPipe, "relay connection closed"));
        }
        for chunk in split_message(message) {
            let q = self.next_seq();
            let frame = match chunk {
                UnpackedChunk::Msg(d) => WireFrame::Msg { s: self.session_id.clone(), q, d },
                UnpackedChunk::Part { m, i, n, d } => WireFrame::Part { s: self.session_id.clone(), q, m, i, n, d },
            };
            self.send_frame(&frame)?;
        }
        Ok(())
    }

    fn abort_handle(&self) -> Option<TransportAbort> {
        let out = self.ws.clone();
        let alive = self.alive.clone();
        Some(Arc::new(move || {
            alive.store(false, Ordering::Release);
            out.close();
        }))
    }
}

impl Drop for RelayPeerWriter {
    fn drop(&mut self) {
        if self.alive.swap(false, Ordering::AcqRel) {
            let q = self.next_seq();
            let _ = self.send_frame(&WireFrame::Bye { s: self.session_id.clone(), q });
        }
        self.ws.close();
    }
}

struct ActiveRelaySession {
    session_id: String,
    window: SeqWindow<SequencedPayload>,
    tx: BoundedTx,
}

struct BridgeState {
    saved: RelaySaved,
    key: KeyPair,
    channels: HashMap<String, Channel>,
    connected: bool,
    last_error: Option<String>,
    online_peers: HashSet<String>,
    sessions: HashMap<String, ActiveRelaySession>,
    seen_opens: VecDeque<String>,
    reassemblers: HashMap<String, Reassembler>,
    unknown_cooldown: HashMap<String, Instant>,
    ws_out: Option<Arc<SharedRelayOut>>,
}

/// Persistent outbound relay bridge running inside `duolo serve`: accepts paired remote desktop clients over the
/// relay, decrypts their E2E frames, and routes each client to its assigned user's [`crate::server::ManagedHost`].
pub struct RelayBridge {
    relay: String,
    data_dir: PathBuf,
    host_name: String,
    server: Arc<Server>,
    state: Mutex<BridgeState>,
    persist_lock: Mutex<()>,
    stop: AtomicBool,
}

impl std::fmt::Debug for RelayBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        f.debug_struct("RelayBridge")
            .field("relay", &self.relay)
            .field("connected", &state.connected)
            .field("clients", &state.saved.clients.len())
            .finish()
    }
}

impl RelayBridge {
    /// Loads (or initializes) `<data_dir>/relay.json` and spawns the background outbound relay connection loop.
    pub fn start(relay_url: String, data_dir: PathBuf, host_name: String, server: Arc<Server>) -> Result<Arc<Self>> {
        let relay = normalize_relay_url(&relay_url)?;
        let path = data_dir.join(RELAY_FILE);
        let mut saved = load_relay_saved(&path)?;
        if saved.relay != relay {
            saved = RelaySaved { relay: relay.clone(), key_secret: saved.key_secret, ..RelaySaved::default() };
        }
        let key = if saved.key_secret.trim().is_empty() {
            KeyPair::generate()
        } else {
            KeyPair::from_base64(&saved.key_secret).unwrap_or_else(|_| KeyPair::generate())
        };
        saved.key_secret = key.secret_base64();
        prune_pending(&mut saved.pending, now_ms());
        let channels = build_host_channels(&key, &saved.clients);
        duolo_core::store::save_private_json(&path, &saved)?;

        let bridge = Arc::new(Self {
            relay,
            data_dir,
            host_name,
            server,
            state: Mutex::new(BridgeState {
                saved,
                key,
                channels,
                connected: false,
                last_error: None,
                online_peers: HashSet::new(),
                sessions: HashMap::new(),
                seen_opens: VecDeque::new(),
                reassemblers: HashMap::new(),
                unknown_cooldown: HashMap::new(),
                ws_out: None,
            }),
            persist_lock: Mutex::new(()),
            stop: AtomicBool::new(false),
        });

        let runner = bridge.clone();
        thread::Builder::new()
            .name("duolo-server-relay".into())
            .spawn(move || runner.run_loop())
            .context("cannot spawn relay bridge thread")?;

        Ok(bridge)
    }

    /// Serializes disk writes strictly in commit order: acquires `persist_lock` first, clones the latest in-memory
    /// `RelaySaved` under `state`, drops `state`, and writes atomically so an older snapshot can never clobber a newer
    /// one.
    fn persist_current(&self) -> Result<()> {
        let _guard = self.persist_lock.lock().unwrap_or_else(|p| p.into_inner());
        let snapshot = self.state.lock().unwrap_or_else(|p| p.into_inner()).saved.clone();
        duolo_core::store::save_private_json(&self.data_dir.join(RELAY_FILE), &snapshot)
    }

    /// Current connection status of the relay bridge.
    pub fn status(&self) -> RelayBridgeStatus {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        RelayBridgeStatus {
            relay: self.relay.clone(),
            connected: state.connected,
            device_id: state.saved.device_id.clone(),
            clients: state.saved.clients.len(),
            error: state.last_error.clone(),
        }
    }

    /// Lists all paired remote desktop clients and whether each is currently online on the relay.
    pub fn clients(&self) -> Vec<RelayClientView> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state
            .saved
            .clients
            .iter()
            .map(|c| {
                let user = c.resolved_user();
                RelayClientView {
                    device_id: c.device_id.clone(),
                    name: c.name.clone(),
                    user_id: user.id,
                    workspace: user.workspace.as_ref().map(|w| w.display().to_string()),
                    online: state.online_peers.contains(&c.device_id),
                    paired_at: c.paired_at,
                }
            })
            .collect()
    }

    /// Generates a one-time 10-minute invite link and QR code bound to `user` (id + optional workspace).
    pub fn create_invite(&self, user: UserConfig) -> Result<RelayInvite> {
        user.validate().map_err(anyhow::Error::from)?;
        let (token, _) = self.ensure_registered()?;
        let api = RelayApi::new(&self.relay);
        let code = api.create_pairing(&token)?;
        let secret = crypto::random_secret();
        let expires_at = now_ms() + PAIRING_TTL_MS;
        let pubkey = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            prune_pending(&mut state.saved.pending, now_ms());
            state.saved.pending.push(PendingPairing {
                secret: crypto::base64(&secret),
                user: user.clone(),
                expires_at,
            });
            state.key.public_bytes()
        };
        self.persist_current()?;
        let link = format_relay_link(&self.relay, &code, &pubkey, &secret, &self.host_name);
        let svg = qr_svg(&link)?;
        Ok(RelayInvite {
            link,
            svg,
            code,
            relay: self.relay.clone(),
            user_id: user.id,
            workspace: user.workspace.map(|w| w.display().to_string()),
            expires_at,
        })
    }

    /// Revokes a paired remote desktop client on both the relay server and local `relay.json`.
    pub fn revoke_client(&self, device_id: &str) -> Result<bool> {
        let (token, removed) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let before = state.saved.clients.len();
            state.saved.clients.retain(|c| c.device_id != device_id);
            let removed = state.saved.clients.len() != before;
            state.channels.remove(device_id);
            if let Some(session) = state.sessions.remove(device_id) {
                session.tx.close();
            }
            state.reassemblers.remove(device_id);
            state.online_peers.remove(device_id);
            (state.saved.auth_token.clone(), removed)
        };
        if removed {
            self.persist_current()?;
        }
        if let Some(tok) = token {
            let _ = RelayApi::new(&self.relay).remove_device(&tok, device_id);
        }
        Ok(removed)
    }

    /// Stops the relay bridge loop and closes the underlying WebSocket immediately.
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        let ws_out = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.connected = false;
            state.sessions.clear();
            state.reassemblers.clear();
            state.ws_out.take()
        };
        if let Some(out) = ws_out {
            out.close();
        }
    }

    fn ensure_registered(&self) -> Result<(String, String)> {
        let (existing_token, existing_device, pubkey) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.saved.auth_token.clone(), state.saved.device_id.clone(), state.key.public_base64())
        };
        if let (Some(token), Some(device)) = (existing_token.clone(), existing_device) {
            return Ok((token, device));
        }
        let api = RelayApi::new(&self.relay);
        let token = match existing_token {
            Some(tok) => tok,
            None => api.sign_in_anonymous()?,
        };
        let (final_token, device) = match api.register_device(&token, &self.host_name, current_platform(), &pubkey) {
            Ok(id) => (token, id),
            Err(HttpFailure::Status(code, _)) if code == 401 || code == 403 => {
                // Only re-issue an anonymous identity when the relay explicitly rejected the token (401/403), never on
                // transient 5xx or network timeouts (which would orphan existing paired clients).
                let fresh = api.sign_in_anonymous()?;
                let id = api
                    .register_device(&fresh, &self.host_name, current_platform(), &pubkey)
                    .map_err(HttpFailure::into_anyhow)?;
                (fresh, id)
            }
            Err(err) => return Err(err.into_anyhow()),
        };
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.saved.auth_token = Some(final_token.clone());
            state.saved.device_id = Some(device.clone());
        }
        self.persist_current()?;
        Ok((final_token, device))
    }

    fn run_loop(self: Arc<Self>) {
        let mut backoff = BACKOFF_MIN;
        while !self.stop.load(Ordering::Acquire) {
            let started = Instant::now();
            match self.run_session() {
                Ok(()) => {}
                Err(err) => {
                    if !self.stop.load(Ordering::Acquire) {
                        let msg = err.to_string();
                        if msg.contains("(4401)") {
                            {
                                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                                state.saved.device_id = None;
                                if msg.contains("unauthorized") {
                                    state.saved.auth_token = None;
                                }
                            }
                            let _ = self.persist_current();
                        }
                        eprintln!("server relay: {err:#}");
                        self.state.lock().unwrap_or_else(|p| p.into_inner()).last_error = Some(msg);
                    }
                }
            }
            let old_out = {
                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                state.connected = false;
                state.online_peers.clear();
                state.sessions.clear();
                state.reassemblers.clear();
                state.ws_out.take()
            };
            if let Some(out) = old_out {
                out.close();
            }
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            if started.elapsed() > BACKOFF_MAX {
                backoff = BACKOFF_MIN;
            }
            let deadline = Instant::now() + backoff;
            while Instant::now() < deadline && !self.stop.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(100));
            }
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }

    fn run_session(self: &Arc<Self>) -> Result<()> {
        let (token, my_device_id) = self.ensure_registered()?;
        let ws_url = relay_ws_url(&self.relay)?;
        let (mut ws_read, ws_write) = ws::connect(&ws_url, Some(&token))?;
        let shared_out = SharedRelayOut::new(ws_write);
        let clock = MonotonicClock::new();

        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if self.stop.load(Ordering::Acquire) {
                shared_out.close();
                return Ok(());
            }
            state.ws_out = Some(shared_out.clone());
            state.last_error = None;
        }

        shared_out.spawn_keepalive(clock.clone());
        let mut handshake_done = false;

        while !self.stop.load(Ordering::Acquire) {
            let line = match ws_read.recv() {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(err) => {
                    shared_out.close();
                    return Err(err.into());
                }
            };
            clock.mark_heard();
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            match msg["type"].as_str() {
                Some("hello") => {
                    if !handshake_done {
                        let _ = ws_read.finish_handshake();
                        handshake_done = true;
                    }
                    let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                    state.connected = true;
                    state.online_peers.clear();
                    if let Some(peers) = msg["peers"].as_array() {
                        for peer in peers {
                            if peer["online"] == true {
                                if let Some(id) = peer["id"].as_str() {
                                    state.online_peers.insert(id.to_string());
                                }
                            }
                        }
                    }
                }
                Some("presence") => {
                    if let Some(id) = msg["device"].as_str() {
                        let online = msg["online"] == true;
                        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                        if online {
                            state.online_peers.insert(id.to_string());
                        } else {
                            state.online_peers.remove(id);
                            if let Some(session) = state.sessions.remove(id) {
                                session.tx.close();
                            }
                            state.reassemblers.remove(id);
                        }
                    }
                }
                Some("removed") => {
                    if let Some(id) = msg["device"].as_str() {
                        let changed = {
                            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                            let before = state.saved.clients.len();
                            state.saved.clients.retain(|c| c.device_id != id);
                            state.channels.remove(id);
                            if let Some(session) = state.sessions.remove(id) {
                                session.tx.close();
                            }
                            state.reassemblers.remove(id);
                            state.online_peers.remove(id);
                            state.saved.clients.len() != before
                        };
                        if changed {
                            let _ = self.persist_current();
                        }
                    }
                }
                Some("message") => {
                    let Some(from) = msg["from"].as_str() else { continue };
                    let Some(id) = msg["id"].as_str() else { continue };
                    let Some(body) = msg["body"].as_str() else { continue };
                    self.handle_incoming_message(&token, &my_device_id, from, id, body, &shared_out);
                }
                _ => {}
            }
        }
        shared_out.close();
        Ok(())
    }

    fn handle_incoming_message(
        self: &Arc<Self>,
        token: &str,
        my_device_id: &str,
        from: &str,
        msg_id: &str,
        body: &str,
        ws_out: &Arc<SharedRelayOut>,
    ) {
        let aad = crypto::header(msg_id, from, my_device_id);
        let (known, can_try_pairing) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let pair = state
                .channels
                .get(from)
                .cloned()
                .zip(state.saved.clients.iter().find(|c| c.device_id == from).map(PairedClient::resolved_user));
            let allow_pairing = if pair.is_none() {
                prune_pending(&mut state.saved.pending, now_ms());
                let now_inst = Instant::now();
                let cooled_down = state.unknown_cooldown.get(from).is_none_or(|until| now_inst >= *until);
                !state.saved.pending.is_empty() && cooled_down
            } else {
                false
            };
            (pair, allow_pairing)
        };

        let (plain, channel, user) = match known {
            Some((channel, user)) => match crypto::open_limited(&channel.from_phone, body, &aad, MAX_FRAME_PLAIN_BYTES)
            {
                Ok(plain) => (plain, channel, user),
                Err(_) => return,
            },
            None if can_try_pairing => match self.try_complete_pairing(token, from, body, &aad) {
                Some(matched) => matched,
                None => {
                    let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                    let now_inst = Instant::now();
                    state.unknown_cooldown.retain(|_, until| *until > now_inst);
                    state.unknown_cooldown.insert(from.to_string(), now_inst + UNKNOWN_SENDER_COOLDOWN);
                    return;
                }
            },
            None => return,
        };

        let Ok(frame) = serde_json::from_slice::<WireFrame>(&plain) else { return };
        match frame {
            WireFrame::Accept { .. } => {}
            WireFrame::Open { s: client_nonce } => {
                if !(16..=64).contains(&client_nonce.len()) {
                    return;
                }
                let host_nonce = Uuid::new_v4().simple().to_string();
                let joint_session = format!("{client_nonce}:{host_nonce}");
                let (in_tx, in_rx) = bounded_channel(None);
                let mut writer = HostBridgeWriter {
                    ws: ws_out.clone(),
                    session_id: joint_session.clone(),
                    from_device: my_device_id.to_string(),
                    to_device: from.to_string(),
                    send_key: channel.to_phone,
                    seq_counter: 0,
                };
                {
                    let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                    // Re-verify the peer wasn't revoked concurrently while pairing or decrypting.
                    if !state.channels.contains_key(from) {
                        return;
                    }
                    if state.seen_opens.iter().any(|seen| seen == &client_nonce) {
                        return;
                    }
                    if state.seen_opens.len() >= SEEN_OPEN_HISTORY {
                        state.seen_opens.pop_front();
                    }
                    state.seen_opens.push_back(client_nonce.clone());
                    state.online_peers.insert(from.to_string());
                    state.reassemblers.remove(from);
                    if let Some(prev) = state.sessions.remove(from) {
                        prev.tx.close();
                    }
                    state.sessions.insert(
                        from.to_string(),
                        ActiveRelaySession {
                            session_id: joint_session.clone(),
                            window: SeqWindow::default(),
                            tx: in_tx,
                        },
                    );
                }
                if writer.send_frame(&WireFrame::Accept { s: client_nonce, h: host_nonce }).is_err() {
                    let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                    if state.sessions.get(from).is_some_and(|cur| cur.session_id == joint_session) {
                        if let Some(removed) = state.sessions.remove(from) {
                            removed.tx.close();
                        }
                    }
                    return;
                }
                let server = self.server.clone();
                let bridge = self.clone();
                let peer_id = from.to_string();
                let worker_session_id = joint_session;
                thread::spawn(move || {
                    let _ = server.serve_authenticated(&user, in_rx, writer);
                    let mut state = bridge.state.lock().unwrap_or_else(|p| p.into_inner());
                    if state.sessions.get(&peer_id).is_some_and(|cur| cur.session_id == worker_session_id) {
                        if let Some(removed) = state.sessions.remove(&peer_id) {
                            removed.tx.close();
                        }
                        state.reassemblers.remove(&peer_id);
                    }
                });
            }
            WireFrame::Msg { s, q, d } => {
                self.dispatch_sequenced(from, &s, q, SequencedPayload::Msg(d));
            }
            WireFrame::Part { s, q, m, i, n, d } => {
                self.dispatch_sequenced(from, &s, q, SequencedPayload::Part { m, i, n, d });
            }
            WireFrame::Bye { s, q } => {
                self.dispatch_sequenced(from, &s, q, SequencedPayload::Bye);
            }
        }
    }

    fn dispatch_sequenced(&self, from: &str, session_id: &str, seq: u64, payload: SequencedPayload) {
        let mut to_deliver = Vec::new();
        let tx = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let (tx, pushed) = {
                let Some(cur) = state.sessions.get_mut(from) else { return };
                if cur.session_id != session_id {
                    return;
                }
                (cur.tx.clone(), cur.window.push(seq, payload))
            };
            let ready = match pushed {
                WindowPush::Ready(items) => items,
                WindowPush::DuplicateOrBuffered => return,
                WindowPush::Overflow => {
                    if let Some(removed) = state.sessions.remove(from) {
                        removed.tx.close();
                    }
                    state.reassemblers.remove(from);
                    return;
                }
            };
            let mut close_now = false;
            for item in ready {
                match item {
                    SequencedPayload::Msg(d) => to_deliver.push(d),
                    SequencedPayload::Part { m, i, n, d } => {
                        if let Some(full) = state.reassemblers.entry(from.to_string()).or_default().push(m, i, n, &d) {
                            to_deliver.push(full);
                        }
                    }
                    SequencedPayload::Bye => {
                        close_now = true;
                        break;
                    }
                }
            }
            if close_now {
                if let Some(removed) = state.sessions.remove(from) {
                    removed.tx.close();
                }
                state.reassemblers.remove(from);
            }
            tx
        };

        for msg in to_deliver {
            if tx.send(msg).is_err() {
                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                if state.sessions.get(from).is_some_and(|cur| cur.session_id == session_id) {
                    if let Some(removed) = state.sessions.remove(from) {
                        removed.tx.close();
                    }
                    state.reassemblers.remove(from);
                }
                break;
            }
        }
    }

    fn try_complete_pairing(
        &self,
        token: &str,
        from: &str,
        body: &str,
        aad: &[u8],
    ) -> Option<(Vec<u8>, Channel, UserConfig)> {
        let (_, devices) = RelayApi::new(&self.relay).devices(token).ok()?;
        let device = devices.into_iter().find(|d| d.id == from && d.platform == "client")?;
        let peer_pub = crypto::key32(&device.public_key).ok()?;

        let result = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            prune_pending(&mut state.saved.pending, now_ms());
            let mut matched_idx = None;
            let mut matched_plain = None;
            let mut matched_channel = None;
            for (idx, pending) in state.saved.pending.iter().enumerate() {
                let Ok(secret) = crypto::from_base64(&pending.secret) else { continue };
                let Some(channel) = state.key.channel(&peer_pub, &secret) else { continue };
                if let Ok(plain) = crypto::open_limited(&channel.from_phone, body, aad, MAX_FRAME_PLAIN_BYTES) {
                    matched_idx = Some(idx);
                    matched_plain = Some(plain);
                    matched_channel = Some(channel);
                    break;
                }
            }
            let idx = matched_idx?;
            let pending = state.saved.pending.remove(idx);
            let channel = matched_channel?;
            let plain = matched_plain?;
            let user = pending.user.clone();
            state.saved.clients.retain(|c| c.device_id != from);
            state.saved.clients.push(PairedClient {
                device_id: from.to_string(),
                name: device.name,
                public_key: device.public_key,
                secret: pending.secret,
                user: Some(user.clone()),
                paired_at: now_ms(),
            });
            state.channels.insert(from.to_string(), channel.clone());
            state.unknown_cooldown.remove(from);
            (plain, channel, user)
        };
        let _ = self.persist_current();
        Some(result)
    }
}

struct HostBridgeWriter {
    ws: Arc<SharedRelayOut>,
    session_id: String,
    from_device: String,
    to_device: String,
    send_key: [u8; 32],
    seq_counter: u64,
}

impl HostBridgeWriter {
    fn next_seq(&mut self) -> u64 {
        self.seq_counter += 1;
        self.seq_counter
    }

    fn send_frame(&mut self, frame: &WireFrame) -> io::Result<()> {
        let plain = serde_json::to_vec(frame).map_err(|e| io::Error::other(e.to_string()))?;
        let msg_id = format!("h-{}", Uuid::new_v4().simple());
        let aad = crypto::header(&msg_id, &self.from_device, &self.to_device);
        let body = seal_auto(&self.send_key, &plain, &aad);
        let envelope = json!({
            "type": "send",
            "to": self.to_device,
            "id": msg_id,
            "body": body,
            "transient": true,
        })
        .to_string();
        self.ws.send(&envelope)
    }
}

impl TransportWrite for HostBridgeWriter {
    fn send(&mut self, message: &str) -> io::Result<()> {
        for chunk in split_message(message) {
            let q = self.next_seq();
            let frame = match chunk {
                UnpackedChunk::Msg(d) => WireFrame::Msg { s: self.session_id.clone(), q, d },
                UnpackedChunk::Part { m, i, n, d } => WireFrame::Part { s: self.session_id.clone(), q, m, i, n, d },
            };
            self.send_frame(&frame)?;
        }
        Ok(())
    }
}

impl Drop for HostBridgeWriter {
    fn drop(&mut self) {
        let q = self.next_seq();
        let s = self.session_id.clone();
        let _ = self.send_frame(&WireFrame::Bye { s, q });
    }
}

#[derive(Default)]
struct Reassembler {
    pending: HashMap<String, PartialMessage>,
    buffered_bytes: usize,
    next_order: u64,
}

struct PartialMessage {
    total: usize,
    parts: Vec<Option<Vec<u8>>>,
    received: usize,
    total_bytes: usize,
    created_at: Instant,
    order: u64,
}

impl Reassembler {
    fn prune_expired(&mut self) {
        let now = Instant::now();
        let mut freed = 0usize;
        self.pending.retain(|_, entry| {
            let keep = now.saturating_duration_since(entry.created_at) <= PARTIAL_TTL;
            if !keep {
                freed = freed.saturating_add(entry.total_bytes);
            }
            keep
        });
        self.buffered_bytes = self.buffered_bytes.saturating_sub(freed);
    }

    fn evict_oldest(&mut self) -> bool {
        let oldest_key = self.pending.iter().min_by_key(|(_, e)| e.order).map(|(k, _)| k.clone());
        if let Some(key) = oldest_key {
            if let Some(removed) = self.pending.remove(&key) {
                self.buffered_bytes = self.buffered_bytes.saturating_sub(removed.total_bytes);
                return true;
            }
        }
        false
    }

    fn push(&mut self, id: String, index: usize, total: usize, data_b64: &str) -> Option<String> {
        if total == 0 || total > MAX_PARTS || index >= total {
            return None;
        }
        self.prune_expired();
        let bytes = STANDARD.decode(data_b64).ok()?;
        if bytes.len() > MAX_REASSEMBLED_BYTES {
            return None;
        }

        if !self.pending.contains_key(&id) {
            while self.pending.len() >= MAX_PARTIAL_MESSAGES
                || self.buffered_bytes.saturating_add(bytes.len()) > MAX_REASSEMBLED_BYTES
            {
                if !self.evict_oldest() {
                    return None;
                }
            }
            self.next_order += 1;
            let order = self.next_order;
            self.pending.insert(
                id.clone(),
                PartialMessage {
                    total,
                    parts: vec![None; total],
                    received: 0,
                    total_bytes: 0,
                    created_at: Instant::now(),
                    order,
                },
            );
        } else {
            while self.buffered_bytes.saturating_add(bytes.len()) > MAX_REASSEMBLED_BYTES {
                // Evict oldest other partial message if possible to make room.
                let other_oldest =
                    self.pending.iter().filter(|(k, _)| *k != &id).min_by_key(|(_, e)| e.order).map(|(k, _)| k.clone());
                match other_oldest {
                    Some(k) => {
                        if let Some(removed) = self.pending.remove(&k) {
                            self.buffered_bytes = self.buffered_bytes.saturating_sub(removed.total_bytes);
                        }
                    }
                    None => {
                        if let Some(removed) = self.pending.remove(&id) {
                            self.buffered_bytes = self.buffered_bytes.saturating_sub(removed.total_bytes);
                        }
                        return None;
                    }
                }
            }
        }

        let entry = self.pending.get_mut(&id)?;
        if entry.total != total {
            let freed = entry.total_bytes;
            self.pending.remove(&id);
            self.buffered_bytes = self.buffered_bytes.saturating_sub(freed);
            return None;
        }
        if entry.parts[index].is_none() {
            let new_total = entry.total_bytes.saturating_add(bytes.len());
            if new_total > MAX_REASSEMBLED_BYTES {
                let freed = entry.total_bytes;
                self.pending.remove(&id);
                self.buffered_bytes = self.buffered_bytes.saturating_sub(freed);
                return None;
            }
            entry.total_bytes = new_total;
            self.buffered_bytes = self.buffered_bytes.saturating_add(bytes.len());
            entry.parts[index] = Some(bytes);
            entry.received += 1;
        }
        if entry.received == entry.total {
            let done = self.pending.remove(&id)?;
            self.buffered_bytes = self.buffered_bytes.saturating_sub(done.total_bytes);
            let mut full = Vec::with_capacity(done.total_bytes);
            for part in done.parts {
                full.extend_from_slice(&part?);
            }
            return String::from_utf8(full).ok();
        }
        None
    }
}

fn split_message(message: &str) -> Vec<UnpackedChunk> {
    if message.len() <= CHUNK_SIZE {
        return vec![UnpackedChunk::Msg(message.to_string())];
    }
    let bytes = message.as_bytes();
    let total = bytes.len().div_ceil(CHUNK_SIZE);
    let msg_id = Uuid::new_v4().simple().to_string();
    bytes
        .chunks(CHUNK_SIZE)
        .enumerate()
        .map(|(i, chunk)| UnpackedChunk::Part { m: msg_id.clone(), i, n: total, d: STANDARD.encode(chunk) })
        .collect()
}

fn seal_auto(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> String {
    if plaintext.len() > DEFLATE_THRESHOLD {
        crypto::seal_deflated(key, plaintext, aad)
    } else {
        crypto::seal(key, plaintext, aad)
    }
}

fn build_host_channels(key: &KeyPair, clients: &[PairedClient]) -> HashMap<String, Channel> {
    clients
        .iter()
        .filter_map(|c| {
            let pubkey = crypto::key32(&c.public_key).ok()?;
            let secret = crypto::from_base64(&c.secret).ok()?;
            Some((c.device_id.clone(), key.channel(&pubkey, &secret)?))
        })
        .collect()
}

fn prune_pending(pending: &mut Vec<PendingPairing>, now: u64) {
    pending.retain(|p| p.expires_at > now);
}

fn load_relay_saved(path: &Path) -> Result<RelaySaved> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(RelaySaved::default()),
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", path.display())),
    };
    match serde_json::from_str(&text) {
        Ok(saved) => Ok(saved),
        Err(err) => {
            let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            let aside = path.with_file_name(format!("{RELAY_FILE}.broken-{secs}"));
            let _ = std::fs::rename(path, &aside);
            eprintln!("server relay: {} was corrupt ({err}); backed up to {}", path.display(), aside.display());
            Ok(RelaySaved::default())
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn current_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

fn decode_b64_any(raw: &str) -> Result<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(raw).or_else(|_| STANDARD.decode(raw)).context("invalid base64 value")
}

fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn percent_decode(text: &str) -> Result<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            ensure!(i + 2 < bytes.len(), "truncated percent encoding");
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).context("invalid UTF-8 in invite link")
}

fn hex_val(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => bail!("invalid hex escape in invite link"),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayDevice {
    id: String,
    name: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    public_key: String,
}

#[derive(Debug, Deserialize)]
struct ClaimedClient {
    token: String,
    device: RelayDevice,
    desktop: RelayDevice,
}

enum HttpFailure {
    Status(u16, String),
    Transport(ureq::Error),
}

impl HttpFailure {
    fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::Status(code, op) => anyhow!("relay {op} failed with HTTP {code}"),
            Self::Transport(err) => anyhow::Error::from(err),
        }
    }
}

struct RelayApi {
    base: String,
    agent: ureq::Agent,
}

impl RelayApi {
    fn new(base: &str) -> Self {
        let agent =
            ureq::Agent::config_builder().timeout_global(Some(HTTP_TIMEOUT)).http_status_as_error(false).build().into();
        Self { base: base.trim_end_matches('/').to_string(), agent }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn sign_in_anonymous(&self) -> Result<String> {
        #[derive(Deserialize)]
        struct Res {
            token: String,
        }
        let mut resp = self.agent.post(self.url("/v1/auth/sign-in/anonymous")).send_json(json!({})).map_err(|e| {
            eprintln!("relay sign-in offline: {e}");
            UserError::LinkOffline
        })?;
        check_http(resp.status().as_u16(), "sign-in")?;
        Ok(resp.body_mut().read_json::<Res>()?.token)
    }

    fn register_device(
        &self,
        token: &str,
        name: &str,
        platform: &str,
        public_key: &str,
    ) -> std::result::Result<String, HttpFailure> {
        #[derive(Deserialize)]
        struct Res {
            device: RelayDevice,
        }
        let mut resp = self
            .agent
            .post(self.url("/v1/devices"))
            .header("authorization", format!("Bearer {token}"))
            .send_json(json!({ "name": name, "platform": platform, "publicKey": public_key }))
            .map_err(HttpFailure::Transport)?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(HttpFailure::Status(status, "register device".to_string()));
        }
        let parsed = resp.body_mut().read_json::<Res>().map_err(HttpFailure::Transport)?;
        Ok(parsed.device.id)
    }

    fn devices(&self, token: &str) -> Result<(String, Vec<RelayDevice>)> {
        #[derive(Deserialize)]
        struct Res {
            me: String,
            devices: Vec<RelayDevice>,
        }
        let mut resp =
            self.agent.get(self.url("/v1/devices")).header("authorization", format!("Bearer {token}")).call()?;
        check_http(resp.status().as_u16(), "list devices")?;
        let res: Res = resp.body_mut().read_json()?;
        Ok((res.me, res.devices))
    }

    fn create_pairing(&self, token: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Res {
            code: String,
        }
        let mut resp = self
            .agent
            .post(self.url("/v1/pairings/client"))
            .header("authorization", format!("Bearer {token}"))
            .send_json(json!({}))
            .map_err(|e| {
                eprintln!("relay create pairing offline: {e}");
                UserError::LinkOffline
            })?;
        check_http(resp.status().as_u16(), "create pairing")?;
        Ok(resp.body_mut().read_json::<Res>()?.code)
    }

    fn claim_client(&self, code: &str, name: &str, public_key: &str) -> Result<ClaimedClient> {
        let mut resp = self
            .agent
            .post(self.url("/v1/pairings/claim-client"))
            .send_json(json!({ "code": code, "device": { "name": name, "publicKey": public_key } }))
            .map_err(|e| {
                eprintln!("relay claim offline: {e}");
                UserError::LinkOffline
            })?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Err(UserError::InviteLinkExpired.into());
        }
        if !(200..300).contains(&status) {
            eprintln!("relay claim refused with HTTP {status}");
            return Err(UserError::LinkRefused.into());
        }
        Ok(resp.body_mut().read_json().map_err(|_| UserError::LinkRefused)?)
    }

    fn remove_device(&self, token: &str, id: &str) -> Result<()> {
        let resp = self
            .agent
            .delete(self.url(&format!("/v1/devices/{id}")))
            .header("authorization", format!("Bearer {token}"))
            .call()?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Ok(());
        }
        check_http(status, "remove device")
    }
}

fn check_http(status: u16, op: &str) -> Result<()> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    bail!("relay {op} failed with HTTP {status}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_parses_relay_invite_link() {
        let key = KeyPair::generate();
        let secret = crypto::random_secret();
        let link =
            format_relay_link("https://relay.example.com/", "AB23CD45", &key.public_bytes(), &secret, "Team Box");
        assert!(link.starts_with("duolo://server?v=1&"));
        let parsed = parse_relay_link(&link).unwrap();
        assert_eq!(parsed.relay, "https://relay.example.com");
        assert_eq!(parsed.code, "AB23CD45");
        assert_eq!(parsed.server_public_key, key.public_bytes());
        assert_eq!(parsed.secret, secret);
        assert_eq!(parsed.name.as_deref(), Some("Team Box"));
        assert!(qr_svg(&link).unwrap().contains("<svg"));
    }

    #[test]
    fn splits_and_reassembles_large_messages_and_rejects_oversized_part_counts() {
        let big = "x".repeat(CHUNK_SIZE * 2 + 12345);
        let frames = split_message(&big);
        assert_eq!(frames.len(), 3);
        let mut reassembler = Reassembler::default();
        // Oversized `total` (> MAX_PARTS) is rejected in O(1) without allocating `vec![None; total]`.
        assert!(reassembler.push("oom".into(), 0, usize::MAX, "AAAA").is_none());
        assert!(reassembler.push("oom2".into(), 0, MAX_PARTS + 1, "AAAA").is_none());

        let mut out = None;
        for frame in frames {
            match frame {
                UnpackedChunk::Part { m, i, n, d } => out = reassembler.push(m, i, n, &d),
                _ => panic!("expected Part chunk"),
            }
        }
        assert_eq!(out.as_deref(), Some(big.as_str()));
        assert_eq!(reassembler.buffered_bytes, 0);
    }

    #[test]
    fn normalizes_relay_urls_and_preserves_standard_base64_in_links() {
        assert_eq!(normalize_relay_url("HTTPS://Relay.Example.com/v1/connect/").unwrap(), "https://Relay.Example.com");
        assert_eq!(normalize_relay_url("WSS://relay.example.com:8443/").unwrap(), "https://relay.example.com:8443");
        assert!(normalize_relay_url("https://user:pass@relay.example.com").is_err());
        assert!(normalize_relay_url("https://relay.example.com?foo=1").is_err());
        assert!(normalize_relay_url("https://relay.example.com#frag").is_err());

        // Standard base64 containing `+` and `=` and a trailing `#fragment` parse cleanly without turning `+` into `' '`.
        let pubkey = [0xfbu8; 32];
        let secret = [0xffu8; 32];
        let raw = format!(
            "DUOLO://SERVER?v=1&relay=https%3A%2F%2Frelay.example.com&code=ABCD2345&key={}&secret={}#copied",
            STANDARD.encode(pubkey),
            STANDARD.encode(secret),
        );
        let parsed = parse_relay_link(&raw).unwrap();
        assert_eq!(parsed.server_public_key, pubkey);
        assert_eq!(parsed.secret, secret);
    }

    #[test]
    fn seq_window_resequences_out_of_order_frames_and_rejects_overflow() {
        let mut win = SeqWindow::<&'static str>::default();
        assert!(matches!(win.push(3, "three"), WindowPush::DuplicateOrBuffered));
        assert!(matches!(win.push(2, "two"), WindowPush::DuplicateOrBuffered));
        assert!(matches!(win.push(2, "dup"), WindowPush::DuplicateOrBuffered));
        match win.push(1, "one") {
            WindowPush::Ready(items) => assert_eq!(items, vec!["one", "two", "three"]),
            _ => panic!("expected in-order release"),
        }
        assert!(matches!(win.push(1, "old"), WindowPush::DuplicateOrBuffered));
        assert!(matches!(win.push(4 + REORDER_WINDOW as u64 + 1, "too-far"), WindowPush::Overflow));
    }
}
