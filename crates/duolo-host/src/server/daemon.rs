//! Cross-platform background daemon lifecycle management for `duolo serve`.
//!
//! Uses an OS file lock (`<data_dir>/server.lock`) to enforce single-instance execution and detect crashes, a
//! permission-restricted state file (`<data_dir>/server.json`, mode `0600` on Unix) holding the listening address and a
//! per-run bearer control token, and authenticated local HTTP admin endpoints (`/admin/status`, `/admin/shutdown`) on
//! [`crate::server::WsServer`]. Because control goes over loopback HTTP instead of OS signals, starting, inspecting and
//! gracefully stopping the background server behaves identically on macOS, Linux and Windows in both headless and
//! desktop environments.

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use duolo_core::UserError;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::server::relay::{RelayBridgeStatus, RelayClientView, RelayInvite};

/// Environment variable passed to a detached daemon child carrying its redirected log file path.
pub const ENV_SERVER_LOG: &str = "DUOLO_SERVER_LOG";
/// One-time launch identifier passed from [`spawn_background`] to the detached child so readiness matches even when an
/// outer wrapper (such as a Linux AppImage FUSE runtime) forks an inner child PID.
pub const ENV_SERVER_LAUNCH: &str = "DUOLO_SERVER_LAUNCH";

const LOCK_FILE: &str = "server.lock";
const STATE_FILE: &str = "server.json";
const LOG_FILE: &str = "server.log";
const ACTIVE_SERVER_FILE: &str = "active-server.json";
const LOG_ROTATE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ADMIN_RESP_BYTES: u64 = 1024 * 1024;
const ADMIN_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActiveServerRef {
    data_dir: PathBuf,
}

/// Records `<duolo_root>/active-server.json` pointing at `data_dir` so both the desktop UI and CLI subcommands without
/// `--data-dir` / `--config` automatically find a running local daemon started with a custom `--data-dir`.
pub fn save_active_server_dir(duolo_root: &Path, data_dir: &Path) {
    let resolved = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let _ = duolo_core::store::save_json(&duolo_root.join(ACTIVE_SERVER_FILE), &ActiveServerRef { data_dir: resolved });
}

/// Removes `<duolo_root>/active-server.json` if it points at `data_dir` (or if its target lock is no longer held).
pub fn clear_active_server_dir_for(duolo_root: &Path, data_dir: &Path) {
    let ref_path = duolo_root.join(ACTIVE_SERVER_FILE);
    let Ok(saved) = duolo_core::store::load_json::<ActiveServerRef>(&ref_path) else {
        return;
    };
    if saved.data_dir.as_os_str().is_empty()
        || duolo_core::paths::same_folder(&saved.data_dir, data_dir)
        || !DaemonLock::is_locked(&saved.data_dir)
    {
        let _ = std::fs::remove_file(ref_path);
    }
}

/// Resolves the target daemon's `data_dir`: explicit `cli_data_dir` or `config_path` takes priority; otherwise prefers
/// an active locked daemon recorded in `<duolo_root>/active-server.json` before falling back to
/// [`crate::server::resolve_data_dir`].
pub fn active_or_resolved_data_dir(
    duolo_root: &Path,
    config_path: Option<&Path>,
    cli_data_dir: Option<&Path>,
) -> Result<PathBuf> {
    if config_path.is_some() || cli_data_dir.is_some() {
        return crate::server::resolve_data_dir_with(duolo_root, config_path, cli_data_dir);
    }
    let ref_path = duolo_root.join(ACTIVE_SERVER_FILE);
    if let Ok(saved) = duolo_core::store::load_json::<ActiveServerRef>(&ref_path) {
        if !saved.data_dir.as_os_str().is_empty() {
            if DaemonLock::is_locked(&saved.data_dir) {
                return Ok(saved.data_dir);
            }
            let _ = std::fs::remove_file(&ref_path);
        }
    }
    crate::server::resolve_data_dir(duolo_root, None)
}

/// Persisted metadata for a running background `duolo serve` instance (`<data_dir>/server.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonState {
    pub pid: u32,
    pub addr: String,
    pub url: String,
    pub started_at: u64,
    pub control_token: String,
    #[serde(default)]
    pub log_file: Option<String>,
    #[serde(default)]
    pub launch_id: Option<String>,
}

/// Live runtime status returned by `GET /admin/status` and [`query_status`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonStatus {
    pub pid: u32,
    pub addr: String,
    pub url: String,
    pub uptime_secs: u64,
    pub active_users: Vec<String>,
    pub live_agents: usize,
    #[serde(default)]
    pub data_dir: Option<String>,
    #[serde(default)]
    pub log_file: Option<String>,
    #[serde(default)]
    pub relay: Option<RelayBridgeStatus>,
}

/// Exclusive OS file lock held for the lifetime of a running `duolo serve` process.
#[derive(Debug)]
pub struct DaemonLock {
    _file: File,
}

impl DaemonLock {
    /// Attempts to acquire `<data_dir>/server.lock`. Returns `Ok(None)` if another server already holds the lock.
    pub fn acquire(data_dir: &Path) -> Result<Option<Self>> {
        duolo_core::store::ensure_private_dir(data_dir)
            .with_context(|| format!("cannot create server data dir {}", data_dir.display()))?;
        let path = data_dir.join(LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("cannot open server lock {}", path.display()))?;
        match file.try_lock() {
            Ok(()) => {
                // Remove any stale `server.json` left by an earlier crashed run before binding sockets.
                let _ = std::fs::remove_file(data_dir.join(STATE_FILE));
                Ok(Some(Self { _file: file }))
            }
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(err)) => Err(err).with_context(|| format!("cannot lock {}", path.display())),
        }
    }

    /// Returns `true` if another process currently holds `<data_dir>/server.lock`.
    pub fn is_locked(data_dir: &Path) -> bool {
        let path = data_dir.join(LOCK_FILE);
        let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
            return false;
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                false
            }
            Err(TryLockError::WouldBlock) => true,
            Err(TryLockError::Error(_)) => false,
        }
    }
}

/// Holds both [`DaemonLock`] and the lifecycle of `<data_dir>/server.json`, cleaning up the state file on shutdown.
#[derive(Debug)]
pub struct DaemonGuard {
    _lock: DaemonLock,
    data_dir: PathBuf,
    state_path: PathBuf,
    active_root: Option<PathBuf>,
}

impl DaemonGuard {
    /// Persists `state` to `<data_dir>/server.json` (with `0600` permissions on Unix) and returns a guard that removes
    /// the file when dropped.
    pub fn enter(lock: DaemonLock, data_dir: &Path, state: &DaemonState) -> Result<Self> {
        let state_path = data_dir.join(STATE_FILE);
        let mut full = state.clone();
        if full.launch_id.is_none() {
            full.launch_id = std::env::var(ENV_SERVER_LAUNCH).ok().filter(|s| !s.is_empty());
        }
        write_state_file(&state_path, &full)?;
        Ok(Self { _lock: lock, data_dir: data_dir.to_path_buf(), state_path, active_root: None })
    }

    /// Records `<duolo_root>/active-server.json` for the lifetime of this guard so Desktop UI and CLI status/link/stop
    /// commands discover this daemon automatically even when started with a custom `--data-dir`.
    pub fn track_active_root(mut self, duolo_root: &Path) -> Self {
        save_active_server_dir(duolo_root, &self.data_dir);
        self.active_root = Some(duolo_root.to_path_buf());
        self
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.state_path);
        if let Some(root) = &self.active_root {
            clear_active_server_dir_for(root, &self.data_dir);
        }
    }
}

/// Generates a random 256-bit hex token for authenticating local `/admin/*` control requests.
pub fn generate_control_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Current Unix epoch timestamp in seconds.
pub fn now_unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Path of the background daemon log file under `data_dir`.
pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LOG_FILE)
}

/// Reads `<data_dir>/server.json` if it exists and is valid JSON.
pub fn read_state(data_dir: &Path) -> Result<Option<DaemonState>> {
    let path = data_dir.join(STATE_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(
            serde_json::from_str(&text).with_context(|| format!("invalid server state file {}", path.display()))?,
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("cannot read server state file {}", path.display())),
    }
}

/// Queries the running background daemon for `data_dir`. Returns `Ok(None)` if no daemon is running (removing any stale
/// `server.json` left by a previous crash).
pub fn query_status(data_dir: &Path) -> Result<Option<DaemonStatus>> {
    if !DaemonLock::is_locked(data_dir) {
        let _ = std::fs::remove_file(data_dir.join(STATE_FILE));
        return Ok(None);
    }
    let Some(state) = read_state(data_dir)? else {
        return Ok(None);
    };
    let (code, body) = admin_request(&state, "GET", "/admin/status", None, ADMIN_TIMEOUT)?;
    if code != 200 {
        bail!("server status request failed (HTTP {code}): {}", body.trim());
    }
    let status: DaemonStatus = serde_json::from_str(&body).context("invalid server status response")?;
    Ok(Some(status))
}

/// Asks the running background daemon to generate a one-time relay invite link for `user_id` / `workspace`.
pub fn create_relay_invite(data_dir: &Path, user_id: Option<&str>, workspace: Option<&str>) -> Result<RelayInvite> {
    let state = running_state(data_dir)?;
    let payload = serde_json::json!({ "userId": user_id, "workspace": workspace }).to_string();
    let (code, body) = admin_request(&state, "POST", "/admin/relay-link", Some(&payload), Duration::from_secs(25))?;
    if code != 200 {
        return Err(decode_http_error(&body, code));
    }
    serde_json::from_str(&body).context("invalid relay invite response")
}

/// Lists all remote desktop clients paired to the running background daemon over relay.
pub fn list_relay_clients(data_dir: &Path) -> Result<Vec<RelayClientView>> {
    let state = running_state(data_dir)?;
    let (code, body) = admin_request(&state, "GET", "/admin/relay-clients", None, ADMIN_TIMEOUT)?;
    if code != 200 {
        return Err(decode_http_error(&body, code));
    }
    serde_json::from_str(&body).context("invalid relay clients response")
}

/// Revokes a paired remote desktop client on the running background daemon.
pub fn revoke_relay_client(data_dir: &Path, device_id: &str) -> Result<bool> {
    let state = running_state(data_dir)?;
    let payload = serde_json::json!({ "deviceId": device_id }).to_string();
    let (code, body) = admin_request(&state, "POST", "/admin/relay-revoke", Some(&payload), Duration::from_secs(15))?;
    if code != 200 {
        return Err(decode_http_error(&body, code));
    }
    let parsed: serde_json::Value = serde_json::from_str(&body).context("invalid relay revoke response")?;
    Ok(parsed["revoked"] == true)
}

fn running_state(data_dir: &Path) -> Result<DaemonState> {
    if !DaemonLock::is_locked(data_dir) {
        let _ = std::fs::remove_file(data_dir.join(STATE_FILE));
        return Err(UserError::ServerNotRunning.into());
    }
    read_state(data_dir)?.ok_or_else(|| anyhow!("server lock is held but server.json is missing"))
}

fn decode_http_error(body: &str, code: u16) -> anyhow::Error {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Ok(host_err) = serde_json::from_value::<crate::Error>(v["hostError"].clone()) {
            return anyhow::Error::new(host_err);
        }
        if let Some(msg) = v["error"].as_str() {
            return anyhow!("{msg}");
        }
    }
    anyhow!("server request failed (HTTP {code}): {}", body.trim())
}

/// Requests a graceful shutdown of the running background daemon for `data_dir` and waits up to `wait` for it to exit
/// and release its lock. Returns `Ok(false)` if no daemon was running.
pub fn stop_daemon(data_dir: &Path, wait: Duration) -> Result<bool> {
    if !DaemonLock::is_locked(data_dir) {
        let _ = std::fs::remove_file(data_dir.join(STATE_FILE));
        return Ok(false);
    }
    let state = read_state(data_dir)?.ok_or_else(|| anyhow!("server lock is held but server.json is missing"))?;
    let (code, body) = admin_request(&state, "POST", "/admin/shutdown", None, ADMIN_TIMEOUT)?;
    if code != 200 {
        bail!("server shutdown request failed (HTTP {code}): {}", body.trim());
    }
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if !DaemonLock::is_locked(data_dir) {
            let _ = std::fs::remove_file(data_dir.join(STATE_FILE));
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(30));
    }
    bail!("timed out waiting for background server (PID {}) to exit", state.pid)
}

/// Launches `program` with `args` as a fully detached background daemon whose stdout/stderr append to
/// `<data_dir>/server.log`, waits up to `wait` for the daemon to write `server.json` and answer `/admin/status`, and
/// returns its live [`DaemonStatus`].
pub fn spawn_background(program: &Path, args: &[OsString], data_dir: &Path, wait: Duration) -> Result<DaemonStatus> {
    if DaemonLock::is_locked(data_dir) {
        return Err(UserError::ServerAlreadyRunning { dir: data_dir.display().to_string() }.into());
    }
    duolo_core::store::ensure_private_dir(data_dir)
        .with_context(|| format!("cannot create server data dir {}", data_dir.display()))?;
    // Remove any stale state file from an earlier crash before launching the new daemon.
    let _ = std::fs::remove_file(data_dir.join(STATE_FILE));

    let log_file = log_path(data_dir);
    if std::fs::metadata(&log_file).is_ok_and(|m| m.len() > LOG_ROTATE_BYTES) {
        let rotated = data_dir.join("server.log.old");
        let _ = std::fs::remove_file(&rotated);
        let _ = std::fs::rename(&log_file, &rotated);
    }
    let log_out = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_file)
        .with_context(|| format!("cannot open server log {}", log_file.display()))?;
    let log_err = log_out.try_clone().context("cannot duplicate server log handle")?;
    let log_offset = log_out.metadata().map(|m| m.len()).unwrap_or(0);
    let launch_id = Uuid::new_v4().simple().to_string();

    let mut cmd = duolo_core::process::command(program);
    cmd.args(args)
        .env(ENV_SERVER_LOG, &log_file)
        .env(ENV_SERVER_LAUNCH, &launch_id)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_out))
        .stderr(Stdio::from(log_err));
    duolo_core::proctree::detach_command(&mut cmd);

    let mut child = cmd.spawn().with_context(|| format!("cannot start background server {}", program.display()))?;
    let child_pid = child.id();
    let deadline = Instant::now() + wait;

    while Instant::now() < deadline {
        if let Some(exit) = child.try_wait()? {
            let tail = read_log_tail(&log_file, log_offset);
            if tail.is_empty() {
                bail!("background server exited immediately with status {exit}");
            }
            bail!("background server exited immediately ({exit}): {tail}");
        }
        if DaemonLock::is_locked(data_dir) {
            if let Ok(Some(state)) = read_state(data_dir) {
                let matches_launch = state.launch_id.as_deref() == Some(launch_id.as_str()) || state.pid == child_pid;
                if matches_launch {
                    if let Ok((200, body)) = admin_request(&state, "GET", "/admin/status", None, Duration::from_secs(1))
                    {
                        if let Ok(status) = serde_json::from_str::<DaemonStatus>(&body) {
                            // Reap the detached child asynchronously if this caller is a long-lived process (such as
                            // the desktop app) so stopping the daemon later never leaves a zombie process.
                            let _ = thread::Builder::new().name("duolo-daemon-reap".into()).spawn(move || {
                                let _ = child.wait();
                            });
                            return Ok(status);
                        }
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(40));
    }

    let _ = child.kill();
    let _ = child.wait();
    let tail = read_log_tail(&log_file, log_offset);
    if tail.is_empty() {
        bail!("timed out waiting for background server (PID {child_pid}) to become ready");
    }
    bail!("timed out waiting for background server (PID {child_pid}) to become ready: {tail}")
}

/// Formats a client-connectable WebSocket URL for a bound socket address (`0.0.0.0:7500` -> `ws://127.0.0.1:7500`).
pub fn connectable_ws_url(addr: SocketAddr) -> String {
    match loopback_addr(addr) {
        SocketAddr::V4(v4) => format!("ws://{v4}"),
        SocketAddr::V6(mut v6) => {
            if v6.ip().is_loopback() {
                v6.set_scope_id(0);
            }
            let raw = v6.to_string();
            format!("ws://{}", raw.replace('%', "%25"))
        }
    }
}

/// Converts a bound socket address into a locally reachable loopback address when bound to `0.0.0.0` or `::`.
pub(crate) fn loopback_addr(addr: SocketAddr) -> SocketAddr {
    if addr.ip().is_unspecified() {
        let ip = if addr.is_ipv4() { IpAddr::V4(Ipv4Addr::LOCALHOST) } else { IpAddr::V6(Ipv6Addr::LOCALHOST) };
        SocketAddr::new(ip, addr.port())
    } else {
        addr
    }
}

fn admin_request(
    state: &DaemonState,
    method: &str,
    path: &str,
    json_body: Option<&str>,
    timeout: Duration,
) -> Result<(u16, String)> {
    let raw: SocketAddr = state.addr.parse().with_context(|| format!("invalid server address {:?}", state.addr))?;
    let target = loopback_addr(raw);
    let mut stream = TcpStream::connect_timeout(&target, timeout)
        .with_context(|| format!("cannot connect to background server at {target}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let body_bytes = json_body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_bytes}",
        state.control_token,
        body_bytes.len()
    );
    stream.write_all(req.as_bytes()).context("cannot write admin request")?;
    stream.flush().context("cannot flush admin request")?;

    let mut raw_resp = Vec::new();
    stream.take(MAX_ADMIN_RESP_BYTES).read_to_end(&mut raw_resp).context("cannot read admin response")?;
    let resp = String::from_utf8_lossy(&raw_resp);
    let (head, body) = resp.split_once("\r\n\r\n").ok_or_else(|| anyhow!("malformed HTTP response from server"))?;
    let status_line = head.lines().next().unwrap_or_default();
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("missing HTTP status code in {status_line:?}"))?;
    Ok((code, body.to_string()))
}

fn write_state_file(path: &Path, state: &DaemonState) -> Result<()> {
    duolo_core::store::save_private_json(path, state)
}

fn read_log_tail(path: &Path, offset: u64) -> String {
    let Ok(mut file) = File::open(path) else { return String::new() };
    use std::io::Seek;
    let _ = file.seek(std::io::SeekFrom::Start(offset));
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let trimmed = text.trim();
    if trimmed.len() <= 512 {
        trimmed.to_string()
    } else {
        let mut start = trimmed.len().saturating_sub(512);
        while start < trimmed.len() && !trimmed.is_char_boundary(start) {
            start += 1;
        }
        trimmed[start..].trim().to_string()
    }
}
