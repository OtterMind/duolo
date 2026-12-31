//! 读 Agent 自己写的会话记录，变成结构化的对话和工具调用（手机上看的是这些，而不是终端画面）。
//!
//! 每种格式实现 [`Format`]，插件的声明按名字引用。只读文件末尾新写的部分；
//! 只要 Agent 这次启动之后的记录（恢复会话时不重复以前的内容）。

mod antigravity;
mod claude;
mod codex;
mod copilot;
mod dsh;
mod gemini;
mod grok;
mod history;
mod kimi;
mod listing;
mod muse;
mod opencode;
mod pi;
mod qwen;

pub use history::HistoricalSession;
pub(crate) use history::{
    file_history, file_history_all, file_history_many, has_file_session, indexed_history, indexed_history_all,
    session_database_all, session_database_one,
};
pub(crate) use listing::{list_history, list_history_all};

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// 会话记录里的一条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    User(String),
    Agent(String),
    Tool { tool: String, target: String },
}

/// 会话现在的上下文有多大（最近一次请求的用量）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    pub tokens: u64,
    /// 模型的上下文窗口；记录里没写时为 None。
    pub window: Option<u64>,
}

/// What the session was answered with last ([`Format::in_use`]): its settings as they are, whoever changed them (the
/// user in its terminal, too).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InUse {
    /// The full id, as the record names it.
    pub model: String,
    /// The reasoning level; None when the record doesn't say.
    pub effort: Option<String>,
}

/// The tokens one reply used ([`Format::usage`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Usage {
    pub tokens: duolo_core::tokens::Tokens,
    pub model: Option<String>,
    /// The same for every copy of the reply: lines repeating it (one per part of the reply, or copied into another
    /// session file) count once.
    pub key: Option<String>,
}

/// Result of reading a non-JSONL usage source (SQLite DB or whole-file JSON).
#[derive(Debug, Clone, Default)]
pub(crate) struct WholeFileUsage {
    pub records: Vec<(u64, Usage)>,
    /// True when `records` are incremental updates since `state` and should merge into existing records.
    pub incremental: bool,
}

/// What earlier lines of a session file said, for reading the usage in the lines after them.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct UsageState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The session's running total so far, where the record keeps one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// Previous cumulative token totals by model (used for Copilot's `accountingSnapshot` shutdown deltas).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prev_models: BTreeMap<String, duolo_core::tokens::Tokens>,
    /// Highest SQLite rowid observed in the active table, so incremental scans also pick up out-of-order inserts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rowid: Option<i64>,
}

/// 一种会话记录的格式：一行一个 JSON 对象，`timestamp` 是 UTC 时间。
pub(crate) trait Format: std::fmt::Debug + Send + Sync {
    /// 在 `worktree` 里工作的会话写在哪些文件：`data` 是 Agent 的数据目录，`since` 之前就没再写过的不算。
    /// 后台运行一次的（审阅、起名）不算。
    fn locate(&self, data: &Path, worktree: &Path, since: SystemTime) -> Vec<PathBuf>;

    /// A one-time scan can include older files that the live watcher deliberately skips.
    fn history_files(&self, data: &Path, worktree: &Path, _wanted: Option<&str>) -> Vec<PathBuf> {
        self.locate(data, worktree, UNIX_EPOCH)
    }

    /// Every session file with the folder its session works in, whatever the folder; None when the records don't
    /// say the folder (then only known folders can be looked in).
    fn history_files_all(&self, _data: &Path) -> Option<Vec<(PathBuf, PathBuf)>> {
        None
    }

    /// [`Format::history_files`] for several folders at once, as `(index in folders, file)`. Formats that find a
    /// folder's files by reading all of them override it to read them once.
    fn history_files_many(&self, data: &Path, folders: &[&Path]) -> Vec<(usize, PathBuf)> {
        let per_folder = folders.iter().enumerate();
        per_folder
            .flat_map(|(i, folder)| self.history_files(data, folder, None).into_iter().map(move |p| (i, p)))
            .collect()
    }

    fn history_titles(&self, _data: &Path) -> HashMap<String, String> {
        HashMap::new()
    }

    /// 会话文件里记着的会话编号，恢复会话时用。
    fn session_id(&self, path: &Path) -> Option<String>;

    /// The exact file required to resume a session, when its path is known without a search.
    fn session_path(&self, _data: &Path, _worktree: &Path, _id: &str) -> Option<PathBuf> {
        None
    }

    fn find(&self, data: &Path, worktree: &Path, id: &str) -> Option<PathBuf> {
        self.session_path(data, worktree, id).filter(|path| path.is_file())
    }

    /// Whether anything is left of session `id`, also in a form that isn't read here (compressed, archived).
    fn keeps(&self, data: &Path, worktree: &Path, id: &str) -> bool {
        self.find(data, worktree, id).is_some()
    }

    /// 一行记录里的内容，不关心的返回空。
    fn parse(&self, line: &Value) -> Vec<Entry>;

    /// 一行记录里写的上下文大小，没有时为 None。最后一个有的就是现在的。
    fn context(&self, _line: &Value) -> Option<Context> {
        None
    }

    /// The model a line with a context ([`Format::context`]) was answered by, when the record says.
    fn model(&self, _line: &Value) -> Option<String> {
        None
    }

    /// The model and level a line says the session runs on; None from lines that don't say, or are a subagent's.
    fn in_use(&self, _line: &Value) -> Option<InUse> {
        None
    }

    /// The folders under the data folder `data` holding all its session records, for counting the tokens it used
    /// (`crate::tokens`); none when its records don't say ([`Format::usage`]).
    fn usage_roots(&self, _data: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    /// Only lines with one of these in them can say anything to [`Format::usage`]: the others aren't parsed.
    fn usage_markers(&self) -> &'static [&'static str] {
        &[]
    }

    /// The tokens a reply used, from one line of its record; `file` is what earlier lines of the file said.
    fn usage(&self, _line: &Value, _file: &mut UsageState) -> Option<Usage> {
        None
    }

    /// Multiple usage records from one line (e.g. Muse `retained_frame` batches or Copilot per-model shutdown metrics).
    fn usage_many(&self, line: &Value, file: &mut UsageState) -> Vec<Usage> {
        self.usage(line, file).into_iter().collect()
    }

    /// Whether `path` is a session record file that [`crate::tokens`] should scan.
    fn usage_file(&self, path: &Path) -> bool {
        path.extension().is_some_and(|e| e == "jsonl")
    }

    /// Optional session identifier derived from the file path before scanning lines.
    fn usage_session_from_path(&self, _path: &Path) -> Option<String> {
        None
    }

    /// Custom timestamp extraction (Unix seconds) when a format does not store UTC time in `timestamp`.
    fn usage_timestamp(&self, _line: &Value) -> Option<u64> {
        None
    }

    /// The folder the session kept in `path` works in, for telling Duolo's own sessions from the user's others
    /// ([`crate::tokens::TokenLedger::own_days`]); None when the record doesn't say. Background runs count too.
    fn usage_folder(&self, path: &Path) -> Option<PathBuf> {
        /// Records read looking for the folder: it is in the first ones, or not at all.
        const LOOK_IN: usize = 50;
        first_lines(path).take(LOOK_IN).filter_map(|line| serde_json::from_str::<Value>(&line).ok()).find_map(|v| {
            let cwd = ["/cwd", "/payload/cwd", "/data/context/cwd"].iter().find_map(|at| v.pointer(at)?.as_str());
            cwd.filter(|dir| !dir.is_empty()).map(PathBuf::from)
        })
    }

    /// For a file holding many sessions (a database): the [`Usage::key`]s of the replies since `since` (Unix seconds)
    /// in the sessions `own` picks by id and folder. None when the file is one session; an error when it can't be read
    /// now (locked).
    fn own_usage_keys(
        &self,
        _path: &Path,
        _since: u64,
        _own: &dyn Fn(&str, &Path) -> bool,
    ) -> Option<anyhow::Result<Vec<String>>> {
        None
    }

    /// Whether this format reads whole/non-JSONL files (SQLite DBs or whole-file JSON) via [`Format::read_usage_file`].
    fn has_whole_file_usage(&self) -> bool {
        false
    }

    /// Read usage records `(unix_secs, Usage)` from a non-JSONL file (e.g. SQLite DB or whole-file JSON).
    /// Return `None` to fall back to incremental JSONL line scanning.
    fn read_usage_file(
        &self,
        _path: &Path,
        _modified_secs: u64,
        _cutoff_secs: u64,
        _now_secs: u64,
        _state: &mut UsageState,
    ) -> Option<WholeFileUsage> {
        None
    }

    /// Ordering priority when multiple files may claim the same session keys (lower wins, e.g. `opencode.db` before backups).
    fn usage_file_priority(&self, _path: &Path) -> u8 {
        0
    }

    /// Whether [`Watch`] should actively tail this format's session files; false for token-analytics-only formats.
    fn watches(&self) -> bool {
        true
    }

    /// 每行都带 `timestamp`：只读这次启动之后的。没有时间的格式（Grok）每行都读：
    /// 新会话的文件是启动后才建的，接回的会话从启动时的文件末尾读起。
    fn dated(&self) -> bool {
        true
    }

    /// Reads the conversation, not just the session id (DeepSeek Harness's compressed log is not read yet).
    fn has_entries(&self) -> bool {
        true
    }

    /// Some native reviewers impose their own schema on the final answer.
    fn native_review_instructions(&self) -> Option<&'static str> {
        None
    }

    fn native_findings(&self, _output: &str) -> Vec<duolo_core::Finding> {
        Vec::new()
    }

    /// A one-shot run can use different records from those in its session files.
    fn stream_line(&self, line: &Value) -> StreamLine {
        StreamLine { entries: self.parse(line), ..StreamLine::default() }
    }
}

/// Reads a one-shot run's standard output as it goes, in a format a plugin names (`[review] stream`).
#[derive(Debug, Clone, Copy)]
pub struct Stream(&'static dyn Format);

/// What one line of a [`Stream`] says.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StreamLine {
    pub entries: Vec<Entry>,
    /// Incremental assistant text only, excluding tool arguments and reasoning.
    pub delta: Option<String>,
    /// The last complete assistant message becomes the answer when this event arrives.
    pub confirm_last: bool,
    /// This message can be shown as progress but cannot be a final answer.
    pub progress_only: bool,
    pub answer: Option<Result<String, String>>,
    pub error: Option<String>,
}

impl Stream {
    /// The format a plugin names, see `[transcript] format`.
    pub fn named(name: &str) -> Option<Self> {
        format(name).map(Self)
    }

    pub fn native_review_instructions(&self) -> Option<&'static str> {
        self.0.native_review_instructions()
    }

    pub fn native_findings(&self, output: &str) -> Vec<duolo_core::Finding> {
        self.0.native_findings(output)
    }

    pub fn read(&self, line: &str) -> StreamLine {
        let Ok(value) = serde_json::from_str::<Value>(line) else { return StreamLine::default() };
        self.0.stream_line(&value)
    }
}

/// Look up a transcript format by manifest name.
pub(crate) fn format(name: &str) -> Option<&'static dyn Format> {
    match name {
        "antigravity" => Some(&antigravity::Antigravity),
        "claude" => Some(&claude::Claude),
        "codex" => Some(&codex::Codex),
        "copilot" => Some(&copilot::Copilot),
        "dsh" => Some(&dsh::Dsh),
        "gemini" => Some(&gemini::Gemini),
        "grok" => Some(&grok::Grok),
        "kimi" => Some(&kimi::Kimi),
        "muse" => Some(&muse::Muse),
        "opencode" => Some(&opencode::OpenCode),
        "pi" => Some(&pi::Pi),
        "qwen" => Some(&qwen::Qwen),
        _ => None,
    }
}

/// Where to find an agent's data, read with the environment it is started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Home {
    /// The user's home folder; the agent's own variables (in Duolo's environment) come first.
    User,
    /// A given folder (tests), no variables looked at.
    At(PathBuf),
    /// Like `User`, with the variables the agent is also started with (later ones win): an account's (see
    /// `Plugin::home_for`), those set for this kind of agent in the settings (see [`Home::with_vars`]). A `HOME`
    /// (`USERPROFILE` on Windows) among them is its home folder.
    With(Vec<(String, std::ffi::OsString)>),
}

impl Home {
    /// Agent 的一个配置文件：设置了 `env` 时是它下面的 `env_file`，否则是家目录下的 `file`。
    /// 账号文件夹里链接到默认文件夹的（见 `accounts::prepare`），写的是链接指向的文件：直接替换会把链接换成普通文件。
    /// A folder in `env` is read as the agent reads it, from `cwd` (where it runs) when relative.
    pub(crate) fn config_file(&self, file: &str, env: Option<&str>, env_file: Option<&str>, cwd: &Path) -> PathBuf {
        match self {
            Self::At(home) => home.join(file),
            _ => match env.and_then(|name| self.env_path(name, cwd)) {
                Some(dir) => {
                    let path = dir.join(env_file.unwrap_or(file));
                    match std::fs::symlink_metadata(&path) {
                        Ok(meta) if meta.file_type().is_symlink() => std::fs::canonicalize(&path).unwrap_or(path),
                        _ => path,
                    }
                }
                None => self.home().join(file),
            },
        }
    }

    /// The agent's home folder: the `HOME` it is started with when one is set for it, else the user's.
    pub(crate) fn home(&self) -> PathBuf {
        let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        match self {
            Self::At(home) => home.clone(),
            Self::With(vars) => vars
                .iter()
                .rev()
                .find(|(var, _)| same_var(var, name, cfg!(windows)))
                .map(|(_, value)| PathBuf::from(value))
                .filter(|dir| dir.is_absolute())
                .unwrap_or_else(duolo_core::process::home_dir),
            Self::User => duolo_core::process::home_dir(),
        }
    }

    /// Where the desktop app `app` keeps its data (Electron's `userData`), whether or not it is there.
    pub fn app_data(&self, app: &str) -> PathBuf {
        let set = |name: &str| self.env_dir(name).filter(|dir| dir.is_absolute());
        let base = if cfg!(target_os = "macos") {
            self.home().join("Library").join("Application Support")
        } else if cfg!(windows) {
            set("APPDATA").unwrap_or_else(|| self.home().join("AppData").join("Roaming"))
        } else {
            set("XDG_CONFIG_HOME").unwrap_or_else(|| self.home().join(".config"))
        };
        base.join(app)
    }

    /// The first of the environment variables `envs` that is set, else `default` under the home folder. A value
    /// is read the way agents do: `~` is the home folder, a relative path is from `cwd` (where the agent runs).
    pub(crate) fn data_dir(&self, default: &str, envs: &[&str], cwd: &Path) -> PathBuf {
        match self {
            Self::At(home) => home.join(default),
            _ => envs.iter().find_map(|name| self.env_path(name, cwd)).unwrap_or_else(|| self.home().join(default)),
        }
    }

    /// Agent 的环境变量 `name` 设成的文件夹；没设、是空的时为 None。测试用的指定目录不看环境变量。
    pub(crate) fn env_dir(&self, name: &str) -> Option<PathBuf> {
        match self {
            Self::At(_) => None,
            _ => self.var(name).filter(|dir| !dir.is_empty()).map(PathBuf::from),
        }
    }

    /// Like [`Home::env_dir`], read the way agents do: `~` is the home folder, a relative path is from `cwd`.
    pub(crate) fn env_path(&self, name: &str, cwd: &Path) -> Option<PathBuf> {
        self.env_dir(name).map(|path| agent_path(&path, &self.home(), cwd))
    }

    /// Agent 看到的环境变量。
    /// The agent also starts with `vars` (after the ones it has, so they win), e.g. those the user set for this
    /// kind of agent in Duolo's settings: where it keeps its data follows them. A test folder (`At`) stays.
    pub fn with_vars(&self, vars: impl IntoIterator<Item = (String, String)>) -> Home {
        let added = vars.into_iter().map(|(k, v)| (k, std::ffi::OsString::from(v)));
        match self {
            Self::At(_) => self.clone(),
            Self::User => Self::With(added.collect()),
            Self::With(had) => Self::With(had.iter().cloned().chain(added).collect()),
        }
    }

    /// The variables the agent is started with beyond Duolo's own environment (see [`Home::with_vars`]).
    pub fn vars(&self) -> Vec<(String, String)> {
        match self {
            Self::With(vars) => vars.iter().map(|(k, v)| (k.clone(), v.to_string_lossy().into_owned())).collect(),
            _ => Vec::new(),
        }
    }

    /// Whether the agent's variable `name` is on: `1`, `true`, `yes` or `on`, in any case.
    pub(crate) fn var_on(&self, name: &str) -> bool {
        self.var(name)
            .and_then(|v| v.into_string().ok())
            .is_some_and(|v| ["1", "true", "yes", "on"].contains(&v.trim().to_lowercase().as_str()))
    }

    fn var(&self, name: &str) -> Option<std::ffi::OsString> {
        match self {
            Self::With(vars) => vars
                .iter()
                .rev()
                .find(|(var, _)| same_var(var, name, cfg!(windows)))
                .map(|(_, value)| value.clone())
                .or_else(|| duolo_core::process::var_os(name)),
            _ => duolo_core::process::var_os(name),
        }
    }
}

/// Environment variable names: on Windows case does not matter, as there the later one set wins over any case.
fn same_var(a: &str, b: &str, windows: bool) -> bool {
    if windows {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// A path from an agent's environment, as the agent reads it: `~` (alone or followed by a separator) is the home
/// folder, and a relative path is from `cwd`, the folder it runs in.
pub(crate) fn agent_path(path: &Path, home: &Path, cwd: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let expanded = match text.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with(['/', '\\']) => home.join(&rest[1..]),
        _ => path.to_path_buf(),
    };
    if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    }
}

/// 已经知道的会话编号。
#[derive(Debug, Clone, Default)]
pub struct Sessions {
    /// 这个 Agent 要恢复的会话。
    pub own: Option<String>,
    /// History imports share the user's workspace with unrelated sessions. Never guess another id there.
    pub pinned: bool,
    /// 同一个目录里别的 Agent 的会话，不会认成它的。
    pub others: Vec<String>,
    /// The agent went on without anyone reading: from then on, not from now.
    pub since: Option<SystemTime>,
    /// When whoever read it before went: what is dated later was read by nobody ([`Found::unread`]).
    pub left: Option<SystemTime>,
}

/// An entry read, for whoever tells apart what was read before ([`Sessions::left`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub entry: Entry,
    /// It is dated after [`Sessions::left`]. False when the format has no dates.
    pub unread: bool,
}

/// In the background, follow an agent's transcript; dropping it stops the thread.
#[derive(Debug)]
pub struct Watch {
    entries: Receiver<Found>,
    in_use: Arc<Mutex<Option<InUse>>>,
    session: Arc<Mutex<Option<String>>>,
    target: Arc<Mutex<Option<String>>>,
    others: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    pace: Arc<Pace>,
}

/// How often the watching thread looks, shared with it: nothing new for a while, it looks less and less often, until
/// [`Watch::nudge`] (the agent is at work) or something new brings it back to [`POLL_EVERY`].
#[derive(Debug, Default)]
struct Pace {
    /// Raised when there are new entries (see [`Watch::raise_on_entries`]).
    changes: OnceLock<Arc<duolo_core::wake::Signal>>,
    nudged: AtomicBool,
    /// Waiting longer than [`POLL_EVERY`]: a nudge wakes it.
    resting: AtomicBool,
    thread: OnceLock<thread::Thread>,
}

impl Pace {
    /// Something for the owner to take: see [`Watch::raise_on_entries`].
    fn raise(&self) {
        if let Some(changes) = self.changes.get() {
            changes.raise();
        }
    }

    fn wake(&self) {
        if let Some(thread) = self.thread.get() {
            thread.unpark();
        }
    }

    /// Sleeps `wait`, or until nudged or stopped.
    fn rest(&self, wait: Duration) {
        self.resting.store(wait > POLL_EVERY, Ordering::Relaxed);
        thread::park_timeout(wait);
    }
}

/// 多久看一次有没有新内容。
const POLL_EVERY: Duration = Duration::from_millis(250);
/// Nothing new, the wait doubles up to this: an agent at work is nudged back to [`POLL_EVERY`] by its owner, so an
/// idle one is only looked at for what happens without it (another program appending to its record).
const POLL_IDLE: Duration = Duration::from_secs(5);
/// 多久找一次新的会话文件（Agent 刚启动时文件还没建好，或者换了会话）。
const LOCATE_EVERY: Duration = Duration::from_secs(2);
/// The same once its file is found and nothing new came for a while: a new session starts with the agent at work.
const LOCATE_IDLE: Duration = Duration::from_secs(10);

/// 认会话时最多读文件开头多少。
const HEAD_BYTES: u64 = 1024 * 1024;

impl Watch {
    pub(crate) fn start(format: &'static dyn Format, worktree: &Path, data: PathBuf, sessions: Sessions) -> Self {
        let (sender, entries) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let pace = Arc::new(Pace::default());
        let mut reader = Reader::new(format, worktree, data, sessions.since.unwrap_or_else(SystemTime::now));
        *reader.others.lock().unwrap_or_else(|p| p.into_inner()) = sessions.others;
        reader.own = sessions.own;
        reader.left = sessions.left.map(utc_stamp);
        let session = Arc::clone(&reader.session);
        let in_use = Arc::clone(&reader.in_use);
        let target = Arc::new(Mutex::new(None));
        let others = Arc::clone(&reader.others);
        let (stopped, paced, target_lock) = (Arc::clone(&stop), Arc::clone(&pace), Arc::clone(&target));
        let spawned = thread::Builder::new().name("duolo-transcript".into()).spawn(move || {
            // Finding a resumed transcript can scan several directories; keep it off the caller's thread.
            reader.find_resumed();
            if sessions.since.is_some() {
                reader.catch_up();
            }
            if sessions.pinned {
                let pending = target_lock.lock().unwrap_or_else(|p| p.into_inner()).take();
                if let Some(id) = pending {
                    reader.rebind(id);
                } else if let Some((path, _)) = reader.resumed.clone() {
                    reader.switch_to(path, reader.own.clone());
                } else {
                    *reader.session.lock().unwrap_or_else(|p| p.into_inner()) = reader.own.clone();
                }
            }
            let mut wait = POLL_EVERY;
            while !stopped.load(Ordering::Relaxed) {
                if sessions.pinned {
                    if let Some(id) = target_lock.lock().unwrap_or_else(|p| p.into_inner()).take() {
                        if reader.own.as_deref() != Some(id.as_str()) {
                            reader.rebind(id);
                        }
                    }
                }
                let locate = if wait >= POLL_IDLE && (reader.file.is_some() || sessions.pinned) {
                    LOCATE_IDLE
                } else {
                    LOCATE_EVERY
                };
                let session = reader.session.lock().unwrap_or_else(|p| p.into_inner()).clone();
                let in_use = reader.in_use.lock().unwrap_or_else(|p| p.into_inner()).clone();
                let found = if sessions.pinned { reader.poll_pinned(locate) } else { reader.poll_locating(locate) };
                let new = !found.is_empty();
                for entry in found {
                    if sender.send(entry).is_err() {
                        return;
                    }
                }
                // New entries, the session it reads changed (its id is kept for resuming), or what it runs on: tell
                // the owner now.
                if new
                    || *reader.session.lock().unwrap_or_else(|p| p.into_inner()) != session
                    || *reader.in_use.lock().unwrap_or_else(|p| p.into_inner()) != in_use
                {
                    paced.raise();
                }
                let nudged = paced.nudged.swap(false, Ordering::Relaxed);
                if nudged && sessions.pinned && reader.file.is_none() {
                    reader.located_at = None;
                }
                wait = if new || nudged { POLL_EVERY } else { (wait * 2).min(POLL_IDLE) };
                paced.rest(wait);
            }
        });
        // Ignore thread creation errors: missing transcript tracking should not block the agent.
        if let Ok(handle) = spawned {
            let _ = pace.thread.set(handle.thread().clone());
        }
        Self { entries, in_use, session, target, others, stop, pace }
    }

    /// 不读会话记录，只用 Agent 自己的命令列出会话、认出会话编号（见 `listing`）。
    pub(crate) fn start_listing(
        command: duolo_core::process::OneShot,
        spec: crate::manifest::SessionListSpec,
        worktree: &Path,
        sessions: Sessions,
    ) -> Self {
        let (_sender, entries) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let pace = Arc::new(Pace::default());
        let session = Arc::new(Mutex::new(None));
        let others = Arc::new(Mutex::new(sessions.others.clone()));
        let (s, o, st, wt) = (Arc::clone(&session), Arc::clone(&others), Arc::clone(&stop), worktree.to_path_buf());
        let paced = Arc::clone(&pace);
        let spawned = thread::Builder::new()
            .name("duolo-sessions".into())
            .spawn(move || listing::run(command, spec, wt, sessions, (o, s), st, &paced));
        if let Ok(handle) = spawned {
            let _ = pace.thread.set(handle.thread().clone());
        }
        let (in_use, target) = (Arc::default(), Arc::default());
        Self { entries, in_use, session, target, others, stop, pace }
    }

    /// 上次之后新写进会话记录的内容，马上返回。
    pub fn take(&self) -> Vec<Entry> {
        self.take_found().into_iter().map(|found| found.entry).collect()
    }

    /// The same, each with whether it can have been read before.
    pub fn take_found(&self) -> Vec<Found> {
        self.entries.try_iter().collect()
    }

    /// What the session was answered with last, since the agent started; None before its first reply, or when its
    /// records don't say.
    pub fn in_use(&self) -> Option<InUse> {
        self.in_use.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The model was just changed: what the last reply says no longer holds, the next one tells.
    pub fn forget_in_use(&self) {
        *self.in_use.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Raise `changes` whenever new entries come in or the session changes, so whoever takes them needn't keep asking.
    pub fn raise_on_entries(&self, changes: Arc<duolo_core::wake::Signal>) {
        let _ = self.pace.changes.set(changes);
    }

    /// The agent is at work: look at its record often again.
    pub fn nudge(&self) {
        self.pace.nudged.store(true, Ordering::Relaxed);
        if self.pace.resting.load(Ordering::Relaxed) {
            self.pace.wake();
        }
    }

    /// The session id currently being followed; None until found.
    pub fn session(&self) -> Option<String> {
        self.session.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Rebind to a session id explicitly reported by the agent (e.g. a SessionStart hook after `/clear`).
    /// Updates the reported session immediately so polling never writes an older id back over it.
    pub fn set_session(&self, id: String) {
        *self.target.lock().unwrap_or_else(|p| p.into_inner()) = Some(id.clone());
        *self.session.lock().unwrap_or_else(|p| p.into_inner()) = Some(id);
        self.pace.nudged.store(true, Ordering::Relaxed);
        self.pace.wake();
    }

    /// 同一个目录里别的 Agent 的会话编号变了（例如后启动的那个刚认出自己的会话）。
    pub fn set_others(&self, others: Vec<String>) {
        *self.others.lock().unwrap_or_else(|p| p.into_inner()) = others;
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.pace.wake();
    }
}

#[derive(Debug)]
struct Reader {
    format: &'static dyn Format,
    worktree: PathBuf,
    data: PathBuf,
    /// Agent 启动的时间（UTC，`YYYY-MM-DDTHH:MM:SS`），早于它的记录不要。
    since: String,
    since_time: SystemTime,
    /// [`Sessions::left`], as `since` is written.
    left: Option<String>,
    file: Option<PathBuf>,
    offset: u64,
    /// 读过的会话文件读到了哪里。
    offsets: HashMap<PathBuf, u64>,
    /// 看到了更新的另一个文件，下次还是它才换过去。
    pending: Option<PathBuf>,
    /// 还没写完的最后一行。
    partial: String,
    /// 上次找会话文件的时间。
    located_at: Option<SystemTime>,
    /// 要恢复的会话。
    own: Option<String>,
    /// 同一个目录里别的 Agent 的会话。
    others: Arc<Mutex<Vec<String>>>,
    /// 要恢复的会话文件和开始跟着它时的大小：之前的内容不算这次的。
    resumed: Option<(PathBuf, u64)>,
    /// 正在读的会话的编号。
    session: Arc<Mutex<Option<String>>>,
    /// See [`Watch::in_use`].
    in_use: Arc<Mutex<Option<InUse>>>,
}

impl Reader {
    fn new(format: &'static dyn Format, worktree: &Path, data: PathBuf, started: SystemTime) -> Self {
        // 留一点余量：会话文件里的时间和这里的时钟可能差一点。
        let since_time = started.checked_sub(Duration::from_secs(2)).unwrap_or(started);
        Self {
            format,
            worktree: worktree.to_path_buf(),
            data,
            since: utc_stamp(since_time),
            since_time,
            left: None,
            file: None,
            offset: 0,
            offsets: HashMap::new(),
            pending: None,
            partial: String::new(),
            located_at: None,
            own: None,
            others: Arc::new(Mutex::new(Vec::new())),
            resumed: None,
            session: Arc::new(Mutex::new(None)),
            in_use: Arc::default(),
        }
    }

    /// The folder as Duolo has it and as it really is: agents may record either (/var on macOS is a link to
    /// /private/var; a folder on Windows may be behind a junction or a short name, `RUNNER~1`).
    fn worktrees(&self) -> Vec<PathBuf> {
        let real = duolo_core::paths::real(&self.worktree).filter(|real| *real != self.worktree);
        [Some(self.worktree.clone()), real].into_iter().flatten().collect()
    }

    /// 恢复会话时，Agent 接着写原来的文件：记下它现在的大小，只读之后写的（时间上留的余量会把上次最后几句再读一遍）。
    fn find_resumed(&mut self) {
        let Some(id) = &self.own else { return };
        let found = self.worktrees().iter().find_map(|worktree| self.format.find(&self.data, worktree, id));
        self.resumed = found.map(|path| {
            let size = fs::metadata(&path).map_or(0, |m| m.len());
            (path, size)
        });
    }

    /// The session was written to while nobody read it: reads what is new by its time, near the file's end. Lines
    /// without one can't be told apart, so those stay unread.
    fn catch_up(&mut self) {
        if !self.format.dated() {
            return;
        }
        if let Some((path, from)) = &mut self.resumed {
            *from = line_start(path, from.saturating_sub(CATCH_UP_BYTES)).unwrap_or(*from);
        }
    }

    fn locate(&mut self) -> Option<(PathBuf, Option<String>)> {
        let mut paths = Vec::new();
        for worktree in self.worktrees() {
            for path in self.format.locate(&self.data, &worktree, self.since_time) {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        if let Some((path, _)) = &self.resumed {
            if !paths.contains(path) {
                paths.push(path.clone());
            }
        }
        let mut found: Vec<(SystemTime, PathBuf)> =
            paths.into_iter().filter_map(|p| modified(&p).filter(|m| *m >= self.since_time).map(|m| (m, p))).collect();
        found.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
        let others = self.others.lock().unwrap_or_else(|p| p.into_inner()).clone();
        found.into_iter().map(|(_, p)| (self.format.session_id(&p).filter(|id| is_session_id(id)), p)).find_map(
            |(id, p)| match &id {
                Some(id) if others.contains(id) => None,
                _ => Some((p, id)),
            },
        )
    }

    /// 改读另一个会话文件，从上次读到的地方接着读。
    fn switch_to(&mut self, file: PathBuf, id: Option<String>) {
        if let Some(old) = self.file.take() {
            self.offsets.insert(old, self.offset);
        }
        self.offset = match (self.offsets.get(&file), &self.resumed) {
            (Some(offset), _) => *offset,
            (None, Some((resumed, size))) if *resumed == file => *size,
            _ => 0,
        };
        self.file = Some(file);
        self.partial.clear();
        *self.session.lock().unwrap_or_else(|p| p.into_inner()) = id;
    }

    /// Switch a pinned reader to an explicitly reported session id without guessing other files in the folder.
    fn rebind(&mut self, id: String) {
        if let Some(old) = self.file.take() {
            self.offsets.insert(old, self.offset);
        }
        self.offset = 0;
        self.partial.clear();
        self.pending = None;
        self.resumed = None;
        self.located_at = None;
        self.own = Some(id.clone());
        *self.session.lock().unwrap_or_else(|p| p.into_inner()) = Some(id);
    }

    fn poll_pinned(&mut self, locate: Duration) -> Vec<Found> {
        if self.file.is_none() {
            let due = self.located_at.is_none_or(|t| t.elapsed().unwrap_or_default() >= locate);
            if due {
                self.located_at = Some(SystemTime::now());
                if let Some(id) = self.own.clone() {
                    if let Some(path) = self.worktrees().iter().find_map(|w| self.format.find(&self.data, w, &id)) {
                        self.switch_to(path, Some(id));
                    }
                }
            }
        }
        self.read_current()
    }

    /// 新写进会话记录的内容。
    #[cfg(test)]
    fn poll(&mut self) -> Vec<Entry> {
        self.poll_locating(LOCATE_EVERY).into_iter().map(|found| found.entry).collect()
    }

    /// The same, looking for another session file when the last look is `locate` ago.
    fn poll_locating(&mut self, locate: Duration) -> Vec<Found> {
        let due = self.located_at.is_none_or(|t| t.elapsed().unwrap_or_default() >= locate);
        if due {
            self.located_at = Some(SystemTime::now());
            match self.locate() {
                Some((file, _)) if Some(&file) == self.file.as_ref() => self.pending = None,
                // 换到另一个文件要再确认一次：可能是同一个目录里别的 Agent 刚建的，等它先认领。
                Some((file, id)) if self.file.is_none() || self.pending.as_ref() == Some(&file) => {
                    self.pending = None;
                    self.switch_to(file, id);
                }
                Some((file, _)) => self.pending = Some(file),
                None => self.pending = None,
            }
        }
        self.read_current()
    }

    fn read_current(&mut self) -> Vec<Found> {
        // The session it reads turned out to be another agent's (another task in the same folder claimed it): not
        // read any further.
        let current = self.session.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if current.is_some_and(|id| self.others.lock().unwrap_or_else(|p| p.into_inner()).contains(&id)) {
            if let Some(old) = self.file.take() {
                self.offsets.insert(old, self.offset);
            }
            *self.session.lock().unwrap_or_else(|p| p.into_inner()) = None;
            return Vec::new();
        }
        let Some(file) = &self.file else { return Vec::new() };
        // Only the session id is known from this format (it may not even be text): nothing to read.
        if !self.format.has_entries() {
            return Vec::new();
        }
        // Nothing written since: a look at its size, not an open and a read.
        if fs::metadata(file).is_ok_and(|m| m.len() == self.offset) {
            return Vec::new();
        }
        let Ok(mut f) = File::open(file) else { return Vec::new() };
        if f.seek(SeekFrom::Start(self.offset)).is_err() {
            return Vec::new();
        }
        let mut buf = String::new();
        let Ok(read) = f.read_to_string(&mut buf) else { return Vec::new() };
        self.offset += read as u64;
        self.partial.push_str(&buf);
        let Some(end) = self.partial.rfind('\n') else { return Vec::new() };
        let complete: String = self.partial.drain(..=end).collect();
        let mut in_use = None;
        let date = |v: &Value| {
            let date = v.get("timestamp").or_else(|| v.get("created_at")).and_then(Value::as_str);
            date.map(|date| date.get(..19).unwrap_or(date).to_string())
        };
        let entries = complete
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|v| !self.format.dated() || date(v).is_some_and(|date| date >= self.since))
            .inspect(|v| in_use = self.format.in_use(v).or(in_use.take()))
            .flat_map(|v| {
                let unread =
                    self.format.dated() && self.left.as_ref().is_some_and(|left| date(&v).as_ref() > Some(left));
                self.format.parse(&v).into_iter().map(move |entry| Found { entry, unread })
            })
            .collect();
        if in_use.is_some() {
            *self.in_use.lock().unwrap_or_else(|p| p.into_inner()) = in_use;
        }
        entries
    }
}

/// How much of a session's end is looked through for what was written while nobody read it.
const CATCH_UP_BYTES: u64 = 16 * 1024 * 1024;

/// Where the first whole line from `offset` on starts.
fn line_start(path: &Path, offset: u64) -> std::io::Result<u64> {
    if offset == 0 {
        return Ok(0);
    }
    let mut file = File::open(path)?;
    // The byte before: at the start of a line already, that line is it.
    file.seek(SeekFrom::Start(offset - 1))?;
    let skipped = BufReader::new(file).skip_until(b'\n')?;
    Ok(offset - 1 + skipped as u64)
}

/// 读上下文大小时最多读会话文件末尾多少。
const TAIL_BYTES: u64 = 1024 * 1024;

/// How large the context of session `id` in `worktree` is now, and the model that answered then (when the record
/// says). Reads only the end of the session file, so it is quick.
pub(crate) fn context_of(
    format: &dyn Format,
    data: &Path,
    worktree: &Path,
    id: &str,
) -> Option<(Context, Option<String>)> {
    let real = duolo_core::paths::real(worktree);
    let path = [Some(worktree), real.as_deref()].into_iter().flatten().find_map(|w| format.find(data, w, id))?;
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES))).ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    // 从中间开始读的第一行不完整，解析不出来，自然跳过。
    String::from_utf8_lossy(&tail)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|v| format.context(&v).map(|context| (context, format.model(&v))))
        .last()
}

/// 文件开头的若干行，用来认出是哪种会话。Codex 的第一行就有近 30 KB。
fn first_lines(path: &Path) -> impl Iterator<Item = String> {
    let file = File::open(path).ok().map(|f| BufReader::new(f.take(HEAD_BYTES)));
    file.into_iter().flat_map(|f| f.lines().map_while(Result::ok))
}

/// What a file says, worked out by `compute` once and remembered until the file changes (its time or size): listing
/// thousands of sessions again then reads only the new ones. `slot` and `extra` tell remembered answers apart.
pub(super) fn memo<T: Clone + Send + Sync + 'static>(
    slot: &'static str,
    path: &Path,
    extra: &Path,
    compute: impl FnOnce() -> T,
) -> T {
    use std::any::Any;
    use std::sync::LazyLock;
    type Stamp = (SystemTime, u64);
    type Memo = HashMap<(&'static str, PathBuf, PathBuf), (Stamp, Arc<dyn Any + Send + Sync>)>;
    static MEMO: LazyLock<Mutex<Memo>> = LazyLock::new(Default::default);
    /// Past this many answers they are all dropped, so a huge history can't keep growing it.
    const MOST: usize = 200_000;
    let Some(stamp) = fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len()))) else {
        return compute();
    };
    let key = (slot, path.to_path_buf(), extra.to_path_buf());
    let lock = || MEMO.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((seen, value)) = lock().get(&key) {
        if let Some(value) = value.downcast_ref::<T>().filter(|_| *seen == stamp) {
            return value.clone();
        }
    }
    let value = compute();
    let mut memo = lock();
    if memo.len() >= MOST {
        memo.clear();
    }
    memo.insert(key, (stamp, Arc::new(value.clone())));
    value
}

/// `dir` 里 `since` 之后写过的 `.jsonl` 文件。
fn recent_sessions(dir: &Path, since: SystemTime) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter(|p| modified(p).is_some_and(|m| m >= since))
        .collect()
}

/// 用户自己说的话；Agent 自动加的内容（`<system-reminder>`、命令输出、AGENTS.md 说明）不算。
/// Pasted text is the user's: Claude Code wraps a multi-line paste (how messages reach a terminal agent) in
/// `<pasted_content id="…">` tags, which would otherwise look generated.
fn user_text(text: &str) -> Option<Entry> {
    let text = without_paste_tags(text);
    let text = text.trim();
    let generated = text.is_empty() || text.starts_with('<') || text.starts_with("# AGENTS.md");
    (!generated).then(|| Entry::User(text.into()))
}

/// `text` without the `<pasted_content …>` and `</pasted_content …>` tags around pasted text.
fn without_paste_tags(text: &str) -> std::borrow::Cow<'_, str> {
    const TAGS: [&str; 2] = ["<pasted_content", "</pasted_content"];
    if !text.contains("pasted_content") {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = TAGS.iter().filter_map(|tag| rest.find(tag)).min() {
        let Some(end) = rest[at..].find('>') else { break };
        out.push_str(&rest[..at]);
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    out.into()
}

/// 工具调用的对象：文件路径、命令、搜索词，取第一个有的。命令排在说明前面：请求授权时要看清楚运行的是什么。
pub(crate) fn tool_target(input: &Value) -> String {
    for key in ["file_path", "path", "notebook_path", "pattern", "url", "query"] {
        if let Some(s) = input[key].as_str() {
            return short(s);
        }
    }
    match &input["command"] {
        Value::String(s) => short(s),
        Value::Array(parts) => short(&parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        _ => input["description"].as_str().map(short).unwrap_or_default(),
    }
}

/// A field of a record that says something: a string, not empty.
fn said(field: &Value) -> Option<String> {
    field.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

/// 第一行，最多 160 个字符。
fn short(s: &str) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    duolo_core::text::truncate_chars(line, 160)
}

/// 会话编号会作为参数交给 Agent：只认字母、数字、`-`、`_`，不能以 `-` 开头（会被当成选项）。
pub(crate) fn is_session_id(id: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    !id.is_empty() && id.len() <= 128 && !id.starts_with('-') && id.chars().all(ok)
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
    dirs.sort();
    dirs
}

/// UTC 时间写成 `YYYY-MM-DDTHH:MM:SS`，和会话记录里时间戳的前 19 位同样格式，可以直接比大小。
fn utc_stamp(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // 公历换算（Howard Hinnant 的 civil_from_days）。
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn reader(format: &str, worktree: &str, data: &Path) -> Reader {
        Reader::new(super::format(format).unwrap(), Path::new(worktree), data.to_path_buf(), SystemTime::now())
    }

    fn soon() -> String {
        utc_stamp(SystemTime::now() + Duration::from_secs(5))
    }

    #[test]
    fn utc_stamps() {
        assert_eq!(utc_stamp(UNIX_EPOCH), "1970-01-01T00:00:00");
        assert_eq!(utc_stamp(UNIX_EPOCH + Duration::from_secs(1_795_251_266)), "2026-11-21T08:54:26");
    }

    #[test]
    fn data_dir_follows_the_environment_variable() {
        // A variable of its own, set in Duolo's environment (PATH is not one: children get Duolo's search directories too).
        const VAR: &str = "DUOLO_TEST_DATA_DIR";
        let path = std::env::temp_dir().join("duolo-data-x");
        std::env::set_var(VAR, &path);
        let cwd = Path::new("/w/1-x");
        assert_eq!(Home::User.data_dir(".x", &[VAR], cwd), path);
        assert_eq!(Home::User.data_dir(".x", &["DUOLO_NO_SUCH_VAR", VAR], cwd), path, "the first one set");
        assert!(Home::User.data_dir(".x", &["DUOLO_NO_SUCH_VAR"], cwd).ends_with(".x"));
        assert_eq!(Home::At("/h".into()).data_dir(".x", &[VAR], cwd), Path::new("/h/.x"));
        // Set for the agent (in Duolo's settings): wins over Duolo's own environment, the later one first.
        let set = Home::User.with_vars([(VAR.to_string(), "/runtime".to_string())]);
        assert_eq!(set.data_dir(".x", &[VAR], cwd), Path::new("/runtime"));
        let account = set.with_vars([(VAR.to_string(), "/account".to_string())]);
        assert_eq!(account.data_dir(".x", &[VAR], cwd), Path::new("/account"));
        // Read as the agent reads it: `~`, and a folder relative to where it runs.
        let tilde = Home::User.with_vars([(VAR.to_string(), "~/runtime".to_string())]);
        assert_eq!(tilde.data_dir(".x", &[VAR], cwd), duolo_core::process::home_dir().join("runtime"));
        let relative = Home::User.with_vars([(VAR.to_string(), "runtime".to_string())]);
        assert_eq!(relative.data_dir(".x", &[VAR], cwd), cwd.join("runtime"));
        // A config folder named relatively is in the task's folder too, not where Duolo runs.
        let conf = Home::User.with_vars([(VAR.to_string(), "conf".to_string())]);
        assert_eq!(conf.config_file(".x/s.json", Some(VAR), Some("s.json"), cwd), cwd.join("conf/s.json"));
    }

    /// A home folder set for the agent alone: its default folders and `~` are there, not in the user's.
    #[test]
    fn the_agents_own_home_folder_counts() {
        let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let cwd = Path::new("/w/1-x");
        for root in [std::env::temp_dir().join("duolo-home-a"), std::env::temp_dir().join("duolo-home-b")] {
            let home = Home::User.with_vars([(name.to_string(), root.display().to_string())]);
            assert_eq!(home.data_dir(".x", &["DUOLO_NO_SUCH_VAR"], cwd), root.join(".x"));
            assert_eq!(home.config_file(".x.json", None, None, cwd), root.join(".x.json"));
            let tilde = home.with_vars([("X_DIR".to_string(), "~/runtime".to_string())]);
            assert_eq!(tilde.data_dir(".x", &["X_DIR"], cwd), root.join("runtime"));
        }
        assert_eq!(Home::User.home(), duolo_core::process::home_dir());
    }

    #[test]
    fn variable_names_ignore_case_on_windows() {
        assert!(same_var("GEMINI_CLI_TRUSTED_FOLDERS_PATH", "gemini_cli_trusted_folders_path", true));
        assert!(!same_var("GEMINI_CLI_TRUSTED_FOLDERS_PATH", "gemini_cli_trusted_folders_path", false));
        // On Windows the later one set wins, whatever its case.
        let vars = [
            ("Qwen_Runtime_Dir".to_string(), std::ffi::OsString::from("/a")),
            ("QWEN_RUNTIME_DIR".to_string(), std::ffi::OsString::from("/b")),
        ];
        let found = vars.iter().rev().find(|(var, _)| same_var(var, "qwen_runtime_dir", true)).map(|(_, v)| v);
        assert_eq!(found.map(|v| v.to_str().unwrap()), Some("/b"));
        assert_eq!(Home::At("/h".into()).with_vars([("PATH".into(), "/r".into())]), Home::At("/h".into()));
    }

    /// DeepSeek Harness's compressed log: the session id is published, the file itself is never read.
    #[test]
    fn an_id_only_format_publishes_the_session_without_reading() {
        let data = tempfile::tempdir().unwrap();
        let folder = data.path().join("sessions/--w-shop-1-x--/e2766e87-6bd5-46ed-a5d3-37d2c0b1a85a");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("session.v4.jsonl.zstd"), [0x28, 0xb5, 0x2f, 0xfd, 0xff, 0x00, b'\n']).unwrap();
        let mut r = reader("dsh", "/w/shop/1-x", data.path());
        for _ in 0..3 {
            assert!(r.poll().is_empty());
            r.located_at = None;
        }
        assert_eq!(r.session.lock().unwrap().as_deref(), Some("e2766e87-6bd5-46ed-a5d3-37d2c0b1a85a"));
        assert_eq!((r.offset, r.partial.as_str()), (0, ""), "nothing read");
    }

    /// The id is what the owner keeps for resuming: it is told as soon as the id is found, with no entries to read.
    #[test]
    fn a_session_id_found_raises_the_owners_changes() {
        let data = tempfile::tempdir().unwrap();
        let watch = Watch::start(
            super::format("dsh").unwrap(),
            Path::new("/w/shop/1-x"),
            data.path().to_path_buf(),
            Sessions::default(),
        );
        let changes = Arc::new(duolo_core::wake::Signal::new());
        watch.raise_on_entries(Arc::clone(&changes));
        let folder = data.path().join("sessions/--w-shop-1-x--/e2766e87-6bd5-46ed-a5d3-37d2c0b1a85a");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("session.v4.jsonl.zstd"), [0x28, 0xb5, 0x2f, 0xfd, 0xff, 0x00, b'\n']).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while watch.session().is_none() {
            assert!(changes.wait(deadline.saturating_duration_since(std::time::Instant::now())), "not raised");
        }
        assert!(watch.take().is_empty(), "no entries");
    }

    #[test]
    fn reads_new_claude_entries_only() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("projects").join(claude::dir_name(Path::new("/w/shop/1-x")));
        fs::create_dir_all(&dir).unwrap();
        let mut f = File::create(dir.join("s.jsonl")).unwrap();
        // 早于这次启动的旧记录不要。
        writeln!(f, r#"{{"type":"user","timestamp":"2000-01-01T00:00:00Z","message":{{"content":"old"}}}}"#).unwrap();
        let now = soon();
        writeln!(f, r#"{{"type":"user","timestamp":"{now}Z","message":{{"content":"fix the login loop"}}}}"#).unwrap();
        writeln!(
            f,
            r#"{{"type":"user","timestamp":"{now}Z","message":{{"content":"<system-reminder>x</system-reminder>"}}}}"#
        )
        .unwrap();
        let assistant = format!(
            r#"{{"type":"assistant","timestamp":"{now}Z","message":{{"content":[{{"type":"thinking"}},{{"type":"text","text":"Looking."}},{{"type":"tool_use","name":"Edit","input":{{"file_path":"src/guard.ts"}}}}]}}}}"#
        );
        // 最后一行还没写完。
        write!(f, "{}", &assistant[..30]).unwrap();
        f.flush().unwrap();

        let mut r = reader("claude", "/w/shop/1-x", data.path());
        assert_eq!(r.poll(), vec![Entry::User("fix the login loop".into())]);
        writeln!(f, "{}", &assistant[30..]).unwrap();
        assert_eq!(
            r.poll(),
            vec![Entry::Agent("Looking.".into()), Entry::Tool { tool: "Edit".into(), target: "src/guard.ts".into() }]
        );
        assert!(r.poll().is_empty());
        let in_use = || r.in_use.lock().unwrap().clone().map(|u| (u.model, u.effort));
        assert_eq!(in_use(), None, "a reply that doesn't say");
        // The last reply counts: the user changed both in the terminal. Not a subagent's, nor a made-up one.
        let mut say = |model: &str, effort: &str, side: bool| {
            writeln!(f, r#"{{"type":"assistant","isSidechain":{side},"timestamp":"{now}Z","effort":"{effort}","message":{{"model":"{model}"}}}}"#).unwrap();
        };
        say("claude-opus-5-5", "medium", false);
        say("claude-opus-5-6", "high", false);
        say("claude-haiku-5-5", "low", true);
        say("<synthetic>", "low", false);
        assert!(r.poll().is_empty());
        let in_use = r.in_use.lock().unwrap().clone().unwrap();
        assert_eq!((in_use.model.as_str(), in_use.effort.as_deref()), ("claude-opus-5-6", Some("high")));
    }

    #[test]
    fn context_is_read_from_the_end_of_the_session() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("projects").join(claude::dir_name(Path::new("/w/shop/1-x")));
        fs::create_dir_all(&dir).unwrap();
        let mut f = File::create(dir.join("abc.jsonl")).unwrap();
        let reply = |tokens: u64| {
            format!(
                r#"{{"type":"assistant","message":{{"model":"claude-opus-5-5","usage":{{"input_tokens":{tokens}}}}}}}"#
            )
        };
        writeln!(f, "{}", reply(10)).unwrap();
        // 很长的一段（超过只读的末尾），后面还有一条回复和不带用量的记录。
        writeln!(f, r#"{{"type":"user","message":{{"content":"{}"}}}}"#, "x".repeat(TAIL_BYTES as usize)).unwrap();
        writeln!(f, "{}", reply(120_000)).unwrap();
        writeln!(f, r#"{{"type":"user","message":{{"content":"next"}}}}"#).unwrap();
        let claude = format("claude").unwrap();
        let found = context_of(claude, data.path(), Path::new("/w/shop/1-x"), "abc");
        assert_eq!(found, Some((Context { tokens: 120_000, window: None }, Some("claude-opus-5-5".into()))));
        assert_eq!(context_of(claude, data.path(), Path::new("/w/shop/1-x"), "nope"), None);
    }

    #[test]
    fn claude_skips_background_runs() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("projects").join(claude::dir_name(Path::new("/w/shop/1-x")));
        fs::create_dir_all(&dir).unwrap();
        let now = soon();
        let session = |name: &str, entrypoint: &str, text: &str| {
            let mut f = File::create(dir.join(name)).unwrap();
            writeln!(f, r#"{{"type":"queue-operation","timestamp":"{now}Z"}}"#).unwrap();
            writeln!(
                f,
                r#"{{"type":"user","entrypoint":"{entrypoint}","timestamp":"{now}Z","message":{{"content":"{text}"}}}}"#
            )
            .unwrap();
        };
        session("writer.jsonl", "cli", "Export orders");
        // 审阅比写代码的晚开始，文件更新。
        thread::sleep(Duration::from_millis(20));
        session("review.jsonl", "sdk-cli", "Review every change");
        let mut r = reader("claude", "/w/shop/1-x", data.path());
        assert_eq!(r.poll(), vec![Entry::User("Export orders".into())]);
    }

    #[test]
    fn knows_the_session_and_leaves_others_alone() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("projects").join(claude::dir_name(Path::new("/w/shop/1-x")));
        fs::create_dir_all(&dir).unwrap();
        let now = soon();
        let session = |id: &str, text: &str| {
            let mut f = File::create(dir.join(format!("{id}.jsonl"))).unwrap();
            writeln!(f, r#"{{"type":"user","timestamp":"{now}Z","message":{{"content":"{text}"}}}}"#).unwrap();
        };
        session("aaa-111", "writer");
        thread::sleep(Duration::from_millis(20));
        // 后开始的是另一个 Agent（例如在终端里审阅的），它的编号已经知道了。
        session("bbb-222", "reviewer");
        let mut r = reader("claude", "/w/shop/1-x", data.path());
        *r.others.lock().unwrap() = vec!["bbb-222".into()];
        assert_eq!(r.poll(), vec![Entry::User("writer".into())]);
        assert_eq!(r.session.lock().unwrap().as_deref(), Some("aaa-111"));
        // Claimed by another agent later (another task in the same folder): not read any further.
        *r.others.lock().unwrap() = vec!["bbb-222".into(), "aaa-111".into()];
        writeln!(
            fs::OpenOptions::new().append(true).open(dir.join("aaa-111.jsonl")).unwrap(),
            r#"{{"type":"user","timestamp":"{now}Z","message":{{"content":"theirs"}}}}"#
        )
        .unwrap();
        assert_eq!(r.poll(), Vec::new());
        assert_eq!(*r.session.lock().unwrap(), None);

        // 不像编号的（会被当成选项）不交出去。
        thread::sleep(Duration::from_millis(20));
        session("-rf", "odd");
        let mut r = reader("claude", "/w/shop/1-x", data.path());
        assert_eq!(r.poll(), vec![Entry::User("odd".into())]);
        assert_eq!(*r.session.lock().unwrap(), None);
    }

    /// 很快又恢复同一次会话：上次最后的几句不再读一遍（它们的时间在留的余量里）。
    #[test]
    fn resumed_session_is_read_from_where_it_was() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("projects").join(claude::dir_name(Path::new("/w/shop/1-x")));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("aaa-111.jsonl");
        let line = |text: &str| {
            format!(
                r#"{{"type":"user","timestamp":"{}Z","message":{{"content":"{text}"}}}}"#,
                utc_stamp(SystemTime::now())
            )
        };
        fs::write(&path, format!("{}\n", line("before"))).unwrap();
        let mut r = reader("claude", "/w/shop/1-x", data.path());
        r.own = Some("aaa-111".into());
        r.find_resumed();
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(format!("{}\n", line("after")).as_bytes())
            .unwrap();
        assert_eq!(r.poll(), vec![Entry::User("after".into())]);
    }

    /// The agent recorded the real path, Duolo has the one with a link in it.
    #[test]
    fn finds_sessions_recorded_under_the_real_path() {
        let data = tempfile::tempdir().unwrap();
        let place = tempfile::tempdir().unwrap();
        let real = duolo_core::paths::real(place.path()).unwrap().join("real");
        fs::create_dir(&real).unwrap();
        let link = place.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // A junction: a symbolic link needs rights most Windows users don't have.
        #[cfg(windows)]
        assert!(duolo_core::process::command("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&link, &real])
            .output()
            .unwrap()
            .status
            .success());
        let dir = data.path().join("projects").join(claude::dir_name(&real));
        fs::create_dir_all(&dir).unwrap();
        let line = format!(r#"{{"type":"user","timestamp":"{}Z","message":{{"content":"hello"}}}}"#, soon());
        fs::write(dir.join("s.jsonl"), format!("{line}\n")).unwrap();
        let mut r = Reader::new(super::format("claude").unwrap(), &link, data.path().to_path_buf(), SystemTime::now());
        assert_eq!(r.poll(), vec![Entry::User("hello".into())]);
    }

    #[test]
    fn codex_finds_an_old_session_it_resumes() {
        let data = tempfile::tempdir().unwrap();
        // 很久以前建的，不在最近几天的目录里。
        let old = data.path().join("sessions/2025/01/02");
        fs::create_dir_all(&old).unwrap();
        for day in ["2026/11/20", "2026/11/21", "2026/11/22"] {
            fs::create_dir_all(data.path().join("sessions").join(day)).unwrap();
        }
        let path = old.join("rollout-2025-01-02T10-00-00-01a2-7d60.jsonl");
        let now = soon();
        let head = r#"{"type":"session_meta","payload":{"id":"01a2-7d60","cwd":"/w/shop/2-y","source":"cli"}}"#;
        fs::write(&path, format!("{head}\n")).unwrap();
        let codex = super::format("codex").unwrap();
        assert_eq!(codex.session_id(&path).as_deref(), Some("01a2-7d60"));

        let mut r = reader("codex", "/w/shop/2-y", data.path());
        r.own = Some("01a2-7d60".into());
        r.find_resumed();
        let line = format!(
            r#"{{"timestamp":"{now}Z","type":"response_item","payload":{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"back"}}]}}}}"#
        );
        fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(format!("{line}\n").as_bytes()).unwrap();
        assert_eq!(r.poll(), vec![Entry::Agent("back".into())]);
        assert_eq!(r.session.lock().unwrap().as_deref(), Some("01a2-7d60"));
    }

    #[test]
    fn codex_skips_background_runs() {
        let data = tempfile::tempdir().unwrap();
        let day = data.path().join("sessions/2026/11/21");
        fs::create_dir_all(&day).unwrap();
        let now = soon();
        let session = |name: &str, source: &str, text: &str| {
            let mut f = File::create(day.join(name)).unwrap();
            // 第一行里有完整的系统提示词，很长。
            let long = "x".repeat(30 * 1024);
            writeln!(f, r#"{{"timestamp":"{now}Z","type":"session_meta","payload":{{"cwd":"/w/shop/2-y","source":"{source}","base_instructions":"{long}"}}}}"#).unwrap();
            writeln!(
                f,
                r#"{{"timestamp":"{now}Z","type":"response_item","payload":{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"{text}"}}]}}}}"#
            )
            .unwrap();
            writeln!(
                f,
                r#"{{"timestamp":"{now}Z","type":"response_item","payload":{{"type":"function_call","name":"shell","arguments":"{{\"command\":[\"pnpm\",\"test\"]}}"}}}}"#
            )
            .unwrap();
        };
        session("rollout-a.jsonl", "exec", "review");
        session("rollout-b.jsonl", "cli", "working");
        let mut r = reader("codex", "/w/shop/2-y", data.path());
        assert_eq!(
            r.poll(),
            vec![Entry::Agent("working".into()), Entry::Tool { tool: "shell".into(), target: "pnpm test".into() }]
        );
    }

    #[test]
    fn watching_stops_when_dropped() {
        let data = tempfile::tempdir().unwrap();
        let watch = Watch::start(
            super::format("claude").unwrap(),
            Path::new("/w/x"),
            data.path().to_path_buf(),
            Sessions::default(),
        );
        let stop = Arc::clone(&watch.stop);
        assert!(watch.take().is_empty());
        drop(watch);
        assert!(stop.load(Ordering::Relaxed));
        // 线程退出后只剩这一份。
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while Arc::strong_count(&stop) > 1 {
            assert!(std::time::Instant::now() < deadline, "线程没有停");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn pasted_text_is_the_users() {
        let pasted =
            "\n\n<pasted_content id=\"437c\">\nFirst line\nsecond line\n</pasted_content id=\"437c\">\n\nGo on";
        assert_eq!(user_text(pasted), Some(Entry::User("First line\nsecond line\n\n\nGo on".into())));
        assert_eq!(user_text("<system-reminder>x</system-reminder>"), None);
        assert_eq!(user_text("a <b> c"), Some(Entry::User("a <b> c".into())));
    }
}
