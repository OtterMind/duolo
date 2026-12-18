//! Persistent multi-user Duolo server layer.
//!
//! Separates the headless host runtime from any single transport or parent process:
//! - [`transport`] abstracts JSON-RPC 2.0 message framing (`stdio` lines, sockets, in-memory channels, WebSockets).
//! - [`ManagedHost`] runs one host's background loops persistently and broadcasts snapshots, task events, task states
//!   and terminal output across zero, one or many concurrent client connections.
//! - [`Server`] authenticates incoming client connections ([`Authenticator`]), lazily opens and caches an isolated
//!   per-user [`ManagedHost`] (with its own Duolo [`Paths`], agent home and non-mandatory `workspace` directory such as
//!   `/data/userA`), and routes each client to its user's running host while sharing the server's OS environment.

pub mod auth;
pub mod config;
pub mod daemon;
pub mod instance;
pub mod relay;
pub mod transport;
pub mod ws;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use duolo_core::Paths;
use duolo_engine::Engine;

use crate::rpc::Incoming;
use crate::{Error, HostState};

pub use auth::{Authenticator, SingleUserAuth, StaticAuth, UserConfig};
pub use config::{
    check_listen_security, configured_data_dir, expand_tilde, resolve_data_dir, resolve_data_dir_with, resolve_server,
    resolve_server_with_options, resolve_server_with_relay, ResolvedServer, ServerConfigFile, UserEntry,
    DEFAULT_LISTEN,
};
pub use daemon::{DaemonGuard, DaemonLock, DaemonState, DaemonStatus};
pub use instance::{HostOptions, Lifecycle, ManagedHost};
pub use relay::{
    claim_relay_link, connect_relay, format_relay_link, normalize_relay_url, parse_relay_link, unpair_relay_client,
    ParsedRelayLink, RelayBridge, RelayBridgeStatus, RelayClientView, RelayCredentials, RelayInvite,
};
pub use transport::{
    channel_pair, ChannelReader, ChannelWriter, LineReader, LineWriter, PeerOut, TransportAbort, TransportRead,
    TransportWrite,
};
pub use ws::{normalize_ws_url, WsServer, WsServerHandle};

/// Constructs an isolated [`HostState`] for a tenant user when their host starts for the first time.
pub trait HostFactory: Send + Sync + 'static {
    fn open(&self, user: &UserConfig, paths: Paths, agent_home: PathBuf) -> anyhow::Result<HostState>;
}

/// Standard [`HostFactory`] that opens an [`Engine`] at the user's isolated `Paths`, redirects its agent home, isolates
/// its locale from other users in the same process, and configures its optional `workspace` directory.
#[derive(Debug, Clone, Default)]
pub struct DefaultHostFactory {
    pub hook_program: Option<PathBuf>,
    pub cli_dir: Option<PathBuf>,
}

impl DefaultHostFactory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_hook_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.hook_program = Some(program.into());
        self
    }

    pub fn with_cli_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cli_dir = Some(dir.into());
        self
    }
}

impl HostFactory for DefaultHostFactory {
    fn open(&self, user: &UserConfig, paths: Paths, agent_home: PathBuf) -> anyhow::Result<HostState> {
        paths.ensure()?;
        let settings = duolo_core::Settings::load(&paths.settings_file()).unwrap_or_default();
        let mut engine = Engine::open(paths.clone())?;
        let isolate = user.isolated_home || user.id != "default" || user.agent_home.is_some();
        if isolate {
            duolo_core::store::ensure_private_dir(&agent_home)?;
            engine.set_tenant_home(agent_home);
        }
        let agents = engine.available_agents();
        std::thread::scope(|scope| {
            for plugin in agents.iter() {
                scope.spawn(move || plugin.probe_hook_version());
            }
        });
        if let Some(hook) = &self.hook_program {
            engine.set_hook_program(hook.clone());
        }
        if let Some(cli_dir) = &self.cli_dir {
            engine.set_cli_dir(cli_dir.clone());
        }
        let mut host = HostState::with_settings(engine, &settings);
        let initial_locale = if settings.language.is_empty() || settings.language == duolo_core::settings::LANGUAGE_AUTO
        {
            duolo_core::i18n::BASE_LOCALE
        } else {
            settings.language.as_str()
        };
        host.isolate_locale(initial_locale);
        if let Some(workspace) = &user.workspace {
            host.set_workspace(workspace.clone());
        } else if isolate {
            let default_ws = paths.root().parent().unwrap_or_else(|| paths.root()).join("workspace");
            let _ = std::fs::create_dir_all(&default_ws);
            host.set_workspace(default_ws);
        }
        Ok(host)
    }
}

fn tenant_map_key(user_id: &str) -> String {
    if cfg!(any(target_os = "macos", windows)) {
        user_id.to_ascii_lowercase()
    } else {
        user_id.to_string()
    }
}

type TenantSlot = Arc<Mutex<Option<Arc<ManagedHost>>>>;

/// Persistent multi-tenant Duolo server: authenticates incoming connections and routes each user to their own running
/// [`ManagedHost`].
pub struct Server {
    root: PathBuf,
    auth: Arc<dyn Authenticator>,
    factory: Arc<dyn HostFactory>,
    tenants: Mutex<HashMap<String, TenantSlot>>,
    stopped: AtomicBool,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self
            .tenants
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .filter(|slot| slot.lock().unwrap_or_else(|p| p.into_inner()).is_some())
            .count();
        f.debug_struct("Server")
            .field("root", &self.root)
            .field("active_tenants", &count)
            .field("stopped", &self.stopped.load(Ordering::Acquire))
            .finish()
    }
}

impl Server {
    /// Creates a multi-user server storing per-user metadata under `root` (`<root>/users/<id>/...`).
    pub fn new(root: impl Into<PathBuf>, auth: impl Authenticator, factory: impl HostFactory) -> Arc<Self> {
        Arc::new(Self {
            root: root.into(),
            auth: Arc::new(auth),
            factory: Arc::new(factory),
            tenants: Mutex::new(HashMap::new()),
            stopped: AtomicBool::new(false),
        })
    }

    /// Root directory where per-user state folders live unless overridden on [`UserConfig`].
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Authenticates `token` through this server's [`Authenticator`].
    pub fn authenticate(&self, token: Option<&str>) -> Result<UserConfig, Error> {
        self.auth.authenticate(token)
    }

    /// Looks up or lazily starts the persistent [`ManagedHost`] for `user`. Concurrent connections for different users
    /// initialize in parallel without blocking one another.
    pub fn tenant_for(&self, user: &UserConfig) -> Result<Arc<ManagedHost>, Error> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(Error::internal("server is shutting down".into()));
        }
        let (data_dir, agent_home) = user.resolve_dirs(&self.root)?;
        let key = tenant_map_key(&user.id);
        let slot = {
            let mut map = self.tenants.lock().unwrap_or_else(|p| p.into_inner());
            map.entry(key).or_insert_with(|| Arc::new(Mutex::new(None))).clone()
        };
        let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
        if self.stopped.load(Ordering::Acquire) {
            return Err(Error::internal("server is shutting down".into()));
        }
        if let Some(existing) = guard.as_ref().filter(|h| !h.is_stopped()) {
            return Ok(existing.clone());
        }
        let host = self.factory.open(user, Paths::at(data_dir), agent_home)?;
        let managed = ManagedHost::start(Arc::new(host), HostOptions::persistent(Some(user.id.clone())));
        *guard = Some(managed.clone());
        Ok(managed)
    }

    /// Returns the running [`ManagedHost`] for `user_id` if it has already been started.
    pub fn active_tenant(&self, user_id: &str) -> Option<Arc<ManagedHost>> {
        let key = tenant_map_key(user_id);
        let slot = self.tenants.lock().unwrap_or_else(|p| p.into_inner()).get(&key).cloned()?;
        let found = slot.lock().unwrap_or_else(|p| p.into_inner()).clone();
        found.filter(|h| !h.is_stopped())
    }

    /// Ids of all currently running user tenants.
    pub fn active_users(&self) -> Vec<String> {
        let map = self.tenants.lock().unwrap_or_else(|p| p.into_inner());
        let mut ids: Vec<String> = map
            .values()
            .filter_map(|slot| {
                let guard = slot.lock().unwrap_or_else(|p| p.into_inner());
                let host = guard.as_ref().filter(|h| !h.is_stopped())?;
                host.hello_reply().user
            })
            .collect();
        ids.sort();
        ids
    }

    /// Total number of live agent/shell sessions running across all active user tenants.
    pub fn live_agent_count(&self) -> usize {
        let hosts: Vec<Arc<ManagedHost>> = {
            let map = self.tenants.lock().unwrap_or_else(|p| p.into_inner());
            map.values()
                .filter_map(|slot| slot.lock().unwrap_or_else(|p| p.into_inner()).clone())
                .filter(|h| !h.is_stopped())
                .collect()
        };
        hosts.iter().map(|h| h.state().engine().live_agent_count()).sum()
    }

    /// Serves a client connection whose user identity was already authenticated at the transport layer (for example,
    /// via an HTTP `Authorization: Bearer` header during WebSocket upgrade).
    pub fn serve_authenticated(
        &self,
        user: &UserConfig,
        mut reader: impl TransportRead,
        writer: impl TransportWrite,
    ) -> Result<(), Error> {
        let _ = reader.finish_handshake();
        let tenant = self.tenant_for(user)?;
        tenant.serve_client(reader, writer);
        Ok(())
    }

    /// Serves a raw JSON-RPC connection on the calling thread, authenticating via the opening `hello` request's
    /// `params.token` before routing all subsequent messages to that user's persistent [`ManagedHost`].
    pub fn serve_connection(&self, mut reader: impl TransportRead, writer: impl TransportWrite) {
        const MAX_PRE_AUTH_ATTEMPTS: usize = 2;
        const MAX_HANDSHAKE_BYTES: usize = 16 * 1024;
        const HANDSHAKE_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);
        const HANDSHAKE_FLUSH: std::time::Duration = std::time::Duration::from_secs(2);

        let out = Arc::new(PeerOut::new(writer));
        let mut pre_auth_attempts = 0usize;
        let started = std::time::Instant::now();
        let tenant = loop {
            if started.elapsed() >= HANDSHAKE_LIMIT {
                out.flush_close(HANDSHAKE_FLUSH);
                return;
            }
            let line = match reader.recv() {
                Ok(Some(line)) => line,
                Ok(None) | Err(_) => {
                    out.flush_close(HANDSHAKE_FLUSH);
                    return;
                }
            };
            if line.len() > MAX_HANDSHAKE_BYTES {
                eprintln!("server: rejecting oversized pre-auth handshake frame ({} bytes)", line.len());
                out.flush_close(HANDSHAKE_FLUSH);
                return;
            }
            if line.trim().is_empty() {
                pre_auth_attempts += 1;
                if pre_auth_attempts >= MAX_PRE_AUTH_ATTEMPTS {
                    out.flush_close(HANDSHAKE_FLUSH);
                    return;
                }
                continue;
            }
            let message: Incoming = match serde_json::from_str(&line) {
                Ok(message) => message,
                Err(err) => {
                    eprintln!("server: unreadable handshake message: {err}");
                    out.flush_close(HANDSHAKE_FLUSH);
                    return;
                }
            };
            let (Some(id), Some(method)) = (message.id, message.method.as_deref()) else {
                out.flush_close(HANDSHAKE_FLUSH);
                return;
            };
            if method != "hello" {
                pre_auth_attempts += 1;
                let _ = out.respond(id, Err(Error::unauthorized("hello handshake required before commands")));
                if pre_auth_attempts >= MAX_PRE_AUTH_ATTEMPTS {
                    out.flush_close(HANDSHAKE_FLUSH);
                    return;
                }
                continue;
            }
            let token = message.params["token"].as_str();
            let user = match self.authenticate(token) {
                Ok(user) => user,
                Err(err) => {
                    let _ = out.respond(id, Err(err));
                    out.flush_close(HANDSHAKE_FLUSH);
                    return;
                }
            };
            let tenant = match self.tenant_for(&user) {
                Ok(tenant) => tenant,
                Err(err) => {
                    let _ = out.respond(id, Err(err));
                    out.flush_close(HANDSHAKE_FLUSH);
                    return;
                }
            };
            if let Some(locale) = message.params["locale"].as_str() {
                tenant.state().set_locale(locale);
            }
            let reply = serde_json::to_value(tenant.hello_reply()).map_err(|e| Error::internal(e.to_string()));
            if out.respond(id, reply).is_err() {
                out.flush_close(HANDSHAKE_FLUSH);
                return;
            }
            let _ = reader.finish_handshake();
            tenant.state().changed();
            break tenant;
        };

        tenant.serve_peer(reader, out);
    }

    /// Spawns a background thread to handle an incoming client connection via [`Server::serve_connection`].
    pub fn spawn_connection(
        self: &Arc<Self>,
        reader: impl TransportRead + Send + 'static,
        writer: impl TransportWrite,
    ) {
        let server = self.clone();
        let _ =
            thread::Builder::new().name("duolo-srv-conn".into()).spawn(move || server.serve_connection(reader, writer));
    }

    /// Stops every active user tenant and all of their running agents in parallel.
    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::Release);
        let slots: Vec<TenantSlot> = self.tenants.lock().unwrap_or_else(|p| p.into_inner()).values().cloned().collect();
        let hosts: Vec<Arc<ManagedHost>> =
            slots.into_iter().filter_map(|slot| slot.lock().unwrap_or_else(|p| p.into_inner()).take()).collect();
        thread::scope(|scope| {
            for host in &hosts {
                scope.spawn(|| host.shutdown());
            }
        });
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if !self.stopped.load(Ordering::Acquire) {
            self.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Remote;
    use base64::Engine as _;
    use serde_json::{json, Value};
    use std::io::BufReader;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    struct TestClient {
        remote: Arc<Remote>,
        notes: Receiver<(String, Value)>,
        worker: thread::JoinHandle<()>,
    }

    fn connect_client(server: &Arc<Server>) -> TestClient {
        let (c_to_s_read, c_to_s_write) = std::io::pipe().unwrap();
        let (s_to_c_read, s_to_c_write) = std::io::pipe().unwrap();
        let srv = server.clone();
        let worker = thread::spawn(move || {
            srv.serve_connection(LineReader::new(BufReader::new(c_to_s_read)), LineWriter::new(s_to_c_write));
        });
        let (tx, notes) = std::sync::mpsc::channel();
        let remote = Remote::start(
            BufReader::new(s_to_c_read),
            c_to_s_write,
            move |method, params| {
                let _ = tx.send((method.to_string(), params));
            },
            || {},
        );
        TestClient { remote, notes, worker }
    }

    fn wait_for(notes: &Receiver<(String, Value)>, method: &str, matches: impl Fn(&Value) -> bool) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let (m, params) = notes.recv_timeout(remaining).expect("timed out waiting for notification");
            if m == method && matches(&params) {
                return params;
            }
        }
    }

    #[test]
    fn isolates_multiple_users_projects_workspaces_and_locales() {
        let dir = tempfile::tempdir().unwrap();
        let ws_a = dir.path().join("data/userA");
        let ws_b = dir.path().join("data/userB");
        std::fs::create_dir_all(ws_a.join("repo-a")).unwrap();
        std::fs::create_dir_all(ws_b.join("repo-b")).unwrap();
        duolo_git::init_repo(&ws_a.join("repo-a")).unwrap();
        duolo_git::init_repo(&ws_b.join("repo-b")).unwrap();

        let auth = StaticAuth::new()
            .with_user("tok-a", UserConfig::new("userA").with_workspace(&ws_a))
            .with_user("tok-b", UserConfig::new("userB").with_workspace(&ws_b));
        let server = Server::new(dir.path().join("server-state"), auth, DefaultHostFactory::new());

        let client_a = connect_client(&server);
        let client_b = connect_client(&server);

        let hello_a: crate::rpc::Hello = serde_json::from_value(
            client_a.remote.call("hello", json!({ "token": "tok-a", "locale": "zh-CN" })).unwrap(),
        )
        .unwrap();
        let hello_b: crate::rpc::Hello =
            serde_json::from_value(client_b.remote.call("hello", json!({ "token": "tok-b", "locale": "en" })).unwrap())
                .unwrap();

        assert!(hello_a.persistent && hello_a.protocol_compatible());
        assert_eq!(hello_a.user.as_deref(), Some("userA"));
        assert_eq!(hello_a.workspace.as_deref(), Some(ws_a.to_str().unwrap()));
        assert_eq!(hello_b.user.as_deref(), Some("userB"));
        assert_eq!(hello_b.workspace.as_deref(), Some(ws_b.to_str().unwrap()));

        // Each user sees their own workspace home and auto-discovered repositories.
        assert_eq!(client_a.remote.call("projects_home", Value::Null).unwrap(), json!(ws_a.display().to_string()));
        assert_eq!(client_b.remote.call("projects_home", Value::Null).unwrap(), json!(ws_b.display().to_string()));

        let repos_a = client_a.remote.call("discover_repos", Value::Null).unwrap();
        let repos_b = client_b.remote.call("discover_repos", Value::Null).unwrap();
        assert_eq!(repos_a[0]["name"], json!("repo-a"));
        assert_eq!(repos_b[0]["name"], json!("repo-b"));

        // Projects opened by User A are invisible to User B and vice versa.
        client_a.remote.call("create_project_folder", json!({ "name": "proj-a", "parent": null })).unwrap();
        client_b.remote.call("create_project_folder", json!({ "name": "proj-b", "parent": null })).unwrap();

        let snap_a = client_a.remote.call("snapshot", Value::Null).unwrap();
        let snap_b = client_b.remote.call("snapshot", Value::Null).unwrap();
        let ids_a: Vec<&str> = snap_a["projects"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
        let ids_b: Vec<&str> = snap_b["projects"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
        assert_eq!(ids_a, ["proj-a"]);
        assert_eq!(ids_b, ["proj-b"]);

        // Each tenant keeps its own locale without clobbering the other user's locale in the same server process.
        client_a.remote.call("set_locale", json!({ "locale": "zh-CN" })).unwrap();
        client_b.remote.call("set_locale", json!({ "locale": "en" })).unwrap();
        let tenant_a = server.active_tenant("userA").unwrap();
        let tenant_b = server.active_tenant("userB").unwrap();
        assert_eq!(tenant_a.state().with_locale(duolo_core::i18n::locale), "zh-CN");
        assert_eq!(tenant_b.state().with_locale(duolo_core::i18n::locale), "en");
        let cancel_a = tenant_a.state().with_locale(|| duolo_core::t("common.cancel"));
        let cancel_b = tenant_b.state().with_locale(|| duolo_core::t("common.cancel"));
        assert_ne!(cancel_a, cancel_b);

        drop(client_a.remote);
        drop(client_b.remote);
        client_a.worker.join().unwrap();
        client_b.worker.join().unwrap();
        server.shutdown();
    }

    #[test]
    fn persists_state_and_agents_across_disconnects_and_fans_out_to_multiple_clients() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("data/userA");
        std::fs::create_dir_all(&ws).unwrap();
        let auth = StaticAuth::new().with_user("tok-a", UserConfig::new("userA").with_workspace(&ws));
        let server = Server::new(dir.path().join("server-state"), auth, DefaultHostFactory::new());

        // First client connects, creates a project and starts a shell terminal, then calls `shutdown` / disconnects.
        let c1 = connect_client(&server);
        c1.remote.call("hello", json!({ "token": "tok-a" })).unwrap();
        let _ = wait_for(&c1.notes, "task-states", |_| true);
        let project = c1
            .remote
            .call("create_project_folder", json!({ "name": "keep-alive", "parent": null }))
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        let created = c1
            .remote
            .call("execute", json!({ "command": { "type": "create_task", "project": project, "prompt": "" } }))
            .unwrap();
        let task_id = created["task"].as_u64().unwrap();
        let shell_agent = c1.remote.call("open_shell", json!({ "task": task_id })).unwrap().as_u64().unwrap() as u32;
        c1.remote.call("attach", json!({ "task": task_id, "agent": shell_agent })).unwrap();
        c1.remote
            .call("write", json!({ "task": task_id, "agent": shell_agent, "data": "echo DUOLO_PERSIST_OK\n" }))
            .unwrap();
        let _ = wait_for(&c1.notes, "terminal", |p| {
            p["data"]
                .as_str()
                .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
                .is_some_and(|b| String::from_utf8_lossy(&b).contains("DUOLO_PERSIST_OK"))
        });

        // Client 1 calls `shutdown` and drops: on a persistent server, the tenant and its shell process stay alive!
        c1.remote.shutdown(Duration::from_secs(5)).unwrap();
        drop(c1.remote);
        c1.worker.join().unwrap();

        let tenant = server.active_tenant("userA").expect("tenant stays running after client disconnect");
        assert!(tenant.state().engine().live_agent_count() >= 1, "shell session is still alive on server");

        // Two new clients connect simultaneously as User A: both receive `task-states`, replay terminal history, and
        // receive live broadcasts when either mutates state.
        let c2 = connect_client(&server);
        let c3 = connect_client(&server);
        c2.remote.call("hello", json!({ "token": "tok-a" })).unwrap();
        c3.remote.call("hello", json!({ "token": "tok-a" })).unwrap();
        let _ = wait_for(&c2.notes, "task-states", |_| true);
        let _ = wait_for(&c3.notes, "task-states", |_| true);

        c2.remote.call("attach", json!({ "task": task_id, "agent": shell_agent })).unwrap();
        c3.remote.call("attach", json!({ "task": task_id, "agent": shell_agent })).unwrap();
        // Both reconnecting clients receive the replayed terminal buffer containing `DUOLO_PERSIST_OK`.
        for notes in [&c2.notes, &c3.notes] {
            let _ = wait_for(notes, "terminal", |p| {
                p["data"]
                    .as_str()
                    .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
                    .is_some_and(|b| String::from_utf8_lossy(&b).contains("DUOLO_PERSIST_OK"))
            });
        }

        // Client 2 creates a second project -> Client 3 receives the live `snapshot` broadcast!
        c2.remote.call("create_project_folder", json!({ "name": "fan-out", "parent": null })).unwrap();
        let pushed = wait_for(&c3.notes, "snapshot", |s| {
            s["projects"].as_array().is_some_and(|ps| ps.iter().any(|p| p["id"] == "fan-out"))
        });
        assert_eq!(pushed["projects"].as_array().unwrap().len(), 2);

        drop(c2.remote);
        drop(c3.remote);
        c2.worker.join().unwrap();
        c3.worker.join().unwrap();
        server.shutdown();
    }

    #[test]
    fn rejects_unauthenticated_or_invalid_token_connections() {
        let dir = tempfile::tempdir().unwrap();
        let auth = StaticAuth::new().with_user("secret-123", UserConfig::new("alice"));
        let server = Server::new(dir.path().join("server-state"), auth, DefaultHostFactory::new());

        // Calling a command before `hello` is rejected as unauthorized.
        let c1 = connect_client(&server);
        let err = c1.remote.call("projects_home", Value::Null).unwrap_err();
        assert_eq!(err.code(), crate::error::UNAUTHORIZED);
        // Wrong token in `hello` is rejected and closes the connection.
        let bad = c1.remote.call("hello", json!({ "token": "wrong" })).unwrap_err();
        assert_eq!(bad.code(), crate::error::UNAUTHORIZED);
        c1.worker.join().unwrap();
        assert!(server.active_users().is_empty(), "failed auth must not boot a tenant");

        server.shutdown();
    }

    #[test]
    fn autodiscovers_server_toml_and_isolates_named_users_including_default() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("duolo-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("server.toml"),
            r#"
listen = "127.0.0.1:7612"
[[users]]
id = "default"
token = "tok-default"
"#,
        )
        .unwrap();
        let resolved = resolve_server(&home, None, None, None, None).unwrap();
        assert_eq!(resolved.listen, "127.0.0.1:7612");
        let user = resolved.auth.authenticate(Some("tok-default")).unwrap();
        assert_eq!(user.id, "default");
        assert!(user.isolated_home, "named [[users]] entries in server.toml always isolate agent state");
    }

    #[test]
    fn ws_connects_over_ipv6_loopback_and_rejects_oversized_preauth_frames() {
        let dir = tempfile::tempdir().unwrap();
        let auth = StaticAuth::new().with_user("tok-v6", UserConfig::new("alice"));
        let server = Server::new(dir.path().join("v6-state"), auth, DefaultHostFactory::new());
        let Ok(bound) = WsServer::bind("[::1]:0", server) else {
            // Skip gracefully on minimal containers with IPv6 loopback disabled.
            return;
        };
        let mut handle = bound.spawn();
        let url = handle.url();
        assert!(url.starts_with("ws://[::1]:"), "unexpected IPv6 URL: {url}");

        // Unauthenticated client sending >16 KiB frame before `hello` is dropped immediately.
        let (mut bad_read, mut bad_write) = ws::connect(&url, None).unwrap();
        let huge = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"hello\",\"params\":{{\"pad\":\"{}\"}}}}",
            "x".repeat(24 * 1024)
        );
        let _ = bad_write.send(&huge);
        assert!(bad_read.recv().is_err() || bad_read.recv().ok().flatten().is_none());

        // Valid IPv6 loopback connection with bearer token succeeds.
        let (read, write) = ws::connect(&url, Some("tok-v6")).unwrap();
        let remote = Remote::start_transport(read, write, |_, _| {}, || {});
        let hello = remote.hello_with_token(Some("tok-v6"), Duration::from_secs(5)).unwrap();
        assert_eq!(hello.user.as_deref(), Some("alice"));
        remote.close_transport();
        handle.shutdown();
    }
}
