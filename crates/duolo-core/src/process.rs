//! 启动外部命令（git、claude、codex、语音识别…）时，按当前系统的规则找到可执行文件。
//!
//! Windows 上 npm 装的 `claude`、`codex` 实际是 `claude.cmd`，直接 `Command::new("claude")` 只会找 `.exe`，
//! 会报找不到命令。这里用 `which` 按 PATH 和 PATHEXT 查找，找不到时原样交给系统（报错由调用方处理）。

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{mpsc, Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

use crate::proctree::ProcessTree;

/// 结束命令时，最长等它的进程消失多久。
const KILL_WAIT: Duration = Duration::from_secs(2);

/// Directories looked in besides PATH: where agents' official install scripts put their commands (`~/.local/bin` and
/// the like; a script doesn't always change the shell's profile). After PATH, so they never shadow a command of the same
/// name in the user's own PATH (Orca learned that the hard way). Not set in this process's environment: other threads
/// may be reading it, and changing it then isn't safe.
static EXTRA_DIRS: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

/// Programs found where a desktop app carries them when nowhere else (the Codex CLI in Codex's app), used only when
/// the user installed none of their own. Only to find that program: the app's folder isn't put on any PATH, as it
/// holds other programs too. Looked up when asked, as Orca does: the app may be installed or updated (a Store app's
/// folder is named by its version) while Duolo runs.
static FALLBACKS: RwLock<Vec<Fallback>> = RwLock::new(Vec::new());

/// Where the user said a program is (Settings → Agents), by its name. Used when it is on no PATH and in none of
/// [`EXTRA_DIRS`], or the one there can't be run ([`is_unrunnable`]): one installed the usual way later goes ahead of it.
static CHOSEN: RwLock<Vec<(OsString, PathBuf)>> = RwLock::new(Vec::new());

/// Other programs that go by the same name, by that name: parts of the paths they live at (`/` between folders, any
/// case). An old Antigravity IDE put its launcher on the PATH as `agy`, now the name of Antigravity's CLI: found
/// first, it would open the editor in place of the agent. See [`set_namesakes`].
static NAMESAKES: RwLock<Vec<(OsString, Vec<String>)>> = RwLock::new(Vec::new());

/// Folders a program is looked for in last: the Nodes nvm has, each with the commands npm installed with it. What is
/// found there gets its own folder first on its PATH ([`search_path_for`]), so it runs with the Node it was installed
/// for (as Orca does), unless the user's own PATH has that folder: its order is theirs.
static LOOKUP_DIRS: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

/// A folder that isn't there, see [`resolve`].
const NOWHERE: &str = if cfg!(windows) { r"C:\duolo-not-found" } else { "/duolo-not-found" };

/// The most a script that only starts another program is expected to hold ([`leads_to`]).
const WRAPPER_MAX: u64 = 4096;

/// How long where a fallback was found (or not) is trusted before looking again (Orca's figure).
const FALLBACK_TTL: Duration = Duration::from_secs(30);

type Locate = Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

struct Fallback {
    program: OsString,
    /// What `locate` works from, to tell the same one given again.
    declared: Vec<String>,
    /// Where the program may be, in order.
    locate: Locate,
    /// The last answer, and when.
    found: Mutex<Option<(Instant, Option<PathBuf>)>>,
}

impl Fallback {
    fn find(&self) -> Option<PathBuf> {
        let mut found = self.found.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, path)) = found.as_ref() {
            if at.elapsed() < FALLBACK_TTL && path.as_ref().is_none_or(|p| p.is_file()) {
                return path.clone();
            }
        }
        let path = (self.locate)().into_iter().find(|p| p.is_file());
        *found = Some((Instant::now(), path.clone()));
        path
    }
}

/// What the user's login shell sets, when it was read after other threads started (`duolo_host::shell_env::start`):
/// given to the processes started from then on, not set in this process (changing its environment then isn't safe).
#[derive(Default)]
struct ShellEnv {
    /// The PATH children get, in place of this process's.
    path: Option<OsString>,
    /// Variables children get on top of this process's.
    vars: Vec<(OsString, OsString)>,
    /// Variables this process has (from the last run's cache) that the shell no longer sets.
    removed: Vec<OsString>,
    /// False while the first read is still going (see [`wait_for_shell_env`]).
    settled: bool,
    /// False until it was read, or the second read failed too (see [`await_shell_env_to_resume`]).
    retried: bool,
}

static SHELL_ENV: Mutex<ShellEnv> =
    Mutex::new(ShellEnv { path: None, vars: Vec::new(), removed: Vec::new(), settled: true, retried: true });
static SHELL_SETTLED: Condvar = Condvar::new();

fn shell_env() -> std::sync::MutexGuard<'static, ShellEnv> {
    SHELL_ENV.lock().unwrap_or_else(|p| p.into_inner())
}

/// The login shell is being read in the background: [`wait_for_shell_env`] waits until it settles.
pub fn expect_shell_env() {
    let mut env = shell_env();
    env.settled = false;
    env.retried = false;
}

/// What the login shell set, for the processes started from now on; also settles the first read.
pub fn set_shell_env(path: Option<OsString>, vars: Vec<(OsString, OsString)>, removed: Vec<OsString>) {
    *shell_env() = ShellEnv { path, vars, removed, settled: true, retried: true };
    forget_found(None);
    SHELL_SETTLED.notify_all();
}

/// The first read is over without an answer (the shell was too slow): nothing more to wait for; a later answer
/// still comes through [`set_shell_env`].
pub fn settle_shell_env() {
    shell_env().settled = true;
    SHELL_SETTLED.notify_all();
}

/// The second read is over without an answer too: agents to resume don't wait any longer; a later answer still comes
/// through [`set_shell_env`].
pub fn give_up_shell_env() {
    let mut env = shell_env();
    env.settled = true;
    env.retried = true;
    SHELL_SETTLED.notify_all();
}

/// Waits, at most `max`, until the login shell's first read has settled; whether it has. Called before starting what
/// needs the user's variables (an agent, a terminal: API keys, proxies), never while holding the engine's lock.
pub fn wait_for_shell_env(max: Duration) -> bool {
    wait_for_shell(max, |env| env.settled)
}

fn wait_for_shell(max: Duration, over: fn(&ShellEnv) -> bool) -> bool {
    let guard = shell_env();
    let (guard, _) = SHELL_SETTLED.wait_timeout_while(guard, max, |env| !over(env)).unwrap_or_else(|p| p.into_inner());
    over(&guard)
}

/// The longest starting an agent or a terminal waits for the login shell's first read ([`await_shell_env`]): the read
/// itself gives up then (`duolo_host::shell_env`).
pub const SHELL_ENV_WAIT: Duration = Duration::from_secs(5);

/// Waits for the login shell's first read ([`SHELL_ENV_WAIT`] at most) before starting what needs the user's variables:
/// an agent, a terminal. At once where it isn't read late (Windows, `duolo serve`, tests). Never while holding the
/// engine's lock.
pub fn await_shell_env() -> bool {
    wait_for_shell_env(SHELL_ENV_WAIT)
}

/// The longest an agent to resume waits ([`await_shell_env_to_resume`]): both reads give up before (5 s and 30 s, see
/// `duolo_host::shell_env`).
const SHELL_ENV_RESUME_WAIT: Duration = Duration::from_secs(40);

/// As [`await_shell_env`], but also waits for the second read when the first was too slow: before resuming the agents
/// that ran when Duolo restarted. Nobody asked for them just now, and one started without the user's proxy or API keys
/// keeps failing until it is started again, with nothing to say why.
pub fn await_shell_env_to_resume() -> bool {
    wait_for_shell(SHELL_ENV_RESUME_WAIT, |env| env.retried)
}

/// Whether the login shell's first or second read is still going: [`await_shell_env_to_resume`] would wait.
pub fn is_shell_env_being_read() -> bool {
    !shell_env().retried
}

/// The variables to give a child on top of this process's, and those to take out of it (see [`ShellEnv`]).
pub fn shell_env_vars() -> (Vec<(OsString, OsString)>, Vec<OsString>) {
    let env = shell_env();
    (env.vars.clone(), env.removed.clone())
}

/// A variable as the processes started now see it: what the login shell set when it was read late, this process's
/// otherwise; PATH is the one they look in ([`search_path`]). For what Duolo reads as an agent would (where it keeps
/// its data).
pub fn var_os(name: &str) -> Option<OsString> {
    if name == "PATH" {
        return search_path().or_else(|| std::env::var_os("PATH"));
    }
    let env = shell_env();
    if let Some((_, value)) = env.vars.iter().find(|(var, _)| var == name) {
        return Some(value.clone());
    }
    if env.removed.iter().any(|var| var == name) {
        return None;
    }
    drop(env);
    std::env::var_os(name)
}

/// The PATH a child looks in: the login shell's when it was read late, this process's otherwise.
fn base_path() -> OsString {
    shell_env().path.clone().or_else(|| std::env::var_os("PATH")).unwrap_or_default()
}

/// Also looks in these directories, see [`EXTRA_DIRS`].
pub fn add_search_dirs(dirs: impl IntoIterator<Item = PathBuf>) {
    let mut extra = EXTRA_DIRS.write().unwrap_or_else(|p| p.into_inner());
    let before = extra.len();
    for dir in dirs {
        if !dir.as_os_str().is_empty() && !extra.contains(&dir) {
            extra.push(dir);
        }
    }
    let added = extra.len() > before;
    drop(extra);
    if added {
        forget_found(None);
    }
}

/// Looks in `dirs` last, without putting them on a child's PATH. See [`LOOKUP_DIRS`].
pub fn add_lookup_dirs(dirs: impl IntoIterator<Item = PathBuf>) {
    let mut lookup = LOOKUP_DIRS.write().unwrap_or_else(|p| p.into_inner());
    let before = lookup.len();
    for dir in dirs {
        if !dir.as_os_str().is_empty() && !lookup.contains(&dir) {
            lookup.push(dir);
        }
    }
    let added = lookup.len() > before;
    drop(lookup);
    if added {
        forget_found(None);
    }
}

/// Finds `program` at the first of the paths `locate` gives that exists, when it is found nowhere else; replaces
/// what was given for it before. See [`FALLBACKS`]. `declared` is what `locate` works from: the same again changes
/// nothing. The agents are read again under the engine's lock, and forgetting where the program is would have it looked
/// for there.
pub fn set_fallback(
    program: impl Into<OsString>,
    declared: Vec<String>,
    locate: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static,
) {
    let program = program.into();
    let mut fallbacks = FALLBACKS.write().unwrap_or_else(|p| p.into_inner());
    if fallbacks.iter().any(|f| f.program == program && f.declared == declared) {
        return;
    }
    let fallback = Fallback { program: program.clone(), declared, locate: Box::new(locate), found: Mutex::new(None) };
    fallbacks.retain(|f| f.program != fallback.program);
    fallbacks.push(fallback);
    drop(fallbacks);
    forget_found(Some(&program));
}

/// Register an agent command and the locations of unrelated programs with the same name.
/// Even with an empty list, automatic discovery in WSL skips Windows PATH entries for the agent.
pub fn set_namesakes(program: impl Into<OsString>, paths: Vec<String>) {
    let program = program.into();
    let paths: Vec<String> = paths.iter().map(|p| comparable(p)).collect();
    let mut namesakes = NAMESAKES.write().unwrap_or_else(|p| p.into_inner());
    if namesakes.iter().any(|(name, known)| *name == program && *known == paths) {
        return;
    }
    namesakes.retain(|(name, _)| *name != program);
    namesakes.push((program.clone(), paths));
    drop(namesakes);
    forget_found(Some(&program));
}

/// The file at `path` is another program that goes by the name of `program` ([`set_namesakes`]).
pub fn is_namesake(program: impl AsRef<OsStr>, path: &std::path::Path) -> bool {
    namesakes(program.as_ref()).is_some_and(|paths| leads_to(path, &paths))
}

fn namesakes(program: &OsStr) -> Option<Vec<String>> {
    let namesakes = NAMESAKES.read().unwrap_or_else(|p| p.into_inner());
    namesakes.iter().find(|(name, _)| name == program).map(|(_, paths)| paths.clone())
}

/// WSL puts the PATH of Windows after its own: npm's commands there are scripts without an extension, which look
/// runnable but start a Windows Node, or none. A link or script of the user's own to one is theirs to use.
fn on_windows_drive(path: &std::path::Path, drives: &[String]) -> bool {
    drives.iter().any(|drive| path.starts_with(drive))
}

/// `program`, found at `path`, is Windows' own: found by its name, not given as a path, which the user means.
fn is_windows_own(program: &OsStr, path: &std::path::Path, drives: &[String]) -> bool {
    std::path::Path::new(program).components().count() == 1 && on_windows_drive(path, drives)
}

/// Where this WSL distro has the Windows drives; none anywhere else.
fn windows_drives() -> &'static [String] {
    static DRIVES: LazyLock<Vec<String>> = LazyLock::new(|| {
        let table = cfg!(target_os = "linux").then(|| std::fs::read_to_string("/proc/mounts").ok()).flatten();
        table.map(|table| drive_mounts(&table)).unwrap_or_default()
    });
    &DRIVES
}

/// Windows drive mount points from the distro's live mount table. WSL 1 exposes drvfs directly;
/// WSL 2 exports it over 9p. procfs escapes whitespace and backslashes in mount points.
pub fn drive_mounts(table: &str) -> Vec<String> {
    table
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let source = fields.next()?;
            let mount = fields.next()?;
            let fs = fields.next()?;
            if !(fs == "drvfs" || (fs == "9p" && fields.next()?.contains("aname=drvfs")))
                || source.as_bytes().get(1) != Some(&b':')
            {
                return None;
            }
            Some(mount.replace(r"\040", " ").replace(r"\011", "\t").replace(r"\012", "\n").replace(r"\134", "\\"))
        })
        .collect()
}

fn comparable(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}

/// `path` is, links to or is a small script naming (Homebrew's wrapper) a file with one of `parts` in its path.
fn leads_to(path: &std::path::Path, parts: &[String]) -> bool {
    if parts.is_empty() {
        return false;
    }
    let names = |text: &str| {
        let text = comparable(text);
        parts.iter().any(|part| text.contains(part.as_str()))
    };
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let wrapper = || {
        let small = std::fs::metadata(&real).is_ok_and(|meta| meta.is_file() && meta.len() <= WRAPPER_MAX);
        small.then(|| std::fs::read(&real).ok()).flatten()
    };
    names(&path.to_string_lossy())
        || names(&real.to_string_lossy())
        || wrapper().is_some_and(|text| {
            let text = String::from_utf8_lossy(&text);
            // A shell script may escape a path's spaces.
            names(&text) || names(&text.replace("\\ ", " "))
        })
}

/// The user says `program` is the file at `path`, whatever it is called; None takes that back. See [`CHOSEN`].
pub fn set_chosen(program: impl Into<OsString>, path: Option<PathBuf>) {
    let program = program.into();
    let mut chosen = CHOSEN.write().unwrap_or_else(|p| p.into_inner());
    chosen.retain(|(name, _)| *name != program);
    chosen.extend(path.map(|path| (program.clone(), path)));
    drop(chosen);
    forget_found(Some(&program));
}

/// Where the user said `program` is, when that is the one in use. As last looked for ([`find_known`]).
pub fn chosen_in_use(program: impl AsRef<OsStr>) -> Option<PathBuf> {
    let program = program.as_ref();
    chosen(program).filter(|path| find_known(program).as_ref() == Some(path))
}

fn chosen(program: &OsStr) -> Option<PathBuf> {
    let chosen = CHOSEN.read().unwrap_or_else(|p| p.into_inner());
    chosen.iter().find(|(name, _)| name == program).map(|(_, path)| path.clone()).filter(|path| path.is_file())
}

/// `program` in the folder of one the user chose, which is on the PATH of what Duolo starts too ([`search_path`]):
/// `dsh` beside the `dsh-tui` they pointed at.
fn beside_chosen(program: &OsStr) -> Option<PathBuf> {
    let chosen = CHOSEN.read().unwrap_or_else(|p| p.into_inner());
    let files = chosen.iter().map(|(_, path)| path).filter(|path| path.is_file());
    let dirs: Vec<PathBuf> = files.filter_map(|path| Some(path.parent()?.to_path_buf())).collect();
    drop(chosen);
    let paths = (!dirs.is_empty()).then(|| std::env::join_paths(dirs).ok()).flatten()?;
    which::which_in(program, Some(paths), std::env::current_dir().ok()?).ok()
}

/// Whether `program` is found only where a desktop app carries it ([`set_fallback`]): it isn't the user's own to
/// update there.
pub fn found_in_app(program: impl AsRef<OsStr>) -> bool {
    let program = program.as_ref();
    find(program).is_some_and(|path| fallback(program).as_ref() == Some(&path))
}

fn fallback(program: &OsStr) -> Option<PathBuf> {
    let same = |name: &OsStr| if cfg!(windows) { name.eq_ignore_ascii_case(program) } else { name == program };
    let fallbacks = FALLBACKS.read().unwrap_or_else(|p| p.into_inner());
    fallbacks.iter().find(|f| same(&f.program)).and_then(Fallback::find)
}

/// A child's PATH: the login shell's PATH (see [`ShellEnv`]) or this process's, then [`EXTRA_DIRS`], then the folders
/// of the programs the user chose ([`CHOSEN`]: a portable Node has its commands beside it). Otherwise a command
/// found in those directories still can't find the others it runs itself (`#!/usr/bin/env node` looking for node).
/// None when it would be this process's own (inherited as it is).
pub fn search_path() -> Option<OsString> {
    let extra = EXTRA_DIRS.read().unwrap_or_else(|p| p.into_inner());
    let late = shell_env().path.is_some();
    let current = base_path();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&current).collect();
    let before = dirs.len();
    let chosen = CHOSEN.read().unwrap_or_else(|p| p.into_inner());
    let chosen = chosen.iter().filter(|(_, path)| path.is_file()).filter_map(|(_, path)| path.parent());
    for dir in extra.iter().map(PathBuf::as_path).chain(chosen) {
        if !dirs.iter().any(|d| d == dir) {
            dirs.push(dir.to_path_buf());
        }
    }
    (late || dirs.len() > before).then(|| std::env::join_paths(dirs).ok()).flatten()
}

/// [`search_path`] for the program at `path`: with its own folder first when it is one of [`LOOKUP_DIRS`] that the
/// user's own PATH doesn't have.
pub fn search_path_for(path: &std::path::Path) -> Option<OsString> {
    let shared = search_path();
    let lookup = LOOKUP_DIRS.read().unwrap_or_else(|p| p.into_inner());
    let theirs = |dir: &std::path::Path| std::env::split_paths(&base_path()).any(|d| d == dir);
    let Some(own) = path.parent().filter(|dir| lookup.iter().any(|d| d == dir) && !theirs(dir)) else {
        return shared;
    };
    let rest = shared.or_else(|| std::env::var_os("PATH")).unwrap_or_default();
    std::env::join_paths(std::iter::once(own.to_path_buf()).chain(std::env::split_paths(&rest))).ok()
}

/// Where programs were found (or that they weren't) when last looked for. Looking for one tries every directory of the
/// PATH with every extension: 100 ms and more on some Windows computers, longest for a program that isn't there.
/// Nothing looks again on a timer: every [`find`] (an environment check, a start) leaves its answer here.
#[derive(Default)]
struct Found {
    /// Raised by [`forget_found`] for all: a search that started before it doesn't leave its answer.
    generation: u64,
    /// When [`forget_found`] was last told of one program: the same, for searches of that one only.
    forgotten: HashMap<OsString, Instant>,
    /// When each was looked for (the search's start), and the answer.
    programs: HashMap<OsString, (Instant, Option<PathBuf>)>,
}

impl Found {
    /// Keeps the answer of a search that began at `started`, in `generation`; not over one that began later: a program
    /// installed in between would be missing again.
    fn keep(&mut self, program: &OsStr, generation: u64, started: Instant, path: Option<PathBuf>) {
        let newer = self.programs.get(program).is_some_and(|(at, _)| *at > started);
        let forgotten = self.forgotten.get(program).is_some_and(|at| *at >= started);
        if self.generation == generation && !forgotten && !newer {
            self.programs.insert(program.to_os_string(), (started, path));
        }
    }
}

/// How long [`resolve`] trusts where a program was found: starting an agent asks for the same one several times over.
const JUST_FOUND: Duration = Duration::from_secs(10);

fn found_cache() -> MutexGuard<'static, Found> {
    static FOUND: LazyLock<Mutex<Found>> = LazyLock::new(Default::default);
    FOUND.lock().unwrap_or_else(|p| p.into_inner())
}

/// The places looked in changed, for `only` this program or for all: they are looked for again when next asked for.
fn forget_found(only: Option<&OsStr>) {
    let mut found = found_cache();
    match only {
        Some(program) => {
            found.programs.remove(program);
            found.forgotten.insert(program.to_os_string(), Instant::now());
        }
        None => {
            found.generation += 1;
            found.programs.clear();
        }
    }
}

/// `program` may have just been installed or moved: looked for again when next asked for. Looks for nothing itself.
pub fn forget(program: impl AsRef<OsStr>) {
    found_cache().programs.remove(program.as_ref());
}

/// Each of `programs` was looked for already: [`find_known`] answers at once.
pub fn all_known<'a>(programs: impl IntoIterator<Item = &'a str>) -> bool {
    let found = found_cache();
    programs.into_iter().all(|p| found.programs.contains_key(OsStr::new(p)))
}

/// The full path of an executable; None when it isn't found. Looks through the PATH every time: for every agent at
/// once, or under the engine's lock, use [`find_known`].
pub fn find(program: impl AsRef<OsStr>) -> Option<PathBuf> {
    let program = program.as_ref();
    let (generation, started) = (found_cache().generation, Instant::now());
    let path = search(program);
    found_cache().keep(program, generation, started, path.clone());
    path
}

/// [`find`] as last answered: looks through the PATH only for a program never looked for, or gone from where it was.
/// One installed since is missed until something asks [`find`].
pub fn find_known(program: impl AsRef<OsStr>) -> Option<PathBuf> {
    let program = program.as_ref();
    let known = found_cache().programs.get(program).map(|(_, path)| path.clone());
    match known {
        Some(path) if path.as_ref().is_none_or(|path| path.is_file()) => path,
        _ => find(program),
    }
}

/// Looks for those of `programs` never looked for, a few at once, so that [`find_known`] answers at once afterwards:
/// called before taking the engine's lock. Costs next to nothing once they are known.
pub fn look_up<'a>(programs: impl IntoIterator<Item = &'a str>) {
    const AT_ONCE: usize = 4;
    /// Two callers at once don't look for the same ones twice.
    static LOOKING: Mutex<()> = Mutex::new(());
    let unknown = |programs: Vec<&'a str>| -> Vec<&'a str> {
        let found = found_cache();
        programs.into_iter().filter(|p| !found.programs.contains_key(OsStr::new(p))).collect()
    };
    let asked = unknown(programs.into_iter().collect());
    if asked.is_empty() {
        return;
    }
    let _looking = LOOKING.lock().unwrap_or_else(|p| p.into_inner());
    let asked = unknown(asked);
    std::thread::scope(|scope| {
        for part in asked.chunks(asked.len().div_ceil(AT_ONCE).max(1)) {
            scope.spawn(move || part.iter().for_each(|program| drop(find(program))));
        }
    });
}

thread_local! {
    static SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static COMMANDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often this thread looked through the PATH, for tests of what must not.
pub fn searches() -> usize {
    SEARCHES.get()
}

/// How often this thread looked through the PATH or got a program ready to run ([`command`]): what must not happen
/// under the engine's lock (`duolo_engine::held` counts it).
pub fn slow_calls() -> usize {
    SEARCHES.get() + COMMANDS.get()
}

fn search(program: &OsStr) -> Option<PathBuf> {
    SEARCHES.set(SEARCHES.get() + 1);
    pick(program, |path| !is_unrunnable(path))
}

/// The first of `program`'s [`candidates`] that `runs`; when none does, the first one: there, but broken.
fn pick(program: &OsStr, mut runs: impl FnMut(&std::path::Path) -> bool) -> Option<PathBuf> {
    // The same folder may be on more than one list.
    let mut seen: Vec<PathBuf> = Vec::new();
    for path in candidates(program) {
        if seen.contains(&path) {
            continue;
        }
        if runs(&path) {
            return Some(path);
        }
        seen.push(path);
    }
    seen.into_iter().next()
}

/// The files `program` may be, in order, each place looked in only when the ones before it didn't do: those installed,
/// the one the user said, the one a desktop app keeps up to date, those an older Node still has.
fn candidates(program: &OsStr) -> impl Iterator<Item = PathBuf> + '_ {
    let exclusions = namesakes(program);
    let within = move |dirs: OsString| -> Vec<PathBuf> {
        let own = |path: &PathBuf| {
            exclusions
                .as_ref()
                .is_none_or(|paths| !is_windows_own(program, path, windows_drives()) && !leads_to(path, paths))
        };
        // Gone when Duolo was started in a folder deleted since: only relative places need it.
        let cwd = std::env::current_dir().unwrap_or_else(|_| NOWHERE.into());
        which::which_in_all(program, Some(dirs), cwd).map(|found| found.filter(own).collect()).unwrap_or_default()
    };
    let within = std::rc::Rc::new(within);
    let listed = |dirs: &RwLock<Vec<PathBuf>>| {
        let dirs = dirs.read().unwrap_or_else(|p| p.into_inner());
        (!dirs.is_empty()).then(|| std::env::join_paths(dirs.iter()).ok()).flatten()
    };
    let find = std::rc::Rc::clone(&within);
    let installed = std::iter::once_with(|| shell_env().path.clone())
        .chain(std::iter::once_with(|| Some(std::env::var_os("PATH").unwrap_or_else(|| NOWHERE.into()))))
        .chain(std::iter::once_with(move || listed(&EXTRA_DIRS)))
        .flatten()
        .flat_map(move |dirs| find(dirs));
    // A file explicitly selected in WSL has already passed its CLI probe, even on a Windows drive.
    let chosen = move || chosen(program).filter(|path| !is_namesake(program, path));
    let other_node = std::iter::once_with(move || listed(&LOOKUP_DIRS)).flatten().flat_map(move |dirs| within(dirs));
    installed
        .chain(std::iter::once_with(chosen).flatten())
        .chain(
            std::iter::once_with(move || beside_chosen(program).filter(|path| !is_namesake(program, path))).flatten(),
        )
        .chain(std::iter::once_with(move || fallback(program)).flatten())
        .chain(other_node)
}

/// Looks for `program` anew, asking each file it may be whether it `runs`, up to the first that does: what an
/// environment check does, so that one repaired since is used again. What it `runs` is for the caller to run and note
/// ([`ask`]). Not under the engine's lock.
pub fn settle(program: impl AsRef<OsStr>, runs: impl FnMut(&std::path::Path) -> bool) -> Option<PathBuf> {
    let program = program.as_ref();
    let (generation, started) = (found_cache().generation, Instant::now());
    SEARCHES.set(SEARCHES.get() + 1);
    let path = pick(program, runs);
    found_cache().keep(program, generation, started, path.clone());
    // What it `runs` told may have had it forgotten: left to whoever asks next, it would be looked for under the lock.
    let known = found_cache().programs.contains_key(program);
    if known {
        path
    } else {
        find(program)
    }
}

/// The file at `path` was found not to run, and hasn't changed since ([`ask`], [`set_runs`]).
pub fn is_unrunnable(path: &std::path::Path) -> bool {
    Place::anywhere(path).runs() == Some(false)
}

/// The file `program` was found at was seen to run, and hasn't changed since.
pub fn seen_to_run(program: &str) -> bool {
    Place::anywhere(file_of(program)).runs() == Some(true)
}

/// The file at `path` can or can't be run, as just seen. Programs it may be are looked for again when that is news.
pub fn set_runs(path: &std::path::Path, runs: bool) {
    if !Place::anywhere(path).set_runs(runs) {
        return;
    }
    let chosen = CHOSEN.read().unwrap_or_else(|p| p.into_inner()).clone();
    let found = found_cache().programs.iter().map(|(name, (_, at))| (name.clone(), at.clone())).collect::<Vec<_>>();
    let found = found.into_iter().filter(|(_, at)| at.as_deref() == Some(path)).map(|(name, _)| name);
    let chosen = chosen.into_iter().filter(|(_, at)| at == path).map(|(name, _)| name);
    for name in found.chain(chosen) {
        forget_found(Some(&name));
    }
}

/// Where a Microsoft Store app is installed, by its package family (`OpenAI.Codex_2p2nqsd0c76g0`): the newest
/// version's folder under `WindowsApps`, which can't be listed but can be read. None elsewhere, or when it isn't
/// installed for this user.
pub fn store_package_root(family: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use crate::win_registry::Key;
        use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;
        // Only `Packages` is there on every Windows (some have no `Families` beside it).
        const PACKAGES: &str =
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
        let packages = Key::open(HKEY_CURRENT_USER, PACKAGES)?;
        let mut names: Vec<String> =
            packages.subkeys().into_iter().filter(|name| package_family(name).as_deref() == Some(family)).collect();
        // `Name_1.2.3.0_x64__publisher`: the newest version first.
        let version = |name: &String| -> Vec<u64> {
            name.split('_').nth(1).unwrap_or_default().split('.').filter_map(|n| n.parse().ok()).collect()
        };
        names.sort_by_key(|name| std::cmp::Reverse(version(name)));
        names.iter().find_map(|name| {
            let root = packages.child(name)?.string("PackageRootFolder")?;
            Some(PathBuf::from(root.trim())).filter(|dir| dir.is_dir())
        })
    }
    #[cfg(not(windows))]
    {
        let _ = family;
        None
    }
}

/// A package's family from its full name: `Name_1.2.3.0_x64__publisher` (name, version, architecture, resource,
/// publisher) → `Name_publisher`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn package_family(full_name: &str) -> Option<String> {
    let parts: Vec<&str> = full_name.split('_').collect();
    let [name, _, _, _, publisher] = parts[..] else { return None };
    Some(format!("{name}_{publisher}"))
}

/// The full path of an executable; the name as given when it isn't found. One just found is not looked for again
/// ([`JUST_FOUND`]); one that wasn't always is, as it may have been installed since. By its name alone the system would
/// still start a namesake the search passed over ([`set_namesakes`]): for a program with those, a path where nothing is.
pub fn resolve(program: impl AsRef<OsStr>) -> PathBuf {
    let program = program.as_ref();
    find_to_run(program).unwrap_or_else(|| match may_have_namesakes(program) {
        true => std::path::Path::new(NOWHERE).join(program),
        false => PathBuf::from(program),
    })
}

fn may_have_namesakes(program: &OsStr) -> bool {
    namesakes(program).is_some_and(|paths| !paths.is_empty() || !windows_drives().is_empty())
}

/// Finds `program` and what it runs through (what is behind an npm shim) before it is started under the engine's lock:
/// there [`resolve`] then has them at hand.
pub fn find_before_start(program: impl AsRef<OsStr>) {
    npm_shim(&resolve(program));
}

/// Where `program` is, looked for unless that was just done ([`find_before_start`]).
pub fn find_to_run(program: impl AsRef<OsStr>) -> Option<PathBuf> {
    let program = program.as_ref();
    let known = found_cache().programs.get(program).cloned();
    match known {
        Some((at, Some(path))) if at.elapsed() < JUST_FOUND && path.is_file() => Some(path),
        _ => find(program),
    }
}

/// As `Command::new`, but finds the executable by the system's rules first, and gives it the login shell's variables
/// read late (see [`ShellEnv`]); on Windows, no console window pops up.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    command_at(&resolve(program))
}

/// [`command`] for the file a program was found at.
fn command_at(program: &std::path::Path) -> Command {
    COMMANDS.set(COMMANDS.get() + 1);
    let path = search_path_for(program);
    let mut cmd = match npm_shim(program) {
        Some((program, script)) => {
            let mut cmd = native_command(program);
            cmd.args(script);
            cmd
        }
        None => native_command(program),
    };
    if let Some(path) = path {
        cmd.env("PATH", path);
    }
    let (vars, removed) = shell_env_vars();
    cmd.envs(vars);
    for name in removed {
        cmd.env_remove(name);
    }
    cmd
}

fn native_command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 桌面应用自己没有控制台，不加这个标志每运行一次 git 都会闪一个黑窗口。
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    cmd
}

/// 运行一次就退出的命令：给它一段提示词，结果从 stdout 读。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OneShot {
    pub argv: Vec<String>,
    /// 放在提示词前面的参数（一般是 `--`），见 [`prompt_args`]。
    pub separator: Option<String>,
    /// Gives the prompt as one argument, joined to this flag (`--prompt=`), in place of `separator`: for commands
    /// whose prompt option would take a prompt starting with `-` for another option.
    pub prompt_flag: Option<String>,
    /// 提示词改从标准输入给时追加的参数。
    pub stdin_args: Vec<String>,
    /// 不传给它的环境变量。
    pub env_remove: Vec<String>,
    /// 要设置的环境变量。
    pub env: Vec<(String, String)>,
    /// 运行前关掉不在允许名单里的功能（见 [`FeatureGate`]）。
    pub features: Option<FeatureGate>,
    /// MCP servers run outside the sandbox. Verify they are all off before spawning.
    pub mcp_servers: Option<FeatureGate>,
    /// Leaves out the arguments of [`OneShot::argv`] its version doesn't take (see [`VersionGate`]).
    pub versions: Option<VersionGate>,
    /// Small files it is pointed at (name, content), e.g. a settings file that turns hooks off: written under
    /// Duolo's data folder before it runs, and `{files}` in [`OneShot::env`] values and in its arguments is that
    /// folder.
    pub files: Vec<(String, String)>,
}

/// Arguments only some versions of a program take: one it doesn't know makes it refuse to run. The version is asked for
/// where the command is run, not where it is put together: that is done under the engine's lock, maybe before any
/// environment check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionGate {
    /// The arguments that make it say its version.
    pub ask: Vec<String>,
    /// Argument → the first version that takes it.
    pub since: std::collections::BTreeMap<String, String>,
    /// Argument → the first version that no longer takes it.
    pub until: std::collections::BTreeMap<String, String>,
}

impl VersionGate {
    /// `version` takes `arg`. One that can't be read counts as a current one.
    pub fn takes(&self, arg: &str, version: Option<&str>) -> bool {
        let older = |than: &String| version.is_some_and(|v| crate::text::is_older(v, than));
        !self.since.get(arg).is_some_and(older) && self.until.get(arg).is_none_or(older)
    }
}

/// Where [`OneShot::files`] are written: `<base>/<hash of the files>/`, rewritten when they differ. Private to
/// the user (unlike a shared temporary folder, nobody else can put their own file there first). Each write goes
/// to a temporary file of its own and replaces the file at once, so two runs writing the same file at the same
/// time both find it. Fails with the path that could not be written.
pub fn write_files(
    base: &std::path::Path,
    files: &[(String, String)],
) -> Result<std::path::PathBuf, (std::path::PathBuf, io::Error)> {
    use std::hash::{Hash, Hasher};
    // Absolute: the program may run in another folder (a review runs in its copy of the repository).
    let base = std::path::absolute(base).map_err(|err| (base.to_path_buf(), err))?;
    let mut hasher = std::hash::DefaultHasher::new();
    files.hash(&mut hasher);
    let dir = base.join(format!("{:016x}", hasher.finish()));
    let at = |path: &std::path::Path| {
        let path = path.to_path_buf();
        move |err| (path, err)
    };
    std::fs::create_dir_all(&dir).map_err(at(&dir))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(at(&dir))?;
    }
    for (name, content) in files {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).is_ok_and(|old| old == *content) {
            continue;
        }
        static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp = dir.join(format!(".{name}.{}.{n}", std::process::id()));
        std::fs::write(&temp, content).map_err(at(&path))?;
        crate::store::replace_file(&temp, &path).map_err(at(&path))?;
    }
    Ok(dir)
}

/// 只留下允许的功能：运行前先问程序开着哪些功能，不在 `allow` 里的都用 `disable` 关掉。
/// 程序以后新加的功能（例如连到云端的工具）也就默认关着，不用每次升级都补名单。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeatureGate {
    /// 列出功能的参数（跟在程序后面）。输出每行 `<功能名> … <true|false>`，最后一列是开没开。
    pub list: Vec<String>,
    pub allow: Vec<String>,
    /// 关掉一个功能的参数，`{feature}` 换成功能名。
    pub disable: Vec<String>,
    /// Run options that also apply to the MCP listing, each followed by its value.
    pub config_flags: Vec<String>,
    /// Diagnostic for a listed server without a configured transport, and the extra arguments to supply it.
    pub missing_transport: String,
    pub fallback: Vec<String>,
}

mod known;
mod mcp;
#[cfg(test)]
mod mcp_tests;

use known::Place;

impl FeatureGate {
    /// Version-keyed features retain their best-effort compatibility checks.
    fn disable_args(&self, program: &str, asked: &Asked<'_>) -> Vec<String> {
        let listing = asked.said(&self.list);
        if listing.is_none() {
            eprintln!("cannot list what to turn off with {program} {}: running it as it is", self.list.join(" "));
        }
        let names: Vec<String> = listing
            .map(|out| parse_enabled(&out))
            .unwrap_or_default()
            .into_iter()
            .filter(|name| !self.allow.contains(name))
            .collect();
        self.accepted(program, asked, names).iter().flat_map(|name| self.args_for(name)).collect()
    }

    fn args_for(&self, name: &str) -> Vec<String> {
        self.disable.iter().map(|arg| arg.replace("{feature}", name)).collect()
    }

    /// The features in `names` the program lets these arguments turn off: the listing is run again with all of them
    /// after it, and when that fails, with halves of them until the refused ones are found. Remembered per version of the program, like the listing.
    fn accepted(&self, program: &str, asked: &Asked<'_>, names: Vec<String>) -> Vec<String> {
        let with = |names: &[String]| -> Vec<String> {
            self.list.iter().cloned().chain(names.iter().flat_map(|name| self.args_for(name))).collect()
        };
        let all = with(&names);
        if names.is_empty() || asked.place.said(&all).is_some() {
            return names;
        }
        if let Some(found) = asked.place.accepted(&all) {
            return found;
        }
        let kept = match asked.takes(&all) {
            Some(true) => return names,
            // Didn't finish: run as before, with all of them, and don't wait for it again on every run.
            None => names,
            Some(false) => Self::refusing(program, names, &|part: &[String]| asked.takes(&with(part)) != Some(false)),
        };
        asked.place.accept(all, kept.clone());
        kept
    }

    /// `names` without the ones `ok` refuses, the whole set having been refused already: halves that pass are kept
    /// whole, so finding the one or two refused takes a few runs, not one per feature. When every one is refused:
    /// the check itself may be broken, so keep the settings and let the run fail.
    fn refusing(program: &str, names: Vec<String>, ok: &dyn Fn(&[String]) -> bool) -> Vec<String> {
        fn split(names: &[String], ok: &dyn Fn(&[String]) -> bool) -> Vec<String> {
            if names.len() == 1 {
                return Vec::new();
            }
            let (a, b) = names.split_at(names.len() / 2);
            let keep = |part: &[String]| if ok(part) { part.to_vec() } else { split(part, ok) };
            [keep(a), keep(b)].concat()
        }
        let kept = split(&names, ok);
        if kept.is_empty() && names.len() > 1 {
            eprintln!("{program} refused every setting to turn features off; turning them off anyway");
            return names;
        }
        let refused: Vec<&str> = names.iter().filter(|name| !kept.contains(name)).map(String::as_str).collect();
        eprintln!("{program} won't let these be turned off, leaving them as they are: {}", refused.join(", "));
        kept
    }
}

/// What a program answered when it was run to be asked something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// It succeeded: its standard output.
    Said(String),
    /// It ran and failed: it may not know the arguments.
    Refused,
    /// It took too long: it may still say when asked again.
    TimedOut,
    /// The system ended it: it won't let it run (a broken signature, a library missing), or it crashed.
    Crashed,
    /// It can't be run: no program, or a script whose Node is gone.
    CannotRun,
}

/// How long a program may take to answer (its version, its features).
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs the file at `path` with `args` and notes what that told (`known.rs`): the only place programs are asked, but
/// for checks that must not be remembered. Not under the engine's lock.
pub fn ask(path: &std::path::Path, args: &[String], timeout: Duration) -> Answer {
    let mut run = command_at(path);
    run.args(args);
    asking(&mut run, &Place::anywhere(path), args, timeout)
}

fn asking(run: &mut Command, place: &Place, args: &[String], timeout: Duration) -> Answer {
    let answer = match output_tree_within(run.stdin(Stdio::null()), timeout) {
        Ok(out) if out.status.success() => Answer::Said(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(out) if cannot_run(out.status) => Answer::CannotRun,
        Ok(out) if crashed(out.status) => Answer::Crashed,
        Ok(_) => Answer::Refused,
        Err(err) if err.kind() == io::ErrorKind::TimedOut => Answer::TimedOut,
        Err(_) => Answer::CannotRun,
    };
    // What happens in one folder (a release the project asks for isn't installed) says nothing about the others.
    let note = |runs: bool| match place.by_folder() {
        true => _ = place.set_runs(runs),
        false => set_runs(&place.file, runs),
    };
    match &answer {
        Answer::Said(_) | Answer::TimedOut => {
            note(true);
            place.answered(args, answer.clone());
        }
        Answer::CannotRun => note(false),
        // With these arguments: it may run with others.
        Answer::Refused | Answer::Crashed => place.answered(args, answer.clone()),
    }
    answer
}

/// Looks for `program` anew and asks it its version: the first of the files it may be that runs ([`settle`]), None when
/// there is none, and what [`ask_version`] says of it.
pub fn settle_version(program: &str, args: &[String], timeout: Duration) -> (Option<PathBuf>, Option<String>) {
    let mut version = None;
    let found = settle(program, |file| {
        version = ask_version(file, args, timeout, args == ["--version"]);
        version.is_some()
    });
    (found, version)
}

/// The version the file at `path` says to `args`, empty when it runs but doesn't say; None when it can't be run.
/// `standard`: `args` is the usual `--version`, which a working command may not know (Windows PowerShell, a user's own).
/// Arguments an agent's plugin declares must work: without them a launcher may start another cached release, hiding a
/// broken install or a version too old to start with the same ones.
pub fn ask_version(path: &std::path::Path, args: &[String], timeout: Duration, standard: bool) -> Option<String> {
    match ask(path, args, timeout) {
        Answer::Said(out) => Some(crate::text::version_in(&out).unwrap_or_default()),
        // There, but slow to say (looking for an update, for example).
        Answer::TimedOut => Some(String::new()),
        Answer::Refused => {
            set_runs(path, standard);
            standard.then(String::new)
        }
        // It can't even say its version.
        Answer::Crashed => {
            set_runs(path, false);
            None
        }
        Answer::CannotRun => None,
    }
}

/// What a shell, `env` (126, 127) or cmd.exe (9009) answers for a command it can't run: a script whose Node is gone.
pub fn cannot_run(status: ExitStatus) -> bool {
    matches!(status.code(), Some(126 | 127 | 9009))
}

/// Ended by a signal, or by an error of the system's on Windows (0xC0000135: a library is missing).
fn crashed(status: ExitStatus) -> bool {
    status.code().is_none_or(|code| cfg!(windows) && (0xC000_0000..=0xC000_FFFF).contains(&code.cast_unsigned()))
}

/// A program about to run, to be asked something before.
struct Asked<'a> {
    place: Place,
    /// Runs it as it will be, in its folder.
    run: &'a Command,
}

impl<'a> Asked<'a> {
    fn new(program: &str, run: &'a Command) -> Self {
        // Where it runs from: one that isn't found may have a namesake, which isn't to be asked either.
        let place = Place::within(resolve(program), run.get_current_dir());
        if place.by_folder() {
            place.forget();
        }
        Self { place, run }
    }

    fn ask(&self, args: &[String]) -> Answer {
        if !self.place.by_folder() {
            return ask(&self.place.file, args, PROBE_TIMEOUT);
        }
        asking(mcp::probe_command(self.run).args(args), &self.place, args, PROBE_TIMEOUT)
    }

    /// As it said before, else asked now. One that didn't say before is asked again: a wrong guess at its version may
    /// make it refuse to run, which is worse than waiting for it once more.
    fn said(&self, args: &[String]) -> Option<String> {
        self.place.said(args).or_else(|| match self.ask(args) {
            Answer::Said(said) => Some(said),
            _ => None,
        })
    }

    /// The version it says to `args`: asked again when what it said before has none in it, but not right after it took
    /// too long.
    fn version(&self, args: &[String]) -> Option<String> {
        let known = self.place.said(args).and_then(|out| crate::text::version_in(&out));
        if known.is_some() || self.place.slow(args) {
            return known;
        }
        match self.ask(args) {
            Answer::Said(said) => crate::text::version_in(&said),
            _ => None,
        }
    }

    /// Whether it succeeds with `args`; None when it didn't finish.
    fn takes(&self, args: &[String]) -> Option<bool> {
        if self.place.said(args).is_some() {
            return Some(true);
        }
        match self.ask(args) {
            Answer::Said(_) => Some(true),
            Answer::TimedOut => None,
            Answer::Refused | Answer::Crashed | Answer::CannotRun => Some(false),
        }
    }
}

/// Some program's answer is remembered. Before that [`probed`] looks for nothing.
pub fn anything_probed() -> bool {
    known::anything()
}

/// The file `program` was found at. Asked under the engine's lock, for every agent: never through the PATH for one
/// known to be missing.
fn file_of(program: &str) -> PathBuf {
    find_known(program).unwrap_or_else(|| PathBuf::from(program))
}

/// 运行 `program args`，返回并记住它的标准输出。没运行成功（找不到、出错、超时）时为 None，不记住。
pub fn probe(program: &str, args: &[String], timeout: Duration) -> Option<String> {
    if let Some(found) = probed(program, args) {
        return Some(found);
    }
    match ask(&find_to_run(OsStr::new(program))?, args, timeout) {
        Answer::Said(said) => Some(said),
        _ => None,
    }
}

/// 只看记住的，不运行（拿着锁的时候用）。
pub fn probed(program: &str, args: &[String]) -> Option<String> {
    // Before the first check there is nothing to look for the program for: the window opens without waiting.
    if !anything_probed() {
        return None;
    }
    Place::anywhere(file_of(program)).said(args)
}

/// Notes `output` as what `program` says to `args`, as if it had been asked ([`ask`]): for tests.
pub fn remember(program: &str, args: &[String], output: &str) {
    let file = file_of(program);
    set_runs(&file, true);
    Place::anywhere(file).answered(args, Answer::Said(output.to_string()));
}

/// `program` runs, but didn't answer `args` when last asked: too slow, or it has no such option.
pub fn runs_unanswered(program: &str, args: &[String]) -> bool {
    Place::anywhere(file_of(program)).answer(args).is_some_and(|answer| !matches!(answer, Answer::Said(_)))
}

/// `program` runs, and answered `args` without a version: another product's of the same name, where the one meant says
/// it. Not one too slow to answer.
pub fn tells_no_version(program: &str, args: &[String]) -> bool {
    anything_probed()
        && Place::anywhere(file_of(program)).answer(args).is_some_and(|answer| match answer {
            Answer::Said(out) => crate::text::version_in(&out).is_none(),
            answer => answer == Answer::Refused,
        })
}

/// `program` took too long to answer `args` a moment ago: asking again would wait as long.
pub fn slow_to_answer(program: &str, args: &[String]) -> bool {
    Place::anywhere(file_of(program)).slow(args)
}

/// `program` may run another release in each folder: its version is to be asked where it runs ([`version_in_folder`]).
pub fn picks_by_folder(program: &str) -> bool {
    known::picks_by_folder(&file_of(program))
}

/// The version of the program `one` runs, as it will run it in `dir`. Not under the engine's lock.
pub fn version_in_folder(one: &OneShot, ask: &[String], dir: &std::path::Path) -> Option<String> {
    let run = one.command(Some(dir));
    Asked::new(one.program(), &run).version(ask)
}

fn name_ok(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Names enabled in a feature or server listing.
fn parse_enabled(listing: &str) -> Vec<String> {
    // Or a JSON array of `{"name": …, "enabled": true|false}` (Codex's `mcp list --json`).
    if let Ok(serde_json::Value::Array(items)) = serde_json::from_str(listing.trim()) {
        return items
            .iter()
            .filter(|item| item.get("enabled").and_then(serde_json::Value::as_bool) == Some(true))
            .filter_map(|item| item.get("name")?.as_str().filter(|name| name_ok(name)).map(str::to_string))
            .collect();
    }
    listing
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next()?;
            (words.last() == Some("true") && name_ok(name)).then(|| name.to_string())
        })
        .collect()
}

impl From<Vec<String>> for OneShot {
    fn from(argv: Vec<String>) -> Self {
        Self { argv, ..Self::default() }
    }
}

impl OneShot {
    pub fn program(&self) -> &str {
        self.argv.first().map_or("", String::as_str)
    }

    /// Its program with its variables, in `dir`; without arguments.
    fn command(&self, dir: Option<&std::path::Path>) -> Command {
        let mut cmd = command(self.program());
        for key in &self.env_remove {
            cmd.env_remove(key);
        }
        // Those naming its files are for when these are written.
        cmd.envs(self.env.iter().filter(|(_, v)| !v.contains("{files}")).map(|(k, v)| (k, v)));
        if let Some(dir) = dir {
            cmd.current_dir(dir).env("PWD", dir);
        }
        cmd
    }
}

/// 提示词作为参数时怎么写，免得以 `-` 开头（例如列表）时被当成选项：
/// 前面放 `separator`；命令不支持的话在最前面加一个空格，意思不变。
pub fn prompt_args(separator: Option<&str>, prompt: &str) -> Vec<String> {
    match separator {
        Some(separator) => vec![separator.to_string(), prompt.to_string()],
        None if prompt.starts_with('-') => vec![format!(" {prompt}")],
        None => vec![prompt.to_string()],
    }
}

/// 把 `prompt` 交给 [`OneShot`] 的命令。提示词一般是最后一个参数。
///
/// Windows 上 npm 装的 `claude.cmd`、`codex.cmd` 是批处理文件，参数里不能有换行（Rust 直接拒绝），
/// 提示词改从标准输入给：`claude -p` 和 `codex exec` 没有提示词参数时都从标准输入读。
#[derive(Debug)]
pub struct Prompted {
    pub cmd: Command,
    /// 要写进标准输入的提示词。
    stdin: Option<String>,
    /// A failed safety check prevents spawning the agent.
    startup_error: Option<crate::UserError>,
}

impl Prompted {
    /// `argv` 为空时返回 None。
    pub fn new(command: &OneShot, prompt: Option<&str>) -> Option<Self> {
        Self::new_in(command, prompt, None)
    }

    /// Like [`Prompted::new`], run in `dir` (see [`Prompted::in_dir`]). What to turn off is asked there too.
    pub fn new_in(command: &OneShot, prompt: Option<&str>, dir: Option<&std::path::Path>) -> Option<Self> {
        let program = command.argv.first()?;
        let files = crate::paths::Paths::discover().map(|paths| paths.root().join("agent-files"));
        Some(Self::build(command, prompt, runs_through_cmd(program), files.ok().as_deref(), dir))
    }

    /// `files` is where [`OneShot::files`] go (None when Duolo's data folder is unknown).
    fn build(
        one: &OneShot,
        prompt: Option<&str>,
        batch: bool,
        files: Option<&std::path::Path>,
        dir: Option<&std::path::Path>,
    ) -> Self {
        let mut cmd = one.command(dir);
        let mut startup_error = None;
        let mut folder = String::new();
        if !one.files.is_empty() {
            let failed = |path: &std::path::Path, detail: String| crate::UserError::AgentFilesFailed {
                path: path.display().to_string(),
                detail,
            };
            match files {
                Some(base) => match write_files(base, &one.files) {
                    Ok(dir) => folder = dir.display().to_string(),
                    Err((path, err)) => startup_error = Some(failed(&path, err.to_string())),
                },
                None => {
                    let why = crate::tf("process.dataFolderUnknown", &[("var", &crate::paths::HOME_ENV)]);
                    startup_error = Some(failed(std::path::Path::new("agent-files"), why));
                }
            }
        }
        for (name, value) in &one.env {
            cmd.env(name, value.replace("{files}", &folder));
        }
        // Asked as it will run, and not when it would not be started anyway.
        let asked = startup_error.is_none().then(|| Asked::new(one.program(), &cmd));
        let gate = one.versions.as_ref().zip(asked.as_ref());
        let version = gate.and_then(|(gate, asked)| asked.version(&gate.ask));
        let takes = |arg: &&String| one.versions.as_ref().is_none_or(|gate| gate.takes(arg, version.as_deref()));
        let mut args: Vec<_> =
            one.argv.iter().skip(1).filter(takes).map(|arg| arg.replace("{files}", &folder)).collect();
        if let Some(asked) = &asked {
            if let Some(features) = &one.features {
                args.extend(features.disable_args(one.program(), asked));
            }
            if let Some(gate) = &one.mcp_servers {
                match gate.verified_args(&cmd, &args) {
                    Ok(disable) => args.extend(disable),
                    Err(error) => startup_error = Some(error),
                }
            }
        }
        cmd.args(&args);
        let mut stdin = None;
        // One that takes it only after a flag isn't known to read its input.
        let reads_stdin = one.prompt_flag.is_none() || !one.stdin_args.is_empty();
        let flag = one.prompt_flag.as_deref().unwrap_or(" ");
        match prompt {
            // Too long for an argument: the same way.
            Some(prompt) if batch || reads_stdin && !fits_an_argument(&format!("{flag}{prompt}"), &args) => {
                cmd.args(&one.stdin_args);
                stdin = Some(prompt.to_string());
            }
            Some(prompt) => match &one.prompt_flag {
                Some(flag) => {
                    cmd.arg(format!("{flag}{prompt}"));
                }
                None => {
                    cmd.args(prompt_args(one.separator.as_deref(), prompt));
                }
            },
            None => {}
        }
        cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
        Self { cmd, stdin, startup_error }
    }

    /// Sends the supplied request through the same pipe on all platforms.
    pub fn with_stdin(mut self, input: String) -> Self {
        self.cmd.stdin(Stdio::piped());
        self.stdin = Some(input);
        self
    }

    /// 在 `dir` 里运行。同时设置 `PWD`：有的程序（例如 OpenCode）按 `PWD` 而不是真正的工作目录找项目，
    /// 只改工作目录的话它会去看 Duolo 自己被启动时所在的目录。
    pub fn in_dir(&mut self, dir: &std::path::Path) -> &mut Command {
        self.cmd.current_dir(dir).env("PWD", dir)
    }

    /// 启动，连同它之后启动的子进程一起管理（见 [`spawn_tree`]）。
    pub fn spawn(mut self) -> io::Result<(Child, ProcessTree)> {
        if let Some(why) = self.startup_error {
            return Err(io::Error::other(why));
        }
        let (mut child, tree) = spawn_tree(&mut self.cmd)?;
        if let (Some(text), Some(mut pipe)) = (self.stdin, child.stdin.take()) {
            // 提示词可能比管道的缓冲区大，另开线程写，免得和读输出的一方互相等。
            std::thread::spawn(move || pipe.write_all(text.as_bytes()));
        }
        Ok((child, tree))
    }
}

/// 启动命令，返回它的进程树：结束时用 [`ProcessTree::kill`]，它启动的子进程也一起结束。
/// 只结束它自己是不够的：npm 装的 `codex` 是一层 node，真正干活的进程会留下来继续跑。
pub fn spawn_tree(cmd: &mut Command) -> io::Result<(Child, ProcessTree)> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let child = cmd.spawn()?;
    let tree = ProcessTree::of(&child);
    Ok((child, tree))
}

/// Makes this process the leader of a session of its own, without a terminal: signals and hangups meant for whoever
/// started it no longer reach it. For a daemon, first thing.
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn new_session() {
    // SAFETY: takes no arguments and touches no memory; it fails, changing nothing, in a process that leads a group.
    unsafe {
        libc::setsid();
    }
}

/// Starts this program over, in place, as a process responsible for itself: macOS asks for (and remembers) access to
/// folders, the microphone and the like in the name of the app that started a process, which is no longer there to
/// answer for one that outlives it. Still this app's program, so what the user allowed Duolo counts. Returns when it
/// already did, or can't. First thing in the process, before threads.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn answer_for_itself() {
    use std::os::unix::ffi::OsStringExt;
    const DONE: &str = "DUOLO_ANSWERS_FOR_ITSELF";
    if std::env::var_os(DONE).is_some() {
        return;
    }
    let Ok(program) = std::env::current_exe() else { return };
    let c_string = |s: OsString| std::ffi::CString::new(s.into_vec()).ok();
    let Some(path) = c_string(program.into_os_string()) else { return };
    let args: Vec<_> = std::env::args_os().filter_map(c_string).collect();
    let mut vars: Vec<_> = std::env::vars_os()
        .filter_map(|(mut name, value)| {
            name.push("=");
            name.push(value);
            c_string(name)
        })
        .collect();
    vars.extend(c_string(format!("{DONE}=1").into()));
    let pointers = |list: &[std::ffi::CString]| -> Vec<*mut libc::c_char> {
        list.iter().map(|s| s.as_ptr().cast_mut()).chain(std::iter::once(std::ptr::null_mut())).collect()
    };
    let (args, vars) = (pointers(&args), pointers(&vars));
    // SAFETY: the function is looked up by name and has this signature in every system that has it (Chromium and LLVM
    // use it the same way); the strings outlive the call, their lists end with a null pointer, and the attributes are
    // set up before they are used. On success the call doesn't return.
    unsafe {
        let disclaim = libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_spawnattrs_setdisclaim".as_ptr());
        if disclaim.is_null() {
            return;
        }
        let disclaim: unsafe extern "C" fn(*mut libc::posix_spawnattr_t, libc::c_int) -> libc::c_int =
            std::mem::transmute(disclaim);
        let mut attributes: libc::posix_spawnattr_t = std::mem::zeroed();
        if libc::posix_spawnattr_init(&mut attributes) != 0 {
            return;
        }
        let flags = libc::POSIX_SPAWN_SETEXEC as libc::c_short;
        if libc::posix_spawnattr_setflags(&mut attributes, flags) == 0 && disclaim(&mut attributes, 1) == 0 {
            let mut pid = 0;
            libc::posix_spawn(&mut pid, path.as_ptr(), std::ptr::null(), &attributes, args.as_ptr(), vars.as_ptr());
        }
        libc::posix_spawnattr_destroy(&mut attributes);
    }
}

/// A command for [`spawn_tied`].
pub fn tied_command(program: impl AsRef<OsStr>) -> Command {
    #[cfg(unix)]
    {
        // A subshell waits for our end of its stdin to close, which happens however this process ends.
        const SCRIPT: &str =
            r#"exec 3<&0; { read -r _ <&3; kill $$; } >/dev/null 2>&1 & exec "$0" "$@" 3<&- </dev/null"#;
        let mut cmd = command("/bin/sh");
        cmd.arg("-c").arg(SCRIPT).arg(resolve(program));
        cmd
    }
    #[cfg(not(unix))]
    command(program)
}

/// [`spawn_tree`] for a helper that would otherwise go on alone: it ends when this process does, a crash included.
/// The command is one from [`tied_command`]; it reads no stdin, and the [`Child`]'s has to be kept.
pub fn spawn_tied(cmd: &mut Command) -> io::Result<(Child, ProcessTree)> {
    #[cfg(unix)]
    cmd.stdin(Stdio::piped());
    #[cfg(not(unix))]
    cmd.stdin(Stdio::null());
    let (child, tree) = spawn_tree(cmd)?;
    #[cfg(windows)]
    tree.end_with_us();
    Ok((child, tree))
}

/// Programs started from now on don't get this process's own stdin, stdout and stderr on top of those they are given:
/// whoever reads what this one prints would wait for them to end, too. `Stdio::inherit` still works, with copies.
#[cfg(windows)]
#[allow(unsafe_code)]
fn keep_std_handles() {
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: only changes a flag of a handle this process has; one that isn't there is refused.
        unsafe { SetHandleInformation(GetStdHandle(which), HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Starts `cmd` (from [`command`]) to go on after this process, whatever this one was started by: on Windows that may
/// have put it in a job object, which ends all in it. Elsewhere the program sees to that itself ([`new_session`]).
pub fn spawn_apart(cmd: &mut Command) -> io::Result<Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW};
        keep_std_handles();
        // Not CREATE_NEW_PROCESS_GROUP as well: that has Ctrl+C ignored, by all the program starts too.
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
        match cmd.spawn() {
            // The job doesn't let go of anything.
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => cmd.creation_flags(CREATE_NO_WINDOW),
            started => return started,
        };
    }
    cmd.spawn()
}

/// Runs `cmd` and what it starts, reading its stdout and stderr; past `timeout` all of it is ended and the
/// answer is `TimedOut`. Its stdin is what `cmd` says.
pub fn output_tree_within(cmd: &mut Command, timeout: Duration) -> io::Result<std::process::Output> {
    collect_tree_output(cmd, None, timeout)
}

/// Feed a finite payload while draining both pipes. The deadline also covers a child that never reads stdin.
pub fn output_tree_with_input(cmd: &mut Command, input: &[u8], timeout: Duration) -> io::Result<std::process::Output> {
    cmd.stdin(if input.is_empty() { Stdio::null() } else { Stdio::piped() });
    collect_tree_output(cmd, Some(input), timeout)
}

fn collect_tree_output(cmd: &mut Command, input: Option<&[u8]>, timeout: Duration) -> io::Result<std::process::Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, tree) = spawn_tree(cmd)?;
    if let Some(input) = input {
        if let Some(mut pipe) = child.stdin.take() {
            let bytes = input.to_vec();
            std::thread::spawn(move || pipe.write_all(&bytes));
        }
    }
    let stdout = read_all(child.stdout.take());
    let stderr = read_all(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => break None,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    // What it left running may hold the pipes open: they would never be read to the end.
    tree.kill(None, KILL_WAIT);
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::ErrorKind::TimedOut.into());
    };
    let stdout = stdout.join().map_err(|_| io::ErrorKind::BrokenPipe)??;
    let stderr = stderr.join().map_err(|_| io::ErrorKind::BrokenPipe)??;
    Ok(std::process::Output { status, stdout, stderr })
}

/// Reads a child's pipe to the end on a thread of its own.
fn read_all(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<io::Result<Vec<u8>>> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        pipe.ok_or(io::ErrorKind::BrokenPipe)?.read_to_end(&mut out)?;
        Ok(out)
    })
}

/// 运行 `command`（和它启动的子进程），读它的 stdout；超过 `timeout` 就全部结束，返回 `TimedOut`。
pub fn output_within(mut command: Prompted, timeout: Duration) -> io::Result<(ExitStatus, String)> {
    command.cmd.stderr(Stdio::null());
    let (status, out, _) = collect_within(command, timeout)?;
    Ok((status, out))
}

/// As [`output_within`], with what it wrote to stderr last.
pub fn output_and_errors_within(mut command: Prompted, timeout: Duration) -> io::Result<(ExitStatus, String, String)> {
    command.cmd.stderr(Stdio::piped());
    collect_within(command, timeout)
}

/// How a program ended, as a word for logs and error records: `1`, `signal_11`, `0xC0000005` (Windows' exceptions).
pub fn exit_word(status: &ExitStatus) -> String {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(status) {
        return format!("signal_{signal}");
    }
    match status.code() {
        Some(code) if code < 0 => format!("0x{code:08X}"),
        Some(code) => code.to_string(),
        None => "unknown".into(),
    }
}

/// The end of what a program writes to stderr. What it left running, out of its process tree, may hold the pipe open for
/// good: that isn't waited for.
struct LastWords {
    kept: Arc<Mutex<Vec<u8>>>,
    /// Closed once all was read.
    over: mpsc::Receiver<()>,
}

impl LastWords {
    const MAX_BYTES: usize = 64 * 1024;
    const WAIT: Duration = Duration::from_millis(500);

    fn read(mut pipe: impl Read + Send + 'static) -> Self {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let (reading, over) = mpsc::channel();
        let theirs = kept.clone();
        std::thread::spawn(move || {
            let _reading = reading;
            let mut chunk = [0; 8 * 1024];
            loop {
                match pipe.read(&mut chunk) {
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                    Ok(0) | Err(_) => return,
                    Ok(read) => {
                        let mut kept = theirs.lock().unwrap_or_else(PoisonError::into_inner);
                        kept.extend_from_slice(&chunk[..read]);
                        let over = kept.len().saturating_sub(Self::MAX_BYTES);
                        kept.drain(..over);
                    }
                }
            }
        });
        Self { kept, over }
    }

    fn take(self) -> Vec<u8> {
        let _ = self.over.recv_timeout(Self::WAIT);
        std::mem::take(&mut *self.kept.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn collect_within(mut command: Prompted, timeout: Duration) -> io::Result<(ExitStatus, String, String)> {
    command.cmd.stdout(Stdio::piped());
    let (mut child, tree) = command.spawn()?;
    let reader = read_all(child.stdout.take());
    let errors = child.stderr.take().map(LastWords::read);
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => break None,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    // Descendants may hold the pipes open even after the command exits.
    tree.kill(None, KILL_WAIT);
    // Windows batch files may write errors in the system's code page.
    let stderr = || errors.map(|errors| crate::text::decode_local(&errors.take())).unwrap_or_default();
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        let said = stderr();
        if !said.trim().is_empty() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("timed out\n{said}")));
        }
        return Err(io::ErrorKind::TimedOut.into());
    };
    let read = |reader: std::thread::JoinHandle<io::Result<Vec<u8>>>| {
        reader.join().ok().and_then(Result::ok).unwrap_or_default()
    };
    let said = stderr();
    Ok((status, String::from_utf8_lossy(&read(reader)).into_owned(), said))
}

/// Windows 上 npm 装的命令（`claude.cmd`、`codex.cmd`）是批处理文件，不能直接作为程序启动，
/// 要交给 `cmd.exe /c`。其他系统上永远是 false。
pub fn is_batch_file(program: impl AsRef<OsStr>) -> bool {
    cfg!(windows) && is_batch_path(program.as_ref())
}

fn is_batch_path(program: &OsStr) -> bool {
    std::path::Path::new(program)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// The command goes through cmd.exe, which cannot carry arguments with line breaks, takes at most 8191 characters and
/// may run what follows a `|` or `&` in them: a batch file that is not an npm shim (see [`npm_shim`]), or a program that
/// hands its arguments to cmd.exe itself ([`hands_to_cmd`]). Always false on other systems.
pub fn runs_through_cmd(program: impl AsRef<OsStr>) -> bool {
    let path = resolve(program);
    goes_through_cmd(&path, npm_shim(&path).as_ref())
}

/// `shim` is what [`npm_shim`] says of `path`.
fn goes_through_cmd(path: &std::path::Path, shim: Option<&(PathBuf, Option<PathBuf>)>) -> bool {
    cfg!(windows)
        && shim.map_or_else(|| is_batch_file(path) || hands_to_cmd(path), |(program, _)| hands_to_cmd(program))
}

/// `args` would not get through a cmd.exe that doesn't know their quoting: too long for it, or with characters it reads
/// as its own once a quote inside an argument ended the quoting.
pub fn trips_cmd(args: &[String]) -> bool {
    const CMD_CHARS: usize = 8191;
    args.iter().map(|arg| arg.encode_utf16().count() + 3).sum::<usize>() > CMD_CHARS
        || args.iter().any(|arg| arg.contains(['|', '&', '<', '>', '^', '\r', '\n']))
}

/// Volta's and nvm-desktop's programs run what they stand for as `cmd.exe /C <command> <arguments>` (the
/// `create_command` of both), quoted for a program rather than for cmd.exe: Volta's `node.exe` beside `volta-shim.exe`,
/// and up to 1.x links to that shim; nvm-desktop's `node.exe` in `.nvmd\bin`.
fn hands_to_cmd(program: &std::path::Path) -> bool {
    if nvmd_home(program).is_some() {
        return true;
    }
    const SHIM: &str = "volta-shim";
    let real = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    real.file_stem().is_some_and(|name| name.eq_ignore_ascii_case(SHIM))
        || real.parent().is_some_and(|dir| dir.join(SHIM).with_extension("exe").is_file())
}

/// nvm-desktop's folder, when `program` is one of the programs it has in `bin` there: copies of its `nvmd.exe`.
fn nvmd_home(program: &std::path::Path) -> Option<&std::path::Path> {
    let bin = program.parent()?;
    let named = |path: &std::path::Path, name: &str| path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name));
    let home = bin.parent().filter(|_| named(bin, "bin"))?;
    (bin.join("nvmd.exe").is_file() || named(home, ".nvmd")).then_some(home)
}

/// What nvm-desktop's `program` runs, so that it can be started without the cmd.exe in between: the one of the Node
/// chosen there for every folder. A project's own Node (`.nvmdrc`) is for the project's commands, which still find
/// nvm-desktop's `node` on the PATH; an agent runs on the user's.
fn behind_nvmd(program: &std::path::Path) -> Option<PathBuf> {
    let home = nvmd_home(program)?;
    let settings = std::fs::read(home.join("setting.json")).ok();
    let settings = settings.and_then(|text| serde_json::from_slice::<serde_json::Value>(&text).ok());
    let versions = settings.as_ref().and_then(|s| s["directory"].as_str()).filter(|dir| !dir.is_empty());
    let versions = versions.map_or_else(|| home.join("versions"), PathBuf::from);
    let wanted = std::fs::read_to_string(home.join("default")).ok()?;
    let wanted = wanted.trim().trim_start_matches('v');
    // Named in full, or by its start (`22`, `22.14`): the latest of those.
    let numbers = |version: &str| version.split('.').map(|n| n.parse::<u64>().ok()).collect::<Option<Vec<_>>>();
    let start = numbers(wanted)?;
    let installed = std::fs::read_dir(versions).ok()?.flatten().filter_map(|entry| {
        let version = numbers(entry.file_name().to_str()?.trim_start_matches('v'))?;
        version.starts_with(&start).then(|| (version, entry.path()))
    });
    let folder = installed.max()?.1;
    let name = program.file_stem()?;
    let candidates = ["exe", "cmd"].map(|ext| folder.join(name).with_extension(ext));
    candidates.into_iter().find(|path| path.is_file())
}

/// Where `program` was last found; the name as given when it wasn't. Looks for nothing: error records are written under
/// the engine's lock, long after the start.
fn last_found(program: &OsStr) -> PathBuf {
    let known = found_cache().programs.get(program).and_then(|(_, path)| path.clone());
    known.unwrap_or_else(|| PathBuf::from(program))
}

/// [`npm_shim`] with the node last found.
fn last_shim(path: &std::path::Path) -> Option<(PathBuf, Option<PathBuf>)> {
    shim_with(path, || Some(last_found(OsStr::new("node"))).filter(|node| node.is_file()))
}

/// How `program` is started, in a word for an error report: it says nothing of where it is. Looks for no program.
pub fn launch_kind(program: impl AsRef<OsStr>) -> &'static str {
    let path = last_found(program.as_ref());
    let shim = last_shim(&path);
    match () {
        _ if is_batch_file(&path) && shim.is_none() => "batch",
        _ if goes_through_cmd(&path, shim.as_ref()) => "through_cmd",
        _ if shim.is_some() => "npm_shim",
        _ => "program",
    }
}

/// What put `program` (or the node it runs on) where it is, in a word for an error report: a version manager or an
/// installer known by its folder's name. The rest are `other`: a folder's name may be the user's.
/// Looks for no program.
pub fn comes_from(program: impl AsRef<OsStr>) -> &'static str {
    let path = last_found(program.as_ref());
    let runs_on = last_shim(&path).map(|(node, _)| node);
    // On Windows the node an npm shim runs may be nvm-desktop's though the shim isn't.
    let node = (cfg!(windows) && is_batch_file(&path)).then(|| last_found(OsStr::new("node")));
    manager_of([node.as_deref(), Some(&path), runs_on.as_deref()].into_iter().flatten())
}

fn manager_of<'a>(paths: impl Iterator<Item = &'a std::path::Path>) -> &'static str {
    const FOLDERS: [(&str, &str); 18] = [
        (".nvmd", "nvmd"),
        (".volta", "volta"),
        ("volta", "volta"),
        (".nvm", "nvm"),
        ("nvm", "nvm"),
        ("nvm4w", "nvm"),
        ("fnm", "fnm"),
        ("fnm_multishells", "fnm"),
        ("mise", "mise"),
        (".asdf", "asdf"),
        (".bun", "bun"),
        ("pnpm", "pnpm"),
        ("scoop", "scoop"),
        ("chocolatey", "chocolatey"),
        ("homebrew", "homebrew"),
        ("Cellar", "homebrew"),
        ("WindowsApps", "store"),
        ("WinGet", "winget"),
    ];
    let known = |path: &std::path::Path| {
        path.components().find_map(|part| {
            let part = part.as_os_str();
            FOLDERS.iter().find(|(folder, _)| part.eq_ignore_ascii_case(folder)).map(|(_, name)| *name)
        })
    };
    paths.into_iter().find_map(known).unwrap_or("other")
}

/// `text` can go on a command line as one argument, next to `others`. False only where the system would refuse to start
/// the program: Windows takes 32,767 characters for the whole line, Linux 128 KB for one argument, macOS 1 MB for all
/// of them and the variables.
pub fn fits_an_argument<'a>(text: &'a str, others: impl IntoIterator<Item = &'a String>) -> bool {
    // Left for the program's path and what is added after this is asked (hooks, MCP servers).
    const MARGIN: usize = 4_000;
    match std::env::consts::OS {
        "windows" => {
            // Quoted, and a quote inside takes a backslash.
            let length = |arg: &str| arg.encode_utf16().count() + arg.matches('"').count() + 3;
            length(text) + others.into_iter().map(|arg| length(arg)).sum::<usize>() <= 32_767 - MARGIN
        }
        "linux" => text.len() < 128 * 1024,
        _ => text.len() <= 900_000,
    }
}

/// [`runs_through_cmd`] as far as known, for showing what an agent can do rather than starting it: false for a program
/// never looked for, which isn't looked for now either.
pub fn known_through_cmd(program: impl AsRef<OsStr>) -> bool {
    let known = found_cache().programs.get(program.as_ref()).and_then(|(_, path)| path.clone());
    known.is_some_and(|path| goes_through_cmd(&path, npm_shim(&path).as_ref()))
}

/// What a Windows npm shim (`claude.cmd` from `npm i -g`, written by npm's cmd-shim) runs: node and the package's
/// script, or, for a package that is a native program (Claude Code since 2.1), that program and no script. The shim
/// only does `node "%dp0%\node_modules\…\cli.js" %*` or `"%dp0%\node_modules\…\claude.exe" %*`, so Duolo starts it
/// itself and the arguments arrive as they are: line breaks, and quotes too. cmd.exe needs those doubled, which some
/// native programs don't take for one quote (Claude Code 2.1.113 to 2.1.220 or later): `--mcp-config`'s JSON came
/// apart and it didn't start. None for any other file, and on other systems.
pub fn npm_shim(program: &std::path::Path) -> Option<(PathBuf, Option<PathBuf>)> {
    shim_with(program, || find_to_run(OsStr::new("node")))
}

fn shim_with(
    program: &std::path::Path,
    find_node: impl FnOnce() -> Option<PathBuf>,
) -> Option<(PathBuf, Option<PathBuf>)> {
    if !cfg!(windows) {
        return None;
    }
    let behind = behind_nvmd(program);
    let program = behind.as_deref().unwrap_or(program);
    if behind.is_some() && !is_batch_file(program) {
        return Some((program.to_path_buf(), None));
    }
    if !is_batch_file(program) {
        return None;
    }
    let dir = program.parent()?;
    let target = dir.join(shim_target(&std::fs::read_to_string(program).ok()?)?);
    if !target.is_file() {
        return None;
    }
    if is_exe(&target.to_string_lossy()) {
        return Some((target, None));
    }
    let node = Some(dir.join("node.exe")).filter(|n| n.is_file()).or_else(find_node)?;
    let node = behind_nvmd(&node).unwrap_or(node);
    // A version manager's `node.cmd`: started directly it is cmd.exe all the same.
    (!is_batch_file(&node)).then_some((node, Some(target)))
}

fn is_exe(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".exe")
}

/// The script an npm shim hands to node, or the native program it starts, relative to the shim's folder: the quoted
/// `%dp0%\…` (or the older `%~dp0\…`) word on the line that passes the arguments on (`%*`). None when the text is not
/// such a shim; a program counts only inside `node_modules`, as a batch file of the user's own may start one too.
fn shim_target(text: &str) -> Option<String> {
    if !text.contains("node") {
        return None;
    }
    let line = text.lines().find(|l| l.trim_end().ends_with("%*"))?;
    // The quoted words: every other piece between quotes.
    let words = line.split('"').skip(1).step_by(2);
    let target = words
        .filter_map(|w| w.strip_prefix(r"%dp0%\").or_else(|| w.strip_prefix(r"%~dp0\")))
        .find(|w| [".js", ".cjs", ".mjs"].iter().any(|ext| w.to_ascii_lowercase().ends_with(ext)))
        .or_else(|| native_shim_target(text))?;
    (!target.contains('%')).then(|| target.replace('\\', std::path::MAIN_SEPARATOR_STR))
}

/// Only bypass cmd-shim's own setup and a direct invocation. A custom wrapper may need to set an environment
/// variable, pass extra arguments, or simply mention an executable as an argument to a different command.
fn native_shim_target(text: &str) -> Option<&str> {
    let mut lines = text.trim().lines();
    let call = lines.next_back()?.strip_suffix(" %*")?.trim_end();
    let target = if let Some(path) = call.strip_prefix(r#""%dp0%\"#) {
        let header = [
            "@ECHO off",
            "GOTO start",
            ":find_dp0",
            "SET dp0=%~dp0",
            "EXIT /b",
            ":start",
            "SETLOCAL",
            "CALL :find_dp0",
        ];
        if !lines.eq(header) {
            return None;
        }
        path
    } else {
        if lines.next().is_some() {
            return None;
        }
        call.strip_prefix(r#"@"%~dp0\"#)?
    };
    let target = target.strip_suffix('"')?;
    let path = target.strip_prefix(r"node_modules\")?;
    if !is_exe(path) || path.contains(['"', ':']) || path.split(['\\', '/']).any(|part| matches!(part, "" | "." | ".."))
    {
        return None;
    }
    Some(target)
}

/// A command as the user types it in a task's shell (`$SHELL` on macOS and Linux, PowerShell on Windows), with
/// its environment variables: `env A=1 prog 'arg'`, or `$env:A='1'; & 'prog' 'arg'`. Every word is quoted, so
/// spaces and special characters stay as they are.
pub fn shell_line(env: &[(String, String)], program: &str, args: &[String]) -> String {
    // What cmd.exe reads as its own in an argument keeps the script, which passes it on as it is.
    let plain = !args.iter().any(|arg| arg.contains(['|', '&', '<', '>', '^', '%', '"', '\r', '\n']));
    let name = if plain { name_in_shell(program) } else { program.to_string() };
    shell_line_for(cfg!(windows), env, &name, args)
}

/// `program` as a line for the user's shell names it. PowerShell takes the `codex.ps1` npm puts beside `codex.cmd`
/// for `codex`, and Windows' default execution policy runs no scripts: there a batch file is named with its
/// extension. As far as known, so nothing is looked for: a program never looked for keeps its name.
pub fn name_in_shell(program: &str) -> String {
    let known = found_cache().programs.get(OsStr::new(program)).and_then(|(_, path)| path.clone());
    match known {
        Some(path) if cfg!(windows) => name_in_powershell(program, &path),
        _ => program.to_string(),
    }
}

fn name_in_powershell(program: &str, found: &std::path::Path) -> String {
    match found.extension() {
        Some(ext) if is_batch_path(found.as_os_str()) && !is_batch_path(OsStr::new(program)) => {
            format!("{program}.{}", ext.to_string_lossy().to_ascii_lowercase())
        }
        _ => program.to_string(),
    }
}

fn shell_line_for(powershell: bool, env: &[(String, String)], program: &str, args: &[String]) -> String {
    if powershell {
        let quote = |word: &str| format!("'{}'", word.replace('\'', "''"));
        let sets = env.iter().map(|(k, v)| format!("$env:{k}={}; ", quote(v)));
        let words = std::iter::once(program).chain(args.iter().map(String::as_str)).map(quote);
        return format!("{}& {}", sets.collect::<String>(), words.collect::<Vec<_>>().join(" "));
    }
    // `env` works the same in bash, zsh and fish. A word without special characters stays as it is.
    let quote = |word: &str| {
        let plain = !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c));
        if plain {
            word.to_string()
        } else {
            format!("'{}'", word.replace('\'', "'\\''"))
        }
    };
    let sets = env.iter().map(|(k, v)| format!("{k}={}", quote(v)));
    let words = std::iter::once(program).chain(args.iter().map(String::as_str)).map(quote);
    let line = sets.chain(words).collect::<Vec<_>>().join(" ");
    if env.is_empty() {
        line
    } else {
        format!("env {line}")
    }
}

/// 用 cmd.exe 运行批处理文件的命令行。调用方把它放进环境变量 `X`，再运行 `cmd.exe /d /c %X%`：
/// cmd 展开变量后才解析，值里的 `%` 不会再被展开，`&`、`|` 等在引号里也只是普通字符。
/// 每个参数加引号，`"` 写成 `""`。参数里有换行时返回 None：cmd.exe 的命令行没法带上换行。
pub fn batch_command_line(script: &OsStr, args: &[String]) -> Option<String> {
    let mut line = String::new();
    for (i, arg) in std::iter::once(script.to_string_lossy().into_owned()).chain(args.iter().cloned()).enumerate() {
        if arg.contains(['\r', '\n']) {
            return None;
        }
        if i > 0 {
            line.push(' ');
        }
        line.push('"');
        let escaped = arg.replace('"', "\"\"");
        // 结尾的反斜杠会把后面的引号转义掉，要成对写。
        let trailing = escaped.len() - escaped.trim_end_matches('\\').len();
        line.push_str(&escaped);
        line.push_str(&"\\".repeat(trailing));
        line.push('"');
    }
    Some(line)
}

/// 文件或目录正被别的进程占用（Windows 上才会这样）：稍等再试可能就好了。
pub fn is_busy(err: &io::Error) -> bool {
    // 5 拒绝访问、32 共享冲突、33 锁定冲突；后两个 Rust 没有归到 PermissionDenied。
    cfg!(windows) && matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

/// 用户的家目录（macOS、Linux 是 `$HOME`，Windows 是 `%USERPROFILE%`）。
pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

/// Where Duolo puts new folders and clones: the storage folder the user chose (see [`crate::storage`]), else
/// [`default_projects_dir`].
pub fn projects_dir() -> PathBuf {
    let chosen = crate::paths::Paths::discover().ok().and_then(|paths| paths.storage_dir());
    chosen.unwrap_or_else(default_projects_dir)
}

/// `~/DuoloProjects`, not mixed with the user's own `~/projects`. With `DUOLO_HOME` set (tests, a second copy) it is
/// in the data folder, so the dispatch bot's and automations' folders aren't shared with the installed Duolo.
pub fn default_projects_dir() -> PathBuf {
    match std::env::var_os(crate::paths::HOME_ENV).filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir).join(crate::storage::FOLDER),
        None => home_dir().join(crate::storage::FOLDER),
    }
}

/// [`search_path`], and what `look` saw with it: tests run alongside each other, and some add folders to look in.
#[cfg(test)]
fn with_one_path<T>(look: impl Fn() -> T) -> (Option<OsString>, T) {
    loop {
        let (before, seen) = (search_path(), look());
        if search_path() == before {
            return (before, seen);
        }
    }
}

#[cfg(all(test, unix))]
mod shell_env_tests {
    use super::*;

    // Other tests run alongside and share this state: only variables nothing else looks at, never PATH.
    #[test]
    fn children_get_what_the_login_shell_set_late() {
        expect_shell_env();
        assert!(!wait_for_shell_env(Duration::from_millis(20)), "not read yet");
        // Both reads failed: agents to resume go on with what there is.
        give_up_shell_env();
        assert!(await_shell_env_to_resume() && !is_shell_env_being_read());
        // The first read was too slow: what the user starts goes on, agents to resume wait for the second.
        expect_shell_env();
        settle_shell_env();
        assert!(wait_for_shell_env(Duration::ZERO));
        assert!(!wait_for_shell(Duration::from_millis(20), |env| env.retried) && is_shell_env_being_read());
        let waiting = std::thread::spawn(await_shell_env_to_resume);
        std::thread::sleep(Duration::from_millis(50));
        set_shell_env(None, vec![("DUOLO_LATE_TEST".into(), "from the shell".into())], vec!["DUOLO_GONE_TEST".into()]);
        assert!(waiting.join().unwrap(), "settled as soon as it was read");
        let out = command("sh").args(["-c", "printf %s \"$DUOLO_LATE_TEST\""]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "from the shell");
        // What the caller sets still wins.
        let out = command("sh")
            .args(["-c", "printf %s \"$DUOLO_LATE_TEST\""])
            .env("DUOLO_LATE_TEST", "mine")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "mine");
        assert_eq!(shell_env_vars().1, vec![OsString::from("DUOLO_GONE_TEST")]);
        // What Duolo reads as an agent would reads the same.
        assert_eq!(var_os("DUOLO_LATE_TEST"), Some("from the shell".into()));
        std::env::set_var("DUOLO_GONE_TEST", "cached");
        assert_eq!(var_os("DUOLO_GONE_TEST"), None);
        set_shell_env(None, Vec::new(), Vec::new());
        assert_eq!(var_os("DUOLO_GONE_TEST"), Some("cached".into()));
        std::env::remove_var("DUOLO_GONE_TEST");
        // PATH too, with the directories Duolo also looks in.
        let (_, (read, out)) =
            with_one_path(|| (var_os("PATH"), command("sh").args(["-c", "printf %s \"$PATH\""]).output().unwrap()));
        assert_eq!(read, Some(OsString::from(String::from_utf8(out.stdout).unwrap())));
    }
}

#[cfg(test)]
mod tests {
    /// This process ending closes its end of the pipe, which dropping it here stands for.
    #[cfg(unix)]
    #[test]
    fn a_tied_command_ends_with_our_end_of_its_stdin() {
        let mut cmd = super::tied_command("sleep");
        let (mut child, _tree) = super::spawn_tied(cmd.arg("30")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(child.try_wait().unwrap().is_none(), "runs while we do");
        drop(child.stdin.take());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < deadline, "still running");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// `codex` alone is npm's `codex.ps1` in PowerShell, which the default execution policy refuses.
    #[test]
    fn powershell_is_given_the_batch_file_rather_than_the_script_beside_it() {
        let named = |program: &str, found: &str| super::name_in_powershell(program, std::path::Path::new(found));
        assert_eq!(named("codex", "npm/codex.CMD"), "codex.cmd");
        assert_eq!(named("codex.cmd", "npm/codex.cmd"), "codex.cmd");
        assert_eq!(named("codex", "bin/codex.exe"), "codex");
    }

    #[test]
    fn shell_lines_quote_every_word() {
        let env = vec![("CLAUDE_CONFIG_DIR".to_string(), "/Users/a b/.claude".to_string())];
        let args = vec!["--permission-mode".to_string(), "it's".to_string()];
        assert_eq!(
            super::shell_line_for(false, &env, "claude", &args),
            "env CLAUDE_CONFIG_DIR='/Users/a b/.claude' claude --permission-mode 'it'\\''s'"
        );
        assert_eq!(super::shell_line_for(false, &[], "codex", &[]), "codex");
        assert_eq!(
            super::shell_line_for(true, &env, "claude", &args),
            "$env:CLAUDE_CONFIG_DIR='/Users/a b/.claude'; & 'claude' '--permission-mode' 'it''s'"
        );
    }

    use super::*;

    #[cfg(unix)]
    #[test]
    fn bounded_command_streams_binary_input_and_times_out_when_it_is_never_read() {
        let bytes: Vec<u8> = (0..=255).cycle().take(512 * 1024).collect();
        let echoed = output_tree_with_input(&mut command("cat"), &bytes, Duration::from_secs(5)).unwrap();
        assert!(echoed.status.success());
        assert_eq!(echoed.stdout, bytes);

        let error = output_tree_with_input(command("sleep").arg("60"), &bytes, Duration::from_millis(100)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[cfg(unix)]
    #[test]
    fn finds_commands_in_extra_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("duolo-test-extra-tool");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(find("duolo-test-extra-tool").is_none());
        add_search_dirs([dir.path().to_path_buf()]);
        assert_eq!(find("duolo-test-extra-tool"), Some(tool));
        // 子进程也找得到。
        let path = search_path().unwrap();
        assert!(std::env::split_paths(&path).any(|d| d == dir.path()));
    }

    /// What is asked under the engine's lock doesn't look through the PATH again, for a missing program neither.
    #[test]
    fn known_programs_are_not_looked_for_again() {
        // Other tests change the places looked in, which forgets every answer: tried again when that got in between.
        let looked = |program: &str, ask: &dyn Fn()| {
            (0..100)
                .map(|_| {
                    find(program);
                    let before = searches();
                    ask();
                    searches() - before
                })
                .min()
                .unwrap()
        };
        let missing = "duolo-test-missing-program";
        // Something was checked already: before that, nothing is looked for at all.
        remember("duolo-test-checked", &["--version".into()], "1.0.0");
        assert_eq!(looked(missing, &|| assert_eq!(find_known(missing), None)), 0);
        assert_eq!(looked(missing, &|| assert_eq!(probed(missing, &["--version".into()]), None)), 0);
        assert_eq!(looked(missing, &|| look_up([missing])), 0);
        // About to run: it may have been installed since.
        assert_eq!(looked(missing, &|| assert_eq!(resolve(missing), PathBuf::from(missing))), 1);
        assert_eq!(looked(missing, &|| assert_eq!(find(missing), None)), 1);
        // Asked for several times over as an agent starts: looked for once.
        let there = if cfg!(windows) { "cmd" } else { "sh" };
        assert_eq!(looked(there, &|| (0..5).for_each(|_| drop(resolve(there)))), 0);
    }

    /// A search that began before an install and ends after the check that found it doesn't make it missing again.
    #[test]
    fn a_slow_search_does_not_undo_a_later_one() {
        let program = OsStr::new("agent");
        let path = Some(PathBuf::from("/bin/agent"));
        let before = Instant::now();
        let after = before + Duration::from_millis(1);
        let mut found = Found::default();
        found.keep(program, 0, after, path.clone());
        found.keep(program, 0, before, None);
        assert_eq!(found.programs[program].1, path);
        // Nor does one that looked in the places from before they changed.
        found.generation += 1;
        found.keep(program, 0, after + Duration::from_millis(1), None);
        assert_eq!(found.programs[program].1, path);
        found.keep(program, 1, after + Duration::from_millis(1), None);
        assert_eq!(found.programs[program].1, None, "uninstalled");
        // The user chose where another program is while this one was looked for: only that one's answer is stale.
        let (other, later) = (OsStr::new("other"), after + Duration::from_millis(2));
        found.forgotten.insert(other.into(), later);
        found.keep(other, 1, after, None);
        found.keep(program, 1, later, Some("/bin/tool".into()));
        assert!(!found.programs.contains_key(other) && found.programs[program].1.is_some());
    }

    #[test]
    fn a_program_beside_one_the_user_chose_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let exe = |name: &str| dir.path().join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let (tui, cli) = (exe("duolo-test-chosen-tui"), exe("duolo-test-chosen-cli"));
        for path in [&tui, &cli] {
            std::fs::write(path, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        assert_eq!(find("duolo-test-chosen-cli"), None);
        set_chosen("duolo-test-chosen-tui", Some(tui));
        assert_eq!(find("duolo-test-chosen-cli"), Some(cli));
        set_chosen("duolo-test-chosen-tui", None);
        assert_eq!(find("duolo-test-chosen-cli"), None);
    }

    /// A known place is trusted only while the program is there; new places to look in forget what was missing.
    #[test]
    fn known_programs_follow_installs_and_removals() {
        let dir = tempfile::tempdir().unwrap();
        let file = |folder: &str| {
            let name = if cfg!(windows) { "duolo-test-moving.exe" } else { "duolo-test-moving" };
            let path = dir.path().join(folder).join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            path
        };
        let program = "duolo-test-moving";
        assert_eq!(find_known(program), None);
        let (first, second) = (file("a"), file("b"));
        add_search_dirs([dir.path().join("a"), dir.path().join("b")]);
        assert_eq!(find_known(program), Some(first.clone()));
        std::fs::remove_file(&first).unwrap();
        assert_eq!(find_known(program), Some(second.clone()));
        std::fs::remove_file(&second).unwrap();
        assert_eq!(find_known(program), None);
        // Installed again: running it finds it, and so it is known.
        file("b");
        assert_eq!(resolve(program), second);
        assert_eq!(find_known(program), Some(second));
        // Then one that goes ahead of it: a check finds that one.
        file("a");
        assert_eq!(find(program), Some(first.clone()));
        assert_eq!(find_known(program), Some(first));
    }

    /// A program a desktop app carries: found only by its name, and only when nothing else is; its folder stays off
    /// the PATH.
    #[test]
    fn falls_back_to_a_program_inside_an_app() {
        let dir = tempfile::tempdir().unwrap();
        let name = |n: &str| if cfg!(windows) { format!("{n}.exe") } else { n.to_string() };
        let (old, new) = (dir.path().join("1.0").join(name("inside")), dir.path().join("2.0").join(name("inside")));
        let versions = std::sync::Arc::new(Mutex::new(vec![old.clone()]));
        let locate = std::sync::Arc::clone(&versions);
        set_fallback("duolo-test-fallback", vec!["1".into()], move || locate.lock().unwrap().clone());
        assert_eq!(find("duolo-test-fallback"), None, "the app isn't installed");
        assert!(!found_in_app("duolo-test-fallback"));
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "").unwrap();
        // Not found is trusted a while; found again once looked for again (here: given other places).
        set_fallback("duolo-test-fallback", vec!["2".into()], {
            let versions = std::sync::Arc::clone(&versions);
            move || versions.lock().unwrap().clone()
        });
        assert_eq!(find("duolo-test-fallback"), Some(old.clone()));
        assert!(found_in_app("duolo-test-fallback"));
        assert_eq!(find("inside"), None, "only by the name it was given for");
        // The app updated: its old folder is gone, the new one is found at once.
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, "").unwrap();
        std::fs::remove_file(&old).unwrap();
        *versions.lock().unwrap() = vec![new.clone()];
        assert_eq!(find("duolo-test-fallback"), Some(new.clone()));
        // Given the same again, as when the agents are read again: not looked for anew. Tests adding places to look in
        // forget what was found: the best of a few tries.
        assert!((0..5).any(|_| {
            assert_eq!(find("duolo-test-fallback"), Some(new.clone()));
            let before = searches();
            set_fallback("duolo-test-fallback", vec!["2".into()], Vec::new);
            assert_eq!(find_known("duolo-test-fallback"), Some(new.clone()));
            searches() == before
        }));
        let path = search_path().unwrap_or_default();
        assert!(!std::env::split_paths(&path).any(|d| d == dir.path()));
        assert_eq!(store_package_root("Duolo.NoSuchApp_0000000000000"), None);
        let codex = package_family("OpenAI.Codex_26.1212.5555.0_x64__2p2nqsd0c76g0");
        assert_eq!(codex.as_deref(), Some("OpenAI.Codex_2p2nqsd0c76g0"));
        let runtime = package_family("OpenAI.CodexPrimaryRuntime.v26-1123-915-0_26.1123.915.0_x64__3k8sg7r9htsxt");
        assert_eq!(runtime.as_deref(), Some("OpenAI.CodexPrimaryRuntime.v26-1123-915-0_3k8sg7r9htsxt"));
        assert_eq!(package_family("Not.A.Package"), None);
    }

    /// Another program of the same name ahead of it on the PATH (an old Antigravity IDE's `agy`) is passed over, put
    /// there as a link or as a script that starts it; alone, the program counts as not installed.
    #[cfg(unix)]
    #[test]
    fn passes_over_another_program_of_the_same_name() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = |path: &str, text: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let program = "duolo-test-namesake";
        let editor = file("Old Editor.app/bin/editor", "#!/bin/sh\necho 9.9.9\n");
        std::fs::create_dir_all(dir.path().join("linked")).unwrap();
        std::os::unix::fs::symlink(&editor, dir.path().join("linked").join(program)).unwrap();
        let script = file(&format!("wrapped/{program}"), &format!("#!/bin/sh\nexec '{}' \"$@\"\n", editor.display()));
        add_search_dirs(["linked", "wrapped", "own"].map(|d| dir.path().join(d)));
        assert!(find(program).is_some_and(|p| p.starts_with(dir.path().join("linked"))), "nothing said about it yet");
        set_namesakes(program, vec!["/old editor.app/bin/".into()]);
        assert_eq!(find(program), None);
        assert!(is_namesake(program, &script));
        // The user could have chosen the launcher before it was recognized as a different program.
        set_chosen(program, Some(script.clone()));
        assert_eq!(find(program), None);
        set_chosen(program, None);
        // Nor does the system find it by its name, on the PATH a command is given.
        assert_eq!(command(program).status().unwrap_err().kind(), io::ErrorKind::NotFound);
        // Nor is it asked in the agent's place.
        let agent = OneShot::from(vec![program.to_string()]);
        assert_eq!(version_in_folder(&agent, &["--version".into()], dir.path()), None);
        // With the spaces of its path escaped, too.
        let escaped = format!("#!/bin/sh\nexec {} \"$@\"\n", editor.display().to_string().replace(' ', "\\ "));
        assert!(is_namesake(program, &file("escaped/agent", &escaped)));
        // One that only starts something else is its own.
        let own = file(&format!("own/{program}"), "#!/bin/sh\nexec /opt/cli/antigravity \"$@\"\n");
        assert_eq!(find(program), Some(own.clone()));
        assert!(!is_namesake(program, &own) && !is_namesake("duolo-test-other", &script));
        set_namesakes(program, Vec::new());
        assert!(find(program).is_some_and(|p| p.starts_with(dir.path().join("linked"))));
    }

    /// Duolo goes on finding programs when the folder it was started in is deleted (a closed task's). In a process of its
    /// own, as the folder is the whole process's.
    #[cfg(unix)]
    #[test]
    fn programs_are_found_without_a_working_directory() {
        const GONE: &str = "DUOLO_TEST_FOLDER_GONE";
        if let Some(folder) = std::env::var_os(GONE) {
            std::env::set_current_dir(&folder).unwrap();
            std::fs::remove_dir(&folder).unwrap();
            assert!(std::env::current_dir().is_err());
            assert!(find("sh").is_some_and(|path| path.is_absolute()));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("task");
        std::fs::create_dir(&folder).unwrap();
        let mut again = Command::new(std::env::current_exe().unwrap());
        again.args(["--exact", "process::tests::programs_are_found_without_a_working_directory"]).env(GONE, &folder);
        let out = again.output().unwrap();
        assert!(out.status.success() && !folder.exists(), "{}", String::from_utf8_lossy(&out.stdout));
    }

    /// An installer puts a working one in a later folder than the broken one: that is used, by the check that finds the
    /// first can't be run and by a search afterwards.
    #[cfg(unix)]
    #[test]
    fn a_working_copy_in_a_later_folder_is_used() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = "duolo-test-later-copy";
        let file = |folder: &str| {
            let path = dir.path().join(folder).join(program);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let (first, later) = (file("npm"), file("local"));
        add_search_dirs([dir.path().join("npm"), dir.path().join("local")]);
        assert_eq!(find(program), Some(first.clone()));
        let mut asked = Vec::new();
        let used = settle(program, |path| {
            asked.push(path.to_path_buf());
            set_runs(path, path == later);
            path == later
        });
        assert_eq!((used, asked), (Some(later.clone()), vec![first.clone(), later.clone()]));
        assert_eq!(find(program), Some(later.clone()));
        set_runs(&later, false);
        assert_eq!(find(program), Some(first), "none runs: the first is the one to tell about");
    }

    /// The file the user chose goes ahead of what an older Node still has, and of one on the PATH that can't be run,
    /// until that one runs again.
    #[cfg(unix)]
    #[test]
    fn a_chosen_file_goes_ahead_of_leftovers() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = |path: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let program = "duolo-test-leftover";
        let old = file(&format!("old-node/{program}"));
        let chosen = file("tools/mine");
        add_lookup_dirs([dir.path().join("old-node")]);
        assert_eq!(find(program), Some(old));
        // So does the one a desktop app carries.
        let app = file("app/inside");
        let carried = app.clone();
        set_fallback(program, vec!["app".into()], move || vec![carried.clone()]);
        assert_eq!(find(program), Some(app));
        set_chosen(program, Some(chosen.clone()));
        assert_eq!((find(program), chosen_in_use(program)), (Some(chosen.clone()), Some(chosen.clone())));
        // One installed the usual way goes ahead, unless it can't be run.
        let installed = file(&format!("bin/{program}"));
        add_search_dirs([dir.path().join("bin")]);
        assert_eq!(find(program), Some(installed.clone()));
        let args = ["--version".to_string()];
        set_runs(&find(program).unwrap(), false);
        assert_eq!(find(program), Some(chosen.clone()));
        set_chosen(program, None);
        assert_ne!(find(program), Some(installed.clone()), "the one the app carries runs");
        set_fallback(program, Vec::new(), Vec::new);
        set_runs(&dir.path().join("old-node").join(program), false);
        assert_eq!(find(program), Some(installed.clone()), "nothing better");
        remember(program, &args, "1.2.3");
        set_chosen(program, Some(chosen));
        assert_eq!(find(program), Some(installed), "it runs again");
        set_chosen(program, None);
    }

    /// npm's commands under a Node nvm doesn't use now: found, and run with that Node, which no other program gets.
    #[test]
    fn a_program_of_another_node_runs_with_that_node() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(if cfg!(windows) { "duolo-test-lookup.exe" } else { "duolo-test-lookup" });
        std::fs::write(&file, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(find("duolo-test-lookup"), None);
        add_lookup_dirs([dir.path().to_path_buf()]);
        assert_eq!(find("duolo-test-lookup"), Some(file.clone()));
        let first = |path: Option<OsString>| std::env::split_paths(&path.unwrap_or_default()).next();
        assert_eq!(first(search_path_for(&file)), Some(dir.path().to_path_buf()));
        assert!(!std::env::split_paths(&search_path().unwrap_or_default()).any(|d| d == dir.path()));
        assert_ne!(first(search_path_for(std::path::Path::new("/elsewhere/git"))), Some(dir.path().to_path_buf()));
        // Also when it is looked in for everything (nvm's default Node, changed while Duolo runs): the Node Duolo
        // started with is ahead of it there.
        add_search_dirs([dir.path().to_path_buf()]);
        assert_eq!(first(search_path_for(&file)), Some(dir.path().to_path_buf()));
        // A folder on the user's own PATH stays where they have it.
        let theirs = std::env::split_paths(&base_path()).last().unwrap();
        add_lookup_dirs([theirs.clone()]);
        let (shared, path) = with_one_path(|| search_path_for(&theirs.join("x")));
        assert_eq!(path, shared);
    }

    #[test]
    fn windows_commands_are_not_wsls_own() {
        let drives = drive_mounts("C:\\134 /mnt/c 9p rw,aname=drvfs;path=C:\\134 0 0\n/dev/sda /mnt/data ext4 rw 0 0");
        let theirs = |path: &str| on_windows_drive(std::path::Path::new(path), &drives);
        assert!(theirs("/mnt/c/Users/me/AppData/Roaming/npm/codex"));
        assert!(!theirs("/mnt/data/bin/codex") && !theirs("/mnt/cc/codex") && !theirs("/home/me/.local/bin/codex"));
        assert!(!on_windows_drive(std::path::Path::new("/mnt/c/codex"), &[]), "not in WSL");
        // One the user gave the path of is theirs to use.
        let tool = "/mnt/c/Tools/zcode";
        assert!(is_windows_own(OsStr::new("zcode"), std::path::Path::new(tool), &drives));
        assert!(!is_windows_own(OsStr::new(tool), std::path::Path::new(tool), &drives));
    }

    /// Where the user said a program is: whatever the file is called, until it is gone or taken back.
    #[test]
    fn finds_a_program_where_the_user_said() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("renamed-by-hand.exe");
        std::fs::write(&file, "").unwrap();
        let program = "duolo-test-chosen";
        assert_eq!((find(program), chosen_in_use(program)), (None, None));
        set_chosen(program, Some(file.clone()));
        let on_path = || std::env::split_paths(&search_path().unwrap_or_default()).any(|d| d == dir.path());
        assert!(on_path(), "what is beside it is found by it");
        assert_eq!((find(program), chosen_in_use(program)), (Some(file.clone()), Some(file.clone())));
        std::fs::remove_file(&file).unwrap();
        assert_eq!((find(program), chosen_in_use(program)), (None, None), "moved away");
        std::fs::write(&file, "").unwrap();
        set_chosen(program, None);
        assert_eq!(find(program), None);
        assert!(!on_path());
        // One found the usual way goes ahead.
        set_chosen("git", Some(file.clone()));
        assert_ne!(find("git"), Some(file));
        assert_eq!(chosen_in_use("git"), None);
        set_chosen("git", None);
    }

    #[test]
    fn a_native_npm_shim_must_only_forward_the_arguments() {
        let header = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\n\
                      CALL :find_dp0\r\n";
        let command = r#""%dp0%\node_modules\tool\bin\tool.exe"   %*"#;
        let shim = format!("{header}{command}");
        for batch in [
            format!("{header}echo {command}"),
            format!("{header}SET API_HOST=local\r\n{command}"),
            format!("{shim}\r\necho done"),
            shim.replace("   %*", " --profile work %*"),
            shim.replace(r"tool\bin", r"..\other"),
            shim.replace("tool.exe", r#"tool.exe" "other.exe"#),
            shim.replace("tool.exe", "%BIN%.exe"),
            "SET API_HOST=local\r\n@\"%~dp0\\node_modules\\tool\\bin\\tool.exe\" %*".into(),
        ] {
            assert_eq!(shim_target(&batch), None, "{batch}");
        }
    }

    #[test]
    fn sees_through_npm_shims() {
        // What npm 10's cmd-shim writes.
        let shim = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\n\
                    CALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  \
                    SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || \
                    title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n";
        let sep = std::path::MAIN_SEPARATOR_STR;
        let expected = ["node_modules", "@anthropic-ai", "claude-code", "cli.js"].join(sep);
        assert_eq!(shim_target(shim), Some(expected));
        // The older one.
        let old =
            "@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\node_modules\\x\\bin\\x.js\" %*\r\n\
                   ) ELSE (\r\n  node  \"%~dp0\\node_modules\\x\\bin\\x.js\" %*\r\n)";
        assert_eq!(shim_target(old), Some(["node_modules", "x", "bin", "x.js"].join(sep)));
        // A package that is a native program: there is no node in between.
        let native = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\n\
                      CALL :find_dp0\r\n\"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe\"   %*\r\n";
        let expected = ["node_modules", "@anthropic-ai", "claude-code", "bin", "claude.exe"].join(sep);
        assert_eq!(shim_target(native).as_deref(), Some(expected.as_str()));
        assert_eq!(shim_target(r#"@"%~dp0\node_modules\@anthropic-ai\claude-code\bin\claude.exe" %*"#), Some(expected));
        // A batch file of the user's own stays a batch file.
        assert_eq!(shim_target("@echo off\r\nC:\\tools\\agent.exe %*\r\n"), None);
        assert_eq!(shim_target("@\"%~dp0\\run.cmd\" %*"), None);
        assert_eq!(shim_target("@set KEY=1\r\n@rem not node\r\n@\"%~dp0\\agent.exe\" %*\r\n"), None);
        // Never on other systems.
        if !cfg!(windows) {
            assert_eq!(npm_shim(std::path::Path::new("/usr/local/bin/claude.cmd")), None);
        }
    }

    /// Asked under the engine's lock, long after the start.
    #[test]
    fn telling_how_a_program_was_started_looks_for_none() {
        find("sh");
        found_cache().programs.get_mut(OsStr::new("sh")).unwrap().0 = Instant::now() - JUST_FOUND * 2;
        let before = slow_calls();
        for program in ["sh", "duolo-never-looked-for"] {
            assert_eq!((launch_kind(program), comes_from(program)), ("program", "other"));
        }
        assert_eq!(slow_calls(), before);
    }

    #[test]
    fn names_a_version_manager_and_no_folder_of_the_users() {
        let of = |paths: &[&str]| manager_of(paths.iter().map(std::path::Path::new));
        assert_eq!(of(&["/home/a/.nvmd/bin/node", "/opt/homebrew/bin/codex"]), "nvmd");
        assert_eq!(of(&["/home/a/.nvm/versions/node/v22/bin/codex"]), "nvm");
        assert_eq!(of(&["/home/volta-fan/secret/bin/codex"]), "other");
    }

    #[test]
    fn knows_what_cmd_cannot_take() {
        let args = |arg: &str| vec!["-c".to_string(), arg.to_string()];
        assert!(!trips_cmd(&args(r#"url="http://127.0.0.1:1/mcp/x""#)));
        assert!(trips_cmd(&args("`duolo automation ls|run`")) && trips_cmd(&args("a\nb")));
        assert!(!trips_cmd(&args(&"x".repeat(8000))) && trips_cmd(&args(&"x".repeat(8200))));
    }

    /// nvm-desktop's `node.exe` runs `cmd.exe /C node …`: the Node it stands for is started instead.
    #[test]
    fn finds_the_node_behind_nvm_desktop() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join(".nvmd");
        let (bin, other) = (home.join("bin"), dir.path().join("other"));
        let put = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        };
        let node = put(bin.join("node.exe"), "");
        assert!(hands_to_cmd(&node));
        assert_eq!(behind_nvmd(&node), None, "no Node chosen");
        for version in ["20.1.0", "22.9.0", "22.14.0"] {
            put(home.join("versions").join(version).join("node.exe"), "");
        }
        put(home.join("default"), "v20.1.0\n");
        assert_eq!(behind_nvmd(&node), Some(home.join("versions/20.1.0/node.exe")));
        put(home.join("default"), "22");
        assert_eq!(behind_nvmd(&node), Some(home.join("versions/22.14.0/node.exe")));
        // What npm installed for that Node, and a program it doesn't have.
        let codex = put(bin.join("codex.exe"), "");
        assert_eq!(behind_nvmd(&codex), None);
        put(home.join("versions/22.14.0/codex.cmd"), "");
        assert_eq!(behind_nvmd(&codex), Some(home.join("versions/22.14.0/codex.cmd")));
        // The versions kept elsewhere.
        put(other.join("22.1.0/node.exe"), "");
        put(home.join("setting.json"), &serde_json::json!({ "directory": other }).to_string());
        assert_eq!(behind_nvmd(&node), Some(other.join("22.1.0/node.exe")));
        // Any other Node is as it was.
        let plain = put(dir.path().join("nodejs/node.exe"), "");
        assert!(!hands_to_cmd(&plain) && behind_nvmd(&plain).is_none());
    }

    /// Only what the system would refuse goes another way: everything that started before starts as it did.
    #[test]
    fn a_prompt_leaves_the_command_line_only_when_it_cannot_be_on_it() {
        let limit = match std::env::consts::OS {
            "windows" => 28_000,
            "linux" => 131_000,
            _ => 900_000,
        };
        assert!(fits_an_argument(&"x".repeat(limit), &[]) && !fits_an_argument(&"x".repeat(limit + 1_000), &[]));
        let instructions = "x".repeat(12_000);
        assert_eq!(fits_an_argument(&"x".repeat(20_000), &[instructions]), !cfg!(windows));
    }

    #[test]
    fn knows_voltas_programs() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join(if cfg!(windows) { "agent.exe" } else { "agent" });
        std::fs::write(&program, "").unwrap();
        assert!(!hands_to_cmd(&program));
        std::fs::write(dir.path().join("volta-shim.exe"), "").unwrap();
        assert!(hands_to_cmd(&program));
    }

    #[test]
    fn quotes_batch_command_lines() {
        assert!(is_batch_path(OsStr::new(r"C:\npm\claude.CMD")));
        assert!(!is_batch_path(OsStr::new(r"C:\bin\codex.exe")));
        let line = batch_command_line(OsStr::new(r"C:\npm\codex.cmd"), &["resume".into(), r#"50% "done" \"#.into()]);
        assert_eq!(line.as_deref(), Some(r#""C:\npm\codex.cmd" "resume" "50% ""done"" \\""#));
        assert_eq!(batch_command_line(OsStr::new("a.cmd"), &["two\nlines".into()]), None);
    }

    #[cfg(unix)]
    #[test]
    fn runs_in_the_folder_it_says() {
        let dir = tempfile::tempdir().unwrap();
        let mut prompted = Prompted::new(&OneShot::from(vec!["printenv".into(), "PWD".into()]), None).unwrap();
        prompted.in_dir(dir.path()).stdout(Stdio::piped());
        let (child, _tree) = prompted.spawn().unwrap();
        let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        assert_eq!(out.trim(), dir.path().display().to_string(), "PWD 也是这个目录");
    }

    #[test]
    fn only_allowed_features_stay_on() {
        let listing = "apps                 stable             true\nshell_tool  stable  true\n\
                       removed_one          removed            false\nName Stage Enabled\n";
        assert_eq!(parse_enabled(listing), ["apps", "shell_tool"]);
        // 假程序：`features list` 时列出功能，其他时候打印收到的参数。
        let dir = tempfile::tempdir().unwrap();
        let prog = dir.path().join("agent.sh");
        std::fs::write(&prog, "if [ \"$1\" = features ]; then printf 'apps x true\\nshell_tool x true\\nold x false\\n'; else echo \"$*\"; fi\n").unwrap();
        let gate = FeatureGate {
            list: vec![prog.display().to_string(), "features".into(), "list".into()],
            allow: vec!["shell_tool".into()],
            disable: vec!["-c".into(), "features.{feature}=false".into()],
            ..Default::default()
        };
        let one = OneShot {
            argv: vec!["sh".into(), "-c".into(), "echo \"$*\"".into(), "sh".into(), "exec".into()],
            features: Some(gate),
            ..Default::default()
        };
        let mut prompted = Prompted::build(&one, Some("go"), false, None, None);
        prompted.cmd.stdout(Stdio::piped());
        let (child, _tree) = prompted.spawn().unwrap();
        let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        assert_eq!(out.trim(), "exec -c features.apps=false go", "新功能默认关掉，允许的留着");
    }

    /// A command run before any environment check still gets only the arguments its version takes: it is asked first.
    #[cfg(unix)]
    #[test]
    fn arguments_follow_the_version_found_when_it_runs() {
        use std::os::unix::fs::PermissionsExt;
        let map = |arg: &str, v: &str| std::collections::BTreeMap::from([(arg.to_string(), v.to_string())]);
        let gate = VersionGate {
            ask: vec!["--version".into()],
            since: map("--standalone", "2.0.0"),
            until: map("--pure", "2.0.0"),
        };
        for (says, expected) in [
            ("echo 1.19.6", "run --pure -- go"),
            ("echo opencode v2.0.0", "run --standalone -- go"),
            ("exit 1", "run --standalone -- go"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let prog = dir.path().join("agent");
            let script = format!("#!/bin/sh\nif [ \"$1\" = --version ]; then {says}; else echo \"$*\"; fi\n");
            std::fs::write(&prog, script).unwrap();
            std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).unwrap();
            let one = OneShot {
                argv: [prog.to_str().unwrap(), "run", "--pure", "--standalone"].map(String::from).to_vec(),
                separator: Some("--".into()),
                versions: Some(gate.clone()),
                ..Default::default()
            };
            let run = Prompted::build(&one, Some("go"), false, None, None);
            let (_, out) = output_within(run, Duration::from_secs(10)).unwrap();
            assert_eq!(out.trim(), expected, "{says}");
        }
    }

    /// What [`FeatureGate::disable_args`] gives for `sh`.
    #[cfg(unix)]
    fn turned_off(gate: &FeatureGate) -> Vec<String> {
        gate.disable_args("sh", &Asked::new("sh", &command("sh")))
    }

    /// `agent` says the version `says` prints to `--version`, else its arguments.
    #[cfg(unix)]
    fn versioned(agent: &std::path::Path, says: &str) -> OneShot {
        use std::os::unix::fs::PermissionsExt;
        let script = format!("#!/bin/sh\nif [ \"$1\" = --version ]; then {says}; else echo \"$*\"; fi\n");
        std::fs::write(agent, script).unwrap();
        std::fs::set_permissions(agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let map = |arg: &str| std::collections::BTreeMap::from([(arg.to_string(), "2.0.0".to_string())]);
        OneShot {
            argv: [agent.to_str().unwrap(), "run", "--pure", "--standalone"].map(String::from).to_vec(),
            versions: Some(VersionGate {
                ask: vec!["--version".into()],
                since: map("--standalone"),
                until: map("--pure"),
            }),
            ..Default::default()
        }
    }

    #[cfg(unix)]
    fn ran(one: &OneShot, dir: Option<&std::path::Path>) -> String {
        let run = Prompted::build(one, None, false, None, dir);
        output_within(run, Duration::from_secs(10)).unwrap().1.trim().to_string()
    }

    /// A version manager's launcher runs what the folder asks for, also when that changed since the last run.
    #[cfg(unix)]
    #[test]
    fn a_program_is_asked_its_version_where_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let one = versioned(&dir.path().join("agent"), "cat .version 2>/dev/null || echo 2.6.7");
        assert_eq!(ran(&one, None), "run --standalone");
        std::fs::write(project.join(".version"), "1.19.6").unwrap();
        assert_eq!(ran(&one, Some(&project)), "run --pure");
        std::fs::write(project.join(".version"), "2.0.0").unwrap();
        assert_eq!(ran(&one, Some(&project)), "run --standalone");
        assert_eq!(version_in_folder(&one, &["--version".into()], &project).as_deref(), Some("2.0.0"));

        // However long the launcher is.
        let padding = format!("{}\ncat .version 2>/dev/null || echo 2.6.7", "# more of it\n".repeat(1000));
        let one = versioned(&dir.path().join("long-agent"), &padding);
        assert_eq!(ran(&one, None), "run --standalone");
        std::fs::write(project.join(".version"), "1.19.6").unwrap();
        assert_eq!(ran(&one, Some(&project)), "run --pure");
    }

    /// Two commands that are links to one launcher, which goes by the name it is called by.
    #[cfg(unix)]
    #[test]
    fn commands_sharing_a_launcher_have_versions_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = dir.path().join("launcher");
        let one = versioned(&launcher, "case \"$0\" in *old) echo 1.19.6;; *) echo 2.6.7;; esac");
        let called = |name: &str| {
            let link = dir.path().join(name);
            std::os::unix::fs::symlink(&launcher, &link).unwrap();
            let mut one = one.clone();
            one.argv[0] = link.display().to_string();
            one
        };
        let (old, new) = (called("old"), called("new"));
        for one in [&old, &new] {
            assert!(probe(one.program(), &["--version".into()], Duration::from_secs(10)).is_some());
        }
        assert_eq!((ran(&old, None), ran(&new, None)), ("run --pure".into(), "run --standalone".into()));
    }

    /// Failing to say its version once (busy, looking for an update) doesn't settle what it is taken for.
    #[cfg(unix)]
    #[test]
    fn a_version_not_said_once_is_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let says = format!("[ -e '{}' ] && echo 1.19.6 || exit 1", ready.display());
        let one = versioned(&dir.path().join("agent"), &says);
        let args = ["--version".to_string()];
        assert_eq!(ask(std::path::Path::new(one.program()), &args, Duration::from_secs(10)), Answer::Refused);
        assert!(runs_unanswered(one.program(), &args));
        std::fs::write(&ready, "").unwrap();
        assert_eq!(ran(&one, None), "run --pure");
        // Known once, not saying it doesn't undo that.
        std::fs::remove_file(&ready).unwrap();
        ask(std::path::Path::new(one.program()), &args, Duration::from_secs(10));
        assert_eq!(ran(&one, None), "run --pure");

        // Neither does printing nothing, which is no version either.
        let ready = dir.path().join("ready-too");
        let says = format!("[ -e '{}' ] && echo 1.19.6 || true", ready.display());
        let one = versioned(&dir.path().join("mute"), &says);
        assert_eq!(probe(one.program(), &args, Duration::from_secs(10)).as_deref(), Some(""));
        std::fs::write(&ready, "").unwrap();
        assert_eq!(ran(&one, None), "run --pure");
    }

    /// Slow once isn't without an answer: asked again, and there to run again. One the system ends can't be run, unless
    /// only the arguments did it.
    #[cfg(unix)]
    #[test]
    fn a_slow_program_runs_and_one_ended_by_the_system_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let args = ["--version".to_string()];
        let version = |file: &std::path::Path, ms| ask_version(file, &args, Duration::from_millis(ms), true);
        let slow = dir.path().join("slow");
        versioned(&slow, "sleep 30");
        let name = slow.to_str().unwrap();
        set_runs(&slow, false);
        assert_eq!(version(&slow, 300), Some(String::new()));
        assert!(!is_unrunnable(&slow));
        assert!(runs_unanswered(name, &args));
        // Not waited for again right away, wherever it runs; once it answers, it is no longer slow.
        assert!(slow_to_answer(name, &args));
        let place = Place::within(&slow, Some(dir.path()));
        place.answered(&args, Answer::TimedOut);
        let started = Instant::now();
        assert_eq!(version_in_folder(&OneShot::from(vec![name.to_string()]), &args, dir.path()), None);
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        Place::anywhere(&slow).answered(&args, Answer::Said("1.0.0".into()));
        assert!(!slow_to_answer(name, &args));

        let killed = dir.path().join("killed");
        versioned(&killed, "kill -9 $$");
        assert_eq!(ask(&killed, &["run".into()], Duration::from_secs(30)), Answer::Said("run\n".into()));
        assert_eq!(ask(&killed, &args, Duration::from_secs(30)), Answer::Crashed);
        assert!(!is_unrunnable(&killed));
        assert_eq!(version(&killed, 30_000), None);
        assert!(is_unrunnable(&killed));
    }

    /// A program may list a feature it won't take a setting for (Codex 0.175 lists `pets` but refuses
    /// `-c features.pets=false`): that one stays on and the run still starts with the others turned off.
    #[cfg(unix)]
    #[test]
    fn features_the_program_refuses_to_turn_off_are_left_on() {
        let dir = tempfile::tempdir().unwrap();
        let prog = dir.path().join("agent.sh");
        let script = "case \"$*\" in *features.pets=false*) echo 'unknown field' >&2; exit 1;; esac\n\
                      if [ \"$1\" = features ]; then printf 'apps x true\\npets x true\\nhooks x true\\n'; else echo \"$*\"; fi\n";
        std::fs::write(&prog, script).unwrap();
        let gate = FeatureGate {
            list: vec![prog.display().to_string(), "features".into(), "list".into()],
            allow: Vec::new(),
            disable: vec!["-c".into(), "features.{feature}=false".into()],
            ..Default::default()
        };
        let args = turned_off(&gate);
        assert_eq!(args.join(" "), "-c features.apps=false -c features.hooks=false");
        // Asked again (as on the next run), the answer is the same.
        assert_eq!(turned_off(&gate), args);
    }

    /// A listing that fails with any setting at all (a broken config) says nothing about the features: they are all
    /// still turned off, so the run fails as before rather than start with them on.
    #[cfg(unix)]
    #[test]
    fn a_check_that_refuses_everything_turns_everything_off() {
        let dir = tempfile::tempdir().unwrap();
        let prog = dir.path().join("agent.sh");
        let script = "case \"$*\" in *-c*) echo 'bad config' >&2; exit 1;; esac\n\
                      printf 'apps x true\\nhooks x true\\n'\n";
        std::fs::write(&prog, script).unwrap();
        let gate = FeatureGate {
            list: vec![prog.display().to_string(), "features".into(), "list".into()],
            allow: Vec::new(),
            disable: vec!["-c".into(), "features.{feature}=false".into()],
            ..Default::default()
        };
        assert_eq!(turned_off(&gate).join(" "), "-c features.apps=false -c features.hooks=false");
    }

    #[test]
    fn prompt_goes_to_stdin_for_batch_files() {
        let run = |batch: bool| {
            // 打印参数个数和标准输入。提示词里有空格，免得 Windows 上 Git 自带的 sh 按换行拆开参数。
            let argv = ["sh", "-c", "echo $#; cat", "sh"].map(String::from).to_vec();
            let mut prompted = Prompted::build(&argv.into(), Some("two words\nand lines"), batch, None, None);
            prompted.cmd.stdout(Stdio::piped());
            let (child, _tree) = prompted.spawn().unwrap();
            String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
        };
        assert_eq!(run(false), "1\n");
        assert_eq!(run(true), "0\ntwo words\nand lines");
        assert!(Prompted::new(&OneShot::default(), Some("x")).is_none());
    }

    /// Nor is it asked which features it has, which starts it too.
    #[cfg(unix)]
    #[test]
    fn no_files_no_feature_probe() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("not-a-folder");
        std::fs::write(&blocked, "").unwrap();
        let probed = dir.path().join("probed");
        let features = FeatureGate {
            list: vec!["-c".into(), format!("touch '{}'", probed.display())],
            allow: Vec::new(),
            disable: vec!["--disable".into(), "{feature}".into()],
            ..Default::default()
        };
        let argv = ["sh", "-c", "true"].map(String::from).to_vec();
        let one =
            OneShot { files: vec![("settings.json".into(), "{}".into())], features: Some(features), ..argv.into() };
        let prompted = Prompted::build(&one, None, false, Some(&blocked), None);
        assert!(prompted.startup_error.is_some());
        assert!(!probed.exists());
    }

    /// The files may be what keeps it safe (Qwen Code's hooks off): when they cannot be written, it does not run.
    #[test]
    fn no_files_no_run() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("not-a-folder");
        std::fs::write(&blocked, "").unwrap();
        // A fixed command run in the folder: no path in the shell text (Windows paths and spaces would break it).
        let marker = dir.path().join("ran");
        let argv = ["sh", "-c", "touch ran"].map(String::from).to_vec();
        let one = OneShot { files: vec![("settings.json".into(), "{}".into())], ..OneShot::from(argv) };
        let start = |one: &OneShot, base: Option<&std::path::Path>| {
            let mut prompted = Prompted::build(one, None, false, base, None);
            prompted.in_dir(dir.path());
            prompted.spawn()
        };
        let err = start(&one, Some(&blocked)).unwrap_err();
        let user = err.get_ref().and_then(|e| e.downcast_ref::<crate::UserError>());
        assert!(matches!(user, Some(crate::UserError::AgentFilesFailed { path, .. }) if path.contains("not-a-folder")));
        assert!(start(&one, None).is_err(), "no data folder either");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!marker.exists());
        // Without files it runs as before.
        let plain = OneShot { files: Vec::new(), ..one };
        let (mut child, _tree) = start(&plain, Some(&blocked)).unwrap();
        assert!(child.wait().unwrap().success());
        assert!(marker.exists());
    }

    /// Duolo's data folder given as a relative path: the program, running in another folder, still finds them.
    #[cfg(unix)]
    #[test]
    fn files_are_found_from_another_folder() {
        let base = tempfile::tempdir_in(".").unwrap();
        let relative = std::path::Path::new(".").join(base.path().file_name().unwrap());
        let files = vec![("settings.json".to_string(), "hooks off".to_string())];
        let argv = ["sh", "-c", "cat \"$SETTINGS\""].map(String::from).to_vec();
        let one =
            OneShot { files, env: vec![("SETTINGS".into(), "{files}/settings.json".into())], ..OneShot::from(argv) };
        let elsewhere = tempfile::tempdir().unwrap();
        let mut prompted = Prompted::build(&one, None, false, Some(&relative), None);
        prompted.in_dir(elsewhere.path());
        prompted.cmd.stdout(Stdio::piped());
        let (child, _tree) = prompted.spawn().unwrap();
        assert_eq!(String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap(), "hooks off");
    }

    /// `{files}` in an argument names the folder too (an agent file given by its path).
    #[cfg(unix)]
    #[test]
    fn files_are_named_in_arguments() {
        let base = tempfile::tempdir().unwrap();
        let files = vec![("agent.md".to_string(), "read only".to_string())];
        let argv = ["cat", "{files}/agent.md"].map(String::from).to_vec();
        let one = OneShot { files, ..OneShot::from(argv) };
        let mut prompted = Prompted::build(&one, None, false, Some(base.path()), None);
        prompted.cmd.stdout(Stdio::piped());
        let (child, _tree) = prompted.spawn().unwrap();
        assert_eq!(String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap(), "read only");
    }

    #[test]
    fn files_are_written_once_and_kept_private() {
        let base = tempfile::tempdir().unwrap();
        let files = vec![("settings.json".to_string(), r#"{"disableAllHooks": true}"#.to_string())];
        let dir = write_files(base.path(), &files).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("settings.json")).unwrap(), files[0].1);
        assert_eq!(write_files(base.path(), &files).unwrap(), dir, "the same files, the same folder");
        // Changed behind our back: written again.
        std::fs::write(dir.join("settings.json"), "{}").unwrap();
        write_files(base.path(), &files).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("settings.json")).unwrap(), files[0].1);
        let other = vec![("settings.json".to_string(), "{}".to_string())];
        assert_ne!(write_files(base.path(), &other).unwrap(), dir);
        // Two writing the same file at once (two reviews starting together): both succeed and find it.
        let together = vec![("together.json".to_string(), "x".repeat(100_000))];
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (base, together) = (base.path().to_path_buf(), together.clone());
                std::thread::spawn(move || {
                    let dir = write_files(&base, &together).unwrap();
                    // Changed each time, so every one of them writes. Windows refuses it while another thread is
                    // replacing the file, which is then being written anyway.
                    let _ = std::fs::write(dir.join("together.json"), "changed");
                    write_files(&base, &together).unwrap()
                })
            })
            .collect();
        for thread in threads {
            let dir = thread.join().unwrap();
            assert!(dir.join("together.json").exists());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    #[test]
    fn prompt_is_not_read_as_an_option() {
        let run = |one: &OneShot, batch: bool| {
            let mut prompted = Prompted::build(one, Some("- two words"), batch, None, None);
            prompted.cmd.stdout(Stdio::piped());
            let (child, _tree) = prompted.spawn().unwrap();
            String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
        };
        let argv = ["sh", "-c", "for a; do echo \"[$a]\"; done; cat", "sh"].map(String::from).to_vec();
        let mut one = OneShot::from(argv);
        assert_eq!(run(&one, false), "[ - two words]\n");
        one.separator = Some("--".into());
        one.stdin_args = vec!["-".into()];
        assert_eq!(run(&one, false), "[--]\n[- two words]\n");
        assert_eq!(run(&one, true), "[-]\n- two words", "从标准输入给的时候不用分隔");
        one.prompt_flag = Some("--prompt=".into());
        assert_eq!(run(&one, false), "[--prompt=- two words]\n", "one argument, in place of the separator");
        assert_eq!(run(&one, true), "[-]\n- two words");
    }

    #[test]
    fn output_is_limited_in_time() {
        // A few seconds: starting `sh` alone can take over a second on a busy Windows runner.
        let sh = |script: &str| {
            let argv = ["sh", "-c", script].map(String::from).to_vec();
            output_within(Prompted::new(&argv.into(), None).unwrap(), Duration::from_secs(4))
        };
        let (status, out) = sh("echo hi; exit 3").unwrap();
        assert_eq!((status.code(), out.trim()), (Some(3), "hi"));
        let started = Instant::now();
        assert_eq!(sh("sleep 30").unwrap_err().kind(), io::ErrorKind::TimedOut);
        // 命令结束了，它留下的后台进程还占着输出管道。
        assert_eq!(sh("sleep 30 & echo done").unwrap().1.trim(), "done");
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
    }

    /// 真实的批处理文件：带换行和特殊字符的提示词要原样到它手里。
    #[cfg(windows)]
    #[test]
    fn batch_file_receives_a_multi_line_prompt() {
        let dir = tempfile::tempdir().unwrap();
        // 路径里有空格，像 C:\Program Files 那样。
        let bin = dir.path().join("my tools");
        std::fs::create_dir(&bin).unwrap();
        let script = bin.join("codex.cmd");
        std::fs::write(&script, "@echo off\r\necho args=%*\r\nfindstr \"^\"\r\n").unwrap();
        let prompt = "first line\nsecond & \"quoted\" 100% %PATH% ^ > <\nlast";
        let argv = [script.display().to_string(), "exec".into(), "--color".into(), "never".into()];
        let mut prompted = Prompted::new(&argv.to_vec().into(), Some(prompt)).unwrap();
        prompted.cmd.stdout(Stdio::piped());
        let (child, _tree) = prompted.spawn().unwrap();
        let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap().replace('\r', "");
        assert!(out.contains("args=exec --color never") && out.contains(prompt), "{out}");
    }

    #[test]
    fn finds_programs_on_path() {
        let git = resolve("git");
        assert!(git.is_absolute(), "{}", git.display());
        assert_eq!(resolve("definitely-not-a-command"), PathBuf::from("definitely-not-a-command"));
    }

    /// A service it started out of its process tree, holding on to its stderr, isn't waited for.
    #[cfg(unix)]
    #[test]
    fn a_service_left_behind_does_not_hold_up_what_was_said() {
        let service = "perl -MPOSIX -e 'exit if fork; setsid; exit if fork; open STDOUT, \">/dev/null\"; sleep 15'";
        let script = format!("echo out; echo why >&2; {service}; sleep 0.5; exit 3");
        let run = OneShot { argv: vec!["sh".into(), "-c".into(), script], ..Default::default() };
        let started = Instant::now();
        let run = Prompted::new(&run, None).unwrap();
        let (status, out, said) = output_and_errors_within(run, Duration::from_secs(10)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(8), "{:?}", started.elapsed());
        assert_eq!((exit_word(&status).as_str(), out.trim(), said.trim()), ("3", "out", "why"));
    }
}
