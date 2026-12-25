//! 启动外部命令（git、claude、codex、语音识别…）时，按当前系统的规则找到可执行文件。
//!
//! Windows 上 npm 装的 `claude`、`codex` 实际是 `claude.cmd`，直接 `Command::new("claude")` 只会找 `.exe`，
//! 会报找不到命令。这里用 `which` 按 PATH 和 PATHEXT 查找，找不到时原样交给系统（报错由调用方处理）。

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, RwLock};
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

/// Where the user said a program is (Settings → Agents), by its name. Used only when it is on no PATH and in none of
/// [`EXTRA_DIRS`]: one installed the usual way later goes ahead of it.
static CHOSEN: RwLock<Vec<(OsString, PathBuf)>> = RwLock::new(Vec::new());

/// How long where a fallback was found (or not) is trusted before looking again (Orca's figure).
const FALLBACK_TTL: Duration = Duration::from_secs(30);

type Locate = Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

struct Fallback {
    program: OsString,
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

/// Finds `program` at the first of the paths `locate` gives that exists, when it is found nowhere else; replaces
/// what was given for it before. See [`FALLBACKS`].
pub fn set_fallback(program: impl Into<OsString>, locate: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static) {
    let program = program.into();
    let fallback = Fallback { program: program.clone(), locate: Box::new(locate), found: Mutex::new(None) };
    let mut fallbacks = FALLBACKS.write().unwrap_or_else(|p| p.into_inner());
    fallbacks.retain(|f| f.program != fallback.program);
    fallbacks.push(fallback);
    drop(fallbacks);
    forget_found(Some(&program));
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
    let late = shell_env().path.clone();
    let in_late = late.and_then(|path| which::which_in(program, Some(path), std::env::current_dir().ok()?).ok());
    in_late
        .or_else(|| which::which(program).ok())
        .or_else(|| {
            let extra = EXTRA_DIRS.read().unwrap_or_else(|p| p.into_inner());
            let paths = (!extra.is_empty()).then(|| std::env::join_paths(extra.iter()).ok()).flatten()?;
            which::which_in(program, Some(paths), std::env::current_dir().ok()?).ok()
        })
        .or_else(|| chosen(program))
        .or_else(|| fallback(program))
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
/// ([`JUST_FOUND`]); one that wasn't always is, as it may have been installed since.
pub fn resolve(program: impl AsRef<OsStr>) -> PathBuf {
    let program = program.as_ref();
    find_to_run(program).unwrap_or_else(|| PathBuf::from(program))
}

/// Finds `program` and what it runs through (node, for an npm shim) before it is started under the engine's lock:
/// there [`resolve`] then has them at hand.
pub fn find_before_start(program: impl AsRef<OsStr>) {
    npm_shim(&resolve(program));
}

fn find_to_run(program: &OsStr) -> Option<PathBuf> {
    let known = found_cache().programs.get(program).cloned();
    match known {
        Some((at, Some(path))) if at.elapsed() < JUST_FOUND && path.is_file() => Some(path),
        _ => find(program),
    }
}

/// As `Command::new`, but finds the executable by the system's rules first, and gives it the login shell's variables
/// read late (see [`ShellEnv`]); on Windows, no console window pops up.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    COMMANDS.set(COMMANDS.get() + 1);
    let program = resolve(program);
    #[allow(unused_mut)]
    let mut cmd = match npm_shim(&program) {
        Some((node, script)) => {
            let mut cmd = Command::new(node);
            cmd.arg(script);
            cmd
        }
        None => Command::new(program),
    };
    if let Some(path) = search_path() {
        cmd.env("PATH", path);
    }
    let (vars, removed) = shell_env_vars();
    cmd.envs(vars);
    for name in removed {
        cmd.env_remove(name);
    }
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
    /// Turns off the MCP servers the user set up for it that aren't allowed, the same way: they run outside its
    /// sandbox, so a read-only run must not start them.
    pub mcp_servers: Option<FeatureGate>,
    /// Small files it is pointed at (name, content), e.g. a settings file that turns hooks off: written under
    /// Duolo's data folder before it runs, and `{files}` in [`OneShot::env`] values and in its arguments is that
    /// folder.
    pub files: Vec<(String, String)>,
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
    /// Asks every time rather than once per version of the program: what it lists follows the user's own settings
    /// (the MCP servers they added), not the program.
    pub fresh: bool,
}

impl FeatureGate {
    /// The arguments that turn features off. Empty when the listing cannot be run (the command itself keeps
    /// whatever limits it has). A fresh listing is asked as `run` will run (its account's variables, its folder):
    /// another account may have other servers, and the settings for names it does not have are dropped like any
    /// the program refuses, rather than fail the run.
    pub fn disable_args(&self, program: &str, run: &OneShot, dir: Option<&std::path::Path>) -> Vec<String> {
        let listing = if self.fresh {
            probe_fresh(program, &self.list, run, dir)
        } else {
            probe(program, &self.list, PROBE_TIMEOUT)
        };
        if listing.is_none() {
            eprintln!("cannot list what to turn off with {program} {}: running it as it is", self.list.join(" "));
        }
        let names: Vec<String> = listing
            .map(|out| parse_enabled(&out))
            .unwrap_or_default()
            .into_iter()
            .filter(|name| !self.allow.contains(name))
            .collect();
        // A listing may name a feature that takes no setting: a program's own list may name one it refuses
        // (Codex 0.175 lists `pets`), and a fresh one may name an MCP server the program's config has no entry
        // for (the Codex desktop app lists its bundled plugins' servers, which `-c mcp_servers.<name>.enabled=false`
        // turns into a config entry with no transport). Passing either fails the whole run, so they are probed
        // first and the refused ones left as they are.
        let names =
            if self.fresh { self.fresh_accepted(program, run, dir, names) } else { self.accepted(program, names) };
        names.iter().flat_map(|name| self.args_for(name)).collect()
    }

    fn args_for(&self, name: &str) -> Vec<String> {
        self.disable.iter().map(|arg| arg.replace("{feature}", name)).collect()
    }

    /// The same check as [`Self::accepted`] for a fresh listing, asked with the run's environment and in its
    /// folder every time, like the listing itself, and not cached: what the listing names follows the user's
    /// settings, so a refusal only holds for the servers listed now. A listing that names a server the program's
    /// config has no entry for (the Codex desktop app lists its bundled plugins' MCP servers) fails with the
    /// setting passed, and that one is left as it is rather than failing the run.
    fn fresh_accepted(
        &self,
        program: &str,
        run: &OneShot,
        dir: Option<&std::path::Path>,
        names: Vec<String>,
    ) -> Vec<String> {
        let with = |names: &[String]| -> Vec<String> {
            self.list.iter().cloned().chain(names.iter().flat_map(|name| self.args_for(name))).collect()
        };
        if names.is_empty() || fresh_takes(program, &with(&names), run, dir) != Some(false) {
            // A probe that did not finish decides nothing, as in `accepted`: the settings stay in, so a wrong
            // one fails the run loudly rather than leave a server silently out of the sandbox.
            return names;
        }
        Self::refusing(program, names, true, &|part: &[String]| {
            fresh_takes(program, &with(part), run, dir) != Some(false)
        })
    }

    /// The features in `names` the program lets these arguments turn off: the listing is run again with all of them
    /// after it, and when that fails, with halves of them until the refused ones are found. Remembered per version of the program, like the listing.
    fn accepted(&self, program: &str, names: Vec<String>) -> Vec<String> {
        let with = |names: &[String]| -> Vec<String> {
            self.list.iter().cloned().chain(names.iter().flat_map(|name| self.args_for(name))).collect()
        };
        if names.is_empty() || probed(program, &with(&names)).is_some() {
            return names;
        }
        let key = probe_key(program, &with(&names));
        let cache = accepted_cache();
        if let Some(found) = cache.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
            return found.clone();
        }
        let kept = match takes(program, &with(&names)) {
            Some(true) => return names,
            // Didn't finish: run as before, with all of them, and don't wait for it again on every run.
            None => names,
            Some(false) => {
                Self::refusing(program, names, false, &|part: &[String]| takes(program, &with(part)) != Some(false))
            }
        };
        cache.lock().unwrap_or_else(|p| p.into_inner()).insert(key, kept.clone());
        kept
    }

    /// `names` without the ones `ok` refuses, the whole set having been refused already: halves that pass are kept
    /// whole, so finding the one or two refused takes a few runs, not one per feature. When every one is refused:
    /// for a version-keyed listing the check itself is what fails (a broken config, a listing that won't take
    /// settings), so all of them stay in and the run fails as it would have; a fresh listing names only what the
    /// program itself just listed, so a refusal means the settings do not apply to them, and they are all left as
    /// they are rather than fail the run.
    fn refusing(program: &str, names: Vec<String>, fresh: bool, ok: &dyn Fn(&[String]) -> bool) -> Vec<String> {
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
            if fresh {
                eprintln!("{program} refused every setting to turn these off; leaving them as they are");
                return Vec::new();
            }
            eprintln!("{program} refused every setting to turn features off; turning them off anyway");
            return names;
        }
        let refused: Vec<&str> = names.iter().filter(|name| !kept.contains(name)).map(String::as_str).collect();
        eprintln!("{program} won't let these be turned off, leaving them as they are: {}", refused.join(", "));
        kept
    }
}

/// Whether `program args` runs and succeeds (remembered like [`probe`] when it does); None when it didn't finish.
fn takes(program: &str, args: &[String]) -> Option<bool> {
    if probed(program, args).is_some() {
        return Some(true);
    }
    let argv: Vec<String> = std::iter::once(program.to_string()).chain(args.iter().cloned()).collect();
    let (status, out) = output_within(Prompted::new(&OneShot::from(argv), None)?, PROBE_TIMEOUT).ok()?;
    if status.success() {
        remember(program, args, &out);
    }
    Some(status.success())
}

/// [`FeatureGate::accepted`]'s answers when some feature was refused, by program version and arguments.
type AcceptedCache =
    std::sync::Mutex<std::collections::HashMap<(PathBuf, Option<std::time::SystemTime>, Vec<String>), Vec<String>>>;

fn accepted_cache() -> &'static AcceptedCache {
    static CACHE: std::sync::OnceLock<AcceptedCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Like [`fresh_takes`], with its output.
fn probe_fresh(program: &str, args: &[String], run: &OneShot, dir: Option<&std::path::Path>) -> Option<String> {
    let (ok, out) = fresh_run(program, args, run, dir)?;
    ok.then_some(out)
}

/// Whether `program args` runs and succeeds, asked with `run`'s environment and in `dir`, every time, like
/// [`takes`] without remembering: the listing follows the user's settings. None when it did not finish (it
/// could not start, or the wait ran out): nothing was decided, unlike a finished run that failed.
fn fresh_takes(program: &str, args: &[String], run: &OneShot, dir: Option<&std::path::Path>) -> Option<bool> {
    fresh_run(program, args, run, dir).map(|(ok, _out)| ok)
}

fn fresh_run(program: &str, args: &[String], run: &OneShot, dir: Option<&std::path::Path>) -> Option<(bool, String)> {
    let argv: Vec<String> = std::iter::once(program.to_string()).chain(args.iter().cloned()).collect();
    let ask = OneShot { argv, env: run.env.clone(), env_remove: run.env_remove.clone(), ..OneShot::default() };
    let (status, out) = output_within(Prompted::new_in(&ask, None, dir)?, PROBE_TIMEOUT).ok()?;
    Some((status.success(), out))
}

/// 问程序一件事（版本号、功能列表）最长等多久。
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// 记住的输出：键是（程序的真实路径，修改时间，参数），程序自己升级后修改时间变了，就重新问。
type ProbeCache =
    std::sync::Mutex<std::collections::HashMap<(PathBuf, Option<std::time::SystemTime>, Vec<String>), String>>;

fn probe_cache() -> &'static ProbeCache {
    static CACHE: std::sync::OnceLock<ProbeCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Some program's answer is remembered. Before that [`probed`] looks for nothing.
pub fn anything_probed() -> bool {
    !probe_cache().lock().unwrap_or_else(|p| p.into_inner()).is_empty()
}

fn probe_key(program: &str, args: &[String]) -> (PathBuf, Option<std::time::SystemTime>, Vec<String>) {
    // Asked under the engine's lock, for every agent: never through the PATH for one known to be missing.
    let path = find_known(program).unwrap_or_else(|| PathBuf::from(program));
    let real = std::fs::canonicalize(&path).unwrap_or(path);
    let modified = std::fs::metadata(&real).and_then(|m| m.modified()).ok();
    (real, modified, args.to_vec())
}

/// 运行 `program args`，返回并记住它的标准输出。没运行成功（找不到、出错、超时）时为 None，不记住。
pub fn probe(program: &str, args: &[String], timeout: Duration) -> Option<String> {
    if let Some(found) = probed(program, args) {
        return Some(found);
    }
    let argv: Vec<String> = std::iter::once(program.to_string()).chain(args.iter().cloned()).collect();
    let (status, out) = output_within(Prompted::new(&OneShot::from(argv), None)?, timeout).ok()?;
    status.success().then(|| remember(program, args, &out)).flatten()
}

/// 只看记住的，不运行（拿着锁的时候用）。
pub fn probed(program: &str, args: &[String]) -> Option<String> {
    // Before the first check there is nothing to look for the program for: the window opens without waiting.
    if !anything_probed() {
        return None;
    }
    let key = probe_key(program, args);
    probe_cache().lock().unwrap_or_else(|p| p.into_inner()).get(&key).cloned()
}

/// 记住别处运行得到的输出（例如环境检查里的 `--version`），返回它。
pub fn remember(program: &str, args: &[String], output: &str) -> Option<String> {
    probe_cache().lock().unwrap_or_else(|p| p.into_inner()).insert(probe_key(program, args), output.to_string());
    Some(output.to_string())
}

/// `<功能名> … <true|false>` 的行里开着的功能名。
fn parse_enabled(listing: &str) -> Vec<String> {
    let name_ok =
        |name: &str| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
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
    /// Why its [`OneShot::files`] could not be written: then it is not started (they may be what keeps it safe,
    /// e.g. a settings file that turns hooks off).
    files_failed: Option<crate::UserError>,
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
        let mut cmd = command(one.program());
        for key in &one.env_remove {
            cmd.env_remove(key);
        }
        let mut files_failed = None;
        let mut folder = String::new();
        if !one.files.is_empty() {
            let failed = |path: &std::path::Path, detail: String| crate::UserError::AgentFilesFailed {
                path: path.display().to_string(),
                detail,
            };
            match files {
                Some(base) => match write_files(base, &one.files) {
                    Ok(dir) => folder = dir.display().to_string(),
                    Err((path, err)) => files_failed = Some(failed(&path, err.to_string())),
                },
                None => {
                    let why = crate::tf("process.dataFolderUnknown", &[("var", &crate::paths::HOME_ENV)]);
                    files_failed = Some(failed(std::path::Path::new("agent-files"), why));
                }
            }
        }
        cmd.args(one.argv.iter().skip(1).map(|arg| arg.replace("{files}", &folder)));
        let env: Vec<(String, String)> =
            one.env.iter().map(|(k, v)| (k.clone(), v.replace("{files}", &folder))).collect();
        // Asking the agent which features it has starts it: not when it would not be started anyway.
        if files_failed.is_none() {
            let run = OneShot { env: env.clone(), env_remove: one.env_remove.clone(), ..OneShot::default() };
            for gate in one.features.iter().chain(&one.mcp_servers) {
                cmd.args(gate.disable_args(one.program(), &run, dir));
            }
        }
        cmd.envs(env);
        if let Some(dir) = dir {
            cmd.current_dir(dir).env("PWD", dir);
        }
        let mut stdin = None;
        match prompt {
            Some(prompt) if batch => {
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
        Self { cmd, stdin, files_failed }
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
        if let Some(why) = self.files_failed {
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
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    Ok(std::process::Output { status, stdout, stderr })
}

/// Reads a child's pipe to the end on a thread of its own.
fn read_all(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut out);
        }
        out
    })
}

/// 运行 `command`（和它启动的子进程），读它的 stdout；超过 `timeout` 就全部结束，返回 `TimedOut`。
pub fn output_within(mut command: Prompted, timeout: Duration) -> io::Result<(ExitStatus, String)> {
    command.cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    let (mut child, tree) = command.spawn()?;
    let mut stdout = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => break None,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    // 正常结束的，它留下的后台进程也可能还占着输出管道，不结束就一直读不完。
    tree.kill(None, KILL_WAIT);
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::ErrorKind::TimedOut.into());
    };
    let out = reader.join().unwrap_or_default();
    Ok((status, String::from_utf8_lossy(&out).into_owned()))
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

/// The command goes through cmd.exe, which cannot carry arguments with line breaks: a batch file that is not an
/// npm shim (see [`npm_shim`]). Always false on other systems.
pub fn runs_through_cmd(program: impl AsRef<OsStr>) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let program = resolve(program);
    is_batch_file(&program) && npm_shim(&program).is_none()
}

/// [`runs_through_cmd`] as far as known, for showing what an agent can do rather than starting it: false for a program
/// never looked for, which isn't looked for now either.
pub fn known_through_cmd(program: impl AsRef<OsStr>) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let known = found_cache().programs.get(program.as_ref()).and_then(|(_, path)| path.clone());
    known.is_some_and(|path| is_batch_file(&path) && npm_shim(&path).is_none())
}

/// What a Windows npm shim (`claude.cmd` from `npm i -g`, written by npm's cmd-shim) runs: node, and the package's
/// script. The shim only does `node "%dp0%\node_modules\…\cli.js" %*`, so Duolo starts node itself and the
/// arguments reach the script as they are, line breaks included. None for any other file, and on other systems.
pub fn npm_shim(program: &std::path::Path) -> Option<(PathBuf, PathBuf)> {
    if !is_batch_file(program) {
        return None;
    }
    let dir = program.parent()?;
    let script = dir.join(shim_script(&std::fs::read_to_string(program).ok()?)?);
    let node = Some(dir.join("node.exe")).filter(|n| n.is_file()).or_else(|| find_to_run(OsStr::new("node")))?;
    script.is_file().then_some((node, script))
}

/// The script an npm shim hands to node, relative to the shim's folder: the quoted `%dp0%\…` (or the older
/// `%~dp0\…`) word on the line that passes the arguments on (`%*`). None when the text is not such a shim.
fn shim_script(text: &str) -> Option<String> {
    if !text.contains("node") {
        return None;
    }
    let line = text.lines().find(|l| l.trim_end().ends_with("%*"))?;
    // The quoted words: every other piece between quotes.
    let words = line.split('"').skip(1).step_by(2);
    let script = words
        .filter_map(|w| w.strip_prefix(r"%dp0%\").or_else(|| w.strip_prefix(r"%~dp0\")))
        .find(|w| [".js", ".cjs", ".mjs"].iter().any(|ext| w.to_ascii_lowercase().ends_with(ext)))?;
    (!script.contains('%')).then(|| script.replace('\\', std::path::MAIN_SEPARATOR_STR))
}

/// A command as the user types it in a task's shell (`$SHELL` on macOS and Linux, PowerShell on Windows), with
/// its environment variables: `env A=1 prog 'arg'`, or `$env:A='1'; & 'prog' 'arg'`. Every word is quoted, so
/// spaces and special characters stay as they are.
pub fn shell_line(env: &[(String, String)], program: &str, args: &[String]) -> String {
    shell_line_for(cfg!(windows), env, program, args)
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

/// Duolo 新建文件夹和克隆仓库的默认位置：`~/DuoloProjects`，不和用户自己的 `~/projects` 混在一起。
/// 设了 `DUOLO_HOME`（测试、多开一份）时放在数据目录里，调度 bot、定时任务的文件夹不和正式的共用。
pub fn projects_dir() -> PathBuf {
    match std::env::var_os(crate::paths::HOME_ENV).filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir).join("DuoloProjects"),
        None => home_dir().join("DuoloProjects"),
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
        let out = command("sh").args(["-c", "printf %s \"$PATH\""]).output().unwrap();
        assert_eq!(var_os("PATH"), Some(OsString::from(String::from_utf8(out.stdout).unwrap())));
    }
}

#[cfg(test)]
mod tests {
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
        set_fallback("duolo-test-fallback", move || locate.lock().unwrap().clone());
        assert_eq!(find("duolo-test-fallback"), None, "the app isn't installed");
        assert!(!found_in_app("duolo-test-fallback"));
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "").unwrap();
        // Not found is trusted a while; found again once looked for again (here: given anew).
        set_fallback("duolo-test-fallback", {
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
        assert_eq!(find("duolo-test-fallback"), Some(new));
        let path = search_path().unwrap_or_default();
        assert!(!std::env::split_paths(&path).any(|d| d == dir.path()));
        assert_eq!(store_package_root("Duolo.NoSuchApp_0000000000000"), None);
        let codex = package_family("OpenAI.Codex_26.1212.5555.0_x64__2p2nqsd0c76g0");
        assert_eq!(codex.as_deref(), Some("OpenAI.Codex_2p2nqsd0c76g0"));
        let runtime = package_family("OpenAI.CodexPrimaryRuntime.v26-1123-915-0_26.1123.915.0_x64__3k8sg7r9htsxt");
        assert_eq!(runtime.as_deref(), Some("OpenAI.CodexPrimaryRuntime.v26-1123-915-0_3k8sg7r9htsxt"));
        assert_eq!(package_family("Not.A.Package"), None);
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
    fn sees_through_npm_shims() {
        // What npm 10's cmd-shim writes.
        let shim = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\n\
                    CALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  \
                    SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || \
                    title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n";
        let sep = std::path::MAIN_SEPARATOR_STR;
        let expected = ["node_modules", "@anthropic-ai", "claude-code", "cli.js"].join(sep);
        assert_eq!(shim_script(shim), Some(expected));
        // The older one.
        let old =
            "@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\node_modules\\x\\bin\\x.js\" %*\r\n\
                   ) ELSE (\r\n  node  \"%~dp0\\node_modules\\x\\bin\\x.js\" %*\r\n)";
        assert_eq!(shim_script(old), Some(["node_modules", "x", "bin", "x.js"].join(sep)));
        // A batch file of the user's own stays a batch file.
        assert_eq!(shim_script("@echo off\r\nC:\\tools\\agent.exe %*\r\n"), None);
        assert_eq!(shim_script("@\"%~dp0\\run.cmd\" %*"), None);
        // Never on other systems.
        if !cfg!(windows) {
            assert_eq!(npm_shim(std::path::Path::new("/usr/local/bin/claude.cmd")), None);
        }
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
            fresh: false,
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
            fresh: false,
        };
        let args = gate.disable_args("sh", &OneShot::default(), None);
        assert_eq!(args.join(" "), "-c features.apps=false -c features.hooks=false");
        // Asked again (as on the next run), the answer is the same.
        assert_eq!(gate.disable_args("sh", &OneShot::default(), None), args);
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
            fresh: false,
        };
        assert_eq!(
            gate.disable_args("sh", &OneShot::default(), None).join(" "),
            "-c features.apps=false -c features.hooks=false"
        );
    }

    /// MCP servers the user added run outside the sandbox: listed as JSON each time, the ones on are turned off.
    /// They are listed as the run will run, with its account's variables and in its folder: another account has
    /// other servers.
    #[cfg(unix)]
    #[test]
    fn mcp_servers_are_turned_off_as_listed_for_the_run() {
        let listing = r#"[{"name":"seo","enabled":true},{"name":"off","enabled":false},{"name":"a.b","enabled":true}]"#;
        assert_eq!(parse_enabled(listing), ["seo"]);
        let dir = tempfile::tempdir().unwrap();
        let (home, work) = (dir.path().join("account"), dir.path().join("work"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(home.join("servers"), r#"[{"name":"seo","enabled":true}]"#).unwrap();
        // A fake agent: `mcp` lists its account's servers and notes where it ran; otherwise it prints its arguments.
        let prog = dir.path().join("agent.sh");
        let script = "if [ \"$1\" = mcp ]; then pwd > \"$AGENT_HOME/where\"; cat \"$AGENT_HOME/servers\"; else echo \"$*\"; fi\n";
        std::fs::write(&prog, script).unwrap();
        let one = OneShot {
            argv: vec!["sh".into(), prog.display().to_string(), "exec".into()],
            env: vec![("AGENT_HOME".into(), home.display().to_string())],
            mcp_servers: Some(FeatureGate {
                list: vec![prog.display().to_string(), "mcp".into(), "list".into()],
                allow: Vec::new(),
                disable: vec!["-c".into(), "mcp_servers.{feature}.enabled=false".into()],
                fresh: true,
            }),
            ..Default::default()
        };
        let run = || {
            let mut prompted = Prompted::build(&one, Some("go"), false, None, Some(&work));
            prompted.cmd.stdout(Stdio::piped());
            let (child, _tree) = prompted.spawn().unwrap();
            String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
        };
        assert_eq!(run().trim(), "exec -c mcp_servers.seo.enabled=false go");
        let listed_in = std::fs::read_to_string(home.join("where")).unwrap();
        assert_eq!(std::fs::canonicalize(listed_in.trim()).unwrap(), std::fs::canonicalize(&work).unwrap());
        // One the user adds later is turned off too, without waiting for the program to change.
        std::fs::write(home.join("servers"), r#"[{"name":"seo","enabled":true},{"name":"db","enabled":true}]"#)
            .unwrap();
        assert!(run().contains("mcp_servers.db.enabled=false"));
    }

    /// A fresh listing may name a server the program's config has no entry for (the Codex desktop app lists its
    /// bundled plugins' MCP servers): the setting for it fails the whole run, so that one is left as it is and
    /// the others are still turned off.
    #[cfg(unix)]
    #[test]
    fn a_fresh_listing_name_the_config_has_no_entry_for_is_left_on() {
        let dir = tempfile::tempdir().unwrap();
        let (home, work) = (dir.path().join("account"), dir.path().join("work"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(home.join("servers"), r#"[{"name":"cua","enabled":true},{"name":"seo","enabled":true}]"#)
            .unwrap();
        // A fake agent: `mcp` lists its account's servers; a setting for a server its config has no entry for
        // fails the run as the real one does.
        let prog = dir.path().join("agent.sh");
        let script = "case \"$*\" in *mcp_servers.cua.enabled=false*) echo 'invalid transport' >&2; exit 1;; esac\n\
                      if [ \"$1\" = mcp ]; then cat \"$AGENT_HOME/servers\"; else echo \"$*\"; fi\n";
        std::fs::write(&prog, script).unwrap();
        let gate = FeatureGate {
            list: vec![prog.display().to_string(), "mcp".into(), "list".into()],
            allow: Vec::new(),
            disable: vec!["-c".into(), "mcp_servers.{feature}.enabled=false".into()],
            fresh: true,
        };
        let run = OneShot {
            argv: vec!["sh".into(), prog.display().to_string(), "exec".into()],
            env: vec![("AGENT_HOME".into(), home.display().to_string())],
            ..Default::default()
        };
        let args = gate.disable_args("sh", &run, Some(&work)).join(" ");
        assert_eq!(args, "-c mcp_servers.seo.enabled=false");
        // Asked again (as on the next run), the answer is the same.
        assert_eq!(gate.disable_args("sh", &run, Some(&work)).join(" "), args);
    }

    /// A fresh listing may name only servers the program's config has no entry for (a Codex desktop profile whose
    /// only listed servers are the bundled plugins'): every setting is refused, and all of them are left as they
    /// are so the run starts, unlike a version-keyed listing where a full refusal means the check itself failed.
    #[cfg(unix)]
    #[test]
    fn a_fresh_listing_refused_entirely_leaves_every_server_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("account");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("servers"), r#"[{"name":"cua","enabled":true},{"name":"app","enabled":true}]"#)
            .unwrap();
        // A fake agent: `mcp` lists its account's servers; a setting for any of them fails the run, as the real
        // one does for a server its config has no entry for.
        let prog = dir.path().join("agent.sh");
        let script = "case \"$*\" in *enabled=false*) echo 'invalid transport' >&2; exit 1;; esac\n\
                      if [ \"$1\" = mcp ]; then cat \"$AGENT_HOME/servers\"; else echo \"$*\"; fi\n";
        std::fs::write(&prog, script).unwrap();
        let gate = FeatureGate {
            list: vec![prog.display().to_string(), "mcp".into(), "list".into()],
            allow: Vec::new(),
            disable: vec!["-c".into(), "mcp_servers.{feature}.enabled=false".into()],
            fresh: true,
        };
        let run = OneShot {
            argv: vec!["sh".into(), prog.display().to_string(), "exec".into()],
            env: vec![("AGENT_HOME".into(), home.display().to_string())],
            ..Default::default()
        };
        assert_eq!(gate.disable_args("sh", &run, None), Vec::<String>::new());
    }

    /// A fresh probe that does not finish decides nothing: the settings stay in, so a wrong one fails the run
    /// loudly rather than leave a server silently out of the sandbox.
    #[cfg(unix)]
    #[test]
    fn a_fresh_check_that_does_not_finish_keeps_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("account");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("servers"), r#"[{"name":"cua","enabled":true}]"#).unwrap();
        // The listing answers at once; a check with a setting to answer hangs past the wait.
        let prog = dir.path().join("agent.sh");
        let script = "if [ \"$1\" = mcp ]; then\n\
                        if [ \"$#\" -gt 2 ]; then sleep 12; else cat \"$AGENT_HOME/servers\"; fi\n\
                      else\n\
                        echo \"$*\"\n\
                      fi\n";
        std::fs::write(&prog, script).unwrap();
        let gate = FeatureGate {
            list: vec![prog.display().to_string(), "mcp".into(), "list".into()],
            allow: Vec::new(),
            disable: vec!["-c".into(), "mcp_servers.{feature}.enabled=false".into()],
            fresh: true,
        };
        let run = OneShot {
            argv: vec!["sh".into(), prog.display().to_string(), "exec".into()],
            env: vec![("AGENT_HOME".into(), home.display().to_string())],
            ..Default::default()
        };
        assert_eq!(gate.disable_args("sh", &run, None), vec!["-c", "mcp_servers.cua.enabled=false"]);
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
            fresh: false,
        };
        let argv = ["sh", "-c", "true"].map(String::from).to_vec();
        let one =
            OneShot { files: vec![("settings.json".into(), "{}".into())], features: Some(features), ..argv.into() };
        let prompted = Prompted::build(&one, None, false, Some(&blocked), None);
        assert!(prompted.files_failed.is_some());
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
}
