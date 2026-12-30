//! What went wrong in Duolo itself, kept as records in `~/.duolo/logs/errors.log` (docs/error-reporting.md): panics in
//! Rust, exceptions in the desktop's UI, commands that failed, crashes the system reported. The same records wait in
//! [`crate::reports`] to be sent to Duolo's developers, where the user lets them.
//!
//! A record holds only what Duolo's own build decided: where in the source, function names, addresses, versions. Never
//! an error's text, which may quote a path, a branch or what the user wrote: that goes to `duolo.log` alone. The
//! exceptions are a panic message that is a literal in the source, and the system's error number in any other.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::panic::PanicHookInfo;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Mutex, OnceLock, TryLockError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::log::Log;
use crate::reports::Reports;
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
const MAX_FACTS: usize = 16;
const MAX_FACT: usize = 40;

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
    /// Duolo's own choosing, like the rest; two errors that differ only here are the same error.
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
    /// How often each error happened in this run.
    seen: Mutex<HashMap<u64, u32>>,
}

impl Recorder {
    fn new(paths: &Paths, program: Program) -> Self {
        Self { program, log: Log::new(&paths.logs(), FILE), reports: Reports::new(paths), seen: Mutex::default() }
    }

    fn record(&self, error: Error, facts: BTreeMap<String, String>) {
        let mut hasher = DefaultHasher::new();
        error.hash(&mut hasher);
        let times = {
            // Never waits: a panic hook that did could hang the thread that panicked.
            let mut seen = match self.seen.try_lock() {
                Ok(seen) => seen,
                Err(TryLockError::Poisoned(seen)) => seen.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            if seen.len() >= MAX_PER_RUN && !seen.contains_key(&hasher.finish()) {
                return;
            }
            let times = seen.entry(hasher.finish()).or_default();
            *times = times.saturating_add(1);
            *times
        };
        // Counted on disk the 1st, 2nd, 4th, 8th time and so on, so one in every frame hardly writes.
        if !times.is_power_of_two() {
            return;
        }
        let record = Record { actions: actions(), facts, ..Record::new(self.program, error) };
        self.keep(&record, times - times / 2, times == 1);
    }

    fn keep(&self, record: &Record, count: u32, log: bool) {
        // A panic may end the process at once, so only what Duolo goes on after is left for the thread.
        let later = QUEUE.get().filter(|_| matches!(record.error, Error::Failure { .. }));
        let job = || Job::Keep { record: Box::new(record.clone()), count, log, era: ERA.load(Ordering::SeqCst) };
        if later.is_none_or(|queue| queue.send(job()).is_err()) {
            self.write(record, log);
            self.reports.add(record, count);
        }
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
    Keep {
        record: Box<Record>,
        count: u32,
        log: bool,
        era: u32,
    },
    /// Everything before it is saved.
    Settled(mpsc::Sender<()>),
}

/// From now on failures are logged and saved for sending on a thread of their own: many are told with the engine's lock
/// held, and both use the disk. For a program that keeps running; it calls [`settle`] before it ends.
pub fn write_behind() {
    let Some(recorder) = RECORDER.get() else { return };
    let (queue, jobs) = mpsc::channel();
    let work = move || {
        for job in jobs {
            match job {
                Job::Keep { record, count, log, era } => {
                    recorder.write(&record, log);
                    let _saving = SAVING.lock().unwrap_or_else(|e| e.into_inner());
                    if era == ERA.load(Ordering::SeqCst) {
                        recorder.reports.add(&record, count);
                    }
                }
                Job::Settled(done) => drop(done.send(())),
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

/// Something an error happened with ([`Record::facts`]): its name, and a word or number.
pub type Fact = (&'static str, String);

/// Records that `name` (as the source calls it) failed with `err`, of which only the kind is kept.
pub fn failed(name: &str, err: &anyhow::Error) {
    failed_with(name, err, Vec::new());
}

/// As [`failed`], with what it happened with.
pub fn failed_with(name: &str, err: &anyhow::Error, mut facts: Vec<Fact>) {
    let user = err.chain().find_map(|e| e.downcast_ref::<UserError>());
    let os_error = err.chain().find_map(|e| e.downcast_ref::<std::io::Error>()?.raw_os_error());
    facts.extend(os_error.map(|code| ("os_error", code.to_string())));
    failure_with(name, user.map_or("internal", |e| e.code()), cause(err).as_deref(), facts);
}

/// [`failed`] for an error that is no `anyhow` one.
pub fn failed_std(name: &str, err: &(dyn std::error::Error + 'static)) {
    let io = std::iter::successors(Some(err), |e| e.source()).find_map(|e| e.downcast_ref::<std::io::Error>());
    let cause = io.map(|io| format!("io.{:?}", io.kind()));
    let os_error = io.and_then(|io| io.raw_os_error()).map(|code| ("os_error", code.to_string()));
    failure_with(name, "internal", cause.as_deref(), os_error.into_iter().collect());
}

/// As [`failed`], with the kind already told.
pub fn failure(name: &str, code: &str, cause: Option<&str>) {
    failure_with(name, code, cause, Vec::new());
}

/// As [`failure`], with what it happened with. A fact that isn't a word or number is left out.
pub fn failure_with(name: &str, code: &str, cause: Option<&str>, facts: Vec<Fact>) {
    if is_name(name) && is_name(code) {
        let cause = cause.filter(|cause| is_name(cause)).map(Into::into);
        let facts = facts.into_iter().filter(|(name, value)| is_name(name) && is_fact(value)).take(MAX_FACTS);
        let facts = facts.map(|(name, value)| (name.to_string(), value)).collect();
        record_with(Error::Failure { name: name.into(), code: code.into(), cause }, facts);
    }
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
        recorder.keep(&Record { version, ..record }, 1, true);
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

/// The kind of error at the bottom of `err`, without its text.
pub fn cause(err: &anyhow::Error) -> Option<String> {
    err.chain().find_map(|e| {
        if let Some(UserError::GitFailed { command, .. }) = e.downcast_ref::<UserError>() {
            return Some(format!("git.{}", git_command(command)));
        }
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            return Some(format!("io.{:?}", io.kind()));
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
        assert_eq!(Reports::new(&paths).take().iter().map(|r| r.count).collect::<Vec<_>>(), [8]);
    }

    #[test]
    fn a_failure_keeps_its_kind_only() {
        let io = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let err = anyhow::Error::new(io).context("cannot open /home/someone/secret");
        assert_eq!(cause(&err).as_deref(), Some("io.PermissionDenied"));
        assert_eq!(cause(&anyhow::anyhow!("/home/someone")), None);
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
