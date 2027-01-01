//! What went wrong in Duolo itself, kept as records in `~/.duolo/logs/errors.log` (docs/error-reporting.md): panics in
//! Rust, exceptions in the desktop's UI, commands that failed, crashes the system reported. The same records wait in
//! [`crate::reports`] to be sent to Duolo's developers, where the user lets them.
//!
//! A record holds only what Duolo's own build decided: where in the source, function names, addresses, versions. Never
//! an error's text, which may quote a path, a branch or what the user wrote: that goes to `duolo.log` alone. The
//! exceptions are a panic message that is a literal in the source, and the system's error number in any other.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::panic::PanicHookInfo;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Mutex, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::log::Log;
use crate::reports::{self, Report, Reports};
use crate::{Paths, UserError};

/// The records, a line each: the time in UTC, a space, a [`Record`] as JSON.
pub const FILE: &str = "errors.log";
/// Different errors one run writes down at most. The same one is written once a run, so an error in every frame or
/// every message doesn't push the others out.
const MAX_PER_RUN: usize = 100;
const MAX_FRAMES: usize = 64;
const MAX_NAME: usize = 200;
/// What was done last, kept for each record.
const MAX_ACTIONS: usize = 20;
/// As the server takes them (server/src/reports.ts).
pub const MAX_FACTS: usize = 16;
pub const MAX_FACT: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// [`crate::build`]
    pub version: String,
    pub os: String,
    /// [`crate::system::version`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    pub arch: String,
    pub program: Program,
    /// The commands run before it, latest last: their names in the source, never what they were given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// What it happened with, for finding out why: the agent and its version, how it was started. Words and numbers of
    /// Duolo's own choosing, with stable categories used by reports::identity.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub facts: BTreeMap<String, String>,
    #[serde(flatten)]
    pub error: Error,
}

impl Record {
    /// Of this process, in this build.
    pub fn new(program: Program, error: Error) -> Self {
        Self {
            version: crate::build().into(),
            os: std::env::consts::OS.into(),
            system: crate::system::version().map(Into::into),
            arch: std::env::consts::ARCH.into(),
            program,
            actions: Vec::new(),
            facts: BTreeMap::new(),
            error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Program {
    /// The desktop app.
    App,
    /// The `duolo` command.
    Cli,
    /// `duolo serve`, a remote host.
    Serve,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Error {
    Panic {
        /// `crates/duolo-core/src/errors.rs:12:5`
        at: String,
        /// Only a message that is a literal in the source; of any other, `os error 32` where it tells one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        frames: Vec<Frame>,
    },
    Ui(UiError),
    /// Something Duolo was doing that didn't work out.
    Failure {
        /// What: `command.create_task`, `update.install`.
        name: String,
        /// [`UserError::code`], or `internal`.
        code: String,
        /// For `internal`, the kind of error it came from, such as `io.PermissionDenied`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<String>,
    },
    /// A crash below Rust (a bad memory access, an abort), as the system reported it.
    Native {
        /// `SIGSEGV`, or Windows' exception code.
        exception: String,
        frames: Vec<Frame>,
    },
    /// The app's last run ended without quitting: a crash, a forced quit, a power cut.
    UncleanExit,
}

/// A frame of a Rust stack. Release builds have no names in them: `module` and `offset` find the function and line in
/// the symbol files the release workflow keeps.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Frame {
    /// The program's or library's file name, without its folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// Where in the module the call is, from the module's start in memory: the address itself differs each run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// An exception in the desktop's UI, as `app/src/lib/errorReport.ts` takes it apart.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UiError {
    pub source: UiSource,
    /// The exception's class, such as `TypeError`.
    pub name: String,
    pub frames: Vec<UiFrame>,
    /// The React components it was thrown in, innermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<UiFrame>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiSource {
    /// Nothing caught it.
    Uncaught,
    /// A promise nobody handled.
    Unhandled,
    /// While rendering the window.
    Window,
    /// While rendering one task's page.
    Pane,
    /// While rendering a built-in plugin's part of the window.
    Plugin,
}

/// A place in the built UI; its source maps give the source.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UiFrame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The script's file name, without its folder.
    pub file: String,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug)]
struct Recorder {
    program: Program,
    log: Log,
    reports: Reports,
    /// One log line per distinct error. Frequent repeats share a single delta until the writer wakes up.
    seen: Mutex<HashMap<u64, Seen>>,
}

#[derive(Debug)]
struct Seen {
    priority: u8,
    pending: Option<Delta>,
}

#[derive(Debug)]
struct Delta {
    report: Report,
    era: u32,
}

impl Delta {
    fn save(self, recorder: &Recorder) {
        let _saving = SAVING.lock().unwrap_or_else(|e| e.into_inner());
        if self.era == ERA.load(Ordering::SeqCst) {
            recorder.reports.put(self.report);
        }
    }
}

impl Recorder {
    fn new(paths: &Paths, program: Program) -> Self {
        Self { program, log: Log::new(&paths.logs(), FILE), reports: Reports::new(paths), seen: Mutex::default() }
    }

    fn record(&self, error: Error, facts: BTreeMap<String, String>) {
        let record = Record { facts, ..Record::new(self.program, error) };
        let id = reports::identity(&record);
        let priority = reports::priority(&record.error);
        let queue = QUEUE.get().filter(|_| matches!(record.error, Error::Failure { .. } | Error::Ui(_)));
        let era = ERA.load(Ordering::SeqCst);
        let mut displaced = None;
        let mut seen = match self.seen.try_lock() {
            Ok(seen) => seen,
            Err(TryLockError::Poisoned(seen)) => seen.into_inner(),
            Err(TryLockError::WouldBlock) if matches!(record.error, Error::Panic { .. }) => {
                // A panic may be on the very thread that holds this lock.
                self.keep(&record, 1, true, era);
                return;
            }
            Err(TryLockError::WouldBlock) => self.seen.lock().unwrap_or_else(|e| e.into_inner()),
        };
        if seen.len() >= MAX_PER_RUN && !seen.contains_key(&id) {
            let Some((&victim, _)) =
                seen.iter().filter(|(_, entry)| entry.priority < priority).min_by_key(|(_, entry)| entry.priority)
            else {
                return;
            };
            displaced = seen.remove(&victim).and_then(|entry| entry.pending);
        }
        let first = !seen.contains_key(&id);
        let entry = seen.entry(id).or_insert(Seen { priority, pending: None });
        if let Some(queue) = queue.filter(|_| !first) {
            let day = reports::today();
            if let Some(delta) = &mut entry.pending {
                if delta.era == era && delta.report.day == day {
                    delta.report.count = delta.report.count.saturating_add(1);
                    return;
                }
                displaced = entry.pending.take();
            }
            let report = Report { day, count: 1, record: Record { actions: actions(), ..record } };
            entry.pending = Some(Delta { report, era });
            drop(seen);
            if let Some(delta) = displaced {
                let _ = queue.send(Job::Save(Box::new(delta)));
            }
            let _ = queue.send(Job::Wake);
            return;
        }
        drop(seen);
        if let Some(delta) = displaced {
            if let Some(queue) = QUEUE.get() {
                let _ = queue.send(Job::Save(Box::new(delta)));
            }
        }
        self.keep(&Record { actions: actions(), ..record }, 1, first, era);
    }

    fn flush(&self) {
        let pending: Vec<_> = self
            .seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values_mut()
            .filter_map(|entry| entry.pending.take())
            .collect();
        for delta in pending {
            delta.save(self);
        }
    }

    fn keep(&self, record: &Record, count: u32, log: bool, era: u32) {
        // A panic may end the process at once. Command failures can wait for the writer.
        if let Some(queue) = QUEUE.get().filter(|_| matches!(record.error, Error::Failure { .. })) {
            let report = Report { day: reports::today(), count, record: record.clone() };
            let delta = Box::new(Delta { report, era });
            if queue.send(Job::First(delta)).is_ok() {
                return;
            }
        }
        self.write(record, log);
        self.reports.add(record, count);
    }

    fn write(&self, record: &Record, log: bool) {
        if let Some(line) = log.then(|| serde_json::to_string(record).ok()).flatten() {
            self.log.write(&line);
        }
    }
}

static RECORDER: OnceLock<Recorder> = OnceLock::new();
static QUEUE: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
/// Goes up when what waits to be sent is forgotten: reports from before are no longer to be saved.
static ERA: AtomicU32 = AtomicU32::new(0);
/// Held while the thread saves a report. Never taken where errors are recorded, which must not wait.
static SAVING: Mutex<()> = Mutex::new(());
static ACTIONS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Records this process's errors from now on. Panics still print to stderr as before. Only the first call counts.
pub fn install(paths: &Paths, program: Program) {
    // Now, so that the panic hook finds it read.
    crate::system::version();
    if RECORDER.set(Recorder::new(paths, program)).is_err() {
        return;
    }
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        print(info);
        record(panic_error(info));
    }));
}

/// Whose errors this process records, once [`install`] told.
pub fn program() -> Option<Program> {
    RECORDER.get().map(|recorder| recorder.program)
}

enum Job {
    First(Box<Delta>),
    Save(Box<Delta>),
    Wake,
    /// Everything before it is saved.
    Settled(mpsc::Sender<()>),
}

/// From now on failures are logged and saved for sending on a thread of their own: many are told with the engine's lock
/// held, and both use the disk. For a program that keeps running; it calls [`settle`] before it ends.
pub fn write_behind() {
    let Some(recorder) = RECORDER.get() else { return };
    let (queue, jobs) = mpsc::channel();
    let work = move || {
        let mut deadline: Option<Instant> = None;
        loop {
            // No polling while idle and no unbounded delay during a stream of failures.
            let job = match deadline {
                None => jobs.recv().ok(),
                Some(at) if Instant::now() >= at => None,
                Some(at) => jobs.recv_timeout(at.saturating_duration_since(Instant::now())).ok(),
            };
            match job {
                Some(Job::First(delta)) => {
                    recorder.write(&delta.report.record, true);
                    delta.save(recorder);
                }
                Some(Job::Save(delta)) => delta.save(recorder),
                Some(Job::Wake) => {
                    deadline.get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
                }
                Some(Job::Settled(done)) => {
                    recorder.flush();
                    deadline = None;
                    let _ = done.send(());
                }
                None if deadline.take().is_some() => recorder.flush(),
                None => break,
            }
        }
    };
    if std::thread::Builder::new().name("errors".into()).spawn(work).is_ok() {
        let _ = QUEUE.set(queue);
    }
}

/// Waits a moment for what [`write_behind`] has left to save.
pub fn settle() {
    let (done, settled) = mpsc::channel();
    if QUEUE.get().is_some_and(|queue| queue.send(Job::Settled(done)).is_ok()) {
        let _ = settled.recv_timeout(Duration::from_secs(2));
    }
}

/// Forgets what waits to be sent, also what [`write_behind`] has yet to save.
pub fn forget(reports: &Reports) {
    let _saving = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    ERA.fetch_add(1, Ordering::SeqCst);
    reports.clear();
}

/// Nothing happens before [`install`].
fn record(error: Error) {
    record_with(error, BTreeMap::new());
}

fn record_with(error: Error, facts: BTreeMap<String, String>) {
    if let Some(recorder) = RECORDER.get() {
        recorder.record(error, facts);
    }
}

/// Records an exception in the UI.
pub fn ui(error: UiError) {
    record(Error::Ui(bounded(error)));
}

/// A browser can supply its own JSON, so retain only recognized classes and positions in built scripts.
/// Function names and exception text are not needed to look up the source maps.
pub fn web_ui(mut error: UiError) {
    if !matches!(
        error.name.as_str(),
        "TypeError" | "RangeError" | "ReferenceError" | "SyntaxError" | "URIError" | "AggregateError" | "DOMException"
    ) {
        error.name = "Error".into();
    }
    for frames in [&mut error.frames, &mut error.components] {
        frames.retain_mut(|frame| {
            frame.name = None;
            frame.file.ends_with(".js")
                && frame.file.len() <= MAX_NAME
                && frame.file.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        });
    }
    record_with(Error::Ui(bounded(error)), BTreeMap::from([("host".into(), "web".into())]));
}

/// Something an error happened with ([`Record::facts`]): its name, and a word or number.
pub type Fact = (&'static str, String);

/// A location in Duolo source, with no build directory, user path or third-party module name.
#[track_caller]
pub fn site() -> Option<String> {
    let location = std::panic::Location::caller();
    let file = source_path(location.file());
    let (root, rest) = file.split_once('/')?;
    if !matches!(root, "crates" | "plugins") {
        return None;
    }
    let (package, source) = rest.split_once("/src/")?;
    let module = source.strip_suffix(".rs")?.replace('/', ".");
    let at = format!("{package}.{module}:{}", location.line());
    is_fact(&at).then_some(at)
}

/// Records that `name` (as the source calls it) failed with `err`, of which only the kind is kept.
#[track_caller]
pub fn failed(name: &str, err: &anyhow::Error) {
    failed_with(name, err, Vec::new());
}

/// As [`failed`], with what it happened with.
#[track_caller]
pub fn failed_with(name: &str, err: &anyhow::Error, mut facts: Vec<Fact>) {
    let user = err.chain().find_map(|e| e.downcast_ref::<UserError>());
    let os_error = err.chain().find_map(|e| innermost(e.downcast_ref()?).raw_os_error());
    facts.extend(os_error.map(|code| ("os_error", code.to_string())));
    failure_with(name, user.map_or("internal", |e| e.code()), cause(err).as_deref(), facts);
}

/// [`failed`] for an error that is no `anyhow` one.
#[track_caller]
pub fn failed_std(name: &str, err: &(dyn std::error::Error + 'static)) {
    let io = io_error(err);
    let cause = io.map(|io| format!("io.{:?}", io.kind()));
    let os_error = io.and_then(|io| io.raw_os_error()).map(|code| ("os_error", code.to_string()));
    failure_with(name, "internal", cause.as_deref(), os_error.into_iter().collect());
}

/// As [`failed`], with the kind already told.
#[track_caller]
pub fn failure(name: &str, code: &str, cause: Option<&str>) {
    failure_with(name, code, cause, Vec::new());
}

/// As [`failure`], with what it happened with. A fact that isn't a word or number is left out.
#[track_caller]
pub fn failure_with(name: &str, code: &str, cause: Option<&str>, mut facts: Vec<Fact>) {
    if code == "internal" && !facts.iter().any(|(name, _)| *name == "site") && !name.starts_with("command.") {
        facts.extend(site().map(|at| ("site", at)));
    }
    if is_name(name) && is_name(code) {
        let cause = cause.filter(|cause| is_name(cause)).map(Into::into);
        let facts = facts.into_iter().filter(|(name, value)| is_name(name) && is_fact(value)).take(MAX_FACTS);
        let facts = facts.map(|(name, value)| (name.to_string(), value)).collect();
        record_with(Error::Failure { name: name.into(), code: code.into(), cause }, facts);
    }
}

/// What a program's last words may say, and the word an error record has for it. The first that fits counts. One with
/// capitals is a name: found as it is written and whole, so `EACCES` isn't in `checkFileAccess`.
const REASONS: &[(&str, &str)] = &[
    ("file is not a database", "database_broken"),
    ("database disk image is malformed", "database_broken"),
    ("database is locked", "database_locked"),
    ("configuration is invalid", "config_invalid"),
    ("config file at", "config_invalid"),
    ("invalid config", "config_invalid"),
    ("ERR_DLOPEN_FAILED", "library_broken"),
    ("cannot find module", "module_missing"),
    ("ERR_MODULE_NOT_FOUND", "module_missing"),
    ("unsupported engine", "runtime_unsupported"),
    ("SyntaxError", "syntax_error"),
    ("heap out of memory", "out_of_memory"),
    ("ENOSPC", "disk_full"),
    ("no space left on device", "disk_full"),
    ("EACCES", "permission_denied"),
    ("EPERM", "permission_denied"),
    ("permission denied", "permission_denied"),
    ("EADDRINUSE", "port_in_use"),
    ("command not found", "command_missing"),
    ("unknown option", "bad_argument"),
    ("unknown argument", "bad_argument"),
    ("unexpected argument", "bad_argument"),
    ("ENOENT", "file_missing"),
    ("no such file or directory", "file_missing"),
    ("TypeError", "type_error"),
    ("ReferenceError", "reference_error"),
];

/// Facts told by what a program said as it failed: a word of [`REASONS`], and the version of Node, which ends what it
/// says of an exception with it. Nothing of the text itself is kept.
pub fn said_facts(said: &str) -> Vec<Fact> {
    let said = &crate::text::strip_ansi(said);
    let lower = said.to_lowercase();
    let reason = REASONS
        .iter()
        .find(|(words, _)| match words.contains(char::is_uppercase) {
            true => said.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|word| word == *words),
            false => lower.contains(words),
        })
        .map(|(_, reason)| reason.to_string());
    let node = said.lines().rev().find_map(|line| {
        let version = line.trim().strip_prefix("Node.js v")?;
        let number = version.split('.').count() == 3 && version.chars().all(|c| c.is_ascii_digit() || c == '.');
        number.then(|| version.to_string())
    });
    [("reason", reason), ("node_version", node)].into_iter().filter_map(|(name, value)| Some((name, value?))).collect()
}

/// Records a crash of an earlier run that the system reported (`duolo-app/src/crashes.rs`), in the version that ran.
pub fn native(version: Option<String>, exception: &str, mut frames: Vec<Frame>) {
    frames.truncate(MAX_FRAMES);
    for frame in &mut frames {
        frame.module = frame.module.as_deref().map(file_name);
        frame.name = frame.name.as_deref().map(short);
    }
    earlier(version, Error::Native { exception: short(exception), frames });
}

pub fn unclean_exit() {
    earlier(None, Error::UncleanExit);
}

/// Records what ended the last run: nothing done in this one led to it.
fn earlier(version: Option<String>, error: Error) {
    if let Some(recorder) = RECORDER.get() {
        let record = Record::new(recorder.program, error);
        let version = version.unwrap_or_else(|| record.version.clone());
        recorder.keep(&Record { version, ..record }, 1, true, ERA.load(Ordering::SeqCst));
    }
}

/// Git's commands as Duolo runs them, the only words of a failed one that are kept: the rest names files and branches.
const GIT: [&str; 42] = [
    "add",
    "apply",
    "branch",
    "cat-file",
    "check-ignore",
    "check-ref-format",
    "checkout",
    "clone",
    "commit",
    "commit-tree",
    "config",
    "diff",
    "diff-files",
    "diff-tree",
    "fetch",
    "for-each-ref",
    "gc",
    "init",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge",
    "merge-base",
    "merge-tree",
    "mv",
    "push",
    "read-tree",
    "rebase",
    "remote",
    "restore",
    "rev-list",
    "rev-parse",
    "show",
    "stash",
    "status",
    "symbolic-ref",
    "update-index",
    "update-ref",
    "var",
    "worktree",
    "write-tree",
];

/// The git command of `args`: the first word after git's own options. Any later one may be the user's.
fn git_command(args: &str) -> &'static str {
    let mut words = args.split_whitespace();
    while let Some(word) = words.next() {
        match word {
            "-c" | "-C" => drop(words.next()),
            option if option.starts_with('-') => {}
            _ => return GIT.iter().find(|known| **known == word).copied().unwrap_or("other"),
        }
    }
    "other"
}

/// The I/O error `err` comes from.
pub fn io_error<'a>(err: &'a (dyn std::error::Error + 'static)) -> Option<&'a std::io::Error> {
    std::iter::successors(Some(err), |e| e.source()).find_map(|e| e.downcast_ref()).map(innermost)
}

/// What an `Other` was put around: a failed TLS handshake comes as one around the reset connection. Its `source`
/// skips that error and goes on with the source of it.
fn innermost(io: &std::io::Error) -> &std::io::Error {
    let inner = io.get_ref().filter(|_| io.kind() == std::io::ErrorKind::Other);
    inner.and_then(|inner| io_error(inner)).unwrap_or(io)
}

/// The kind of error at the bottom of `err`, without its text.
pub fn cause(err: &anyhow::Error) -> Option<String> {
    err.chain().find_map(|e| {
        if let Some(UserError::GitFailed { command, .. }) = e.downcast_ref::<UserError>() {
            return Some(format!("git.{}", git_command(command)));
        }
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            return Some(format!("io.{:?}", innermost(io).kind()));
        }
        if let Some(json) = e.downcast_ref::<serde_json::Error>() {
            return Some(format!("json.{:?}", json.classify()));
        }
        e.is::<toml::de::Error>().then(|| "toml".into())
    })
}

/// Notes what the app is doing, for the records of errors that follow: a command's name in the source.
pub fn action(name: &str) {
    if let Ok(mut actions) = ACTIONS.try_lock() {
        if !is_name(name) || actions.back().is_some_and(|last| last == name) {
            return;
        }
        if actions.len() == MAX_ACTIONS {
            actions.pop_front();
        }
        actions.push_back(name.into());
    }
}

fn actions() -> Vec<String> {
    ACTIONS.try_lock().map(|actions| actions.iter().cloned().collect()).unwrap_or_default()
}

/// A name as source code spells one, which no path or sentence is. The server takes nothing else.
fn is_name(text: &str) -> bool {
    text.len() <= 80
        && text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
}

/// A word or number: no spaces and no slashes, so no sentence and no path.
fn is_fact(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_FACT && text.chars().all(|c| c.is_ascii_alphanumeric() || "_.:+-".contains(c))
}

fn panic_error(info: &PanicHookInfo<'_>) -> Error {
    let at = info
        .location()
        .map_or_else(String::new, |at| format!("{}:{}:{}", source_path(at.file()), at.line(), at.column()));
    // A message put together at run time is a `String` and may hold anything; `&'static str` was in the source.
    let payload = info.payload();
    let message = match payload.downcast_ref::<&'static str>() {
        Some(text) => Some(short(text)),
        None => payload.downcast_ref::<String>().and_then(|text| os_error(text)),
    };
    Error::Panic { at, message, frames: frames() }
}

/// The system's error number in a panic's message, as an [`std::io::Error`] prints it: `… (os error 32)`, or
/// `Os { code: 32, …` from an `unwrap`. The number alone, as the text around it may hold anything.
fn os_error(text: &str) -> Option<String> {
    ["(os error ", "Os { code: "].iter().find_map(|before| {
        let (_, rest) = text.rsplit_once(before)?;
        let end = rest.find([')', ',']).unwrap_or(rest.len());
        rest[..end].parse::<i32>().ok().map(|code| format!("os error {code}"))
    })
}

/// A source file's path without the folders of the computer that built it: from `crates/` or `plugins/` for Duolo's
/// own, from the package's folder for a dependency.
fn source_path(file: &str) -> String {
    let file = file.replace('\\', "/");
    if let Some((_, rest)) = file.split_once("/registry/src/") {
        return rest.split_once('/').map_or(rest, |(_index, path)| path).into();
    }
    for own in ["crates/", "plugins/"] {
        if file.starts_with(own) {
            return file;
        }
        if let Some(at) = file.rfind(&format!("/{own}")) {
            return file[at + 1..].into();
        }
    }
    // The standard library is `/rustc/<commit>/library/…`; anything else keeps only its name.
    match file.find("/library/") {
        Some(at) if file.starts_with("/rustc/") => file[at + 1..].into(),
        _ => file.rsplit('/').next().unwrap_or_default().into(),
    }
}

fn frames() -> Vec<Frame> {
    let mut frames = Vec::new();
    backtrace::trace(|frame| {
        let mut name = None;
        backtrace::resolve_frame(frame, |symbol| {
            // The outermost of the functions inlined here: the one this address is in.
            name = symbol.name().map(|n| short(&format!("{n:#}"))).or(name.take());
        });
        let (module, base) = module_of(frame).unzip();
        // A frame has the address its call returns to. One before is in the call itself; the address after a call that
        // never returns, as to a panic, may be in the next function.
        let offset = base.and_then(|base| (frame.ip() as usize).checked_sub(base + 1)).map(|offset| offset as u64);
        frames.push(Frame { module, offset, name });
        frames.len() < MAX_FRAMES
    });
    frames
}

/// The file name and start in memory of the program or library a frame is in.
#[cfg(unix)]
#[allow(unsafe_code)]
fn module_of(frame: &backtrace::Frame) -> Option<(String, usize)> {
    // SAFETY: dladdr only looks the address up and fills in `info`, which is plain data; the name it points to
    // belongs to a loaded module.
    let (path, base) = unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(frame.ip().cast_const(), &mut info) == 0 || info.dli_fname.is_null() {
            return None;
        }
        (std::ffi::CStr::from_ptr(info.dli_fname).to_string_lossy().into_owned(), info.dli_fbase as usize)
    };
    Some((file_name(&path), base))
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn module_of(frame: &backtrace::Frame) -> Option<(String, usize)> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    let base = frame.module_base_address()? as usize;
    let mut path = [0u16; 1024];
    // SAFETY: a module's base address is its handle, and `path` is as long as said.
    let len = unsafe { GetModuleFileNameW(base as _, path.as_mut_ptr(), path.len() as u32) } as usize;
    (len > 0).then(|| (file_name(&String::from_utf16_lossy(&path[..len])), base))
}

fn file_name(path: &str) -> String {
    short(path.rsplit(['/', '\\']).next().unwrap_or_default())
}

fn short(text: &str) -> String {
    text.chars().take(MAX_NAME).collect()
}

fn bounded(mut error: UiError) -> UiError {
    error.name = short(&error.name);
    for frames in [&mut error.frames, &mut error.components] {
        frames.truncate(MAX_FRAMES);
        for frame in frames {
            frame.name = frame.name.as_deref().map(short);
            frame.file = file_name(&frame.file);
        }
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(paths: &Paths) -> Vec<Record> {
        let text = std::fs::read_to_string(paths.logs().join(FILE)).unwrap_or_default();
        text.lines().map(|line| serde_json::from_str(line.split_once(' ').unwrap().1).unwrap()).collect()
    }

    fn ui_error(line: u32) -> UiError {
        let frame = UiFrame { name: Some("save".into()), file: "index.js".into(), line, column: 7 };
        UiError { source: UiSource::Uncaught, name: "TypeError".into(), frames: vec![frame], components: vec![] }
    }

    /// One test for the process-wide hook: tests share the process.
    #[test]
    fn records_panics_without_what_they_say() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        install(&paths, Program::Cli);
        let secret = "/home/someone/secret-project";
        let _ = std::panic::catch_unwind(|| panic!("cannot open {}", std::hint::black_box(secret)));
        let _ = std::panic::catch_unwind(|| panic!("a literal"));

        let own = |record: &Record| match &record.error {
            Error::Panic { at, message, frames } if at.starts_with("crates/duolo-core/src/errors.rs:") => {
                Some((message.clone(), frames.clone()))
            }
            _ => None,
        };
        let panics: Vec<_> = read(&paths).iter().filter_map(own).collect();
        assert_eq!(panics.iter().map(|p| p.0.as_deref()).collect::<Vec<_>>(), [None, Some("a literal")]);
        let frames = &panics[0].1;
        assert!(frames.iter().any(|f| f.name.as_deref().is_some_and(|n| n.contains("records_panics"))), "{frames:?}");
        assert!(frames.iter().any(|f| f.offset.is_some()), "{frames:?}");
        assert!(frames.iter().filter_map(|f| f.module.as_deref()).all(|m| !m.contains(['/', '\\'])));
        let text = std::fs::read_to_string(paths.logs().join(FILE)).unwrap();
        assert!(!text.contains("secret-project"));
    }

    #[test]
    fn a_message_put_together_keeps_the_systems_error_number_only() {
        let io = std::io::Error::from_raw_os_error(32);
        assert_eq!(os_error(&format!("failed printing to stdout: {io}")).as_deref(), Some("os error 32"));
        assert_eq!(os_error(&format!("cannot open /home/someone: {io:?}")).as_deref(), Some("os error 32"));
        for text in ["cannot open /home/someone", "(os error /home/someone)", "(os error ", "Os { code: x, "] {
            assert_eq!(os_error(text), None, "{text}");
        }
    }

    #[test]
    fn a_git_failure_is_named_by_its_command_not_by_the_users_words() {
        assert_eq!(git_command("commit -q -m Show status in the log"), "commit");
        assert_eq!(git_command("-c core.quotepath=off --no-pager diff --stat"), "diff");
        assert_eq!(git_command("my-alias status"), "other");
        assert_eq!(git_command(""), "other");
    }

    #[test]
    fn keeps_what_it_happened_with_and_no_text() {
        for fact in ["codex", "0.180.0", "npm_shim", "2.1.0-beta+1", "255"] {
            assert!(is_fact(fact), "{fact}");
        }
        for text in ["", "C:\\Users\\someone", "/home/someone", "my project", &"x".repeat(41)] {
            assert!(!is_fact(text), "{text}");
        }
        let git = |command: &str| {
            let failed = UserError::GitFailed { command: command.into(), detail: "secret".into() };
            cause(&anyhow::Error::from(failed).context("making the task"))
        };
        assert_eq!(git("worktree add /home/someone/x -b secret").as_deref(), Some("git.worktree"));
        assert_eq!(git("-c core.editor=true rebase secret").as_deref(), Some("git.rebase"));
        assert_eq!(git("secret").as_deref(), Some("git.other"));

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let recorder = Recorder::new(&paths, Program::App);
        let failure = || Error::Failure { name: "agent.start".into(), code: "internal".into(), cause: None };
        let version = |v: &str| BTreeMap::from([("agent_version".to_string(), v.to_string())]);
        recorder.record(failure(), version("1.0.0"));
        recorder.record(failure(), version("2.0.0"));
        let written = read(&paths);
        assert_eq!(written.len(), 1, "the same error");
        assert_eq!(written[0].facts, version("1.0.0"));
    }

    #[test]
    fn tells_why_a_program_failed_without_its_words() {
        let node = "file:///Users/someone/pi/all.js:12\nSyntaxError: Unexpected token 'with'\n\nNode.js v18.19.1\n";
        assert_eq!(said_facts(node), [("reason", "syntax_error".into()), ("node_version", "18.19.1".into())]);
        let config = "\u{1b}[91mError: \u{1b}[0mConfiguration is invalid at /Users/someone/opencode.json";
        assert_eq!(said_facts(config), [("reason", "config_invalid".to_string())]);
        let access = "TypeError: Cannot read properties of undefined\n    at checkFileAccess (/x.js:1:2)";
        assert_eq!(said_facts(access), [("reason", "type_error".to_string())]);
        assert_eq!(said_facts("\u{1b}[91mTypeError\u{1b}[0m: x"), [("reason", "type_error".to_string())]);
        assert_eq!(said_facts("Error: EACCES, open"), [("reason", "permission_denied".to_string())]);
        assert_eq!(said_facts("secret\nNode.js v18 of someone\nNode.js v1.2.secret"), []);
    }

    #[test]
    fn writes_the_same_error_once_and_stops_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let recorder = Recorder::new(&paths, Program::App);
        recorder.record(Error::Ui(ui_error(1)), BTreeMap::new());
        recorder.record(Error::Ui(ui_error(1)), BTreeMap::new());
        assert_eq!(read(&paths).len(), 1);
        for line in 2..500 {
            recorder.record(Error::Ui(ui_error(line)), BTreeMap::new());
        }
        assert_eq!(read(&paths).len(), MAX_PER_RUN);
    }

    #[test]
    fn counts_what_repeats() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let recorder = Recorder::new(&paths, Program::App);
        (0..9).for_each(|_| recorder.record(Error::UncleanExit, BTreeMap::new()));
        assert_eq!(Reports::new(&paths).take().iter().map(|r| r.count).collect::<Vec<_>>(), [9]);
    }

    #[test]
    fn a_failure_keeps_its_kind_only() {
        let io = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let err = anyhow::Error::new(io).context("cannot open /home/someone/secret");
        assert_eq!(cause(&err).as_deref(), Some("io.PermissionDenied"));
        assert_eq!(cause(&anyhow::anyhow!("/home/someone")), None);
        // Put around another, as a failed TLS handshake is.
        let reset = std::io::Error::other(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
        assert_eq!(cause(&anyhow::Error::new(reset)).as_deref(), Some("io.ConnectionReset"));
        assert_eq!(cause(&anyhow::Error::new(std::io::Error::other("secret"))).as_deref(), Some("io.Other"));
        assert!(is_name("command.create_task"));
        for text in ["/home/someone", "two words", "", "1st"] {
            assert!(!is_name(text), "{text}");
        }
    }

    #[test]
    fn source_paths_leave_out_the_folders_of_the_computer_that_built_them() {
        for (file, want) in [
            ("crates/duolo-core/src/log.rs", "crates/duolo-core/src/log.rs"),
            ("/Users/me/duolo/crates/duolo-core/src/log.rs", "crates/duolo-core/src/log.rs"),
            (r"C:\Users\me\duolo\plugins\duolo.naming\src\lib.rs", "plugins/duolo.naming/src/lib.rs"),
            ("/Users/me/.cargo/registry/src/index.crates.io-1949/serde-1.0.1/src/lib.rs", "serde-1.0.1/src/lib.rs"),
            ("/rustc/4a4ef493e/library/core/src/option.rs", "library/core/src/option.rs"),
            ("/Users/me/elsewhere/build.rs", "build.rs"),
        ] {
            assert_eq!(source_path(file), want);
        }
    }

    #[test]
    fn ui_errors_are_cut_to_size() {
        let mut error = ui_error(1);
        error.name = "x".repeat(5000);
        error.frames[0].file = "/Users/me/app/index.js".into();
        error.frames = vec![error.frames[0].clone(); 500];
        let error = bounded(error);
        assert_eq!((error.name.len(), error.frames.len()), (MAX_NAME, MAX_FRAMES));
        assert_eq!(error.frames[0].file, "index.js");
    }
}
