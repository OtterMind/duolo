//! The remote hosts the desktop app connects to (docs/design/wsl-host.md, docs/design/ssh-host.md): which there are
//! (`hosts.json`), starting each one's `duolo serve`, its connection state, and passing the UI's commands on to it. The
//! local host is not here: the desktop runs it in its own process.

use std::collections::{BTreeMap, HashMap};
use std::io::BufReader;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream};
use std::process::{Child, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_core::proctree::ProcessTree;
use duolo_core::{Paths, UserError};
use duolo_plugin_host::node::HttpFetch;
use duolo_ssh::{Answer, Ask, Cancel, Question, Target};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{Answer as Reply, Forward, Remote};
use crate::{commands, ssh, wsl, Error, Res};

/// One remote host as `hosts.json` lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostEntry {
    /// Stable and unique: `wsl:<distro>`, `ssh:<user@host>`, or a name of its own for a command.
    pub id: String,
    /// What the UI shows.
    pub name: String,
    pub launch: Launch,
}

/// How to start a host's `duolo serve`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Launch {
    /// A program run as given, which speaks the protocol on its standard input and output: `duolo serve --stdio`
    /// itself, for development and tests.
    Command {
        program: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    /// `duolo serve` of this build in a WSL distro, through `wsl.exe` (see `crate::wsl`).
    Wsl { distro: String },
    /// `duolo serve --attach` of this build on a server (see `crate::ssh`): `target` as `duolo_ssh::Target` writes it.
    Ssh {
        target: String,
        #[serde(default)]
        mode: duolo_ssh::Mode,
    },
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

    /// The file to change: a broken one is kept beside it as `hosts.json.broken-<seconds>` (for whoever wants to
    /// look at it) and the list starts empty, rather than refusing every change from then on.
    pub fn load_or_set_aside(paths: &Paths) -> (Self, Option<std::path::PathBuf>) {
        match Self::load(paths) {
            Ok(file) => (file, None),
            Err(_) => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let aside = paths.hosts_file().with_file_name(format!("hosts.json.broken-{now}"));
                match std::fs::rename(paths.hosts_file(), &aside) {
                    Ok(()) => (Self::default(), Some(aside)),
                    Err(_) => (Self::default(), None),
                }
            }
        }
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        duolo_core::store::save_json(&paths.hosts_file(), self)
    }

    /// The server `target` names, added unless it is there already. Without a `mode`, one that is there keeps its own.
    pub fn add_ssh(&mut self, target: &Target, mode: Option<duolo_ssh::Mode>) -> HostEntry {
        let id = ssh::host_id(target);
        let at = self.hosts.iter().position(|h| h.id == id);
        let own = match at.map(|at| &self.hosts[at].launch) {
            Some(Launch::Ssh { mode, .. }) => *mode,
            _ => duolo_ssh::Mode::Auto,
        };
        let launch = Launch::Ssh { target: target.to_string(), mode: mode.unwrap_or(own) };
        match at {
            Some(at) => {
                self.hosts[at].launch = launch;
                self.hosts[at].clone()
            }
            None => {
                let entry = HostEntry { id, name: target.to_string(), launch };
                self.hosts.push(entry.clone());
                entry
            }
        }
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

/// Asks the user something a connection to a host needs, and waits for the answer. Told to give up by the
/// [`Cancel`].
pub type AskUser = Arc<dyn Fn(&HostEntry, Question, &Cancel) -> Answer + Send + Sync>;

/// What a connection runs through, to end it.
enum Process {
    Child(Child, ProcessTree),
    Ssh(duolo_ssh::Handle),
}

/// An ssh config to read in place of `~/.ssh/config`.
pub const SSH_CONFIG: &str = "DUOLO_SSH_CONFIG";

/// How a connection is made.
#[derive(Debug, Clone, Copy, Default)]
struct How {
    /// The user is there and wants it now: they may be asked for a password.
    attended: bool,
    /// Replaces a daemon of an older build though agents run in it.
    replace: bool,
}

struct Conn {
    entry: HostEntry,
    status: Status,
    /// Tells this connection's callbacks from a later one's after a reconnect.
    generation: u64,
    remote: Option<Arc<Remote>>,
    process: Option<Process>,
    /// Gives up signing in to a server.
    cancel: Cancel,
    /// Stopped only to be connected anew: what waits for the host goes on waiting.
    again: bool,
    /// The run of the host it is connected to, for requests asked again (see [`Hosts::call_within`]).
    instance: String,
    /// For a WSL host: its distro and the name its `duolo serve` noted itself under (`wsl::serve_args`).
    run: Option<(String, String)>,
}

impl Conn {
    /// It was stopped, and not to be connected anew.
    fn left(&self) -> bool {
        self.status == Status::Stopped && !self.again
    }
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
    /// Servers whose connection dropped: since when, and the run of it that was connected (see [`Hosts::back`]).
    down: Mutex<HashMap<String, (Instant, String)>>,
    hello_timeout: Mutex<Duration>,
    ask: Mutex<Option<AskUser>>,
    /// Counts the times something said the network may be back (see [`Hosts::try_now`]).
    nudged: (Mutex<u64>, Condvar),
    /// This computer's ports that lead to one on a host, by host and port.
    forwards: Mutex<BTreeMap<(String, u16), Forward>>,
}

/// After a connected host went away (its distro restarted, `wsl --shutdown`, the computer slept), it is connected
/// again after each of these in turn; then it stays failed until the user reconnects it. A server over SSH is tried on
/// at the last of them: a laptop may be without its network for hours, and its agents go on meanwhile.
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
    const AGAIN: [&str; 6] = [
        "hostDisconnected",
        "hostNotResponding",
        "sshDisconnected",
        "sshUnreachable",
        "downloadFailed",
        "checksumMismatch",
    ];
    AGAIN.contains(&error.code())
}

impl std::fmt::Debug for Hosts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hosts").field("hosts", &lock(&self.conns).keys().collect::<Vec<_>>()).finish()
    }
}

/// A host's answer to come ([`Hosts::start_call`]).
#[derive(Debug)]
pub struct HostAnswer {
    hosts: Arc<Hosts>,
    /// The host's name, for the error when it doesn't answer.
    host: String,
    to: Waiting,
}

#[derive(Debug)]
enum Waiting {
    /// On its way to a host that ends with its connection.
    Sent(Reply),
    /// For a server, whose connection may drop before the answer (see [`Hosts::across`]).
    Across { asked: Asked, sent: Option<Sent> },
}

/// A request to a server, kept to be asked again.
#[derive(Debug)]
struct Asked {
    id: String,
    key: String,
    method: String,
    params: Value,
}

/// It was sent to this run of the server, on this connection.
#[derive(Debug)]
struct Sent {
    remote: Arc<Remote>,
    instance: String,
    answer: Reply,
}

impl HostAnswer {
    /// Waits as long as [`Hosts::call`] does.
    pub fn wait(self) -> Res<Value> {
        self.hosts.answer(self.host, self.to, CALL_TIMEOUT)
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
            down: Mutex::default(),
            hello_timeout: Mutex::new(crate::client::HELLO_TIMEOUT),
            ask: Mutex::default(),
            nudged: Default::default(),
            forwards: Mutex::default(),
        })
    }

    /// How to ask the user for what signing in to a server needs. Without it nobody is asked.
    pub fn set_ask(&self, ask: AskUser) {
        *lock(&self.ask) = Some(ask);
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
        let conns = lock(&self.conns);
        let mut list: Vec<_> = conns.values().map(|c| (c.generation, c.entry.clone(), c.status.clone())).collect();
        list.sort_by_key(|(generation, ..)| *generation);
        list.into_iter().map(|(_, entry, status)| (entry, status)).collect()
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
        self.start_retries_over(&entry);
        self.connect_again(entry, How { attended: true, replace: false });
    }

    /// The same when Duolo starts, without the user asking for it: no dialogs, and a server that can't be reached is
    /// tried again by itself.
    pub fn connect_quietly(self: &Arc<Self>, entry: HostEntry) {
        self.start_retries_over(&entry);
        self.connect_again(entry, How::default());
    }

    /// A server that can't be reached is tried again from the first connection on, whoever asked for it; another host
    /// only once it was connected.
    fn start_retries_over(&self, entry: &HostEntry) {
        let mut retries = lock(&self.retries);
        match entry.launch {
            Launch::Ssh { .. } => retries.insert(entry.id.clone(), 0),
            _ => retries.remove(&entry.id),
        };
    }

    /// Connects a server whose daemon is of an older build, replacing that: its agents are interrupted and resume.
    pub fn update(self: &Arc<Self>, entry: HostEntry) {
        self.start_retries_over(&entry);
        self.connect_again(entry, How { attended: true, replace: true });
    }

    /// The network may be back (the computer woke, or found one): hosts waiting to be tried again are tried now.
    pub fn try_now(&self) {
        *lock(&self.nudged.0) += 1;
        self.nudged.1.notify_all();
    }

    fn connect_again(self: &Arc<Self>, entry: HostEntry, how: How) {
        self.stop(&entry.id, Duration::from_secs(5), true);
        let generation = {
            let mut next = lock(&self.generation);
            *next += 1;
            *next
        };
        let id = entry.id.clone();
        let cancel = Cancel::default();
        lock(&self.conns).insert(
            id.clone(),
            Conn {
                entry: entry.clone(),
                status: Status::Connecting,
                generation,
                remote: None,
                process: None,
                cancel: cancel.clone(),
                again: false,
                instance: String::new(),
                run: None,
            },
        );
        (self.on_event)(Event::Status { host: id.clone(), status: Status::Connecting });
        let hosts = self.clone();
        let reconnecting = lock(&self.retries).contains_key(&id);
        thread::spawn(move || {
            let attempt = |fresh_log| match hosts.start(&entry, generation, how, &cancel, fresh_log) {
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
            let retry = matches!(&status, Status::Failed { error } if worth_retrying(error));
            let connected = matches!(status, Status::Connected { .. });
            // The reason first: ending the process closes the connection, which must not be reported instead.
            if hosts.set_status(&id, generation, status) && connected {
                lock(&hosts.retries).remove(&id);
                // Gone between its answer and now, when nobody took that for the end of a connection.
                let remote =
                    lock(&hosts.conns).get(&id).filter(|c| c.generation == generation).map(|c| c.remote.clone());
                if remote.is_some_and(|remote| remote.is_none_or(|remote| remote.is_closed())) {
                    hosts.closed(&id, generation);
                }
            }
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
    fn start(
        self: &Arc<Self>,
        entry: &HostEntry,
        generation: u64,
        how: How,
        cancel: &Cancel,
        fresh_log: bool,
    ) -> Res<Status> {
        let mut run = None;
        let mut cmd = match &entry.launch {
            Launch::Ssh { target, mode } => {
                let (process, started) = self.start_ssh(entry, generation, target, *mode, how, cancel, fresh_log)?;
                return self.serve(entry, generation, process, None, started.input, started.output);
            }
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
        };
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(self.log_file(&entry.id, fresh_log));
        let (mut child, tree) = duolo_core::process::spawn_tree(&mut cmd)?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(Error::internal("no pipes to the host".into()));
        };
        self.serve(entry, generation, Process::Child(child, tree), run, input, BufReader::new(output))
    }

    /// Signs in to a server and starts its `duolo serve --attach`, installing this build first when it isn't there.
    #[allow(clippy::too_many_arguments)]
    fn start_ssh(
        self: &Arc<Self>,
        entry: &HostEntry,
        generation: u64,
        target: &str,
        mode: duolo_ssh::Mode,
        how: How,
        cancel: &Cancel,
        fresh_log: bool,
    ) -> Res<(Process, ssh::Started)> {
        drop(self.log_file(&entry.id, fresh_log));
        let asking = lock(&self.ask).clone().filter(|_| how.attended);
        let build = crate::rpc::build();
        let request = duolo_ssh::Request {
            target: Target::parse(target)?,
            name: entry.name.clone(),
            mode,
            config: std::env::var_os(SSH_CONFIG).map(std::path::PathBuf::from),
            command: ssh::command(build, how.replace),
            ask: match asking {
                Some(ask) => Arc::new(Asker { ask, entry: entry.clone(), cancel: cancel.clone() }),
                None => Arc::new(duolo_ssh::Nobody),
            },
            cancel: cancel.clone(),
            log: Some(self.log_path(&entry.id)),
            askpass: std::env::current_exe().ok(),
        };
        let connection = duolo_ssh::connect(&request)?;
        let handle = connection.handle.clone();
        let local = std::env::var_os(LOCAL_ARCHIVE);
        let installing = || {
            self.set_status(&entry.id, generation, Status::Installing);
        };
        let started =
            ssh::start(&entry.name, build, connection, cancel, local.is_some(), installing, |file| match &local {
                Some(path) => Ok(std::fs::read(path)?),
                None => wsl::download_release(&HttpFetch, build, file),
            });
        match started {
            Ok(started) => Ok((Process::Ssh(handle), started)),
            Err(err) => {
                handle.end();
                Err(err)
            }
        }
    }

    /// Speaks the protocol with a host that was started.
    fn serve(
        self: &Arc<Self>,
        entry: &HostEntry,
        generation: u64,
        process: Process,
        run: Option<(String, String)>,
        input: impl std::io::Write + Send + 'static,
        output: impl std::io::BufRead + Send + 'static,
    ) -> Res<Status> {
        let id = entry.id.clone();
        let notify = self.on_event.clone();
        let closed = Arc::downgrade(self);
        let closed_id = id.clone();
        let replaced = closed.clone();
        let remote = Remote::start(
            output,
            input,
            move |method, params| match replaced.upgrade().filter(|_| method == "replaced") {
                Some(hosts) => hosts.replaced(&id, generation),
                None => notify(Event::Notify { host: id.clone(), method: method.to_string(), params }),
            },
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
                    conn.process = Some(process);
                    conn.run = run;
                }
                // Disconnected meanwhile.
                None => {
                    end(process);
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
                    gone_away(&entry.id, entry.name.clone()).into()
                }
                false => err,
            }
        })?;
        let printed = remote.stray_output();
        if !printed.is_empty() {
            eprintln!("hosts: {} printed before serving: {printed:?}", entry.name);
        }
        if !hello.compatible() {
            let (theirs, ours) = (hello.build, crate::rpc::build().to_string());
            return Err(UserError::HostOtherBuild { host: entry.name.clone(), theirs, ours }.into());
        }
        if let Some(conn) = lock(&self.conns).get_mut(&entry.id).filter(|c| c.generation == generation) {
            conn.instance = hello.instance;
        }
        Ok(Status::Connected { os: hello.os, arch: hello.arch })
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
                Some(Conn { process: Some(Process::Child(child, _)), .. }) => child.try_wait().ok().flatten(),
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
        let how = if exited.is_some() { "ended" } else { "silent" };
        duolo_core::errors::failure("hosts.start", "hostNotAnswering", Some(how));
    }

    /// Connects the host again after the next wait, unless it was connected, stopped or removed meanwhile, or its
    /// attempts ran out.
    fn retry(self: &Arc<Self>, id: &str, generation: u64) {
        let wait = {
            let mut retries = lock(&self.retries);
            let attempt = retries.entry(id.to_string()).or_insert(0);
            let waits = lock(&self.retry_after);
            let wait = waits.get(*attempt).or(waits.last().filter(|_| ssh::is_ssh(id))).copied();
            *attempt += 1;
            wait
        };
        let Some(wait) = wait else {
            lock(&self.retries).remove(id);
            return;
        };
        let (hosts, id) = (self.clone(), id.to_string());
        thread::spawn(move || {
            hosts.wait_or_nudge(wait);
            let entry = {
                let conns = lock(&hosts.conns);
                let conn =
                    conns.get(&id).filter(|c| c.generation == generation && matches!(c.status, Status::Failed { .. }));
                conn.map(|c| c.entry.clone())
            };
            // Otherwise it was stopped, or connected anew with tries of its own, which aren't this one's to end.
            if let Some(entry) = entry {
                hosts.connect_again(entry, How::default());
            }
        });
    }

    /// Waits for `wait`, or until something says the network may be back.
    fn wait_or_nudge(&self, wait: Duration) {
        let deadline = Instant::now() + wait;
        let mut nudged = lock(&self.nudged.0);
        let before = *nudged;
        while *nudged == before {
            let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return };
            nudged = self.nudged.1.wait_timeout(nudged, left).unwrap_or_else(|p| p.into_inner()).0;
        }
    }

    /// Another desktop took the server over. Not connected again by itself: the two would take it from each other
    /// forever.
    fn replaced(self: &Arc<Self>, id: &str, generation: u64) {
        let Some(name) = lock(&self.conns).get(id).filter(|c| c.generation == generation).map(|c| c.entry.name.clone())
        else {
            return;
        };
        lock(&self.retries).remove(id);
        self.set_status(id, generation, Status::Failed { error: UserError::HostReplaced { host: name }.into() });
        // Not on the connection's own thread, which this waits for.
        let (hosts, id) = (self.clone(), id.to_string());
        thread::spawn(move || hosts.end_process(&id, generation));
    }

    /// The host's output ended: it exited or its pipe broke. Once connected that is a failure, and it is connected
    /// again in a moment ([`RETRY_AFTER`]); while connecting, `start` reports it (with the more precise reason it may
    /// have).
    fn closed(self: &Arc<Self>, id: &str, generation: u64) {
        let gone = {
            let conns = lock(&self.conns);
            let conn =
                conns.get(id).filter(|c| c.generation == generation && matches!(c.status, Status::Connected { .. }));
            conn.map(|c| (c.entry.name.clone(), c.instance.clone()))
        };
        if let Some((host, instance)) = gone {
            if ssh::is_ssh(id) {
                lock(&self.down).insert(id.to_string(), (Instant::now(), instance));
            }
            self.end_process(id, generation);
            let error = gone_away(id, host).into();
            // Told twice, by the end of its output and by whoever connected it.
            if !self.set_status(id, generation, Status::Failed { error }) {
                return;
            }
            lock(&self.retries).insert(id.to_string(), 0);
            self.retry(id, generation);
        }
    }

    /// Whether the status changed.
    fn set_status(&self, id: &str, generation: u64, status: Status) -> bool {
        {
            let mut conns = lock(&self.conns);
            let Some(conn) = conns.get_mut(id).filter(|c| c.generation == generation) else { return false };
            // A failure found later doesn't undo a stop, nor does an answer from before it a failure.
            let over = match conn.status {
                Status::Stopped => true,
                Status::Failed { .. } => matches!(status, Status::Connected { .. }),
                _ => false,
            };
            if over || conn.status == status {
                return false;
            }
            conn.status = status.clone();
        }
        (self.on_event)(Event::Status { host: id.to_string(), status });
        true
    }

    fn end_process(&self, id: &str, generation: u64) {
        let (process, remote, run) = {
            let mut conns = lock(&self.conns);
            match conns.get_mut(id).filter(|c| c.generation == generation) {
                Some(c) => (c.process.take(), c.remote.take(), c.run.take()),
                None => return,
            }
        };
        // Still printing: it may not have finished stopping (a moment after `shutdown`), or it hangs.
        let open = |remote: &Option<Arc<Remote>>| remote.as_ref().is_some_and(|r| !r.is_closed());
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        while open(&remote) && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let hung = open(&remote);
        if let Some(process) = process {
            end(process);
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
                    duolo_core::errors::failed_std("hosts.end", &err);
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
        let (host, to) = self.ask(id, method, params)?;
        self.answer(host, to, timeout)
    }

    /// The same, returning once the request is on its way (see [`Remote::start_call`]). Not yet for what is typed while
    /// a server is away: that is sent once it is back, by whoever waits for the answer.
    pub fn start_call(self: &Arc<Self>, id: &str, method: &str, params: Value) -> Res<HostAnswer> {
        let (host, to) = self.ask(id, method, params)?;
        Ok(HostAnswer { hosts: self.clone(), host, to })
    }

    fn ask(&self, id: &str, method: &str, params: Value) -> Res<(String, Waiting)> {
        if !(commands::METHODS.contains(&method) || method == "snapshot" || method == "attach") {
            return Err(Error::internal(format!("{method} doesn't run on a remote host")));
        }
        let host = self.entry(id).map_or_else(|| id.to_string(), |entry| entry.name);
        if !ssh::is_ssh(id) {
            return Ok((host, Waiting::Sent(self.connection(id)?.0.start_call(method, params)?)));
        }
        let asked = Asked { id: id.to_string(), key: request_key(), method: method.to_string(), params };
        let away = TYPED.contains(&method) && lock(&self.down).contains_key(id);
        let sent = if away { None } else { Some(self.send(&asked)?) };
        Ok((host, Waiting::Across { asked, sent }))
    }

    fn answer(&self, host: String, to: Waiting, timeout: Duration) -> Res<Value> {
        let answer = match to {
            Waiting::Sent(answer) => answer.wait(timeout),
            Waiting::Across { asked, sent } => self.across(&asked, sent, timeout),
        };
        answer.map_err(|err| match err.code() {
            crate::error::TIMED_OUT => UserError::HostNotResponding { host }.into(),
            _ => err,
        })
    }

    /// The host's connection and which run of the host it is to.
    fn connection(&self, id: &str) -> Res<(Arc<Remote>, String)> {
        let conns = lock(&self.conns);
        let host = conns.get(id).map_or_else(|| id.to_string(), |conn| conn.entry.name.clone());
        let open = conns.get(id).and_then(|conn| Some((conn.remote.clone()?, conn.instance.clone())));
        open.filter(|(remote, _)| !remote.is_closed()).ok_or_else(|| UserError::HostNotConnected { host }.into())
    }

    fn send(&self, asked: &Asked) -> Res<Sent> {
        let (remote, instance) = self.connection(&asked.id)?;
        let answer = remote.start_once(&asked.key, &asked.method, asked.params.clone())?;
        Ok(Sent { remote, instance, answer })
    }

    /// Waits a while for a server whose connection dropped, for what the user goes on typing: some of it lost would
    /// leave the rest meaning something else. Not for another run of the server, where the terminal is another one.
    fn back(&self, id: &str) -> Res<()> {
        let mut waited = false;
        loop {
            let Some((since, instance)) = lock(&self.down).get(id).cloned() else { return Ok(()) };
            let (up, ended, same, host) = match lock(&self.conns).get(id) {
                Some(c) => {
                    let open = c.remote.as_ref().is_some_and(|remote| !remote.is_closed());
                    let up = open && matches!(c.status, Status::Connected { .. });
                    (up, c.left(), c.instance == instance, c.entry.name.clone())
                }
                None => (false, true, false, id.to_string()),
            };
            if up || ended {
                lock(&self.down).remove(id);
                return match waited && !same {
                    true => Err(UserError::HostNotConnected { host }.into()),
                    false => Ok(()),
                };
            }
            if since.elapsed() > ASK_AGAIN_WITHIN {
                return Ok(());
            }
            waited = true;
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The answer of a server whose connection may drop before it: once connected to the same run of it again, it is
    /// asked for the answer, and doesn't run the command twice.
    fn across(&self, asked: &Asked, sent: Option<Sent>, timeout: Duration) -> Res<Value> {
        let until = Instant::now() + timeout;
        let id = asked.id.as_str();
        let Sent { remote, instance, answer } = match sent {
            Some(sent) => sent,
            None => {
                self.back(id)?;
                self.send(asked)?
            }
        };
        let now = || {
            let conns = lock(&self.conns);
            conns.get(id).map(|c| (c.remote.clone(), c.instance.clone(), c.status.clone(), c.left()))
        };
        let mut answer = answer.wait(until.saturating_duration_since(Instant::now()));
        let mut lost = remote.is_closed().then(Instant::now);
        while let (Err(err), Some(since)) = (&answer, lost) {
            if err.code() != "internal" || since.elapsed() > ASK_AGAIN_WITHIN || Instant::now() >= until {
                break;
            }
            thread::sleep(Duration::from_millis(100));
            match now() {
                Some((Some(remote), run, Status::Connected { .. }, _)) if !remote.is_closed() => {
                    if run != instance {
                        break;
                    }
                    let left = until.saturating_duration_since(Instant::now());
                    let again = remote.start_once(&asked.key, &asked.method, asked.params.clone());
                    answer = again.and_then(|answer| answer.wait(left));
                    lost = remote.is_closed().then(Instant::now);
                }
                Some((.., true)) | None => break,
                _ => {}
            }
        }
        match (&answer, lost, self.entry(id)) {
            (Err(err), Some(_), Some(entry)) if err.code() == "internal" => Err(gone_away(id, entry.name).into()),
            _ => answer,
        }
    }

    /// Takes connections to a port of this computer to `port` on the host's `localhost`; the port here, the same one when
    /// it is free. Stays through reconnections, until [`Hosts::end_forward`] or the host is removed.
    pub fn forward(self: &Arc<Self>, id: &str, port: u16) -> Res<u16> {
        let mut forwards = lock(&self.forwards);
        let key = (id.to_string(), port);
        if let Some(forward) = forwards.get(&key) {
            return Ok(forward.port());
        }
        let start = |near: u16| {
            let (hosts, id) = (Arc::downgrade(self), id.to_string());
            Forward::start(near, move |socket| {
                let remote = hosts.upgrade().and_then(|hosts| lock(&hosts.conns).get(&id)?.remote.clone());
                match remote.filter(|r| !r.is_closed()) {
                    Some(remote) => remote.carry(socket, port),
                    None => Err(UserError::HostNotConnected { host: id.clone() }.into()),
                }
            })
        };
        // Below 1024 only an administrator may listen, and another program may have it: also on another loopback address,
        // which this one could be taken next to, and a browser would open that program instead.
        let ours = forwards.values().any(|forward| forward.port() == port);
        let forward = Some(port)
            .filter(|p| *p >= 1024 && !ours && !answers(*p))
            .and_then(|p| start(p).ok())
            .map_or_else(|| start(0), Ok)?;
        let near = forward.port();
        forwards.insert(key, forward);
        Ok(near)
    }

    /// The forwarded ports of a host: the port on it and the one here.
    pub fn forwards(&self, id: &str) -> Vec<(u16, u16)> {
        lock(&self.forwards).iter().filter(|((host, _), _)| host == id).map(|((_, p), f)| (*p, f.port())).collect()
    }

    pub fn end_forward(&self, id: &str, port: u16) {
        let ended = lock(&self.forwards).remove(&(id.to_string(), port));
        drop(ended);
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
    /// connected again by itself. A server over SSH is only disconnected from: its agents go on.
    pub fn disconnect(&self, id: &str, timeout: Duration) {
        lock(&self.retries).remove(id);
        self.stop(id, timeout, false);
    }

    /// Stops every agent on a server, and its daemon.
    pub fn shut_down(&self, id: &str, timeout: Duration) -> Res<()> {
        let (remote, host) = match lock(&self.conns).get(id) {
            Some(conn) => (conn.remote.clone(), conn.entry.name.clone()),
            None => (None, id.to_string()),
        };
        let remote = remote.filter(|r| !r.is_closed()).ok_or(UserError::HostNotConnected { host: host.clone() })?;
        lock(&self.retries).remove(id);
        // It isn't lost: it ends because it was asked to.
        if let Some(conn) = lock(&self.conns).get_mut(id) {
            conn.status = Status::Stopped;
        }
        let ended = remote.shutdown(timeout);
        self.stop(id, timeout, false);
        ended.map_err(|err| match err.code() {
            crate::error::TIMED_OUT => UserError::HostNotResponding { host }.into(),
            _ => err,
        })
    }

    /// `again`: only to connect it anew.
    fn stop(&self, id: &str, timeout: Duration, again: bool) {
        let (remote, generation) = {
            let mut conns = lock(&self.conns);
            let Some(conn) = conns.get_mut(id) else { return };
            if again && ssh::is_ssh(id) && matches!(conn.status, Status::Connected { .. }) {
                lock(&self.down).insert(id.to_string(), (Instant::now(), conn.instance.clone()));
            }
            conn.status = Status::Stopped;
            conn.again = again;
            conn.cancel.cancel();
            // What it runs through may still be starting, where `end_process` doesn't know of it: the cancel ends that.
            (conn.remote.clone(), conn.generation)
        };
        if let Some(remote) = remote.filter(|_| !ssh::is_ssh(id)) {
            let _ = remote.shutdown(timeout);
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

    /// Before the desktop restarts to update: every connected host that ends with the desktop marks the agents running there to resume when
    /// it serves again, as this computer's do (`Engine::prepare_restart`). Asked at once; one that doesn't answer
    /// within `timeout` is left as it is. Returns how many agents were marked.
    pub fn prepare_restart(self: &Arc<Self>, timeout: Duration) -> usize {
        let asks: Vec<_> = self
            .connected()
            .into_iter()
            .filter(|entry| !ssh::is_ssh(&entry.id))
            .map(|entry| {
                let hosts = self.clone();
                thread::spawn(move || match hosts.call_within(&entry.id, "prepare_restart", Value::Null, timeout) {
                    Ok(marked) => marked.as_u64().unwrap_or(0) as usize,
                    Err(err) => {
                        eprintln!("host {}: cannot prepare the restart: {err}", entry.id);
                        duolo_core::errors::failure("hosts.prepare_restart", err.code(), None);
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
        lock(&self.forwards).retain(|(host, _), _| host != id);
    }
}

/// Passes the questions of one connection on to the user.
struct Asker {
    ask: AskUser,
    entry: HostEntry,
    cancel: Cancel,
}

impl Ask for Asker {
    fn ask(&self, question: Question, withdrawn: &Cancel) -> Answer {
        (self.ask)(&self.entry, question, &self.cancel.or(withdrawn))
    }
}

/// A connection that ended by itself: with a WSL distro its agents went too, on a server they go on.
fn gone_away(id: &str, host: String) -> UserError {
    match ssh::is_ssh(id) {
        true => UserError::SshDisconnected { host },
        false => UserError::HostDisconnected { host },
    }
}

fn end(process: Process) {
    match process {
        Process::Child(mut child, tree) => {
            tree.kill(None, Duration::from_secs(1));
            let _ = child.wait();
        }
        Process::Ssh(handle) => handle.end(),
    }
}

/// Whether something on this computer takes connections to `port`.
fn answers(port: u16) -> bool {
    // Refused at once where nothing does, but on Windows, which tries for two seconds.
    let within = Duration::from_millis(200);
    let loopback = [IpAddr::from(Ipv6Addr::LOCALHOST), IpAddr::from(Ipv4Addr::LOCALHOST)];
    loopback.into_iter().any(|ip| TcpStream::connect_timeout(&(ip, port).into(), within).is_ok())
}

/// Commands that carry single key presses, which wait for a server to be back.
const TYPED: [&str; 2] = ["write", "newline"];

/// Unique among this and other desktops' requests.
fn request_key() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("{}-{nanos}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// How long a command whose connection dropped waits for the next one to hear its answer.
const ASK_AGAIN_WITHIN: Duration = Duration::from_secs(60);

/// How long a UI command may take on a host before it is given up on: merges and pull requests can take minutes.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(300);

/// How long a host gets to take the desktop's language.
const LOCALE_TIMEOUT: Duration = Duration::from_secs(10);

/// The desktop's language, as `hello` and `set_locale` pass it.
pub(crate) fn locale_args() -> Value {
    serde_json::json!({ "locale": duolo_core::i18n::locale() })
}

/// The desktop's language and build, as `hello` passes them.
pub(crate) fn hello_args() -> Value {
    serde_json::json!({ "locale": duolo_core::i18n::locale(), "build": crate::rpc::build() })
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
        let (file, aside) = HostsFile::load_or_set_aside(&paths);
        assert_eq!(file, HostsFile::default());
        let aside = aside.expect("kept");
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{\"hosts\": [");
        assert!(!paths.hosts_file().exists());
        // A good file is used as it is.
        HostsFile::default().save(&paths).unwrap();
        assert_eq!(HostsFile::load_or_set_aside(&paths), (HostsFile::default(), None));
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

    /// A server that can't be reached goes on being tried after the user asked for it, also once a try made before that
    /// woke up.
    #[test]
    fn a_server_the_user_reconnected_is_tried_on() {
        let (dir, paths) = paths();
        let config = dir.path().join("config");
        std::fs::write(&config, "").unwrap();
        let tries = Arc::new(Mutex::new(0));
        let seen = tries.clone();
        let hosts = Hosts::new(paths, move |event| {
            if let Event::Status { status: Status::Connecting, .. } = event {
                *lock(&seen) += 1;
            }
        });
        hosts.set_retry_after(vec![Duration::from_millis(300)]);
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let target = format!("nobody@127.0.0.1:{port}");
        let launch = Launch::Ssh { target: target.clone(), mode: duolo_ssh::Mode::Builtin };
        let entry = HostEntry { id: format!("ssh:{target}"), name: "Box".into(), launch };
        let until = |count: usize| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while *lock(&tries) < count {
                assert!(Instant::now() < deadline, "{} tries: {:?}", lock(&tries), hosts.list());
                thread::sleep(Duration::from_millis(10));
            }
        };
        hosts.connect(entry.clone());
        until(2);
        thread::sleep(Duration::from_millis(100));
        hosts.connect(entry.clone());
        let before = *lock(&tries);
        until(before + 4);
        hosts.disconnect(&entry.id, Duration::from_millis(200));
        thread::sleep(Duration::from_millis(700));
        let stopped = *lock(&tries);
        thread::sleep(Duration::from_millis(700));
        assert_eq!(*lock(&tries), stopped, "still tried after disconnecting");
    }

    /// A host that answers `hello` and at once says something that ends the connection, or goes away: it never stays
    /// shown as connected.
    #[cfg(unix)]
    #[test]
    fn a_host_lost_right_after_hello_isnt_connected() {
        let replaced = r#"printf '{"jsonrpc":"2.0","method":"replaced","params":null}\n'; cat > /dev/null"#;
        for (then, code) in [(replaced, "hostReplaced"), ("exit 0", "hostDisconnected")] {
            for _ in 0..15 {
                let (dir, paths) = paths();
                std::fs::write(dir.path().join("started-once"), "").unwrap();
                let mut entry = flaky_host(dir.path());
                if let Launch::Command { args, .. } = &mut entry.launch {
                    args[1] = args[1].replace("cat > /dev/null", then);
                }
                let hosts = Hosts::new(paths, |_| {});
                hosts.set_retry_after(vec![]);
                hosts.connect(entry);
                // Told once its process is ended, which takes a moment; and it stays so.
                until(&hosts, |s| matches!(s, Status::Failed { .. }));
                thread::sleep(Duration::from_millis(100));
                let status = until(&hosts, |_| true);
                assert!(matches!(&status, Status::Failed { error } if error.code() == code), "{code}: {status:?}");
                hosts.disconnect("flaky", Duration::from_millis(50));
            }
        }
    }

    /// Typing in a server that is there already connects it, by the client the user chose for it.
    #[test]
    fn adding_a_server_again_keeps_its_client() {
        use duolo_ssh::Mode;
        let mut file = HostsFile::default();
        let target = Target::parse("me@box").unwrap();
        let mode = |entry: HostEntry| match entry.launch {
            Launch::Ssh { mode, .. } => mode,
            other => panic!("{other:?}"),
        };
        assert_eq!(mode(file.add_ssh(&target, None)), Mode::Auto);
        assert_eq!(mode(file.add_ssh(&target, Some(Mode::System))), Mode::System);
        assert_eq!(mode(file.add_ssh(&target, None)), Mode::System);
        assert_eq!(mode(file.add_ssh(&target, Some(Mode::Auto))), Mode::Auto);
        assert_eq!(file.hosts.len(), 1);
    }

    /// Connecting a server anew (the user pressed Reconnect, or chose another client) isn't leaving it: what was asked
    /// before is still answered, and what is typed meanwhile arrives. Leaving it ends both at once.
    #[cfg(unix)]
    #[test]
    fn reconnecting_by_hand_loses_nothing() {
        let (dir, paths) = paths();
        let at = dir.path().display();
        // Hangs up on the first `snapshot`'s answer, as a merge still running would; answers it to the next connection.
        let script = format!(
            r#"while read -r line; do
id=$(printf %s "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
case "$line" in
*'"method":"hello"'*) r='{{"protocol":{protocol},"build":"{build}","os":"linux","arch":"x86_64","instance":"one"}}';;
*'"method":"snapshot"'*) if [ ! -e '{at}/asked' ]; then touch '{at}/asked'; continue; fi; r='"merged"';;
*'"method":"write"'*) printf %s "$line" | sed 's/.*"data":"\([^"]*\)".*/\1/' >> '{at}/typed'; r=null;;
*) r=null;;
esac
printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$r"
done"#,
            protocol = crate::rpc::PROTOCOL,
            build = crate::rpc::build(),
        );
        let launch =
            Launch::Command { program: "/bin/sh".into(), args: vec!["-c".into(), script], env: BTreeMap::new() };
        let entry = HostEntry { id: "ssh:box".into(), name: "Box".into(), launch };
        let hosts = Hosts::new(paths, |_| {});
        let connected = || {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !matches!(hosts.list().first(), Some((_, Status::Connected { .. }))) {
                assert!(Instant::now() < deadline, "{:?}", hosts.list());
                thread::sleep(Duration::from_millis(20));
            }
        };
        hosts.connect(entry.clone());
        connected();
        let (asking, typing) = (hosts.clone(), hosts.clone());
        let merge = thread::spawn(move || asking.call("ssh:box", "snapshot", Value::Null));
        while !dir.path().join("asked").exists() {
            thread::sleep(Duration::from_millis(10));
        }
        let typed = thread::spawn(move || {
            "abcdefghijklmnopqrstuvwxyz".chars().try_for_each(|key| {
                thread::sleep(Duration::from_millis(30));
                typing.call("ssh:box", "write", serde_json::json!({ "data": key.to_string() })).map(drop)
            })
        });
        thread::sleep(Duration::from_millis(200));
        hosts.connect(entry);
        assert_eq!(merge.join().unwrap().unwrap(), "merged");
        typed.join().unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("typed")).unwrap(), "abcdefghijklmnopqrstuvwxyz");
        // Leaving it is another matter.
        std::fs::remove_file(dir.path().join("asked")).unwrap();
        connected();
        let asking = hosts.clone();
        let lost = thread::spawn(move || asking.call("ssh:box", "snapshot", Value::Null));
        while !dir.path().join("asked").exists() {
            thread::sleep(Duration::from_millis(10));
        }
        let since = Instant::now();
        hosts.disconnect("ssh:box", Duration::from_millis(100));
        assert_eq!(lost.join().unwrap().unwrap_err().code(), "sshDisconnected");
        assert!(since.elapsed() < Duration::from_secs(5));
        let typed = hosts.call("ssh:box", "write", serde_json::json!({ "data": "x" }));
        assert_eq!(typed.unwrap_err().code(), "hostNotConnected");
    }

    /// A port of this computer something listens on already, on any loopback address, isn't taken for a server's.
    #[test]
    fn a_forward_leaves_ports_in_use_alone() {
        let (_dir, paths) = paths();
        let hosts = Hosts::new(paths, |_| {});
        for address in ["[::1]:0", "0.0.0.0:0", "127.0.0.1:0"] {
            let Ok(own) = std::net::TcpListener::bind(address) else { continue };
            let port = own.local_addr().unwrap().port();
            assert_ne!(hosts.forward("ssh:box", port).unwrap(), port, "{address}");
        }
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(hosts.forward("ssh:box", free).unwrap(), free);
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
