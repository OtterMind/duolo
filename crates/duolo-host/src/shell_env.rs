//! 从 Dock、Finder 或桌面图标启动的应用没有用户在 shell 里设置的环境变量：PATH 只有系统默认的（/usr/bin:/bin…），
//! 找不到装在 Homebrew、~/.local/bin 等位置的 claude 和 codex；代理、API 密钥也没有，Agent 会连不上网。
//! 启动时从用户的登录 shell 读一遍。
//!
//! 读不到时（开机后 shell 配置很慢、超时）不能就此找不到命令：
//! - 先用上次读到的 PATH（只存 PATH，见 `Paths::shell_path_file`）；
//! - 常见的安装位置（Homebrew、~/.local/bin、版本管理器）总是也去找；
//! - 在后台多等一会儿再读，之后隔一会儿再试几次；
//! - 启动 Agent 时找不到命令，再读一遍再试（见 `commands::start_agent`）。

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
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
    duolo_core::process::add_search_dirs(install_dirs(&duolo_core::process::home_dir()));
    // 从 Dock 启动时没有语言设置，命令行程序会按 ASCII 处理中文：和系统自带的终端一样用 UTF-8。
    if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|name| std::env::var_os(name).is_none_or(|v| v.is_empty())) {
        std::env::set_var("LANG", if cfg!(target_os = "macos") { "en_US.UTF-8" } else { "C.UTF-8" });
    }
}

/// 重新读一遍登录 shell 的 PATH（刚装好的 Agent 可能把自己的目录加进了 shell 的配置），新出现的目录之后也去找。
/// 不改进程的 PATH：这时已经有别的线程在跑，改环境变量不安全（见 `duolo_core::process::add_search_dirs`）。
/// 读到了返回真。要一会儿，不要拿着引擎的锁调用。
pub fn refresh_path() -> bool {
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
}

/// 命令行工具常装的位置。从 Dock 启动、又没读到登录 shell 时，PATH 里没有它们。只作为最后去找的地方，
/// 不排在用户自己的 PATH 前面（见 `EXTRA_DIRS`）。版本管理器的放在前面：它们管着 node，`codex` 要用。
fn install_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = [
        ".local/share/mise/shims",
        ".asdf/shims",
        ".volta/bin",
        ".fnm/aliases/default/bin",
        ".bun/bin",
        ".local/share/pnpm",
        ".yarn/bin",
        ".npm-global/bin",
    ]
    .iter()
    .map(|dir| home.join(dir))
    .collect();
    dirs.extend(newest_nvm_node(home));
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/opt/homebrew/sbin"].map(PathBuf::from));
    }
    dirs.extend(["/usr/local/bin", "/usr/local/sbin"].map(PathBuf::from));
    if cfg!(target_os = "linux") {
        dirs.extend(["/home/linuxbrew/.linuxbrew/bin", "/snap/bin"].map(PathBuf::from));
    }
    dirs.push("/nix/var/nix/profiles/default/bin".into());
    dirs.extend([".nix-profile/bin", ".local/bin", "bin"].map(|dir| home.join(dir)));
    dirs.into_iter().filter(|dir| dir.is_dir()).collect()
}

/// nvm 装的版本号最大的 node（没有设默认版本时 nvm 也用它）。
fn newest_nvm_node(home: &Path) -> Option<PathBuf> {
    let version =
        |name: &str| -> Vec<u64> { name.trim_start_matches('v').split('.').filter_map(|n| n.parse().ok()).collect() };
    std::fs::read_dir(home.join(".nvm/versions/node"))
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .max_by_key(|name| version(name))
        .map(|name| home.join(".nvm/versions/node").join(name).join("bin"))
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

fn login_env(timeout: Duration) -> Option<HashMap<OsString, OsString>> {
    let fallback = if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/sh" };
    login_env_of(&std::env::var("SHELL").unwrap_or_else(|_| fallback.into()), timeout)
}

fn login_env_of(shell: &str, timeout: Duration) -> Option<HashMap<OsString, OsString>> {
    // 交互式登录 shell 才会读 .zshrc；输出前后加标记，避开 shell 启动时打印的其他内容。
    // 变量的值里可能有换行，用 \0 分隔。
    let script = format!("printf {MARKER}%s BEGIN; /usr/bin/env -0; printf {MARKER}%s END");
    // Its output goes to a file, not a pipe: when Duolo goes away while the shell still writes, a pipe would send it
    // SIGPIPE, and zsh running its exit hooks from that signal handler deadlocks on its own output lock, staying
    // behind for good. A background program its profile starts can't hold a file open past the point either.
    let (out, mut reader) = output_file()?;
    // 不放进单独的进程组：从终端启动时，交互式 shell 在后台进程组里会被系统暂停。
    let mut child = Command::new(shell)
        .args(["-ilc", &script])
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
        let dirs = install_dirs(home.path());
        assert!(dirs.contains(&home.path().join(".local/bin")));
        assert!(dirs.contains(&home.path().join(".nvm/versions/node/v22.3.1/bin")), "版本号按数字比，不按字母");
        assert!(!dirs.contains(&home.path().join(".bun/bin")), "不存在的不加");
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
        let vars = login_env_of(shell.to_str().unwrap(), SLOW_TIMEOUT).unwrap();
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
        let vars = login_env_of(shell.to_str().unwrap(), SLOW_TIMEOUT).unwrap();
        assert_eq!(vars[&OsString::from("OUT")], "file");
    }

    /// A shell that exits without the end marker gives up at once instead of waiting out the timeout.
    #[test]
    fn a_shell_that_fails_is_not_waited_for() {
        let started = std::time::Instant::now();
        assert!(login_env_of("/usr/bin/false", SLOW_TIMEOUT).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// A profile that keeps printing is cut off at the timeout; one that printed the end marker is done at once.
    #[test]
    fn a_shell_that_keeps_printing_is_not_waited_for() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let shell = dir.path().join("shell");
        let write = |script: &str| {
            std::fs::write(&shell, script).unwrap();
            std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write("#!/bin/sh\nwhile :; do echo noise; done\n");
        let started = std::time::Instant::now();
        assert!(login_env_of(shell.to_str().unwrap(), Duration::from_secs(1)).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
        write(&format!("#!/bin/sh\nprintf '{BEGIN}PATH=/bin\\000{END}'\nwhile :; do echo noise; done\n"));
        let started = std::time::Instant::now();
        assert!(login_env_of(shell.to_str().unwrap(), SLOW_TIMEOUT).is_some());
        assert!(started.elapsed() < Duration::from_secs(5));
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

    #[test]
    fn reads_a_real_shell() {
        std::env::set_var("DUOLO_TEST_VALUE", "two\nlines");
        let vars = login_env(SLOW_TIMEOUT).unwrap();
        assert_eq!(vars[&OsString::from("DUOLO_TEST_VALUE")], "two\nlines");
    }
}
