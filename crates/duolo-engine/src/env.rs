//! 运行环境检查：git、Agent CLI 和语音是否可用。首页和 `duolo doctor` 共用。

use std::io::ErrorKind;
use std::path::Path;
use std::thread;
use std::time::Duration;

use duolo_agent::Registry;
use duolo_core::process::{self, output_within, OneShot, Prompted};
use duolo_core::text::{is_older, version_in};
use duolo_core::{t, tf, AgentKind, Config, UserError};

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
    /// `command` isn't installed, but this other one of the same product is (`dsh` without `dsh-tui`); empty otherwise.
    /// When `ok` all the same, it is enough for chat mode, and `version` is its version.
    pub part: String,
    /// The file the user said it is (Settings → Agents), while that is the one in use; empty otherwise.
    pub location: String,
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
    // Where the agents' own installers put them, by variables that may have been set since Duolo started (Windows).
    process::add_search_dirs(agents.iter().flat_map(|plugin| plugin.bin_dirs()));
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
        part: String::new(),
        location: String::new(),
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
    if plugin.chats_alone() {
        // Whether it is the one meant, and recent enough, is known once it told its version.
        plugin.probe_hook_version();
        return plugin.chats_alone();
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
            let mut check = command_check(CheckKind::Agent, plugin.name(), plugin.command());
            // Without the terminal's command, the program for chat mode may be enough.
            let alone = plugin.lone_chat_command().filter(|_| !check.ok).and_then(|c| chat_check(plugin.name(), c));
            if check.ok && plugin.chat_minimum_version().is_some() && plugin.chat_command() != plugin.command() {
                // Whether chat mode is offered depends on the version of its own program (`Plugin::chat`).
                process::probe(plugin.chat_command(), &["--version".to_string()], VERSION_TIMEOUT);
            }
            let mut minimum = plugin.minimum_version();
            if let Some(alone) = &alone {
                minimum = plugin.chat_minimum_version();
                (check.ok, check.version) = (true, alone.version.clone());
            }
            let too_old = minimum.filter(|min| check.ok && is_older(&check.version, min));
            // The one a desktop app carries is updated by installing the CLI of the user's own; some say to install
            // again rather than run their own updater.
            let updatable = if plugin.updates_by_installing() {
                plugin.install_runnable().is_some()
            } else {
                plugin.update_command(Some(&check.version)).is_some()
            };
            let part = if alone.is_some() {
                plugin.lone_chat_command()
            } else if check.ok {
                None
            } else {
                plugin.installed_part()
            };
            Check {
                agent: kind.0.clone(),
                install: plugin.install().to_string(),
                ok: check.ok && too_old.is_none(),
                detail: match (too_old, part) {
                    (Some(min), _) => tf("env.tooOld", &[("version", &check.version), ("minimum", &min)]),
                    (None, Some(_)) if check.ok => tf("env.chatOnly", &[("command", &check.command)]),
                    (None, Some(part)) => tf("env.partInstalled", &[("part", &part), ("command", &check.command)]),
                    (None, None) => check.detail.clone(),
                },
                part: part.unwrap_or_default().to_string(),
                location: process::chosen_in_use(plugin.command()).map(|p| p.display().to_string()).unwrap_or_default(),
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
            part: String::new(),
            location: String::new(),
            signed_in: None,
            can_install: false,
            can_update: false,
            updatable: false,
            can_sign_in: false,
        },
    }
}

/// How long the program the user chose may take to say its version: some take over 10 s the first time they run.
const CHOSEN_TIMEOUT: Duration = Duration::from_secs(30);

/// Checks that `file` is the program `plugin` runs, before Duolo starts using it (Settings → Agents): named after the
/// command (`codex-x86_64-pc-windows-msvc.exe` too), and answering `--version` as a command-line program does. A desktop
/// app of the same name (`Claude.exe`) opens or stays silent instead. Runs it: not under the engine's lock.
pub fn check_location(plugin: &duolo_agent::Plugin, file: &Path) -> Result<(), UserError> {
    let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (chosen, command) = (name(file), name(Path::new(plugin.command())));
    if !file.is_file() || !named_after(&chosen, &command) {
        return Err(UserError::AgentLocationWrong { file: chosen, command });
    }
    // As it will be started: with its own folder on the PATH (see `process::search_path`), for the Node beside it.
    let mut run = process::command(file);
    let path = process::search_path().or_else(|| std::env::var_os("PATH")).unwrap_or_default();
    let dirs = std::env::split_paths(&path).chain(file.parent().map(Path::to_path_buf));
    if let Ok(path) = std::env::join_paths(dirs) {
        run.env("PATH", path);
    }
    run.arg("--version").stdin(std::process::Stdio::null());
    let answer = process::output_tree_within(&mut run, CHOSEN_TIMEOUT).ok().filter(|out| out.status.success());
    // Anywhere in it: some say something else first (a newer release is out), or answer on stderr.
    let says_version = |out: &[u8]| String::from_utf8_lossy(out).lines().any(|line| version_in(line).is_some());
    match answer.is_some_and(|out| says_version(&out.stdout) || says_version(&out.stderr)) {
        true => Ok(()),
        false => Err(UserError::AgentLocationFailed { file: chosen, command }),
    }
}

/// What a build's name may hold after the command, besides versions and `x64`, `arm64`, `win32`…
const BUILD_WORDS: &[&str] = &[
    "exe",
    "cmd",
    "bat",
    "windows",
    "win",
    "pc",
    "msvc",
    "gnu",
    "musl",
    "darwin",
    "macos",
    "mac",
    "osx",
    "apple",
    "universal",
    "linux",
    "unknown",
    "arm",
    "cli",
    "portable",
    "baseline",
    "stable",
    "latest",
];

/// `file` is `command`, with an extension or a build's name after it (`codex-x86_64-pc-windows-msvc.exe`); not another
/// program that starts alike (`pip` for `pi`, `codex-acp` for `codex`), nor a shorter one (`dsh` for `dsh-tui`).
fn named_after(file: &str, command: &str) -> bool {
    let (file, command) = (file.to_lowercase(), command.to_lowercase());
    let Some(rest) = file.strip_prefix(command.trim_end_matches(".exe")) else { return false };
    let mut words = rest.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    !rest.starts_with(char::is_alphanumeric)
        && words.all(|w| BUILD_WORDS.contains(&w) || w.contains(|c: char| c.is_ascii_digit()))
}

/// 运行查登录的命令：退出码为 0 是登录了。超时或者运行不了时不知道。
pub(crate) fn signed_in(status: OneShot) -> Option<bool> {
    let prompted = Prompted::new(&status, None)?;
    output_within(prompted, VERSION_TIMEOUT).ok().map(|(status, _)| status.success())
}

pub(crate) fn command_check(kind: CheckKind, name: &str, command: &str) -> Check {
    // Looked for anew: it may have just been installed, or updated to another place.
    process::forget(command);
    check_within(kind, name, OneShot::from(vec![command.to_string(), "--version".into()]), VERSION_TIMEOUT)
}

/// The program that is enough for chat mode, when it is there and tells its version: another product's of the same name
/// may not. That is noted for `Plugin::chats_alone`, which is asked under the engine's lock. One that took too long
/// to answer (its first run, a virus scan) is taken for the one meant, as other agents are.
fn chat_check(name: &str, command: &str) -> Option<Check> {
    process::forget(command);
    let argv = OneShot::from(vec![command.to_string(), "--version".into()]);
    let (check, in_time) = answer_within(CheckKind::Agent, name, argv, VERSION_TIMEOUT);
    chat_program(command, check, in_time)
}

fn chat_program(command: &str, check: Check, in_time: bool) -> Option<Check> {
    let unknown = check.ok && check.version.is_empty() && in_time;
    if unknown {
        process::remember(command, &["--version".to_string()], "");
    }
    (check.ok && !unknown).then_some(check)
}

fn check_within(kind: CheckKind, name: &str, command: OneShot, timeout: Duration) -> Check {
    answer_within(kind, name, command, timeout).0
}

/// The check, and whether the command ended within `timeout`.
fn answer_within(kind: CheckKind, name: &str, command: OneShot, timeout: Duration) -> (Check, bool) {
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
        part: String::new(),
        location: String::new(),
        signed_in: None,
        can_install: false,
        can_update: false,
        updatable: false,
        can_sign_in: false,
    };
    let Some(prompted) = Prompted::new(&command, None) else { return (base, true) };
    let answer = output_within(prompted, timeout);
    let in_time = !matches!(&answer, Err(err) if err.kind() == ErrorKind::TimedOut);
    let check = match answer {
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
    };
    (check, in_time)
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

    /// The program for chat mode is enough where the terminal's is missing, unless it is another product's.
    #[cfg(unix)]
    #[test]
    fn a_chat_program_alone_is_enough_for_chat() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = |name: &str, script: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let kind = AgentKind("lone".into());
        let look = |chat: &Path, bundled: &str| {
            let folder = dir.path().join("agents/lone");
            std::fs::create_dir_all(&folder).unwrap();
            let text = format!(
                "schema = 1\nid = \"lone\"\nname = \"Lone\"\ncommand = \"{}\"\nminimum_version = \"9.0.0\"\n\
                 [install]\ndefault = \"npm install -g lone\"\n\
                 [chat]\nprotocol = \"acp\"\ncommand = \"{}\"\nalone = true\nminimum_version = \"0.2.0\"\n{bundled}",
                dir.path().join("lone-tui").display(),
                chat.display()
            );
            std::fs::write(folder.join("agent.toml"), text).unwrap();
            let (agents, problems) = Registry::load(&Config::default(), &dir.path().join("agents"));
            assert!(problems.is_empty(), "{problems:?}");
            let check = agent_check(&agents, &kind);
            (check, agents.get(&kind).unwrap().clone())
        };
        let (found, plugin) = look(&program("lone", "echo 0.4.0-rc.1"), "");
        assert!(found.ok && found.minimum.is_empty() && found.can_install, "{found:?}");
        assert_eq!((found.version.as_str(), found.part.is_empty()), ("0.4.0-rc.1", false));
        assert!(plugin.is_installed() && plugin.known_installed() && plugin.chat_only() && agent_usable(&plugin));
        // Another product's program of that name, which knows no `--version`.
        let (other, plugin) = look(&program("other", "exit 1"), "");
        assert!(!other.ok, "{other:?}");
        assert!(!plugin.is_installed() && !plugin.known_installed() && !plugin.chat_only() && !agent_usable(&plugin));
        let (old, plugin) = look(&program("old", "echo 0.1.9"), "");
        assert!(!old.ok && old.minimum == "0.2.0", "{old:?}");
        assert!(!plugin.is_installed());
        // Only a desktop app carries it.
        let app = program("in-app", "echo 0.4.0");
        let name = Path::new("duolo-test-lone-chat");
        let (carried, plugin) = look(name, &format!("bundled = [\"{}\"]\n", app.display()));
        assert!(carried.ok && plugin.chat_only(), "{carried:?}");
        assert_eq!(process::find(name), Some(app));
        // With the terminal's program there, it is an agent like the others.
        program("lone-tui", "echo 9.1.0");
        let (both, plugin) = look(&dir.path().join("lone"), "");
        assert!(both.ok && both.part.is_empty() && both.version == "9.1.0", "{both:?}");
        assert!(!plugin.chat_only());
    }

    /// Only one that answered without a version is another product's: a slow one is asked again, not ruled out.
    #[cfg(unix)]
    #[test]
    fn a_slow_chat_program_is_not_taken_for_another() {
        let check = |script: &str| {
            let argv = ["sh", "-c", script].map(String::from).to_vec();
            answer_within(CheckKind::Agent, "x", argv.into(), Duration::from_millis(300))
        };
        let version = ["--version".to_string()];
        let (slow, in_time) = check("sleep 30");
        assert!(!in_time && chat_program("duolo-test-slow-chat", slow, in_time).is_some());
        assert_eq!(process::probed("duolo-test-slow-chat", &version), None);
        let (other, in_time) = check("exit 1");
        assert!(in_time && chat_program("duolo-test-other-chat", other, in_time).is_none());
        assert_eq!(process::probed("duolo-test-other-chat", &version).as_deref(), Some(""));
    }

    #[cfg(unix)]
    fn lone_agent(dir: &Path, chat: &str, tui: Option<&str>) -> (Registry, AgentKind) {
        use std::os::unix::fs::PermissionsExt;
        let folder = dir.join("agents/lone");
        std::fs::create_dir_all(&folder).unwrap();
        for (name, script) in [("chat", Some(chat)), ("tui", tui)] {
            let Some(script) = script else { continue };
            std::fs::write(dir.join(name), format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let text = format!(
            "schema = 1\nid = \"lone\"\nname = \"Lone\"\ncommand = \"{0}/tui\"\n\
             [chat]\nprotocol = \"acp\"\ncommand = \"{0}/chat\"\nalone = true\nminimum_version = \"0.2.0\"\n",
            dir.display()
        );
        std::fs::write(folder.join("agent.toml"), text).unwrap();
        (Registry::load(&Config::default(), &dir.join("agents")).0, AgentKind("lone".into()))
    }

    /// Both are installed and the one for chat mode is too old for it: only the terminal is offered.
    #[cfg(unix)]
    #[test]
    fn an_old_chat_program_beside_the_terminals_offers_no_chat() {
        let dir = tempfile::tempdir().unwrap();
        let (agents, kind) = lone_agent(dir.path(), "echo 0.1.9", Some("echo 9.1.0"));
        assert!(agent_check(&agents, &kind).ok, "the terminal works");
        assert!(agents.get(&kind).unwrap().chat().is_none(), "chat needs 0.2.0");
    }

    /// The official CLI without the terminal interface Duolo runs (`dsh` without `dsh-tui`): says what is missing.
    #[test]
    fn a_product_installed_in_part_says_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("half");
        std::fs::create_dir_all(&agent).unwrap();
        let check = |part: &str| {
            let text = format!(
                "schema = 1\nid = \"half\"\nname = \"Half\"\ncommand = \"duolo-no-such-command\"\n[install]\npart = \"{part}\"\n"
            );
            std::fs::write(agent.join("agent.toml"), text).unwrap();
            let (agents, problems) = Registry::load(&Config::default(), dir.path());
            assert!(problems.is_empty(), "{problems:?}");
            agent_check(&agents, &AgentKind("half".into()))
        };
        let found = check("git");
        assert!(!found.ok && found.part == "git", "{found:?}");
        assert!(found.detail.contains("git") && found.detail.contains("duolo-no-such-command"), "{found:?}");
        assert_eq!(check("duolo-no-such-part").part, "");
    }

    #[test]
    fn a_chosen_file_must_be_the_command() {
        assert!(named_after("dsh-tui", "dsh-tui") && named_after("DSH-TUI.cmd", "dsh-tui"));
        assert!(named_after("codex-x86_64-pc-windows-msvc.exe", "codex"));
        assert!(named_after("opencode-windows-x64-baseline (1).exe", "opencode"));
        assert!(!named_after("codex-acp.exe", "codex") && !named_after("codex-app-server", "codex"));
        assert!(!named_after("dsh.exe", "dsh-tui") && !named_after("pip.exe", "pi") && !named_after("", "pi"));
    }

    #[test]
    fn a_chosen_file_must_say_its_version() {
        let dir = tempfile::tempdir().unwrap();
        // A folder with spaces, as on many Windows computers.
        let tools = dir.path().join("my tools");
        std::fs::create_dir(&tools).unwrap();
        let (agents, _) = Registry::load(&Config::default(), dir.path());
        let agent = agents.get(&AgentKind("ante".into())).unwrap();
        let ext = if cfg!(windows) { ".cmd" } else { "" };
        let name = |stem: &str| format!("{stem}{ext}");
        let check = |stem: &str, says: &str, code: i32| {
            let path = tools.join(name(stem));
            let says = if says.is_empty() { String::new() } else { format!("echo {says}") };
            #[cfg(windows)]
            std::fs::write(&path, format!("@echo off\r\n{says}\r\nexit /b {code}\r\n")).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::write(&path, format!("#!/bin/sh\n{says}\nexit {code}\n")).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            check_location(agent, &path)
        };
        let failed = |stem: &str| UserError::AgentLocationFailed { file: name(stem), command: "ante".into() };
        let wrong = |stem: &str| UserError::AgentLocationWrong { file: name(stem), command: "ante".into() };
        assert_eq!(check("ante-x64", "ante 1.2.3", 0), Ok(()));
        assert_eq!(check("ante", "a newer release is out&& echo ante 1.2.3", 0), Ok(()));
        assert_eq!(check("ante-cli", "ante 1.2.3 1>&2", 0), Ok(()));
        // Runs another program kept beside it, which is on no PATH.
        let beside = tools.join(name("duolo-test-beside"));
        std::fs::copy(tools.join(name("ante-x64")), &beside).unwrap();
        let runs_it = if cfg!(windows) { "ante& call duolo-test-beside" } else { "ante; duolo-test-beside || exit 1" };
        assert_eq!(check("ante-x86", runs_it, 0), Ok(()));
        assert_eq!(check("ante-2", "", 0), Err(failed("ante-2")));
        assert_eq!(check("ante-3", "1.2.3", 1), Err(failed("ante-3")));
        assert_eq!(check("other", "1.2.3", 0), Err(wrong("other")));
        assert_eq!(check_location(agent, &tools.join(name("ante-4"))), Err(wrong("ante-4")));
    }

    /// Kept in the settings: used again by the next start, until forgotten.
    #[test]
    fn a_chosen_file_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let open = || crate::Engine::open(duolo_core::Paths::at(dir.path().join("home"))).unwrap();
        // An agent no computer running the tests has.
        let kind = AgentKind("ante".into());
        let file = dir.path().join("ante-1.2.exe");
        std::fs::write(&file, "").unwrap();
        let mut engine = open();
        let command = engine.agents().get(&kind).unwrap().command().to_string();
        engine.set_agent_location(&kind, Some(file.clone())).unwrap();
        assert_eq!(process::chosen_in_use(&command), Some(file.clone()));
        process::set_chosen(&command, None);
        let mut engine = open();
        assert_eq!(process::chosen_in_use(&command), Some(file));
        engine.set_agent_location(&kind, None).unwrap();
        drop(open());
        assert_eq!(process::find(&command), None);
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
