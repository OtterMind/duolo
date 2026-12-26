//! Runs a command on an SSH host and gives its input and output (docs/design/ssh-host.md). There are two ways to:
//!
//! - **built in** ([`builtin`]): a client of our own. It needs no `ssh` program, asks for passwords and codes in
//!   Duolo's own words, and reads the user's keys, `ssh-agent`, `~/.ssh/config` and `known_hosts`.
//! - **the system's** ([`system`]): the user's own `ssh`, for everything the first doesn't do: jump hosts and proxy
//!   commands, security keys, Kerberos, certificates, and whatever else a config asks for.
//!
//! Which one a host takes is worked out from its config ([`choose`]) unless the user picked one. Where the built-in
//! client gets nowhere for a reason of its own, the system's is tried too.

mod ask;
pub mod askpass;
mod builtin;
pub mod choose;
pub mod config;
pub mod known_hosts;
mod system;
mod target;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use duolo_core::UserError;
use serde::{Deserialize, Serialize};

pub use ask::{Answer, Ask, Kind, Nobody, Question};
pub use target::Target;

/// How to connect: the user's choice for a host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// By what the host's config needs.
    #[default]
    Auto,
    Builtin,
    System,
}

/// Which of the two a connection took.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Transport {
    Builtin,
    System,
}

/// Gives up a connection being made, or a question of one.
#[derive(Debug, Clone, Default)]
pub struct Cancel {
    own: Arc<AtomicBool>,
    others: Vec<Arc<AtomicBool>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.own.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        std::iter::once(&self.own).chain(&self.others).any(|flag| flag.load(Ordering::SeqCst))
    }

    /// One that is cancelled when either is.
    pub fn or(&self, other: &Self) -> Self {
        let flags = [self, other].into_iter().flat_map(|c| std::iter::once(&c.own).chain(&c.others));
        Self { own: Arc::default(), others: flags.cloned().collect() }
    }
}

/// How long connecting may take without anything asked of the user: name lookup, the TCP connection and the server's
/// own checks. A server that takes the connection and says nothing would otherwise keep a host connecting for good.
const PATIENCE: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A connection that carries nothing is asked for a sign of life this often, and is gone after this many went
/// unanswered.
const ALIVE_EVERY: Duration = Duration::from_secs(15);
const ALIVE_TRIES: u32 = 3;

/// A connection to make.
#[derive(Clone)]
pub struct Request {
    pub target: Target,
    /// What the user calls the host, for messages.
    pub name: String,
    pub mode: Mode,
    /// Read in place of `~/.ssh/config`, as `ssh -F` does.
    pub config: Option<PathBuf>,
    /// What to run there, given to the user's login shell as `ssh <host> <command>` does.
    pub command: String,
    pub ask: Arc<dyn Ask>,
    pub cancel: Cancel,
    /// Gets what `ssh` and the command say on standard error.
    pub log: Option<PathBuf>,
    /// The program `ssh` runs to ask for a password: this one, with [`askpass::run_if_asked`] first thing.
    pub askpass: Option<PathBuf>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request").field("target", &self.target).field("mode", &self.mode).finish_non_exhaustive()
    }
}

/// A command running on a host.
pub struct Connection {
    /// The command's standard input; dropping it ends the input.
    pub input: Box<dyn Write + Send>,
    /// Its standard output, to the end of the connection.
    pub output: Box<dyn Read + Send>,
    pub handle: Handle,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection").field("handle", &self.handle).finish_non_exhaustive()
    }
}

impl Connection {
    /// One that isn't to any host, for tests of what goes over it; `end` runs when it is ended.
    #[doc(hidden)]
    pub fn stand_in(
        input: impl Write + Send + 'static,
        output: impl Read + Send + 'static,
        end: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let handle = Handle { transport: Transport::Builtin, running: Arc::new(StandIn(end)) };
        Self { input: Box::new(input), output: Box::new(output), handle }
    }
}

struct StandIn<F>(F);

impl<F: Fn() + Send + Sync> Running for StandIn<F> {
    fn end(&self) {
        (self.0)();
    }

    fn failure(&self) -> UserError {
        UserError::SshFailed { host: String::new(), detail: String::new() }
    }

    fn said(&self) -> String {
        String::new()
    }

    fn exit_code(&self) -> Option<u32> {
        None
    }
}

trait Running: Send + Sync {
    fn end(&self);
    /// Why it ended before the command said anything, once the output ended.
    fn failure(&self) -> UserError;
    /// The end of what it said on standard error.
    fn said(&self) -> String;
    /// The command's own exit code, once it ended by itself.
    fn exit_code(&self) -> Option<u32>;
}

/// Ends a connection and tells how it ended.
#[derive(Clone)]
pub struct Handle {
    pub transport: Transport,
    running: Arc<dyn Running>,
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handle").field("transport", &self.transport).finish_non_exhaustive()
    }
}

impl Handle {
    pub fn end(&self) {
        self.running.end();
    }

    /// Why the output ended before the command did anything: with the system's `ssh`, connecting and signing in are
    /// only known to have failed then.
    pub fn failure(&self) -> UserError {
        self.running.failure()
    }

    /// The end of what the command, or `ssh`, said on standard error.
    pub fn said(&self) -> String {
        self.running.said()
    }

    pub fn exit_code(&self) -> Option<u32> {
        self.running.exit_code()
    }
}

/// Runs the request's command on its host. With the system's `ssh` this returns as soon as that is started: read the
/// output to know more, and [`Handle::failure`] when it ends at once.
pub fn connect(request: &Request) -> Result<Connection, UserError> {
    let resolved = config::resolve(&request.target, request.config.as_deref());
    let has_ssh = config::ssh_program().is_some();
    let system = || system::connect(request);
    match request.mode {
        Mode::System => system(),
        Mode::Builtin => builtin::connect(request, &resolved).map_err(|failed| failed.error),
        Mode::Auto => {
            if let (Some(reason), true) = (choose::needs_system(&resolved), has_ssh) {
                note(&request.log, &format!("using the system's ssh: {reason}"));
                return system();
            }
            match builtin::connect(request, &resolved) {
                Ok(connection) => Ok(connection),
                Err(failed) if failed.try_system && has_ssh && !request.cancel.is_cancelled() => {
                    note(&request.log, &format!("trying the system's ssh: {}", failed.error));
                    system()
                }
                Err(failed) => Err(failed.error),
            }
        }
    }
}

/// The system's `ssh` and its arguments to run `command` on the host in a terminal window.
pub fn in_terminal(target: &Target, config: Option<&Path>, command: &str) -> Result<(PathBuf, Vec<String>), UserError> {
    let ssh = config::ssh_program().ok_or_else(|| UserError::SshMissing { host: target.to_string() })?;
    let mut args = ["-t", "-o", system::NO_COMMAND].map(String::from).to_vec();
    args.extend(config::host_args(target, config));
    args.push(command.to_string());
    Ok((ssh, args))
}

/// Adds a line to the host's log.
fn note(log: &Option<PathBuf>, line: &str) {
    if let Some(log) = log {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
            let _ = writeln!(file, "duolo: {line}");
        }
    }
}

/// The end of what a connection said on standard error, also written to its log.
#[derive(Debug, Clone, Default)]
struct Said(Arc<Mutex<Vec<u8>>>);

/// How much of it is kept in memory, for the reason a connection failed.
const SAID_KEPT: usize = 16 * 1024;

impl Said {
    fn add(&self, log: Option<&mut std::fs::File>, bytes: &[u8]) {
        if let Some(log) = log {
            let _ = log.write_all(bytes);
        }
        let mut said = self.0.lock().unwrap_or_else(|p| p.into_inner());
        said.extend_from_slice(bytes);
        let over = said.len().saturating_sub(SAID_KEPT);
        said.drain(..over);
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|p| p.into_inner())).into_owned()
    }
}

fn open_log(log: &Option<PathBuf>) -> Option<std::fs::File> {
    std::fs::OpenOptions::new().create(true).append(true).open(log.as_ref()?).ok()
}
