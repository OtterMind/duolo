//! 运行环境检查：git、Agent CLI 和语音是否可用。首页和 `duolo doctor` 共用。

use std::io::ErrorKind;
use std::thread;
use std::time::Duration;

use duolo_agent::Registry;
use duolo_core::process::{self, output_within, OneShot, Prompted};
use duolo_core::text::{is_older, version_in};
use duolo_core::{t, tf, AgentKind, Config};

/// `--version` 最长等多久。
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// 检查的是什么。界面按它选择对应语言的文案。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    Git,
    Agent,
    Voice,
}

/// 一项检查的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub kind: CheckKind,
    /// Agent 的种类，其他检查为空。
    pub agent: String,
    /// 显示名，例如 `git`、Agent 的名字。
    pub name: String,
    pub ok: bool,
    /// 检查的命令。
    pub command: String,
    /// 版本号，取不到时为空。
    pub version: String,
    /// 当前语言的说明（终端界面和 `duolo doctor` 使用）：版本号或问题。
    pub detail: String,
    /// 没安装时的安装命令（Agent 才有）。
    pub install: String,
    /// 装的版本太旧时，最低要求的版本；不旧时为空。
    pub minimum: String,
    /// 本机装了的、用同一个账号的桌面客户端（Agent 才有），没有时为空。
    pub app: String,
    /// That desktop app can be opened from Duolo (not only seen installed).
    pub app_opens: bool,
    /// 有没有登录；没装、插件不知道怎么查或者查不出来时为 None。
    pub signed_in: Option<bool>,
    /// 能一键安装（这个系统上有能直接运行的安装命令）。
    pub can_install: bool,
    /// 太旧时能一键升级（用它自己的升级命令）。
    pub can_update: bool,
    /// 装了的能一键升级（不管旧不旧），设置的"关于"里有新版本时用。
    pub updatable: bool,
    /// 能一键登录。
    pub can_sign_in: bool,
}

/// 检查 git、每一种 Agent（默认的写代码和审阅 Agent 排在前面）、语音。
/// 会同时调用各个命令的 `--version`，一般一秒内，最长 [`VERSION_TIMEOUT`]，界面里请在后台线程调用。
pub fn check_environment(config: &Config, agents: &Registry) -> Vec<Check> {
    let mut kinds: Vec<AgentKind> = vec![config.writer.clone(), config.reviewer.clone()];
    kinds.extend(agents.iter().map(|plugin| plugin.kind()));
    let mut seen = std::collections::HashSet::new();
    kinds.retain(|k| !agents.excluded(k) && seen.insert(k.clone()));
    let mut checks: Vec<Check> = thread::scope(|scope| {
        let git = scope.spawn(|| command_check(CheckKind::Git, "git", "git"));
        let found: Vec<_> = kinds.iter().map(|kind| scope.spawn(|| agent_check(agents, kind))).collect();
        std::iter::once(git).chain(found).filter_map(|check| check.join().ok()).collect()
    });
    checks.push(Check {
        kind: CheckKind::Voice,
        agent: String::new(),
        install: String::new(),
        name: t("env.voice"),
        // 语音用 Duolo 服务器识别，配了服务器就算可用。
        ok: !config.server.is_empty(),
        command: config.server.clone(),
        version: String::new(),
        minimum: String::new(),
        detail: if config.server.is_empty() { t("env.notConfigured") } else { t("env.configured") },
        app: String::new(),
        app_opens: false,
        signed_in: None,
        can_install: false,
        can_update: false,
        updatable: false,
        can_sign_in: false,
    });
    checks
}

/// Whether `plugin` is installed and meets its declared `minimum_version`, matching [`agent_check`].
/// Runs outside the engine lock; `--version` output is cached via `duolo_core::process::probe`.
pub(crate) fn agent_usable(plugin: &duolo_agent::Plugin) -> bool {
    if !plugin.is_installed() {
        return false;
    }
    let Some(min) = plugin.minimum_version() else {
        return true;
    };
    let version = process::probe(plugin.command(), &["--version".to_string()], VERSION_TIMEOUT)
        .and_then(|out| version_in(&out))
        .unwrap_or_default();
    !is_older(&version, min)
}

fn agent_check(agents: &Registry, kind: &AgentKind) -> Check {
    match agents.get(kind) {
        Ok(plugin) => {
            let check = command_check(CheckKind::Agent, plugin.name(), plugin.command());
            let too_old = plugin.minimum_version().filter(|min| check.ok && is_older(&check.version, min));
            // The one a desktop app carries is updated by installing the CLI of the user's own; some say to install
            // again rather than run their own updater.
            let updatable = if plugin.updates_by_installing() {
                plugin.install_runnable().is_some()
            } else {
                plugin.update_command(Some(&check.version)).is_some()
            };
            Check {
                agent: kind.0.clone(),
                install: plugin.install().to_string(),
                ok: check.ok && too_old.is_none(),
                detail: match too_old {
                    Some(min) => tf("env.tooOld", &[("version", &check.version), ("minimum", &min)]),
                    None => check.detail.clone(),
                },
                minimum: too_old.unwrap_or_default().to_string(),
                app: plugin.installed_app().unwrap_or_default().to_string(),
                app_opens: plugin.installed_app_path().is_some(),
                signed_in: if check.ok && plugin.uses_own_provider(&duolo_agent::Account::default_account()) {
                    Some(true)
                } else {
                    plugin
                        .account_status()
                        .filter(|_| check.ok)
                        .and_then(|status| signed_in(OneShot { env_remove: agents.env_remove(), ..status }))
                },
                can_install: plugin.install_runnable().is_some(),
                can_update: too_old.is_some() && updatable,
                updatable,
                can_sign_in: plugin.login_args().is_some(),
                ..check
            }
        }
        Err(_) => Check {
            kind: CheckKind::Agent,
            agent: kind.0.clone(),
            name: agents.name(kind),
            ok: false,
            command: kind.0.clone(),
            version: String::new(),
            detail: t("env.notInConfig"),
            install: String::new(),
            minimum: String::new(),
            app: String::new(),
            app_opens: false,
            signed_in: None,
            can_install: false,
            can_update: false,
            updatable: false,
            can_sign_in: false,
        },
    }
}

/// 运行查登录的命令：退出码为 0 是登录了。超时或者运行不了时不知道。
pub(crate) fn signed_in(status: OneShot) -> Option<bool> {
    let prompted = Prompted::new(&status, None)?;
    output_within(prompted, VERSION_TIMEOUT).ok().map(|(status, _)| status.success())
}

fn command_check(kind: CheckKind, name: &str, command: &str) -> Check {
    // Looked for anew: it may have just been installed, or updated to another place.
    process::forget(command);
    check_within(kind, name, OneShot::from(vec![command.to_string(), "--version".into()]), VERSION_TIMEOUT)
}

fn check_within(kind: CheckKind, name: &str, command: OneShot, timeout: Duration) -> Check {
    let base = Check {
        kind,
        agent: String::new(),
        install: String::new(),
        name: name.into(),
        ok: false,
        command: command.program().into(),
        version: String::new(),
        detail: tf("env.missing", &[("command", &command.program())]),
        minimum: String::new(),
        app: String::new(),
        app_opens: false,
        signed_in: None,
        can_install: false,
        can_update: false,
        updatable: false,
        can_sign_in: false,
    };
    let Some(prompted) = Prompted::new(&command, None) else { return base };
    match output_within(prompted, timeout) {
        Ok((status, out)) if status.success() => {
            // 记下来：启动 Agent 时要按版本决定用哪些功能，那时拿着锁，不能再运行它。
            process::remember(command.program(), &command.argv[1..], &out);
            let version = version_in(&out).unwrap_or_default();
            Check { ok: true, detail: version.clone(), version, ..base }
        }
        // 装了，只是版本号半天出不来（例如正在检查更新）。
        Err(err) if err.kind() == ErrorKind::TimedOut => Check { ok: true, detail: String::new(), ..base },
        // It ran, it just has no `--version` of its own (a command of the user's, Windows PowerShell): usable,
        // version unknown. Only a command that can't be started is missing.
        Ok(_) => Check { ok: true, detail: String::new(), ..base },
        Err(_) => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(version_in("codex-cli 0.169.1\n").as_deref(), Some("0.169.1"));
        assert_eq!(version_in("2.1.311 (Claude Code)").as_deref(), Some("2.1.311"));
        assert_eq!(version_in("git version 2.50.1 (Apple Git-155)").as_deref(), Some("2.50.1"));
        assert_eq!(version_in("Hermes Agent v0.23.6 (2026.9.24) · stable").as_deref(), Some("0.23.6"));
        assert_eq!(version_in("@deepseek-harness-tui/dsh-tui 0.20.2 (launcher)").as_deref(), Some("0.20.2"));
        assert_eq!(version_in("no digits"), None);
    }

    /// Every agent is checked as the app starts: no more looks through the PATH than running the command takes.
    #[test]
    fn a_check_looks_for_its_command_once() {
        let looked = |command: &str| {
            let before = process::searches();
            command_check(CheckKind::Agent, "x", command);
            process::searches() - before
        };
        // A missing one is looked for again by each step on Windows (does it run through cmd.exe, then to run it).
        let steps = if cfg!(windows) { 2 } else { 1 };
        // Tests adding places to look in forget what was found: the best of a few tries.
        assert_eq!((0..5).map(|_| looked("duolo-no-such-command")).min(), Some(steps));
        assert_eq!((0..5).map(|_| looked("git")).min(), Some(1));
    }

    #[test]
    fn missing_command() {
        let check = command_check(CheckKind::Agent, "x", "duolo-no-such-command");
        assert!(!check.ok);
    }

    #[test]
    fn a_command_without_its_own_version_flag_is_installed() {
        #[cfg(unix)]
        let refuses = ["sh", "-c", "echo 'unknown option' >&2; exit 2"];
        #[cfg(windows)]
        let refuses = ["cmd", "/c", "exit 2"];
        let check = check_within(CheckKind::Agent, "x", refuses.map(String::from).to_vec().into(), VERSION_TIMEOUT);
        assert!(check.ok && check.version.is_empty(), "{check:?}");
    }

    #[test]
    fn slow_command_does_not_hold_up_the_rest() {
        let slow = ["sh", "-c", "sleep 30"].map(String::from).to_vec();
        let started = std::time::Instant::now();
        let check = check_within(CheckKind::Agent, "x", slow.into(), Duration::from_millis(300));
        assert!(check.ok && check.version.is_empty(), "装了，只是没等到版本号");
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    #[test]
    fn every_agent_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let (builtin, _) = Registry::load(&Config::default(), dir.path());
        let ids: Vec<String> = builtin.iter().map(|p| p.id().to_string()).collect();
        let mut text = "writer = \"gone\"\nreviewer = \"codex\"\n".to_string();
        for id in &ids {
            let command = if id == "codex" { "git" } else { "duolo-no-such-command" };
            text.push_str(&format!("[agents.{id}]\ncommand = \"{command}\"\n"));
        }
        let config: Config = toml::from_str(&text).unwrap();
        let (agents, _) = Registry::load(&config, dir.path());
        let checks = check_environment(&config, &agents);
        let found: Vec<_> = checks.iter().map(|c| (c.agent.as_str(), c.ok)).collect();
        // Git first, the unknown writer, the reviewer, then every other agent; voice last (it uses Duolo's
        // server by default, so it counts as set up).
        let mut expected = vec![("", true), ("gone", false), ("codex", true)];
        expected.extend(ids.iter().filter(|id| *id != "codex").map(|id| (id.as_str(), false)));
        expected.push(("", true));
        assert_eq!(found, expected);
    }
}
