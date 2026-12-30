//! An app started from the Dock, Finder or a desktop icon lacks what the user set in their shell: PATH is only the
//! system's (/usr/bin:/bin…), missing claude and codex installed by Homebrew, in ~/.local/bin and the like; proxies and
//! API keys are missing too, and agents can't reach the network. So the user's login shell is read.
//!
//! The desktop app doesn't wait for it before opening its window ([`start`], as Orca and T3 Code do): a slow profile
//! kept the window out of sight for seconds, and a program the profile ran (nvm's node) checked in with the system as
//! Duolo meanwhile, so the Dock icon came, went and came back. It starts with what the last run read and the system
//! offers, reads the shell in the background, and gives what it reads to the processes started after
//! (`duolo_core::process::set_shell_env`); starting an agent or a terminal waits for that first read, a few seconds at
//! most (`duolo_core::process::await_shell_env`). Agents resumed after a restart wait for the second read too
//! (`duolo_core::process::await_shell_env_to_resume`). Without anything kept from a last run (the first start, the first since
//! an update) the shell is read once before the window, as it was before there was a cache: it may set where Duolo's
//! data is (`DUOLO_HOME`).
//!
//! When the shell can't be read (a profile slow right after booting, a timeout), commands are still found:
//! - the usual install places (Homebrew, ~/.local/bin, version managers) are always looked in too;
//! - it is read again in the background at once, waiting longer, then retried a few times;
//! - an agent whose command isn't found reads it again and tries once more (see `commands::start_agent`).
//!
//! `duolo serve` (a host in WSL, no window) reads it before anything else instead ([`load`]).

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use duolo_core::paths::Paths;

/// 开头和结尾的标记，由 shell 里的 printf 用两段拼出来：有的 shell（dash）把上一条命令的最后一个参数放进
/// 环境变量 `_`，标记要是整个写在参数里，就会在环境变量中间提前出现。
const MARKER: &str = "__DUOLO_ENV_";
const BEGIN: &str = "__DUOLO_ENV_BEGIN";
const END: &str = "__DUOLO_ENV_END";
/// 启动时最多等多久：要在打开窗口之前读完。
const TIMEOUT: Duration = Duration::from_secs(5);
/// 后台再读时等得久一点：shell 配置慢（开机后第一次、pyenv 等着锁）也能等到。
const SLOW_TIMEOUT: Duration = Duration::from_secs(30);
/// 后台读不到时隔多久再试、最多试几次。电脑刚醒、网络盘还没挂上时读不到，过一会儿就好了。
const RETRY_EVERY: Duration = Duration::from_secs(30);
const RETRIES: u32 = 10;
/// The most a login shell's output is read: past it, what it prints is not the variables.
const MAX_OUTPUT: usize = 4 << 20;

/// 描述那个 shell 自己的变量，不带进来。
const SHELL_ONLY: &[&str] = &[
    "_",
    PROBE,
    "PWD",
    "OLDPWD",
    "SHLVL",
    "SHELL",
    "TERM",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "TERM_SESSION_ID",
    "TMPDIR",
];

/// Set in the shell that is read, so a heavy profile can tell and skip what only a person at a terminal needs (a
/// prompt, a multiplexer), as Orca's `ORCA_SHELL_PATH_PROBE`.
const PROBE: &str = "DUOLO_SHELL_ENV_PROBE";

/// What is kept for the next start ([`start`]): what finds programs and sets the language, never what may be a secret
/// (API keys, a proxy with a password in it), which only ever comes from the shell itself (T3 Code keeps a list too).
pub const CACHED: &[&str] = &[
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "DUOLO_HOME",
    "HOMEBREW_PREFIX",
    "HOMEBREW_CELLAR",
    "HOMEBREW_REPOSITORY",
    "NVM_DIR",
    "NVM_BIN",
    "VOLTA_HOME",
    "BUN_INSTALL",
    "PNPM_HOME",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GOPATH",
    "JAVA_HOME",
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
];

/// What the desktop app started with: the launch's environment, and which variables it took from the cache, to tell
/// later what the shell adds or no longer sets.
struct Launch {
    env: HashMap<OsString, OsString>,
    from_cache: Vec<OsString>,
    cache: Option<PathBuf>,
}

static LAUNCH: std::sync::OnceLock<Launch> = std::sync::OnceLock::new();

/// The desktop app's start: what the last run read, at once, and the login shell in the background, so the window doesn't
/// wait for it. Before other threads start: it sets this process's environment from the cache.
pub fn start() {
    let launch: HashMap<OsString, OsString> = std::env::vars_os().collect();
    let cache = Paths::discover().ok().map(|paths| (paths.shell_env_file(), paths.shell_path_file()));
    // Nothing kept yet (the first start, or the first since an update): read the shell now, as before there was a
    // cache, so a data folder (`DUOLO_HOME`) set only there is the one opened, by this run as by the next.
    let read_now = cache.as_ref().filter(|(file, _)| !file.exists()).and_then(|(file, _)| {
        let login = login_env(TIMEOUT)?;
        write_cache(file, &login);
        Some(kept_of(&login).map(|(name, value)| (name.into(), value.into())).collect())
    });
    let kept = read_now.or_else(|| cache.as_ref().map(|(file, old)| read_cache(file, old))).unwrap_or_default();
    let mut from_cache = Vec::new();
    for (name, value) in kept {
        if name == "PATH" {
            // The last one first, as when it was read; the launch's after it, not lost.
            let current = launch.get(OsStr::new("PATH")).cloned().unwrap_or_default();
            let dirs = std::env::split_paths(&value).chain(std::env::split_paths(&current)).collect();
            if let Ok(path) = std::env::join_paths(dedup(dirs)) {
                std::env::set_var("PATH", path);
            }
        } else if !launch.contains_key(&name) {
            std::env::set_var(&name, value);
            from_cache.push(name);
        }
    }
    defaults();
    let cache = cache.map(|(file, _)| file);
    let _ = LAUNCH.set(Launch { env: launch, from_cache, cache: cache.clone() });
    duolo_core::process::expect_shell_env();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let missed = |attempt| match attempt {
            // Too slow the first time: what the user starts goes on with what there is.
            0 => {
                eprintln!("shell env: no answer in {} s, going on without it", TIMEOUT.as_secs());
                duolo_core::errors::failure("shell_env.read", "shellSlow", None);
                duolo_core::process::settle_shell_env();
            }
            // Agents to resume waited for this one too.
            1 => duolo_core::process::give_up_shell_env(),
            _ => {}
        };
        if read_until_answered(read_and_publish, missed, || std::thread::sleep(RETRY_EVERY)) {
            eprintln!("shell env: read in {} ms", started.elapsed().as_millis());
        } else {
            eprintln!("shell env: cannot read the login shell");
            duolo_core::errors::failure("shell_env.read", "internal", Some("unanswered"));
        }
    });
}

/// Reads until there is an answer, a few times at most; whether there was one. `missed` is told of each read without
/// one. The second read follows the first at once: a shell slow only just after the start answers then, and agents to
/// resume wait for it. Later ones come after a `pause`.
fn read_until_answered(
    mut read: impl FnMut(Duration) -> bool,
    mut missed: impl FnMut(u32),
    mut pause: impl FnMut(),
) -> bool {
    for attempt in 0..=RETRIES {
        if attempt > 1 {
            pause();
        }
        if read(if attempt == 0 { TIMEOUT } else { SLOW_TIMEOUT }) {
            return true;
        }
        missed(attempt);
    }
    false
}

/// What the last run kept ([`CACHED`]); the old file with only PATH when there's none yet.
fn read_cache(file: &Path, old: &Path) -> Vec<(OsString, OsString)> {
    if let Some(kept) =
        std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<HashMap<String, String>>(&b).ok())
    {
        return kept
            .into_iter()
            .filter(|(name, _)| CACHED.contains(&name.as_str()))
            .map(|(n, v)| (n.into(), v.into()))
            .collect();
    }
    std::fs::read(old)
        .ok()
        .filter(|p| !p.is_empty())
        .map(|p| vec![("PATH".into(), OsString::from_vec(p))])
        .unwrap_or_default()
}

/// What [`CACHED`] names of what the shell set.
fn kept_of(login: &HashMap<OsString, OsString>) -> impl Iterator<Item = (&'static str, &str)> {
    CACHED.iter().filter_map(|name| Some((*name, login.get(OsStr::new(name))?.to_str()?)))
}

/// Keeps what [`CACHED`] names of what the shell set, readable by this user only.
fn write_cache(file: &Path, login: &HashMap<OsString, OsString>) {
    let kept: HashMap<&str, &str> = kept_of(login).collect();
    let Ok(json) = serde_json::to_vec(&kept) else { return };
    let tmp = file.with_extension("json.tmp");
    let written = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &json));
    if written.is_ok() {
        let _ = duolo_core::store::replace_file(&tmp, file);
    }
}

/// Reads the login shell and gives what it set to the processes started from now on; whether it was read.
fn read_and_publish(timeout: Duration) -> bool {
    let Some(launch) = LAUNCH.get() else { return false };
    let Some(login) = login_env(timeout) else { return false };
    if let Some(file) = &launch.cache {
        write_cache(file, &login);
    }
    let current = launch.env.get(OsStr::new("PATH")).cloned().unwrap_or_default();
    let path = login.get(OsStr::new("PATH")).map(|path| {
        let dirs = std::env::split_paths(path).chain(std::env::split_paths(&current)).collect();
        std::env::join_paths(dedup(dirs)).unwrap_or_else(|_| path.clone())
    });
    // The data folder is the one this run opened: what the shell says only takes effect at the next start (the cache).
    let data = |name: &OsString| name == duolo_core::paths::HOME_ENV;
    let removed = launch.from_cache.iter().filter(|name| !login.contains_key(*name) && !data(name)).cloned().collect();
    let vars = additions(&launch.env, login).filter(|(name, _)| name != "PATH" && !data(name)).collect();
    duolo_core::process::set_shell_env(path, vars, removed);
    true
}

/// What every start adds: the usual install places, and a language for programs that would take Chinese for ASCII.
fn defaults() {
    refresh_dirs();
    // Started from the Dock there is no language: use UTF-8, as the system's own terminal does.
    if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|name| std::env::var_os(name).is_none_or(|v| v.is_empty())) {
        std::env::set_var("LANG", if cfg!(target_os = "macos") { "en_US.UTF-8" } else { "C.UTF-8" });
    }
}

/// 补上用户在 shell 里设置的环境变量：PATH 换成登录 shell 的，其他的只补当前没有的。
/// 读不到时先用上次的 PATH，并在后台接着读。要在启动其他线程之前调用。
pub fn load() {
    let cache = Paths::discover().ok().map(|paths| paths.shell_path_file());
    let current: HashMap<OsString, OsString> = std::env::vars_os().collect();
    match login_env(TIMEOUT) {
        Some(login) => {
            if let (Some(file), Some(path)) = (&cache, login.get(OsStr::new("PATH"))) {
                let _ = std::fs::write(file, path.as_bytes());
            }
            for (name, value) in additions(&current, login) {
                std::env::set_var(name, value);
            }
        }
        None => {
            if let Some(path) = cache.as_ref().and_then(|file| std::fs::read(file).ok()).filter(|p| !p.is_empty()) {
                // 上次的放前面，和读到时一样；现在的接在后面，不丢。
                let current = current.get(OsStr::new("PATH")).cloned().unwrap_or_default();
                let dirs =
                    std::env::split_paths(&OsString::from_vec(path)).chain(std::env::split_paths(&current)).collect();
                if let Ok(path) = std::env::join_paths(dedup(dirs)) {
                    std::env::set_var("PATH", path);
                }
            }
            std::thread::spawn(move || retry(cache));
        }
    }
    defaults();
}

/// Reads the login shell again (an agent just installed may have added its directory to the profile): the desktop app
/// gives all it sets to the processes started from now on, `duolo serve` looks in its PATH's new directories too. Not
/// set in this process: other threads are running, and changing the environment then isn't safe. Whether it was read.
/// Takes a while: never while holding the engine's lock.
pub fn refresh_path() -> bool {
    if LAUNCH.get().is_some() {
        return read_and_publish(TIMEOUT);
    }
    refresh(TIMEOUT, None)
}

fn refresh(timeout: Duration, cache: Option<&Path>) -> bool {
    let Some(path) = login_env(timeout).and_then(|mut env| env.remove(OsStr::new("PATH"))) else { return false };
    if let Some(file) = cache {
        let _ = std::fs::write(file, path.as_bytes());
    }
    duolo_core::process::add_search_dirs(std::env::split_paths(&path));
    true
}

/// 启动时没读到：在后台多等一会儿再读，读不到隔一会儿再试。
fn retry(cache: Option<PathBuf>) {
    for _ in 0..RETRIES {
        if refresh(SLOW_TIMEOUT, cache.as_deref()) {
            return;
        }
        std::thread::sleep(RETRY_EVERY);
    }
    eprintln!("shell env: cannot read PATH from the login shell");
    duolo_core::errors::failure("shell_env.path", "internal", Some("unanswered"));
}

/// Where command-line tools are usually installed. Started from the Dock without the login shell read, PATH lacks them.
/// Only looked in last, never ahead of the user's own PATH (see `EXTRA_DIRS`). Version managers first: they own node,
/// which `codex` needs.
/// Return the shared PATH additions and the Nodes whose commands run with that Node (see `LOOKUP_DIRS`): nvm's default
/// one is both, as it may not be the one Duolo started with.
fn install_dirs(home: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let within = |name: &str, dir: &str| moved_to(name).map(|d| d.join(dir));
    let mut dirs: Vec<PathBuf> =
        [within("MISE_DATA_DIR", "shims"), within("ASDF_DATA_DIR", "shims"), within("VOLTA_HOME", "bin")]
            .into_iter()
            .flatten()
            .collect();
    dirs.extend([".local/share/mise/shims", ".asdf/shims", ".volta/bin"].iter().map(|dir| home.join(dir)));
    dirs.extend(fnm_dirs(home).into_iter().map(|dir| dir.join("aliases/default/bin")));
    let mut lookup = Vec::new();
    let mut npm_configs = Vec::new();
    for nvm in nvm_dirs(home) {
        let bins: Vec<PathBuf> = nvm_nodes(&nvm).into_iter().filter(|dir| dir.is_dir()).collect();
        if let Some(default) = bins.first() {
            if let Some(prefix) = default.parent() {
                npm_configs.push(prefix.join("etc/npmrc"));
            }
            dirs.push(default.clone());
        }
        lookup.extend(bins);
    }
    dirs.extend([within("BUN_INSTALL", "bin"), moved_to("PNPM_HOME"), within("N_PREFIX", "bin")].into_iter().flatten());
    // Read the user's and global npm settings without running npm or reading a project's .npmrc.
    let npm = |key: &str| moved_to(key).or_else(|| moved_to(&key.to_ascii_lowercase()));
    if let Some(prefix) = npm("NPM_CONFIG_PREFIX") {
        dirs.push(prefix.join("bin"));
        npm_configs.insert(0, prefix.join("etc/npmrc"));
    }
    if let Some(global) = npm("NPM_CONFIG_GLOBALCONFIG") {
        npm_configs = vec![global];
    } else {
        if cfg!(target_os = "macos") {
            npm_configs.push("/opt/homebrew/etc/npmrc".into());
        }
        npm_configs.extend(["/usr/local/etc/npmrc".into(), "/etc/npmrc".into()]);
    }
    let user = npm("NPM_CONFIG_USERCONFIG").into_iter().chain([home.join(".npmrc")]);
    for file in user.chain(npm_configs) {
        if !file.is_file() {
            continue;
        }
        let Ok(npmrc) = std::fs::read(file) else { continue };
        let var = |name: &str| duolo_core::process::var_os(name)?.into_string().ok();
        dirs.extend(crate::agent_path::npmrc_dirs(&String::from_utf8_lossy(&npmrc), home, "bin", var));
    }
    dirs.extend([".bun/bin", ".local/share/pnpm", ".yarn/bin", ".npm-global/bin"].iter().map(|dir| home.join(dir)));
    if cfg!(target_os = "macos") {
        dirs.push(home.join("Library/pnpm"));
        dirs.extend(["/opt/homebrew/bin", "/opt/homebrew/sbin"].map(PathBuf::from));
    }
    dirs.extend(["/usr/local/bin", "/usr/local/sbin"].map(PathBuf::from));
    if cfg!(target_os = "linux") {
        dirs.extend(["/home/linuxbrew/.linuxbrew/bin", "/snap/bin"].map(PathBuf::from));
    }
    dirs.push("/nix/var/nix/profiles/default/bin".into());
    dirs.extend([".nix-profile/bin", ".local/bin", "bin", ".vite-plus/bin"].map(|dir| home.join(dir)));
    // MacPorts, last as in Orca.
    if cfg!(target_os = "macos") {
        dirs.push("/opt/local/bin".into());
    }
    // Never a relative one (`prefix=packages` in npm's settings): on an agent's PATH that is a folder of the project.
    dirs.retain(|dir| dir.is_absolute() && dir.is_dir());
    (dirs, lookup)
}

/// fnm's folders, in the order fnm looks: `FNM_DIR`, the XDG data folder, the old `~/.fnm`, and on macOS
/// Application Support.
fn fnm_dirs(home: &Path) -> Vec<PathBuf> {
    let absolute = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let data = absolute("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
    let mut dirs: Vec<PathBuf> = absolute("FNM_DIR").into_iter().collect();
    dirs.extend([data.join("fnm"), home.join(".fnm")]);
    if cfg!(target_os = "macos") {
        dirs.push(home.join("Library/Application Support/fnm"));
    }
    dirs
}

/// The Nodes nvm has in `nvm`, the one it uses first: its `default` alias (`22`, `v22.3.1`, or other aliases such as
/// `lts/*`), else the newest installed, as nvm does without one. Then the others, newest first: what npm installed with
/// one of those is there only.
fn nvm_nodes(nvm: &Path) -> Vec<PathBuf> {
    let version =
        |name: &str| -> Vec<u64> { name.trim_start_matches('v').split('.').filter_map(|n| n.parse().ok()).collect() };
    let Ok(entries) = std::fs::read_dir(nvm.join("versions/node")) else { return Vec::new() };
    let mut installed: Vec<String> =
        entries.flatten().filter_map(|entry| entry.file_name().into_string().ok()).collect();
    installed.sort_by_key(|name| std::cmp::Reverse(version(name)));
    let read = |alias: &str| std::fs::read_to_string(nvm.join("alias").join(alias)).ok().map(|t| t.trim().to_string());
    let mut wanted = read("default");
    // An alias naming another one, as nvm writes them: `lts/*` names `lts/jod`, which names `v22.…`. One that comes
    // round again (edited by hand) prefers none, as in nvm and Orca.
    let mut seen = Vec::new();
    while let Some(alias) = wanted.clone().filter(|_| seen.len() < 10) {
        if seen.contains(&alias) {
            wanted = None;
            break;
        }
        let Some(next) = read(&alias) else { break };
        seen.push(alias);
        wanted = Some(next);
    }
    let prefix = wanted.map(|w| version(&w)).filter(|v| !v.is_empty());
    if let Some(used) = prefix.and_then(|p| installed.iter().position(|name| version(name).starts_with(&p))) {
        installed[..=used].rotate_right(1);
    }
    installed.iter().map(|name| nvm.join("versions/node").join(name).join("bin")).collect()
}

/// nvm's folders: where the user moved it to, and its usual one.
fn nvm_dirs(home: &Path) -> Vec<PathBuf> {
    dedup(moved_to("NVM_DIR").into_iter().chain([home.join(".nvm")]).collect())
}

/// Where the user moved a tool's folder to, by the variable it reads.
fn moved_to(name: &str) -> Option<PathBuf> {
    duolo_core::process::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The usual install places as they are now: one that wasn't there at the start is, once something was installed in
/// it. Quick (a few folders looked at).
pub fn refresh_dirs() {
    let (shared, lookup) = install_dirs(&duolo_core::process::home_dir());
    duolo_core::process::add_search_dirs(shared);
    duolo_core::process::add_lookup_dirs(lookup);
}

fn dedup(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = Vec::new();
    for dir in dirs {
        if !seen.contains(&dir) {
            seen.push(dir);
        }
    }
    seen
}

fn additions(
    current: &HashMap<OsString, OsString>,
    login: HashMap<OsString, OsString>,
) -> impl Iterator<Item = (OsString, OsString)> + '_ {
    login.into_iter().filter(|(name, _)| {
        let shell_only = SHELL_ONLY.iter().any(|s| name.as_os_str() == *s);
        !shell_only && (name == "PATH" || !current.contains_key(name))
    })
}

/// The desktop app's shell starts with the launch's environment, not this process's: what [`start`] took from the
/// cache would otherwise come back from it, still there after the user took it out of their profile.
fn login_env(timeout: Duration) -> Option<HashMap<OsString, OsString>> {
    let fallback = if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/sh" };
    login_env_of(&std::env::var("SHELL").unwrap_or_else(|_| fallback.into()), timeout, LAUNCH.get().map(|l| &l.env))
}

/// `base`: the environment the shell starts with, instead of this process's.
fn login_env_of(
    shell: &str,
    timeout: Duration,
    base: Option<&HashMap<OsString, OsString>>,
) -> Option<HashMap<OsString, OsString>> {
    // 交互式登录 shell 才会读 .zshrc；输出前后加标记，避开 shell 启动时打印的其他内容。
    // 变量的值里可能有换行，用 \0 分隔。
    let script = format!("printf {MARKER}%s BEGIN; /usr/bin/env -0; printf {MARKER}%s END");
    // Its output goes to a file, not a pipe: when Duolo goes away while the shell still writes, a pipe would send it
    // SIGPIPE, and zsh running its exit hooks from that signal handler deadlocks on its own output lock, staying
    // behind for good. A background program its profile starts can't hold a file open past the point either.
    let (out, mut reader) = output_file()?;
    // 不放进单独的进程组：从终端启动时，交互式 shell 在后台进程组里会被系统暂停。
    let mut command = Command::new(shell);
    if let Some(base) = base {
        command.env_clear().envs(base);
    }
    let mut child = command
        .args(["-ilc", &script])
        .env(PROBE, "1")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // What its profile started (a prompt's helper, an agent's daemon) goes with it: once it printed the variables,
    // a shell that doesn't exit would otherwise leave them running for good.
    let tree = duolo_core::proctree::ProcessTree::of(&child);
    // 边运行边读，读到结尾的标记就够了：.zshrc 里启动的后台程序可能一直不退出，等不到 shell 结束。
    let deadline = std::time::Instant::now() + timeout;
    let (mut out, mut seen) = (Vec::new(), 0_usize);
    let found = loop {
        let mut buf = [0; 8192];
        match reader.read(&mut buf) {
            Ok(n @ 1..) => out.extend_from_slice(&buf[..n]),
            // Gone without the end marker: nothing more is coming.
            Ok(0) if !matches!(child.try_wait(), Ok(None)) => {
                let _ = reader.read_to_end(&mut out);
                break markers(&out).is_some();
            }
            Ok(_) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break false,
        }
        // Only what came since the last look can hold the end marker.
        let new = &out[seen.saturating_sub(END.len())..];
        seen = out.len();
        if new.windows(END.len()).any(|w| w == END.as_bytes()) && markers(&out).is_some() {
            break true;
        }
        // A profile that keeps printing neither holds up the window nor fills memory.
        if out.len() > MAX_OUTPUT || std::time::Instant::now() >= deadline {
            break false;
        }
    };
    tree.kill(None, Duration::from_millis(500));
    let _ = child.kill();
    let _ = child.wait();
    found.then(|| parse(&out)).flatten()
}

/// A file for the shell to write to and a separate handle to read it from as it grows. Removed at once: the
/// variables (API keys among them) never stay on disk, even if Duolo goes away meanwhile.
fn output_file() -> Option<(std::fs::File, std::fs::File)> {
    static FILES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let names = (0..16).map(|_| {
        let n = FILES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("duolo-shell-env-{}-{nanos:08x}-{n}", std::process::id())
    });
    output_file_in(&std::env::temp_dir(), names)
}

/// Like [`output_file`], in `dir` at the first of `names` that is free. Only a file this call created is removed:
/// a name already taken is skipped, never replaced.
fn output_file_in(dir: &Path, names: impl Iterator<Item = String>) -> Option<(std::fs::File, std::fs::File)> {
    use std::os::unix::fs::OpenOptionsExt;
    for name in names {
        let path = dir.join(name);
        let write = match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        };
        let read = std::fs::File::open(&path).ok();
        let _ = std::fs::remove_file(&path);
        return Some((write, read?));
    }
    None
}

/// 两个标记之间的范围。
fn markers(out: &[u8]) -> Option<std::ops::Range<usize>> {
    let find = |from: usize, marker: &str| {
        out[from..].windows(marker.len()).position(|w| w == marker.as_bytes()).map(|i| from + i)
    };
    let start = find(0, BEGIN)? + BEGIN.len();
    Some(start..find(start, END)?)
}

fn parse(stdout: &[u8]) -> Option<HashMap<OsString, OsString>> {
    let vars: HashMap<OsString, OsString> = stdout[markers(stdout)?]
        .split(|b| *b == 0)
        .filter_map(|entry| {
            let eq = entry.iter().position(|b| *b == b'=').filter(|i| *i > 0)?;
            let (name, value) = (&entry[..eq], &entry[eq + 1..]);
            Some((OsString::from_vec(name.to_vec()), OsString::from_vec(value.to_vec())))
        })
        .collect();
    // PATH 一定有；没有说明读到的不是环境变量。
    vars.get(std::ffi::OsStr::from_bytes(b"PATH")).is_some_and(|p| !p.is_empty()).then_some(vars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn reads_variables_and_ignores_shell_noise() {
        let out = format!(
            "welcome!\n{BEGIN}PATH=/opt/homebrew/bin:/usr/bin\0HTTPS_PROXY=http://127.0.0.1:7890\0\
             MULTI=a\nb=c\0_=BEGIN\0{END}bye"
        );
        let vars = parse(out.as_bytes()).unwrap();
        assert_eq!(vars.len(), 4);
        assert_eq!(vars[&OsString::from("PATH")], "/opt/homebrew/bin:/usr/bin");
        assert_eq!(vars[&OsString::from("MULTI")], "a\nb=c");
        assert!(parse(b"nothing").is_none());
        assert!(parse(format!("{BEGIN}oops{END}").as_bytes()).is_none());
    }

    #[test]
    fn a_slow_shell_is_read_again_at_once_and_then_now_and_then() {
        use std::cell::RefCell;
        let run = |answers_at: Option<usize>| {
            let log = RefCell::new(Vec::new());
            let mut reads = 0;
            let read = |timeout: Duration| {
                log.borrow_mut().push(format!("read {}", timeout.as_secs()));
                reads += 1;
                Some(reads) == answers_at
            };
            let missed = |attempt| log.borrow_mut().push(format!("missed {attempt}"));
            let answered = read_until_answered(read, missed, || log.borrow_mut().push("pause".into()));
            (answered, log.into_inner())
        };
        assert_eq!(run(Some(1)), (true, vec!["read 5".into()]));
        assert_eq!(run(Some(2)), (true, ["read 5", "missed 0", "read 30"].map(String::from).to_vec()));
        let third = ["read 5", "missed 0", "read 30", "missed 1", "pause", "read 30"];
        assert_eq!(run(Some(3)), (true, third.map(String::from).to_vec()));
        let (answered, log) = run(None);
        assert!(!answered);
        assert_eq!(log.iter().filter(|line| line.starts_with("read")).count(), RETRIES as usize + 1);
    }

    #[test]
    fn keeps_only_what_may_be_kept_for_this_user_only() {
        let dir = tempfile::tempdir().unwrap();
        let (file, old) = (dir.path().join("shell-env.json"), dir.path().join("shell-path"));
        // The old file with only PATH, until there is a new one.
        std::fs::write(&old, "/opt/old/bin").unwrap();
        assert_eq!(read_cache(&file, &old), vec![("PATH".into(), "/opt/old/bin".into())]);
        let login: HashMap<OsString, OsString> = [
            ("PATH", "/opt/bin"),
            ("HOMEBREW_PREFIX", "/opt/homebrew"),
            ("ANTHROPIC_API_KEY", "secret"),
            ("HTTPS_PROXY", "http://u:p@x"),
        ]
        .iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        write_cache(&file, &login);
        let mut kept = read_cache(&file, &old);
        kept.sort();
        assert_eq!(kept, vec![("HOMEBREW_PREFIX".into(), "/opt/homebrew".into()), ("PATH".into(), "/opt/bin".into())]);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("secret") && !text.contains("u:p"), "secrets never reach the disk: {text}");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn keeps_what_is_already_set() {
        let map = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.into(), v.into())).collect();
        let current: HashMap<OsString, OsString> = map(&[("PATH", "/usr/bin"), ("HTTPS_PROXY", "mine")]);
        let login = map(&[("PATH", "/opt/bin"), ("HTTPS_PROXY", "rc"), ("ANTHROPIC_API_KEY", "k"), ("SHLVL", "2")]);
        let added: HashMap<OsString, OsString> = additions(&current, login).collect();
        assert_eq!(added, map(&[("PATH", "/opt/bin"), ("ANTHROPIC_API_KEY", "k")]));
    }

    #[test]
    fn finds_install_dirs_that_exist() {
        let home = tempfile::tempdir().unwrap();
        for dir in [".local/bin", ".nvm/versions/node/v9.1.0/bin", ".nvm/versions/node/v22.3.1/bin"] {
            std::fs::create_dir_all(home.path().join(dir)).unwrap();
        }
        let (dirs, _) = install_dirs(home.path());
        assert!(dirs.contains(&home.path().join(".local/bin")));
        assert!(dirs.contains(&home.path().join(".nvm/versions/node/v22.3.1/bin")), "versions compare as numbers");
        assert!(!dirs.contains(&home.path().join(".bun/bin")), "only folders that exist");
        // nvm's default alias wins over the newest, also through another alias.
        std::fs::create_dir_all(home.path().join(".nvm/alias/lts")).unwrap();
        std::fs::write(home.path().join(".nvm/alias/default"), "9\n").unwrap();
        assert!(install_dirs(home.path()).0.contains(&home.path().join(".nvm/versions/node/v9.1.0/bin")));
        std::fs::write(home.path().join(".nvm/alias/default"), "lts/old").unwrap();
        std::fs::write(home.path().join(".nvm/alias/lts/old"), "v9.1.0").unwrap();
        assert!(install_dirs(home.path()).0.contains(&home.path().join(".nvm/versions/node/v9.1.0/bin")));
        // nvm's most common: `default` → `lts/*` → `lts/old` → the version.
        std::fs::write(home.path().join(".nvm/alias/default"), "lts/*").unwrap();
        std::fs::write(home.path().join(".nvm/alias/lts/*"), "lts/old").unwrap();
        assert!(install_dirs(home.path()).0.contains(&home.path().join(".nvm/versions/node/v9.1.0/bin")));
        // Aliases naming each other: none preferred, the newest.
        std::fs::write(home.path().join(".nvm/alias/lts/*"), "lts/old").unwrap();
        std::fs::write(home.path().join(".nvm/alias/lts/old"), "lts/*").unwrap();
        assert!(install_dirs(home.path()).0.contains(&home.path().join(".nvm/versions/node/v22.3.1/bin")));
        std::fs::write(home.path().join(".nvm/alias/lts/old"), "v9.1.0").unwrap();
        // One it doesn't have: the newest.
        std::fs::write(home.path().join(".nvm/alias/default"), "18").unwrap();
        assert!(install_dirs(home.path()).0.contains(&home.path().join(".nvm/versions/node/v22.3.1/bin")));
        // The others are looked in too, but only looked in.
        std::fs::write(home.path().join(".nvm/alias/default"), "9").unwrap();
        let other = home.path().join(".nvm/versions/node/v22.3.1/bin");
        let (shared, lookup) = install_dirs(home.path());
        assert!(!shared.contains(&other) && lookup.contains(&other));
        // The default one is both: its commands run with it, also when Duolo started with another.
        let default = home.path().join(".nvm/versions/node/v9.1.0/bin");
        assert!(shared.contains(&default) && lookup.contains(&default));
        // Where npm's settings say its global commands go.
        std::fs::create_dir_all(home.path().join("packages/bin")).unwrap();
        std::fs::write(home.path().join(".npmrc"), "prefix=~/packages\n").unwrap();
        assert!(install_dirs(home.path()).0.contains(&home.path().join("packages/bin")));
        // Node's global npm settings, alongside the default installation.
        let global = home.path().join(".nvm/versions/node/v9.1.0/etc");
        std::fs::create_dir_all(&global).unwrap();
        std::fs::create_dir_all(home.path().join("global/bin")).unwrap();
        std::fs::write(global.join("npmrc"), "prefix=~/global\n").unwrap();
        if moved_to("NPM_CONFIG_GLOBALCONFIG").or_else(|| moved_to("npm_config_globalconfig")).is_none() {
            assert!(install_dirs(home.path()).0.contains(&home.path().join("global/bin")));
        }
        // Tests run in the crate's folder, which has a `src`.
        std::fs::write(home.path().join(".npmrc"), "prefix=src/..\n").unwrap();
        assert!(install_dirs(home.path()).0.iter().all(|dir| dir.is_absolute()));
        std::fs::create_dir_all(home.path().join(".local/share/fnm/aliases/default/bin")).unwrap();
        assert!(install_dirs(home.path()).0.contains(&home.path().join(".local/share/fnm/aliases/default/bin")));
    }

    /// A login shell that stays after printing (seen on a Mac whose profile starts helpers): it and what it started
    /// are ended once the variables are read, instead of staying behind for days.
    #[test]
    fn a_shell_that_stays_is_ended_with_what_it_started() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let pids = dir.path().join("pids");
        let shell = dir.path().join("shell");
        let script = format!(
            "#!/bin/sh\nsleep 60 &\necho $$ $! > '{}'\nprintf '{BEGIN}PATH=/bin\\000X=1\\000{END}'\nsleep 60\n",
            pids.display()
        );
        std::fs::write(&shell, script).unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let vars = login_env_of(shell.to_str().unwrap(), SLOW_TIMEOUT, None).unwrap();
        assert_eq!(vars[&OsString::from("X")], "1");
        let text = std::fs::read_to_string(&pids).unwrap();
        let alive =
            |pid: &str| Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while text.split_whitespace().any(alive) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!text.split_whitespace().any(alive), "left running: {text}");
    }

    /// The shell writes to a file, not a pipe: a pipe whose reader goes away (Duolo quit meanwhile) sends it SIGPIPE,
    /// and zsh running its exit hooks from that signal deadlocks and stays for good.
    #[test]
    fn the_shell_does_not_write_to_a_pipe() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let shell = dir.path().join("shell");
        let script = format!(
            "#!/bin/sh\nif [ -p /dev/fd/1 ]; then k=pipe; else k=file; fi\nprintf '{BEGIN}PATH=/bin\\000OUT=%s\\000{END}' $k\n"
        );
        std::fs::write(&shell, script).unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let vars = login_env_of(shell.to_str().unwrap(), SLOW_TIMEOUT, None).unwrap();
        assert_eq!(vars[&OsString::from("OUT")], "file");
    }

    /// A shell that exits without the end marker gives up at once instead of waiting out the timeout.
    #[test]
    fn a_shell_that_fails_is_not_waited_for() {
        let started = std::time::Instant::now();
        assert!(login_env_of("/usr/bin/false", SLOW_TIMEOUT, None).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// A profile that keeps printing is cut off at the timeout; one that printed the end marker is done at once.
    ///
    /// The system's own shell reads it: macOS checks an executable it hasn't seen before it runs, one after another, so
    /// a script written here as the shell started seconds late while something else was being built.
    #[test]
    fn a_shell_that_keeps_printing_is_not_waited_for() {
        let home = tempfile::tempdir().unwrap();
        let env: HashMap<OsString, OsString> =
            [("PATH".into(), "/usr/bin:/bin".into()), ("HOME".into(), home.path().into())].into();
        let read = |profile: &str, timeout: Duration| {
            std::fs::write(home.path().join(".profile"), profile).unwrap();
            let started = std::time::Instant::now();
            let vars = login_env_of("/bin/sh", timeout, Some(&env));
            assert!(started.elapsed() < Duration::from_secs(5), "waited {:?}", started.elapsed());
            vars
        };
        assert!(read("while :; do echo noise; done\n", Duration::from_secs(1)).is_none());
        let printed = format!("printf '{BEGIN}PATH=/bin\\000{END}'\nwhile :; do echo noise; done\n");
        assert!(read(&printed, SLOW_TIMEOUT).is_some());
    }

    /// A file already at the name it would take is left alone; the one it makes is gone once opened.
    #[test]
    fn output_files_never_replace_one_already_there() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("taken"), "mine").unwrap();
        let names = ["taken", "free"].map(String::from).into_iter();
        let (mut write, mut read) = output_file_in(dir.path(), names).unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("taken")).unwrap(), "mine");
        assert!(!dir.path().join("free").exists());
        std::io::Write::write_all(&mut write, b"x").unwrap();
        let mut text = String::new();
        read.read_to_string(&mut text).unwrap();
        assert_eq!(text, "x");
    }

    /// The shell starts with what it is given (the launch's environment), not with what this process took from the
    /// cache since: a variable the user took out of their profile is no longer set.
    #[test]
    fn the_shell_starts_with_the_launch_environment() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let shell = dir.path().join("shell");
        let script = format!("#!/bin/sh\nprintf '{BEGIN}PATH=/bin\\000GONE=%s\\000{END}' \"$DUOLO_GONE_SHELL_TEST\"\n");
        std::fs::write(&shell, script).unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("DUOLO_GONE_SHELL_TEST", "/retired-jdk");
        let launch: HashMap<OsString, OsString> = [("PATH".into(), "/bin".into())].into();
        let vars = login_env_of(shell.to_str().unwrap(), SLOW_TIMEOUT, Some(&launch)).unwrap();
        assert_eq!(vars[&OsString::from("GONE")], "");
        let vars = login_env_of(shell.to_str().unwrap(), SLOW_TIMEOUT, None).unwrap();
        assert_eq!(vars[&OsString::from("GONE")], "/retired-jdk");
        std::env::remove_var("DUOLO_GONE_SHELL_TEST");
    }

    #[test]
    fn reads_a_real_shell() {
        std::env::set_var("DUOLO_TEST_VALUE", "two\nlines");
        let vars = login_env(SLOW_TIMEOUT).unwrap();
        assert_eq!(vars[&OsString::from("DUOLO_TEST_VALUE")], "two\nlines");
    }
}
