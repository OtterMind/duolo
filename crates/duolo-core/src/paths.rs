//! Duolo 在本机使用的目录。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// 环境变量，用来覆盖默认的数据目录（测试和多实例时使用）。
pub const HOME_ENV: &str = "DUOLO_HOME";

/// Duolo 的数据目录布局：
///
/// ```text
/// ~/.duolo/
///   config.toml   用户配置
///   state.json    项目和任务
///   account.json  在 Duolo 服务器上的登录凭据
///   agents/       用户自己装的 Agent 插件
///   updates/      a downloaded new version of Duolo, installed at the next start
///   wt/           每个任务的 git worktree
///   review/       审阅时的临时副本，审阅完就删
///   attachments/  images sent with messages, `<id>.<ext>` (see docs/design/attachments.md)
///   hooks/        Agent 的钩子事件：`<任务>-<Agent>/` 里一个事件一个文件，`<任务>-<Agent>.settings.json` 是交给它的设置
/// ```
#[derive(Debug, Clone)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    /// 按 `DUOLO_HOME` 或 `~/.duolo` 定位数据目录。
    /// A relative `DUOLO_HOME` is made absolute here, from where Duolo runs: everything under it (task folders,
    /// files handed to agents) is used by programs running elsewhere.
    pub fn discover() -> Result<Self> {
        if let Some(dir) = std::env::var_os(HOME_ENV).filter(|dir| !dir.is_empty()) {
            return Ok(Self::at(std::path::absolute(PathBuf::from(dir))?));
        }
        let home = dirs::home_dir().context("cannot determine the home directory")?;
        Ok(Self::at(home.join(".duolo")))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    /// The remote hosts the desktop app connects to (a WSL distro); only there once one is added.
    pub fn hosts_file(&self) -> PathBuf {
        self.root.join("hosts.json")
    }

    /// 界面里修改的偏好设置（语言等）。用户手写的配置在 `config.toml`。
    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    /// The models each agent offers, by account (docs/design/task-models.md): a cache, safe to delete.
    pub fn models_file(&self) -> PathBuf {
        self.root.join("models.json")
    }

    /// 在 Duolo 服务器上的登录凭据，见 [`crate::account`]。
    pub fn account_file(&self) -> PathBuf {
        self.root.join("account.json")
    }

    /// 和手机之间的连接：这台电脑的密钥、配好对的手机（见 `duolo-link`）。
    pub fn link_file(&self) -> PathBuf {
        self.root.join("link.json")
    }

    /// LAN peer identity, configuration, paired peers, exchanges, and verified downloads (`~/.duolo/lan/`).
    pub fn lan_dir(&self) -> PathBuf {
        self.root.join("lan")
    }

    /// 上次从登录 shell 读到的 PATH：下次启动时读不到（开机时 shell 很慢）就先用它。只存 PATH，不存密钥。
    pub fn shell_path_file(&self) -> PathBuf {
        self.root.join("shell-path")
    }

    /// What the login shell set last time that the desktop app starts with before the shell answers: what finds
    /// programs and sets the language, never what may be a secret (`duolo_host::shell_env::CACHED`).
    pub fn shell_env_file(&self) -> PathBuf {
        self.root.join("shell-env.json")
    }

    pub fn state_file(&self) -> PathBuf {
        self.root.join("state.json")
    }

    /// 用户自己装的 Agent 插件：`agents/<id>/agent.toml`。
    pub fn agents(&self) -> PathBuf {
        self.root.join("agents")
    }

    /// Builds of ACP agents added from the ACP Registry: `acp/<id>/<version>/`.
    pub fn acp_builds(&self) -> PathBuf {
        self.root.join("acp")
    }

    /// Plugins the user installed: `plugins/<id>/duolo-plugin.toml` (see docs/plugin-p0.md).
    pub fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }

    /// Which plugins are on, what they were granted, and plugin folders in development (`plugins.json`).
    pub fn plugin_state_file(&self) -> PathBuf {
        self.root.join("plugins.json")
    }

    /// Files a plugin keeps for itself (storage, logs): `plugin-data/<id>/`.
    pub fn plugin_data(&self) -> PathBuf {
        self.root.join("plugin-data")
    }

    /// Duolo's own logs, for working out what went wrong afterwards (`logs/duolo.log`, `logs/link.log`).
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// Error records waiting to be sent and those sent ([`crate::reports`]).
    pub fn reports(&self) -> PathBuf {
        self.root.join("reports")
    }

    /// Images sent with messages, one file each, named by their id ([`crate::Image::file_name`]).
    pub fn attachments(&self) -> PathBuf {
        self.root.join("attachments")
    }

    /// Where `image` is kept, or None when its id or type isn't one Duolo takes.
    pub fn image(&self, image: &crate::Image) -> Option<PathBuf> {
        image.file_name().map(|name| self.attachments().join(name))
    }

    /// Programs Duolo downloads to run plugins (`runtime/node-<version>/`) and the shared JS plugin runner.
    pub fn runtime(&self) -> PathBuf {
        self.root.join("runtime")
    }

    /// A new version of Duolo downloaded and not installed yet (`updates/update.json` and its package), so it
    /// survives a restart and the next start installs it.
    pub fn updates(&self) -> PathBuf {
        self.root.join("updates")
    }

    /// What chats keep beside the events (`duolo_engine`'s `chat_files`).
    pub fn chat(&self) -> PathBuf {
        self.root.join("chat")
    }

    /// The user's messages no agent has read yet, for the next start (`duolo_engine`'s `waiting`).
    pub fn waiting_file(&self) -> PathBuf {
        self.root.join("waiting.json")
    }

    pub fn worktrees(&self) -> PathBuf {
        self.root.join("wt")
    }

    /// Agent 的钩子：事件目录和设置文件，见 `duolo_core::hook`。
    pub fn hooks(&self) -> PathBuf {
        self.root.join("hooks")
    }

    /// 审阅时的临时副本：`review/<开始时间>-<任务>-<序号>`。
    pub fn reviews(&self) -> PathBuf {
        self.root.join("review")
    }

    /// 桌面应用定时写下的各任务实时状态，给命令行（调度 bot 用的 `duolo status`）读，见 `duolo_engine::dispatch`。
    pub fn live_file(&self) -> PathBuf {
        self.root.join("live.json")
    }

    /// Locked by the desktop app while it runs, for the command line to tell (see `duolo_engine::dispatch::LiveWriter`).
    pub fn live_lock(&self) -> PathBuf {
        self.root.join("live.lock")
    }

    /// What the usage statistics keep until they are sent (`duolo_host::stats`): only there while the user shares them.
    pub fn stats_file(&self) -> PathBuf {
        self.root.join("stats.json")
    }

    /// What was read of the agents' session records for counting their tokens (`duolo_agent::tokens`): rebuilt
    /// from them when it's gone.
    pub fn token_usage_file(&self) -> PathBuf {
        self.root.join("token-usage.json")
    }

    /// The newest release of each agent found by the background check, and the versions the user dismissed
    /// (`duolo_engine::AgentUpdates`): a cache, safe to delete.
    pub fn agent_updates_file(&self) -> PathBuf {
        self.root.join("agent-updates.json")
    }

    /// 每个任务的事件流：`events/<任务编号>.jsonl`，一行一个事件。
    pub fn events(&self) -> PathBuf {
        self.root.join("events")
    }

    pub fn ensure(&self) -> Result<()> {
        std::fs::create_dir_all(&self.root)
            .with_context(|| format!("cannot create data directory {}", self.root.display()))
    }
}

/// A path as this system writes it. Git for Windows hands out `D:/work/shop`; Windows users read `D:\work\shop`,
/// and the paths Duolo builds itself have `\`. Elsewhere the path is returned as it is.
pub fn native(path: PathBuf) -> PathBuf {
    if cfg!(windows) {
        if let Some(text) = path.to_str().and_then(backslashed) {
            return PathBuf::from(text);
        }
    }
    path
}

/// The folder's real path, links resolved, written the plain way. On Windows `canonicalize` gives a verbatim path
/// (`\\?\C:\…`, `\\?\UNC\server\share\…`) that never compares equal to the plain one (`C:\…`, `\\server\share\…`) the
/// home folder, agents and users write. None when the path can't be resolved.
pub fn real(path: &Path) -> Option<PathBuf> {
    let real = path.canonicalize().ok()?;
    Some(match real.to_str().and_then(plain_windows_path) {
        Some(plain) => PathBuf::from(plain),
        None => real,
    })
}

/// A verbatim Windows path written the plain way; None when it is not one.
pub fn plain_windows_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    match rest.strip_prefix(r"UNC\") {
        Some(share) => Some(format!(r"\\{share}")),
        None => rest.get(1..2).is_some_and(|c| c == ":").then(|| rest.to_string()),
    }
}

/// `/` as `\`, or None when there is nothing to change. In a `\\?\` path `/` is part of a name, not a separator.
fn backslashed(path: &str) -> Option<String> {
    (path.contains('/') && !path.starts_with(r"\\?\")).then(|| path.replace('/', "\\"))
}

/// Whether `path` is `folder` itself or inside it. Windows doesn't tell letter case apart in names: `D:\Code\shop`
/// typed in a terminal is the project registered as `D:\code\shop`. Elsewhere names are compared as they are.
pub fn is_within(path: &Path, folder: &Path) -> bool {
    within(path, folder, cfg!(windows))
}

/// Before a program is started in `dir`: a missing folder is said as such. The system reports it with the same error as
/// a missing program, and a terminal would open in the home folder instead.
pub fn check_run_dir(dir: &Path) -> Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    Err(crate::UserError::FolderGone { path: dir.display().to_string() }.into())
}

/// Whether `a` and `b` name the same folder (see [`is_within`]).
pub fn same_folder(a: &Path, b: &Path) -> bool {
    within(a, b, cfg!(windows)) && within(b, a, cfg!(windows))
}

fn within(path: &Path, folder: &Path, fold_case: bool) -> bool {
    if !fold_case {
        return path.starts_with(folder);
    }
    let fold = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    fold(path).starts_with(fold(folder))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_compare_without_letter_case_on_windows() {
        let (typed, registered) = (Path::new("/Work/Shop/src"), Path::new("/work/shop"));
        assert!(within(typed, registered, true));
        assert!(!within(typed, registered, false), "other systems compare names as they are");
        assert!(!within(Path::new("/work/shopping"), registered, true), "a longer name is another folder");
        assert!(within(Path::new("/work/shop"), Path::new("/WORK/SHOP"), true));
    }

    #[test]
    fn windows_paths_from_git_get_backslashes() {
        assert_eq!(backslashed("D:/work/shop").as_deref(), Some(r"D:\work\shop"));
        assert_eq!(backslashed("//wsl.localhost/Ubuntu/home/me").as_deref(), Some(r"\\wsl.localhost\Ubuntu\home\me"));
        assert_eq!(backslashed(r"D:\work\shop"), None);
        assert_eq!(backslashed(r"\\?\D:\odd/name"), None);
    }

    #[test]
    fn verbatim_windows_paths_are_written_plainly() {
        assert_eq!(plain_windows_path(r"\\?\C:\Users\Me\shop").as_deref(), Some(r"C:\Users\Me\shop"));
        assert_eq!(plain_windows_path(r"\\?\UNC\nas\work\shop").as_deref(), Some(r"\\nas\work\shop"));
        assert_eq!(plain_windows_path(r"C:\Users\Me"), None);
        assert_eq!(plain_windows_path("/w/shop"), None);
    }

    #[test]
    fn a_real_path_is_one_the_home_folder_compares_with() {
        let home = crate::process::home_dir();
        if home.is_dir() {
            assert!(same_folder(&real(&home).unwrap(), &home), "{}", real(&home).unwrap().display());
        }
        assert_eq!(real(Path::new("/no/such/folder/anywhere")), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn other_systems_keep_their_paths() {
        assert_eq!(native(PathBuf::from("/home/me/shop")), PathBuf::from("/home/me/shop"));
    }
}
