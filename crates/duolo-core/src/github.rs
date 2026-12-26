//! GitHub through the user's own `gh` command: finding it, running it, and telling which GitHub repository a
//! remote URL points to. No git state is read here, so plugins can use it too (the GitHub Issues plugin).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;

use crate::UserError;

/// These make git (and gh, which runs git) work on another repository whatever directory it runs in. Duolo
/// inherits them when started from a git hook or alias.
pub const REPO_VARS: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// A repository on GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubRepo {
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl GitHubRepo {
    /// 从远端地址认出 GitHub 仓库：`https://github.com/a/b(.git)`、`git@github.com:a/b.git`、
    /// `ssh://git@github.com/a/b.git`。GitHub Enterprise（`github.<公司>.com`）也算；
    /// ssh 配置里的别名（`git@github-work:a/b.git`）当作 github.com。别的网站返回 None。
    pub fn from_remote(url: &str) -> Option<Self> {
        let url = url.trim();
        let (host, path) = match url.split_once("://") {
            Some((_, rest)) => rest.split_once('/')?,
            // scp 式写法：`[user@]host:path`
            None => url.split_once(':')?,
        };
        // 去掉 `user[:token]@` 和端口。
        let host = host.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
        let host = match host.as_str() {
            "github.com" | "www.github.com" | "ssh.github.com" => "github.com".to_string(),
            h if h.contains("github") && !h.contains('.') => "github.com".to_string(),
            h if h.starts_with("github.") => host,
            _ => return None,
        };
        let mut parts = path.trim_matches('/').split('/');
        let owner = parts.next().filter(|s| !s.is_empty())?;
        let name = parts.next()?;
        let name = name.strip_suffix(".git").unwrap_or(name);
        if name.is_empty() || parts.next().is_some() {
            return None;
        }
        Some(Self { host, owner: owner.into(), name: name.into() })
    }

    /// 交给 `gh --repo` 的写法：`[HOST/]OWNER/REPO`。
    pub fn spec(&self) -> String {
        if self.host == "github.com" {
            format!("{}/{}", self.owner, self.name)
        } else {
            format!("{}/{}/{}", self.host, self.owner, self.name)
        }
    }
}

/// How long a `gh` command may take unless said otherwise: a stuck network never holds Duolo forever.
pub const GH_TIMEOUT: Duration = Duration::from_secs(120);

/// GitHub's command line, as the user installed and signed in to it (Duolo keeps no token).
#[derive(Debug, Clone)]
pub struct Gh {
    program: PathBuf,
    timeout: Duration,
}

impl Gh {
    /// 找到装好的 `gh`；没装时报 `ghMissing`。
    pub fn find() -> Result<Self> {
        let program = crate::process::find("gh").ok_or(UserError::GhMissing)?;
        Ok(Self { program, timeout: GH_TIMEOUT })
    }

    /// 用指定的程序（测试里换成假的）。
    pub fn at(program: &Path) -> Self {
        Self { program: program.to_path_buf(), timeout: GH_TIMEOUT }
    }

    /// Each command may take at most `timeout`; past it, `gh` and what it started are ended (`ghTimedOut`).
    pub fn within(self, timeout: Duration) -> Self {
        Self { timeout, ..self }
    }

    /// 在 `dir` 里运行，返回标准输出。不让它提问（没有终端，会一直等着）、不提示升级、不加颜色、不分页。
    /// 失败时：要登录的报 `ghSignedOut`，超时报 `ghTimedOut`，别的报 `ghFailed`，带上它报错的第一行。
    pub fn run(&self, dir: &Path, args: &[&str]) -> Result<String> {
        self.run_without(dir, args, &[])
    }

    /// Signed in to `host`, as `gh` remembers it: read without the network, so an expired token or a server out
    /// of reach still counts. An enterprise token in the environment counts only for its `GH_HOST`: `gh` would
    /// hand it out for any host asked about.
    pub fn signed_in_to(&self, dir: &Path, host: &str) -> bool {
        const ENTERPRISE_TOKENS: [&str; 2] = ["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"];
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        if ENTERPRISE_TOKENS.iter().any(|t| var(t).is_some()) && var("GH_HOST").as_deref() == Some(host) {
            return true;
        }
        self.run_without(dir, &["auth", "token", "--hostname", host], &ENTERPRISE_TOKENS).is_ok()
    }

    /// [`Gh::run`] with the variables `removed` left out of its environment.
    fn run_without(&self, dir: &Path, args: &[&str], removed: &[&str]) -> Result<String> {
        let mut cmd = crate::process::command(&self.program);
        for var in removed {
            cmd.env_remove(var);
        }
        cmd.current_dir(dir).args(args);
        for var in REPO_VARS {
            cmd.env_remove(var);
        }
        cmd.env("GH_PROMPT_DISABLED", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .env("GH_PAGER", "")
            .stdin(std::process::Stdio::null());
        #[cfg(target_os = "linux")]
        if no_session_bus(std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref(), &user_runtime_dir()) {
            cmd.env("DBUS_SESSION_BUS_ADDRESS", "disabled:");
        }
        let output = crate::process::output_tree_within(&mut cmd, self.timeout).map_err(|err| match err.kind() {
            std::io::ErrorKind::TimedOut => UserError::GhTimedOut { seconds: self.timeout.as_secs() },
            _ => UserError::GhMissing,
        })?;
        if !output.status.success() {
            return Err(classify(output.status.code(), &String::from_utf8_lossy(&output.stderr)).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

/// `/run/user/<uid>`, where a user's session bus lives (`/proc/self` belongs to this process's user).
#[cfg(target_os = "linux")]
fn user_runtime_dir() -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
    PathBuf::from(format!("/run/user/{uid}"))
}

/// Whether `gh` would find no session bus. It reads its keyring through D-Bus and then starts one of its own
/// (`dbus-launch`), which detaches and outlives it: on WSL and headless Linux each `gh` command left one running,
/// until inotify ran out (T3 #23603). Without a bus the keyring read just fails and `gh` uses its own config.
/// A bus is there when the address is set, or `<runtime>/bus` exists, or `<runtime>/dbus-session` gives an address
/// (what godbus looks at before starting one).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn no_session_bus(address: Option<&str>, runtime: &Path) -> bool {
    if address.is_some_and(|a| !a.is_empty() && a != "autolaunch:") {
        return false;
    }
    if runtime.join("bus").exists() {
        return false;
    }
    let session = std::fs::read_to_string(runtime.join("dbus-session")).unwrap_or_default();
    session.strip_prefix("DBUS_SESSION_BUS_ADDRESS=").is_none_or(|a| a.trim().is_empty())
}

/// `gh` 失败的原因：要登录（退出码 4，或者报错里叫你 `gh auth login`），或者别的。
fn classify(code: Option<i32>, stderr: &str) -> UserError {
    let lower = stderr.to_ascii_lowercase();
    if code == Some(4) || lower.contains("gh auth login") || lower.contains("not logged in") {
        return UserError::GhSignedOut;
    }
    let detail = stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    UserError::GhFailed { detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gh_starts_no_bus_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path();
        // Nothing to find: no address, no socket, no session file.
        assert!(no_session_bus(None, runtime));
        assert!(no_session_bus(Some(""), runtime));
        assert!(no_session_bus(Some("autolaunch:"), runtime));
        assert!(!no_session_bus(Some("unix:path=/run/user/1000/bus"), runtime));
        // An empty or broken session file is no address either.
        std::fs::write(runtime.join("dbus-session"), "DBUS_SESSION_BUS_ADDRESS=\r\n").unwrap();
        assert!(no_session_bus(None, runtime));
        std::fs::write(runtime.join("dbus-session"), "something else").unwrap();
        assert!(no_session_bus(None, runtime));
        std::fs::write(runtime.join("dbus-session"), "DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/b\n").unwrap();
        assert!(!no_session_bus(None, runtime));
        std::fs::remove_file(runtime.join("dbus-session")).unwrap();
        // A session's own bus.
        std::fs::write(runtime.join("bus"), "").unwrap();
        assert!(!no_session_bus(Some("autolaunch:"), runtime));
    }

    /// A `gh` that never answers is ended in time, and so is what it started.
    #[cfg(unix)]
    #[test]
    fn a_stuck_gh_times_out() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("gh");
        let started = dir.path().join("started");
        std::fs::write(&script, format!("#!/bin/sh\nsleep 30 &\necho $! > {}\nwait\n", started.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A busy machine may not have started the script within the first limit: then with a longer one.
        for seconds in [2, 10] {
            let gh = Gh::at(&script).within(Duration::from_secs(seconds));
            let begun = std::time::Instant::now();
            let err = gh.run(dir.path(), &["issue", "list"]).unwrap_err();
            assert_eq!(err.downcast_ref(), Some(&UserError::GhTimedOut { seconds }));
            assert!(begun.elapsed() < Duration::from_secs(25), "ended before what it runs would be");
            if std::fs::read_to_string(&started).is_ok_and(|pid| pid.ends_with('\n')) {
                break;
            }
        }
        let pid = std::fs::read_to_string(&started).unwrap().trim().to_string();
        let alive = std::process::Command::new("kill").args(["-0", &pid]).status().unwrap().success();
        assert!(!alive, "what it started is gone too");
    }

    /// An enterprise token in the environment, which `gh` hands out for any host, doesn't make every host GitHub.
    #[cfg(unix)]
    #[test]
    fn a_host_is_signed_in_to_by_gh_s_own_record() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("gh");
        let fake =
            "#!/bin/sh\n[ -n \"$GH_ENTERPRISE_TOKEN\" ] && exit 0\n[ \"$4\" = known.example ] && exit 0\nexit 1\n";
        std::fs::write(&script, fake).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let gh = Gh::at(&script);
        std::env::set_var("GH_ENTERPRISE_TOKEN", "token");
        std::env::set_var("GH_HOST", "ghe.example");
        let signed_in = |host: &str| gh.signed_in_to(dir.path(), host);
        let (gitlab, known, ghe) = (signed_in("gitlab.example"), signed_in("known.example"), signed_in("ghe.example"));
        std::env::remove_var("GH_ENTERPRISE_TOKEN");
        std::env::remove_var("GH_HOST");
        assert!(!gitlab, "the environment's token is not a sign-in to every host");
        assert!(known, "one gh has a record of");
        assert!(ghe, "the token's own host");
    }

    #[test]
    fn github_remotes() {
        let repo =
            |owner: &str, name: &str| GitHubRepo { host: "github.com".into(), owner: owner.into(), name: name.into() };
        let shop = Some(repo("acme", "shop"));
        assert_eq!(GitHubRepo::from_remote("https://github.com/acme/shop.git"), shop);
        assert_eq!(GitHubRepo::from_remote("https://github.com/acme/shop/"), shop);
        assert_eq!(GitHubRepo::from_remote("git@github.com:acme/shop.git"), shop);
        assert_eq!(GitHubRepo::from_remote("ssh://git@github.com:22/acme/shop.git"), shop);
        assert_eq!(GitHubRepo::from_remote("https://bot:token@github.com/acme/shop"), shop);
        assert_eq!(GitHubRepo::from_remote("git@github-work:acme/shop.git"), shop, "ssh 别名");
        let enterprise = GitHubRepo::from_remote("https://github.corp.example/acme/shop").unwrap();
        assert_eq!(enterprise.spec(), "github.corp.example/acme/shop");
        assert_eq!(repo("acme", "shop").spec(), "acme/shop");
        assert_eq!(GitHubRepo::from_remote("https://gitlab.com/acme/shop.git"), None);
        assert_eq!(GitHubRepo::from_remote("/srv/git/shop.git"), None);
        assert_eq!(GitHubRepo::from_remote("https://github.com/acme"), None);
    }

    #[test]
    fn gh_failures() {
        assert_eq!(classify(Some(4), ""), UserError::GhSignedOut);
        let hint = "To get started with GitHub CLI, please run:  gh auth login";
        assert_eq!(classify(Some(1), hint), UserError::GhSignedOut);
        assert_eq!(
            classify(Some(1), "\nHTTP 502: Bad gateway\nmore"),
            UserError::GhFailed { detail: "HTTP 502: Bad gateway".into() }
        );
    }
}
