//! The remote hosts the desktop app connects to (docs/design/wsl-host.md): which there are (`hosts.json`), starting
//! each one's `duolo serve --stdio`, its connection state, and passing the UI's commands on to it. The local host
//! is not here: the desktop runs it in its own process.

use std::collections::{BTreeMap, HashMap};
use std::io::BufReader;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use duolo_core::proctree::ProcessTree;
use duolo_core::{Paths, UserError};
use duolo_plugin_host::node::HttpFetch;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::Remote;
use crate::{commands, wsl, Error, Res};

/// One remote host as `hosts.json` lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostEntry {
    /// Stable and unique: `wsl:<distro>`, or a name of its own for a command.
    pub id: String,
    /// What the UI shows.
    pub name: String,
    pub launch: Launch,
}

/// How to start a host's `duolo serve --stdio`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Launch {
    /// A program run as given, which speaks the protocol on its standard input and output: `duolo serve --stdio`
    /// itself (for development and tests), or through `ssh` later.
    Command {
        program: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    /// `duolo serve` of this build in a WSL distro, through `wsl.exe` (see `crate::wsl`).
    Wsl { distro: String },
    /// A persistent remote Duolo server connected over WebSocket (`ws://` or `wss://`).
    Remote {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    /// A persistent remote Duolo server reached through an end-to-end encrypted relay pairing link.
    Relay(crate::server::RelayCredentials),
}

impl Launch {
    /// Returns `true` for remote servers whose lifecycle is independent of this desktop process.
    pub fn is_persistent(&self) -> bool {
        matches!(self, Self::Remote { .. } | Self::Relay(_))
    }
}

/// `hosts.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostsFile {
    #[serde(default)]
    pub hosts: Vec<HostEntry>,
}

impl HostsFile {
    /// No file means no remote hosts, as for everyone who never added one.
    pub fn load(paths: &Paths) -> Result<Self> {
        duolo_core::store::load_json(&paths.hosts_file())
    }

    /// The file to change: a JSON-corrupted file is kept beside it as `hosts.json.broken-<seconds>` (for whoever wants
    /// to look at it) and the list starts empty, while transient OS/filesystem read failures propagate as errors rather
    /// than wiping the user's saved hosts.
    pub fn load_or_set_aside(paths: &Paths) -> Result<(Self, Option<std::path::PathBuf>)> {
        match Self::load(paths) {
            Ok(file) => Ok((file, None)),
            Err(err) if err.downcast_ref::<serde_json::Error>().is_some() => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let aside = paths.hosts_file().with_file_name(format!("hosts.json.broken-{now}"));
                match std::fs::rename(paths.hosts_file(), &aside) {
                    Ok(()) => Ok((Self::default(), Some(aside))),
                    Err(_) => Ok((Self::default(), None)),
                }
            }
            Err(err) => Err(err),
        }
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        // Access tokens for remote servers live here: write atomically with owner-only `0600` permissions from birth.
        duolo_core::store::save_private_json(&paths.hosts_file(), self)
    }
}

/// Where a host's connection stands.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Connecting,
    /// Downloading and installing this build's `duolo` in the distro (the first time, or after an update): a
    /// minute or so on a slow network, which "connecting" alone would look stuck for.
    Installing,
    Connected {
        os: String,
        arch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<String>,
    },
    /// Couldn't start, didn't answer, is another build, or went away; `error` says which.
    Failed {
        error: Error,
    },
    /// Disconnected on purpose (Duolo is quitting, or the user removed or stopped it).
    Stopped,
}

/// What the hosts tell the desktop: a host's new status, or one of its notifications (`snapshot`, `task-events`,
/// `terminal`).
#[derive(Debug, Clone)]
pub enum Event {
    Status { host: String, status: Status },
    Notify { host: String, method: String, params: Value },
}

type OnEvent = Arc<dyn Fn(Event) + Send + Sync>;

struct Conn {
    entry: HostEntry,
    status: Status,
    /// Tells this connection's callbacks from a later one's after a reconnect.
    generation: u64,
    remote: Option<Arc<Remote>>,
    process: Option<(Child, ProcessTree)>,
    /// For a WSL host: its distro and the name its `duolo serve` noted itself under (`wsl::serve_args`).
    run: Option<(String, String)>,
}

/// The remote hosts' connections.
pub struct Hosts {
    paths: Paths,
    conns: Mutex<HashMap<String, Conn>>,
    generation: Mutex<u64>,
    on_event: OnEvent,
    /// Reconnections tried in a row per host, and how long to wait before each (see [`RETRY_AFTER`]).
    retries: Mutex<HashMap<String, usize>>,
    retry_after: Mutex<Vec<Duration>>,
    hello_timeout: Mutex<Duration>,
}

/// After a connected host went away (its distro restarted, `wsl --shutdown`, the computer slept), it is connected
/// again after each of these in turn; then it stays failed until the user reconnects it.
pub const RETRY_AFTER: [Duration; 5] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
];

/// How long a first connection whose host went away before answering waits before its one more try.
const FIRST_RETRY_AFTER: Duration = Duration::from_secs(1);

/// Failures connecting again may fix: the host went away, or a download broke off. Not those the user has to act on
/// (another build, a machine Duolo isn't built for, WSL missing).
fn worth_retrying(error: &Error) -> bool {
    matches!(error.code(), "hostDisconnected" | "hostNotResponding" | "downloadFailed" | "checksumMismatch")
}

impl std::fmt::Debug for Hosts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hosts").field("hosts", &lock(&self.conns).keys().collect::<Vec<_>>()).finish()
    }
}

impl Hosts {
    pub fn new(paths: Paths, on_event: impl Fn(Event) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            paths,
            conns: Mutex::default(),
            generation: Mutex::new(0),
            on_event: Arc::new(on_event),
            retries: Mutex::default(),
            retry_after: Mutex::new(RETRY_AFTER.to_vec()),
            hello_timeout: Mutex::new(crate::client::HELLO_TIMEOUT),
        })
    }

    /// Waits between reconnections other than [`RETRY_AFTER`], for tests.
    #[doc(hidden)]
    pub fn set_retry_after(&self, after: Vec<Duration>) {
        *lock(&self.retry_after) = after;
    }

    /// How long a starting host has to answer `hello` ([`crate::client::HELLO_TIMEOUT`]); tests make it short.
    #[doc(hidden)]
    pub fn set_hello_timeout(&self, timeout: Duration) {
        *lock(&self.hello_timeout) = timeout;
    }

    /// Each host and its status, in the order connected.
    pub fn list(&self) -> Vec<(HostEntry, Status)> {
        self.list_with_generation().into_iter().map(|(_, entry, status)| (entry, status)).collect()
    }

    /// Each host with its monotonic connection generation and status, in the order connected.
    pub fn list_with_generation(&self) -> Vec<(u64, HostEntry, Status)> {
        let conns = lock(&self.conns);
        let mut list: Vec<_> = conns.values().map(|c| (c.generation, c.entry.clone(), c.status.clone())).collect();
        list.sort_by_key(|(generation, ..)| *generation);
        list
    }

    /// Snapshot of one host's current `(generation, entry)` if still tracked.
    pub fn entry_with_generation(&self, id: &str) -> Option<(u64, HostEntry)> {
        lock(&self.conns).get(id).map(|c| (c.generation, c.entry.clone()))
    }

    /// Updates a tracked host's display name in place without tearing down its active connection.
    pub fn rename(&self, id: &str, name: String) -> Option<(u64, HostEntry, Status)> {
        let mut conns = lock(&self.conns);
        let conn = conns.get_mut(id)?;
        conn.entry.name = name;
        Some((conn.generation, conn.entry.clone(), conn.status.clone()))
    }

    /// The host and its own number of a remote task number; `None` for this computer's or an unknown host's.
    pub fn task_on(&self, task: u64) -> Option<(String, u64)> {
        if task < REMOTE_BASE {
            return None;
        }
        let index = task / REMOTE_BASE;
        let conns = lock(&self.conns);
        conns.keys().find(|id| host_index(id) == index).map(|id| (id.clone(), task % REMOTE_BASE))
    }

    /// The connected hosts, by id.
    pub fn connected(&self) -> Vec<HostEntry> {
        let conns = lock(&self.conns);
        let mut list: Vec<_> = conns
            .values()
            .filter(|c| matches!(c.status, Status::Connected { .. }))
            .map(|c| (c.generation, c.entry.clone()))
            .collect();
        list.sort_by_key(|(generation, _)| *generation);
        list.into_iter().map(|(_, entry)| entry).collect()
    }

    /// The host as it was connected.
    pub fn entry(&self, id: &str) -> Option<HostEntry> {
        lock(&self.conns).get(id).map(|c| c.entry.clone())
    }

    /// Starts the host's `duolo serve` and connects, in the background; a connection it already had is stopped
    /// first. The outcome comes as a status event. Asked for by the user, it starts the reconnection attempts over.
    pub fn connect(self: &Arc<Self>, entry: HostEntry) {
        lock(&self.retries).remove(&entry.id);
        self.connect_again(entry);
    }

    fn connect_again(self: &Arc<Self>, entry: HostEntry) {
        self.stop(&entry.id, Duration::from_secs(5));
        let generation = {
            let mut next = lock(&self.generation);
            *next += 1;
            *next
        };
        let id = entry.id.clone();
        lock(&self.conns).insert(
            id.clone(),
            Conn {
                entry: entry.clone(),
                status: Status::Connecting,
                generation,
                remote: None,
                process: None,
                run: None,
            },
        );
        (self.on_event)(Event::Status { host: id.clone(), status: Status::Connecting });
        let hosts = self.clone();
        let reconnecting = lock(&self.retries).contains_key(&id);
        thread::spawn(move || {
            let attempt = |fresh_log| match hosts.start(&entry, generation, fresh_log) {
                Ok(status) => status,
                Err(error) => Status::Failed { error },
            };
            let mut status = attempt(true);
            // Starting a WSL 1 distro, the WSL service now and then answers "not found" (`wsl::TRANSIENT`) and
            // `wsl.exe` ends at once: a first connection that went away before answering is started once more
            // before the failure is shown (a reconnection has its own attempts).
            let went_away = |s: &Status| matches!(s, Status::Failed { error } if error.code() == "hostDisconnected");
            if !reconnecting && went_away(&status) {
                hosts.end_process(&id, generation);
                thread::sleep(FIRST_RETRY_AFTER);
                if hosts.still_connecting(&id, generation) {
                    status = attempt(false);
                }
            }
            let failed = matches!(status, Status::Failed { .. });
            if matches!(status, Status::Connected { .. }) {
                lock(&hosts.retries).remove(&id);
            }
            let retry = matches!(&status, Status::Failed { error } if worth_retrying(error));
            // The reason first: ending the process closes the connection, which must not be reported instead.
            hosts.set_status(&id, generation, status);
            if failed {
                hosts.end_process(&id, generation);
            }
            // A reconnection that failed the same way tries again, until the attempts run out.
            if retry && lock(&hosts.retries).contains_key(&id) {
                hosts.retry(&id, generation);
            }
        });
    }

    fn still_connecting(&self, id: &str, generation: u64) -> bool {
        lock(&self.conns).get(id).is_some_and(|c| c.generation == generation && c.status == Status::Connecting)
    }

    /// Starts the host and waits for its `hello`; `fresh_log` starts its log over, otherwise it is added to (a
    /// second try keeps what the first one said).
    fn start(self: &Arc<Self>, entry: &HostEntry, generation: u64, fresh_log: bool) -> Res<Status> {
        if let Launch::Remote { url, token } = &entry.launch {
            return self.start_remote(entry, url, token.as_deref(), generation, fresh_log);
        }
        if let Launch::Relay(creds) = &entry.launch {
            return self.start_relay(entry, creds, generation, fresh_log);
        }
        let mut run = None;
        let mut cmd = match &entry.launch {
            Launch::Command { program, args, env } => {
                let mut cmd = duolo_core::process::command(program);
                cmd.args(args).envs(env);
                cmd
            }
            Launch::Wsl { distro } => {
                let build = crate::rpc::build();
                let shell = wsl::Shell::wsl(wsl_exe()?, distro);
                wsl::ensure_installed(distro, build, &shell, |file| {
                    self.set_status(&entry.id, generation, Status::Installing);
                    match std::env::var_os(LOCAL_ARCHIVE) {
                        Some(path) => Ok(std::fs::read(path)?),
                        None => wsl::download_release(&HttpFetch, build, file),
                    }
                })?;
                // Unique among desktops and connections: another Duolo may serve from the same distro.
                let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                let name = format!("{}-{generation}-{}", std::process::id(), nanos.subsec_nanos());
                let mut cmd = duolo_core::process::command(&shell.program);
                cmd.args(wsl::serve_args(distro, build, &name)).envs(shell.env.iter().map(|(k, v)| (k, v)));
                run = Some((distro.clone(), name));
                cmd
            }
            Launch::Remote { .. } | Launch::Relay(_) => unreachable!(),
        };
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(self.log_file(&entry.id, fresh_log));
        let (mut child, tree) = duolo_core::process::spawn_tree(&mut cmd)?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(Error::internal("no pipes to the host".into()));
        };
        let id = entry.id.clone();
        let notify = self.on_event.clone();
        let closed = Arc::downgrade(self);
        let closed_id = id.clone();
        let remote = Remote::start(
            BufReader::new(output),
            input,
            move |method, params| notify(Event::Notify { host: id.clone(), method: method.to_string(), params }),
            move || {
                if let Some(hosts) = closed.upgrade() {
                    hosts.closed(&closed_id, generation);
                }
            },
        );
        {
            let mut conns = lock(&self.conns);
            match conns.get_mut(&entry.id).filter(|c| c.generation == generation) {
                Some(conn) => {
                    conn.remote = Some(remote.clone());
                    conn.process = Some((child, tree));
                    conn.run = run;
                }
                // Disconnected meanwhile.
                None => {
                    tree.kill(None, Duration::from_secs(1));
                    return Ok(Status::Stopped);
                }
            }
        }
        let hello = remote.hello_within(*lock(&self.hello_timeout)).map_err(|err| {
            // A host that ended before the request went out fails the write ("Broken pipe"); its output ends a
            // moment later.
            let deadline = std::time::Instant::now() + Duration::from_millis(500);
            while err.code() != crate::error::TIMED_OUT && !remote.is_closed() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            match remote.is_closed() {
                true => {
                    self.note_exit(entry, generation, &remote.stray_output());
                    UserError::HostDisconnected { host: entry.name.clone() }.into()
                }
                false => err,
            }
        })?;
        let printed = remote.stray_output();
        if !printed.is_empty() {
            eprintln!("hosts: {} printed before serving: {printed:?}", entry.name);
        }
        if hello.persistent {
            if !hello.protocol_compatible() {
                return Err(UserError::HostTooOld { host: entry.name.clone() }.into());
            }
        } else if !hello.compatible() {
            let (theirs, ours) = (hello.build, crate::rpc::build().to_string());
            return Err(UserError::HostOtherBuild { host: entry.name.clone(), theirs, ours }.into());
        }
        Ok(Status::Connected { os: hello.os, arch: hello.arch, user: hello.user, workspace: hello.workspace })
    }

    fn start_remote(
        self: &Arc<Self>,
        entry: &HostEntry,
        url: &str,
        token: Option<&str>,
        generation: u64,
        fresh_log: bool,
    ) -> Res<Status> {
        let (reader, writer) = crate::server::ws::connect(url, token).map_err(|err| {
            self.append_log(&entry.id, fresh_log, &format!("connect {url}: {err:#}\n"));
            if err.downcast_ref::<Error>().is_some_and(|e| e.code() == crate::error::UNAUTHORIZED) {
                return UserError::HostUnauthorized { host: entry.name.clone() }.into();
            }
            Error::from(UserError::HostDisconnected { host: entry.name.clone() })
        })?;
        self.append_log(&entry.id, fresh_log, &format!("connected to {url}\n"));
        self.finish_remote_transport(entry, reader, writer, token, generation)
    }

    fn start_relay(
        self: &Arc<Self>,
        entry: &HostEntry,
        creds: &crate::server::RelayCredentials,
        generation: u64,
        fresh_log: bool,
    ) -> Res<Status> {
        let (reader, writer) = crate::server::connect_relay(creds).map_err(|err| {
            self.append_log(&entry.id, fresh_log, &format!("relay {}: {err:#}\n", creds.relay));
            if err.downcast_ref::<Error>().is_some_and(|e| e.code() == crate::error::UNAUTHORIZED) {
                return UserError::HostUnauthorized { host: entry.name.clone() }.into();
            }
            Error::from(UserError::HostDisconnected { host: entry.name.clone() })
        })?;
        self.append_log(&entry.id, fresh_log, &format!("connected via relay {}\n", creds.relay));
        self.finish_remote_transport(entry, reader, writer, None, generation)
    }

    fn finish_remote_transport(
        self: &Arc<Self>,
        entry: &HostEntry,
        reader: Box<dyn crate::server::TransportRead + Send>,
        writer: Box<dyn crate::server::TransportWrite>,
        token: Option<&str>,
        generation: u64,
    ) -> Res<Status> {
        let id = entry.id.clone();
        let notify = self.on_event.clone();
        let closed = Arc::downgrade(self);
        let closed_id = id.clone();
        let remote = Remote::start_transport(
            reader,
            writer,
            move |method, params| notify(Event::Notify { host: id.clone(), method: method.to_string(), params }),
            move || {
                if let Some(hosts) = closed.upgrade() {
                    hosts.closed(&closed_id, generation);
                }
            },
        );
        {
            let mut conns = lock(&self.conns);
            match conns.get_mut(&entry.id).filter(|c| c.generation == generation) {
                Some(conn) => {
                    conn.remote = Some(remote.clone());
                    conn.process = None;
                    conn.run = None;
                }
                None => return Ok(Status::Stopped),
            }
        }
        let hello = remote.hello_with_token(token, *lock(&self.hello_timeout)).map_err(|err| {
            self.append_log(&entry.id, false, &format!("hello failed: {err}\n"));
            if err.code() == crate::error::UNAUTHORIZED {
                return UserError::HostUnauthorized { host: entry.name.clone() }.into();
            }
            if remote.is_closed() {
                return UserError::HostDisconnected { host: entry.name.clone() }.into();
            }
            err
        })?;
        if !hello.protocol_compatible() {
            return Err(UserError::HostTooOld { host: entry.name.clone() }.into());
        }
        Ok(Status::Connected { os: hello.os, arch: hello.arch, user: hello.user, workspace: hello.workspace })
    }

    fn append_log(&self, id: &str, fresh: bool, line: &str) {
        use std::io::Write as _;
        let path = self.log_path(id);
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
        let mut options = std::fs::OpenOptions::new();
        match fresh {
            true => options.write(true).create(true).truncate(true),
            false => options.append(true).create(true),
        };
        if let Ok(mut file) = options.open(&path) {
            let _ = file.write_all(line.as_bytes());
        }
    }

    /// The host's own messages (its standard error), one log per host, for "View log".
    pub fn log_path(&self, id: &str) -> std::path::PathBuf {
        let name: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        self.paths.root().join("logs").join(format!("host-{name}.log"))
    }

    fn log_file(&self, id: &str, fresh: bool) -> Stdio {
        let path = self.log_path(id);
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
        let mut options = std::fs::OpenOptions::new();
        match fresh {
            true => options.write(true).create(true).truncate(true),
            false => options.append(true).create(true),
        };
        options.open(&path).map(Stdio::from).unwrap_or_else(|_| Stdio::null())
    }

    /// How a host that closed its output before answering ended, and what it printed on its output meanwhile
    /// (`wsl.exe` prints its own errors there), for the desktop's log.
    fn note_exit(&self, entry: &HostEntry, generation: u64, printed: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        let exited = loop {
            let exited = match lock(&self.conns).get_mut(&entry.id).filter(|c| c.generation == generation) {
                Some(Conn { process: Some((child, _)), .. }) => child.try_wait().ok().flatten(),
                _ => return,
            };
            if exited.is_some() || std::time::Instant::now() >= deadline {
                break exited;
            }
            thread::sleep(Duration::from_millis(20));
        };
        let how = match exited {
            Some(status) => format!("ended before answering ({status})"),
            None => "closed its output before answering and is still running".to_string(),
        };
        eprintln!("hosts: {} {how}; it printed: {printed:?}", entry.name);
    }

    /// Connects the host again after the next wait, unless it was connected, stopped or removed meanwhile, or its
    /// attempts ran out.
    fn retry(self: &Arc<Self>, id: &str, generation: u64) {
        let wait = {
            let mut retries = lock(&self.retries);
            let attempt = retries.entry(id.to_string()).or_insert(0);
            let wait = lock(&self.retry_after).get(*attempt).copied();
            *attempt += 1;
            wait
        };
        let Some(wait) = wait else {
            lock(&self.retries).remove(id);
            return;
        };
        let (hosts, id) = (self.clone(), id.to_string());
        thread::spawn(move || {
            thread::sleep(wait);
            let entry = {
                let conns = lock(&hosts.conns);
                let conn =
                    conns.get(&id).filter(|c| c.generation == generation && matches!(c.status, Status::Failed { .. }));
                conn.map(|c| c.entry.clone())
            };
            match entry {
                Some(entry) => hosts.connect_again(entry),
                None => {
                    lock(&hosts.retries).remove(&id);
                }
            }
        });
    }

    /// The host's output ended: it exited or its pipe broke. Once connected that is a failure, and it is connected
    /// again in a moment ([`RETRY_AFTER`]); while connecting, `start` reports it (with the more precise reason it may
    /// have).
    fn closed(self: &Arc<Self>, id: &str, generation: u64) {
        let gone = {
            let conns = lock(&self.conns);
            let conn =
                conns.get(id).filter(|c| c.generation == generation && matches!(c.status, Status::Connected { .. }));
            conn.map(|c| c.entry.name.clone())
        };
        if let Some(host) = gone {
            self.end_process(id, generation);
            let error = UserError::HostDisconnected { host }.into();
            self.set_status(id, generation, Status::Failed { error });
            lock(&self.retries).insert(id.to_string(), 0);
            self.retry(id, generation);
        }
    }

    fn set_status(&self, id: &str, generation: u64, status: Status) {
        {
            let mut conns = lock(&self.conns);
            let Some(conn) = conns.get_mut(id).filter(|c| c.generation == generation) else { return };
            // A failure found later doesn't undo a stop.
            if conn.status == Status::Stopped || conn.status == status {
                return;
            }
            conn.status = status.clone();
        }
        (self.on_event)(Event::Status { host: id.to_string(), status });
    }

    fn end_process(&self, id: &str, generation: u64) {
        let (process, remote, run) = {
            let mut conns = lock(&self.conns);
            match conns.get_mut(id).filter(|c| c.generation == generation) {
                Some(c) => (c.process.take(), c.remote.take(), c.run.take()),
                None => return,
            }
        };
        if let Some(remote) = &remote {
            remote.close_transport();
        }
        // Only local child-process transports (`Command`, `Wsl`) wait up to 500ms for stdout EOF after `shutdown`.
        let open = |remote: &Option<Arc<Remote>>| remote.as_ref().is_some_and(|r| !r.is_closed());
        let hung = if process.is_some() || run.is_some() {
            let deadline = std::time::Instant::now() + Duration::from_millis(500);
            while open(&remote) && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            open(&remote)
        } else {
            false
        };
        if let Some((mut child, tree)) = process {
            tree.kill(None, Duration::from_secs(1));
            let _ = child.wait();
        }
        // Ending `wsl.exe` leaves a `duolo serve` that doesn't read its input running in the distro, with its agents.
        if let (true, Some((distro, name))) = (hung, run) {
            thread::spawn(move || {
                let Ok(program) = wsl_exe() else { return };
                let mut cmd = duolo_core::process::command(program);
                cmd.args(wsl::script_args(&distro, &wsl::end_serve_script(&name))).env("WSL_UTF8", "1");
                cmd.stdin(Stdio::null());
                if let Err(err) = duolo_core::process::output_tree_within(&mut cmd, Duration::from_secs(30)) {
                    eprintln!("hosts: couldn't end the host in {distro}: {err}");
                }
            });
        }
    }

    /// Sends the images of a message for a task on host `id` there, from this computer's `attachments/` (where the
    /// desktop keeps those picked here and those received from phones); this computer keeps its copies, to show them.
    pub fn send_images(&self, id: &str, paths: &Paths, images: &[duolo_core::Image]) -> Res<()> {
        use base64::Engine as _;
        for image in images {
            let path = paths.image(image).ok_or(UserError::ImageUnavailable)?;
            let data = std::fs::read(&path).map_err(|_| UserError::ImageUnavailable)?;
            let data = base64::engine::general_purpose::STANDARD.encode(data);
            let image = duolo_core::Image { key: None, ..image.clone() };
            self.call(id, "put_image", serde_json::json!({ "image": image, "data": data }))?;
            duolo_engine::attachments::mark_remote(paths, &image);
        }
        Ok(())
    }

    /// Passes a UI command on to the host, waiting as long as a merge or a pull request may take
    /// ([`CALL_TIMEOUT`]). Only the commands a host runs (`commands::METHODS`), its snapshot and `attach` go through.
    pub fn call(&self, id: &str, method: &str, params: Value) -> Res<Value> {
        self.call_within(id, method, params, CALL_TIMEOUT)
    }

    /// The same, waiting at most `timeout`: for the desktop's own loops, which a host that hangs mustn't stop.
    pub fn call_within(&self, id: &str, method: &str, params: Value, timeout: Duration) -> Res<Value> {
        if !(commands::METHODS.contains(&method) || method == "snapshot" || method == "attach") {
            return Err(Error::internal(format!("{method} doesn't run on a remote host")));
        }
        let (remote, host) = match lock(&self.conns).get(id) {
            Some(conn) => (conn.remote.clone(), conn.entry.name.clone()),
            None => (None, id.to_string()),
        };
        match remote {
            Some(remote) if !remote.is_closed() => {
                remote.call_timeout(method, params, timeout).map_err(|err| match err.code() {
                    crate::error::TIMED_OUT => UserError::HostNotResponding { host }.into(),
                    _ => err,
                })
            }
            _ => Err(UserError::HostNotConnected { host }.into()),
        }
    }

    /// The desktop's language changed: the connected hosts follow it.
    pub fn set_locale(&self) {
        for entry in self.connected() {
            if let Err(err) = self.call_within(&entry.id, "set_locale", locale_args(), LOCALE_TIMEOUT) {
                eprintln!("hosts: {}: setting the language: {err}", entry.id);
            }
        }
    }

    /// Asks the host to stop its agents and exit, then ends its process; its status becomes `Stopped`, and it isn't
    /// connected again by itself.
    pub fn disconnect(&self, id: &str, timeout: Duration) {
        lock(&self.retries).remove(id);
        self.stop(id, timeout);
    }

    fn stop(&self, id: &str, timeout: Duration) {
        let (remote, persistent, generation) = {
            let mut conns = lock(&self.conns);
            let Some(conn) = conns.get_mut(id) else { return };
            conn.status = Status::Stopped;
            (conn.remote.clone(), conn.entry.launch.is_persistent(), conn.generation)
        };
        if let Some(remote) = remote {
            if persistent {
                remote.close_transport();
            } else {
                let _ = remote.shutdown(timeout);
            }
        }
        self.end_process(id, generation);
        (self.on_event)(Event::Status { host: id.to_string(), status: Status::Stopped });
    }

    /// Disconnects every host at once (Duolo is quitting), waiting at most `timeout` for each to stop its agents.
    pub fn disconnect_all(self: &Arc<Self>, timeout: Duration) {
        let ids: Vec<String> = lock(&self.conns).keys().cloned().collect();
        let waits: Vec<_> = ids
            .into_iter()
            .map(|id| {
                let hosts = self.clone();
                thread::spawn(move || hosts.disconnect(&id, timeout))
            })
            .collect();
        for wait in waits {
            let _ = wait.join();
        }
    }

    /// Before the desktop restarts to update: every connected host marks the agents running there to resume when
    /// it serves again, as this computer's do (`Engine::prepare_restart`). Asked at once; one that doesn't answer
    /// within `timeout` is left as it is. Returns how many agents were marked.
    pub fn prepare_restart(self: &Arc<Self>, timeout: Duration) -> usize {
        let asks: Vec<_> = self
            .connected()
            .into_iter()
            .filter(|entry| !entry.launch.is_persistent())
            .map(|entry| {
                let hosts = self.clone();
                thread::spawn(move || match hosts.call_within(&entry.id, "prepare_restart", Value::Null, timeout) {
                    Ok(marked) => marked.as_u64().unwrap_or(0) as usize,
                    Err(err) => {
                        eprintln!("host {}: cannot prepare the restart: {err}", entry.id);
                        0
                    }
                })
            })
            .collect();
        asks.into_iter().map(|ask| ask.join().unwrap_or(0)).sum()
    }

    /// Forgets the host: disconnects it and takes it off the list.
    pub fn remove(&self, id: &str) {
        self.disconnect(id, Duration::from_secs(5));
        lock(&self.conns).remove(id);
    }
}

/// How long a UI command may take on a host before it is given up on: merges and pull requests can take minutes.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(300);

/// How long a host gets to take the desktop's language.
const LOCALE_TIMEOUT: Duration = Duration::from_secs(10);

/// The desktop's language, as `hello` and `set_locale` pass it.
pub(crate) fn locale_args() -> Value {
    serde_json::json!({ "locale": duolo_core::i18n::locale() })
}

/// Where remote hosts' task numbers start for clients that know one computer (the UI, phones): a remote task is
/// `host_index(host) × REMOTE_BASE + its number on the host`, out of reach of this computer's own. The same as
/// `app/src/lib/hosts.ts`, so the UI and phones number a task alike.
pub const REMOTE_BASE: u64 = 1 << 32;
/// Between a remote project's host and its id, for those clients.
pub const PROJECT_SEP: char = '\u{1f}';

/// 1 to 2²⁰, the same for a host every time: FNV-1a over its id's UTF-16 code units, as JavaScript sees the string.
pub fn host_index(host: &str) -> u64 {
    let mut hash: u32 = 0x811c_9dc5;
    for unit in host.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    u64::from(hash & 0xf_ffff) + 1
}

pub fn remote_task(host: &str, id: u64) -> u64 {
    host_index(host) * REMOTE_BASE + id
}

pub fn remote_project(host: &str, id: &str) -> String {
    format!("{host}{PROJECT_SEP}{id}")
}

/// The host and its own id of a remote project id; `None` for this computer's.
pub fn project_on(project: &str) -> Option<(&str, &str)> {
    project.split_once(PROJECT_SEP)
}

/// A `duolo` release archive to install in WSL instead of downloading one, for builds that aren't released.
const LOCAL_ARCHIVE: &str = "DUOLO_WSL_ARCHIVE";

/// Windows' own `wsl.exe`, by its full path: a bare name could find another program first (in the working folder).
pub fn wsl_exe() -> Res<std::path::PathBuf> {
    match std::env::var_os("SystemRoot") {
        Some(root) if cfg!(windows) => Ok(std::path::Path::new(&root).join("System32").join("wsl.exe")),
        _ => Err(Error::internal("WSL is only on Windows".into())),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join(".duolo"));
        (dir, paths)
    }

    /// Without `hosts.json` there are no remote hosts, and nothing is started for them.
    #[test]
    fn no_file_means_no_hosts() {
        let (_dir, paths) = paths();
        assert_eq!(HostsFile::load(&paths).unwrap(), HostsFile::default());
        assert!(Hosts::new(paths, |_| {}).list().is_empty());
    }

    #[test]
    fn hosts_are_saved_and_read_back() {
        let (_dir, paths) = paths();
        let file = HostsFile {
            hosts: vec![
                HostEntry {
                    id: "wsl:Ubuntu".into(),
                    name: "Ubuntu".into(),
                    launch: Launch::Wsl { distro: "Ubuntu".into() },
                },
                HostEntry {
                    id: "dev".into(),
                    name: "Dev".into(),
                    launch: Launch::Command {
                        program: "duolo".into(),
                        args: vec!["serve".into(), "--stdio".into()],
                        env: BTreeMap::from([("DUOLO_HOME".into(), "/tmp/x".into())]),
                    },
                },
            ],
        };
        file.save(&paths).unwrap();
        assert_eq!(HostsFile::load(&paths).unwrap(), file);
        // What other versions may add is kept out of the way, not an error.
        let text = r#"{"hosts":[{"id":"wsl:Debian","name":"Debian","launch":{"kind":"wsl","distro":"Debian"},"later":1}],"more":true}"#;
        std::fs::write(paths.hosts_file(), text).unwrap();
        assert_eq!(HostsFile::load(&paths).unwrap().hosts[0].launch, Launch::Wsl { distro: "Debian".into() });
    }

    /// A broken `hosts.json` (a crash or power loss while saving) is reported and left as it is, never replaced by
    /// an empty list (T3 #4750, #34076: a corrupt file emptied the app for good).
    #[test]
    fn a_broken_file_is_reported_and_kept() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.root()).unwrap();
        for broken in ["", "\0\0\0\0", "{\"hosts\": [", "{\"hosts\": 3}"] {
            std::fs::write(paths.hosts_file(), broken).unwrap();
            assert!(HostsFile::load(&paths).is_err(), "{broken:?}");
            assert_eq!(std::fs::read_to_string(paths.hosts_file()).unwrap(), broken);
        }
    }

    /// Changing a broken list keeps the broken file and starts over, instead of failing for good.
    #[test]
    fn a_broken_file_is_set_aside_when_changing_the_list() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.root()).unwrap();
        std::fs::write(paths.hosts_file(), "{\"hosts\": [").unwrap();
        let (file, aside) = HostsFile::load_or_set_aside(&paths).unwrap();
        assert_eq!(file, HostsFile::default());
        let aside = aside.expect("kept");
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{\"hosts\": [");
        assert!(!paths.hosts_file().exists());
        // A good file is used as it is.
        HostsFile::default().save(&paths).unwrap();
        assert_eq!(HostsFile::load_or_set_aside(&paths).unwrap(), (HostsFile::default(), None));
    }

    /// Windows' own `wsl.exe` by its full path, never one found on `PATH` (Orca #45172).
    #[test]
    fn wsl_exe_is_windows_own() {
        let found = wsl_exe();
        assert_eq!(found.is_ok(), cfg!(windows), "{found:?}");
        if let Ok(path) = found {
            assert!(path.is_absolute(), "{}", path.display());
            assert!(path.ends_with("System32/wsl.exe") || path.ends_with("System32\\wsl.exe"), "{}", path.display());
        }
    }

    /// The same numbers as the UI's (`app/src/lib/hosts.test.ts` checks the same ones), non-ASCII ids included.
    #[test]
    fn numbers_remote_tasks_as_the_ui_does() {
        for (host, index) in
            [("wsl:Ubuntu", 171_727), ("wsl:Debian", 349_037), ("wsl:Übuntu-测试", 1_003_667), ("dev", 628_669)]
        {
            assert_eq!(host_index(host), index, "{host}");
        }
        assert_eq!(remote_task("wsl:Ubuntu", 7), 737_561_848_840_199);
        assert_eq!(project_on(&remote_project("wsl:Ubuntu", "shop")), Some(("wsl:Ubuntu", "shop")));
        assert_eq!(project_on("shop"), None);
        let (_dir, paths) = paths();
        let hosts = Hosts::new(paths, |_| {});
        assert_eq!(hosts.task_on(7), None);
        // Unknown hosts' numbers aren't taken for anything.
        assert_eq!(hosts.task_on(remote_task("wsl:Ubuntu", 7)), None);
    }

    /// A stand-in host: the first time it ends at once after saying `first try` on its error output, as hosts in
    /// WSL 1 now and then do right after the distro starts; then it answers `hello` and waits, as a real one does.
    #[cfg(unix)]
    fn flaky_host(dir: &std::path::Path) -> HostEntry {
        let marker = dir.join("started-once");
        let script = format!(
            r#"if [ ! -e '{marker}' ]; then touch '{marker}'; echo 'first try' >&2; exit 3; fi
read -r line
id=$(printf %s "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocol":{protocol},"build":"{build}","os":"linux","arch":"x86_64"}}}}\n' "$id"
cat > /dev/null"#,
            marker = marker.display(),
            protocol = crate::rpc::PROTOCOL,
            build = crate::rpc::build(),
        );
        let launch =
            Launch::Command { program: "/bin/sh".into(), args: vec!["-c".into(), script], env: BTreeMap::new() };
        HostEntry { id: "flaky".into(), name: "Flaky".into(), launch }
    }

    #[cfg(unix)]
    fn until(hosts: &Hosts, done: impl Fn(&Status) -> bool) -> Status {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            if let Some((_, status)) = hosts.list().into_iter().find(|(e, s)| e.id == "flaky" && done(s)) {
                return status;
            }
            assert!(std::time::Instant::now() < deadline, "{:?}", hosts.list());
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// A first connection whose host ends before answering is tried once more before it fails, and the log keeps
    /// what the first try said.
    #[cfg(unix)]
    #[test]
    fn a_host_gone_at_once_is_started_once_more() {
        let (dir, paths) = paths();
        let failed = Arc::new(Mutex::new(false));
        let seen = failed.clone();
        let hosts = Hosts::new(paths, move |event| {
            if let Event::Status { status: Status::Failed { .. }, .. } = event {
                *lock(&seen) = true;
            }
        });
        hosts.connect(flaky_host(dir.path()));
        let status = until(&hosts, |s| matches!(s, Status::Connected { .. } | Status::Failed { .. }));
        assert!(matches!(status, Status::Connected { .. }), "{status:?}");
        // The first try's failure wasn't shown.
        assert!(!*lock(&failed));
        let log = std::fs::read_to_string(hosts.log_path("flaky")).unwrap();
        assert!(log.contains("first try"), "{log:?}");
        hosts.disconnect("flaky", Duration::from_millis(200));
    }

    /// Only once: a host that keeps ending at once fails, and isn't started again and again.
    #[cfg(unix)]
    #[test]
    fn a_host_that_keeps_going_away_fails() {
        let (dir, paths) = paths();
        let launch = Launch::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "exit 3".into()],
            env: BTreeMap::new(),
        };
        let hosts = Hosts::new(paths, |_| {});
        hosts.connect(HostEntry { id: "flaky".into(), name: "Flaky".into(), launch });
        let started = std::time::Instant::now();
        let status = until(&hosts, |s| matches!(s, Status::Failed { .. }));
        assert!(matches!(&status, Status::Failed { error } if error.code() == "hostDisconnected"), "{status:?}");
        assert!(started.elapsed() >= FIRST_RETRY_AFTER, "{:?}", started.elapsed());
        thread::sleep(FIRST_RETRY_AFTER * 2);
        assert!(matches!(until(&hosts, |_| true), Status::Failed { .. }));
        drop(dir);
    }

    /// A host that isn't connected says so by name, in the user's language.
    #[test]
    fn calls_to_a_host_that_isnt_there_say_so() {
        let (_dir, paths) = paths();
        let hosts = Hosts::new(paths, |_| {});
        let err = hosts.call("wsl:Ubuntu", "projects_home", Value::Null).unwrap_err();
        assert_eq!(err.code(), "hostNotConnected");
        assert_ne!(hosts.call("wsl:Ubuntu", "set_language", Value::Null).unwrap_err().code(), "hostNotConnected");
    }
}
