//! 运行环境检查：git、Agent CLI 和语音是否可用。首页和 `duolo doctor` 共用。

use std::path::Path;
use std::process::ExitStatus;
use std::thread;
use std::time::Duration;

use duolo_agent::{named_after, Account, Registry};
use duolo_core::process::{self, output_within, OneShot, Prompted};
use duolo_core::text::{is_older, version_in};
use duolo_core::{t, tf, AgentKind, Config, UserEnv, UserError};

/// The account new tasks use, by agent ([`crate::Engine::chosen_accounts`]).
pub type ChosenAccounts = std::collections::HashMap<AgentKind, (Account, UserEnv)>;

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
    /// Its command is there but can't be run (a script whose Node is gone, a build for another processor).
    pub broken: bool,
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
pub fn check_environment(config: &Config, agents: &Registry, accounts: &ChosenAccounts) -> Vec<Check> {
    let mut kinds: Vec<AgentKind> = vec![config.writer.clone(), config.reviewer.clone()];
    kinds.extend(agents.iter().map(|plugin| plugin.kind()));
    let mut seen = std::collections::HashSet::new();
    kinds.retain(|k| !agents.excluded(k) && seen.insert(k.clone()));
    // Where the agents' own installers put them, by variables that may have been set since Duolo started (Windows).
    process::add_search_dirs(agents.iter().flat_map(|plugin| plugin.bin_dirs()));
    let mut checks: Vec<Check> = thread::scope(|scope| {
        let git = scope.spawn(|| command_check(CheckKind::Git, "git", "git", vec!["--version".into()]));
        let found: Vec<_> = kinds.iter().map(|kind| scope.spawn(|| agent_check(agents, kind, accounts))).collect();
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
        broken: false,
        location: String::new(),
        signed_in: None,
        can_install: false,
        can_update: false,
        updatable: false,
        can_sign_in: false,
    });
    checks
}

/// [`agent_usable`], asked anew: just updated, a version manager's launcher is still the same file.
pub fn agent_usable_now(plugin: &duolo_agent::Plugin) -> bool {
    let check = command_check(CheckKind::Agent, plugin.name(), plugin.command(), plugin.version_args());
    check.ok && recent_enough(plugin, &check.version)
}

fn recent_enough(plugin: &duolo_agent::Plugin, version: &str) -> bool {
    plugin.minimum_version().is_none_or(|min| !is_older(version, min))
}

/// Whether `plugin` is installed, can be run and meets its declared `minimum_version`, matching [`agent_check`].
/// Runs outside the engine lock; a version it has said before is taken as it is.
pub fn agent_usable(plugin: &duolo_agent::Plugin) -> bool {
    if !plugin.is_installed() {
        return false;
    }
    if plugin.chats_alone() {
        // Whether it is the one meant, and recent enough, is known once it told its version.
        plugin.learn_version();
        return plugin.chats_alone();
    }
    // A successful probe is still evidence that the program runs when its output has no version number.
    let args = plugin.version_args();
    match process::probed(plugin.command(), &args) {
        Some(out) => recent_enough(plugin, &version_in(&out).unwrap_or_default()),
        // Asked before: waiting for it again would tell no more.
        None if process::runs_unanswered(plugin.command(), &args) => true,
        None => agent_usable_now(plugin),
    }
}

/// Whether the account new tasks use is signed in (this computer's own sign-in when none is given). None when the
/// plugin has no command that says so.
fn signed_in_as(agents: &Registry, plugin: &duolo_agent::Plugin, account: Option<&(Account, UserEnv)>) -> Option<bool> {
    let (account, set) = account.cloned().unwrap_or_else(|| (Account::default_account(), UserEnv::default()));
    if plugin.uses_own_provider(&account, &set) {
        return Some(true);
    }
    signed_in(OneShot { env_remove: agents.env_remove(), ..plugin.account_status_of(&account, &set)? })
}

fn agent_check(agents: &Registry, kind: &AgentKind, accounts: &ChosenAccounts) -> Check {
    match agents.get(kind) {
        Ok(plugin) => {
            let mut check = command_check(CheckKind::Agent, plugin.name(), plugin.command(), plugin.version_args());
            // Without the terminal's command, the program for chat mode may be enough.
            let missing = !check.ok && !check.broken;
            let alone = plugin.lone_chat_command().filter(|_| missing).and_then(|c| chat_check(plugin, c));
            if check.ok {
                // Whether chat mode is offered may depend on the version of its own program (`Plugin::chat`).
                plugin.learn_version();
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
            } else if check.ok || check.broken {
                None
            } else {
                plugin.installed_part()
            };
            let app = plugin.installed_app();
            let installed = part.or(app.filter(|_| !check.ok && !check.broken));
            Check {
                agent: kind.0.clone(),
                install: plugin.install().to_string(),
                ok: check.ok && too_old.is_none(),
                detail: match (too_old, installed) {
                    (Some(min), _) => tf("env.tooOld", &[("version", &check.version), ("minimum", &min)]),
                    (None, Some(_)) if check.ok => tf("env.chatOnly", &[("command", &check.command)]),
                    (None, Some(part)) => tf("env.partInstalled", &[("part", &part), ("command", &check.command)]),
                    (None, None) => check.detail.clone(),
                },
                part: part.unwrap_or_default().to_string(),
                location: process::chosen_in_use(plugin.command()).map(|p| p.display().to_string()).unwrap_or_default(),
                minimum: too_old.unwrap_or_default().to_string(),
                app: app.unwrap_or_default().to_string(),
                app_opens: plugin.installed_app_path().is_some(),
                signed_in: if check.ok { signed_in_as(agents, plugin, accounts.get(kind)) } else { None },
                can_install: plugin.install_runnable().is_some(),
                can_update: too_old.is_some() && updatable,
                updatable,
                // Signing in runs the terminal's command.
                can_sign_in: plugin.login_args().is_some() && alone.is_none(),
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
            broken: false,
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

/// Checks that the file chosen in Settings is named after the command (including platform suffixes) and answers
/// the CLI version query. A desktop app of the same name may open or stay silent. Run outside the engine lock.
pub fn check_location(plugin: &duolo_agent::Plugin, file: &Path) -> Result<(), UserError> {
    let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (chosen, command) = (name(file), name(Path::new(plugin.command())));
    if !file.is_file() || !named_after(&chosen, &command) || process::is_namesake(plugin.command(), file) {
        return Err(UserError::AgentLocationWrong { file: chosen, command });
    }
    // As it will be started: with its own folder on the PATH (see `process::search_path`), for the Node beside it.
    let mut run = process::command(file);
    let path = process::search_path_for(file).or_else(|| std::env::var_os("PATH")).unwrap_or_default();
    let dirs = std::env::split_paths(&path).chain(file.parent().map(Path::to_path_buf));
    if let Ok(path) = std::env::join_paths(dirs) {
        run.env("PATH", path);
    }
    run.args(plugin.version_args()).stdin(std::process::Stdio::null());
    let answer = process::output_tree_within(&mut run, CHOSEN_TIMEOUT).ok().filter(|out| out.status.success());
    // Anywhere in it: some say something else first (a newer release is out), or answer on stderr.
    let says_version = |out: &[u8]| String::from_utf8_lossy(out).lines().any(|line| version_in(line).is_some());
    if !answer.is_some_and(|out| says_version(&out.stdout) || says_version(&out.stderr)) {
        return Err(UserError::AgentLocationFailed { file: chosen, command });
    }
    // It may not have been able to before.
    process::set_runs(file, true);
    Ok(())
}

/// Runs the command that checks the sign-in. None when it can't tell ([`says_signed_in`]) or takes too long.
pub(crate) fn signed_in(status: OneShot) -> Option<bool> {
    let prompted = Prompted::new(&status, None)?;
    output_within(prompted, VERSION_TIMEOUT).ok().and_then(|(status, _)| says_signed_in(status))
}

/// The program that is enough for chat mode, when it is there and tells its version: another product's of the same name
/// may not. One that took too long to answer (its first run, a virus scan) is taken for the one meant, as other agents
/// are.
fn chat_check(plugin: &duolo_agent::Plugin, command: &str) -> Option<Check> {
    let args = plugin.version_args_of(command);
    let check = command_check(CheckKind::Agent, plugin.name(), command, args.clone());
    (check.ok && !process::tells_no_version(command, &args)).then_some(check)
}

/// Exit code 0: signed in; otherwise not. Unless it never got to look, which says nothing about the account: ended by
/// a signal, the wrong arguments (2), or a shell or `env` that couldn't run it (see [`process::cannot_run`]).
pub(crate) fn says_signed_in(status: ExitStatus) -> Option<bool> {
    let looked = status.code().is_some_and(|code| code != 2) && !process::cannot_run(status);
    (status.success() || looked).then(|| status.success())
}

/// Looks for `command` anew (it may have just been installed, or updated to another place) and asks its version: the
/// first of the files it may be that runs, so one repaired since is used again.
pub(crate) fn command_check(kind: CheckKind, name: &str, command: &str, version_args: Vec<String>) -> Check {
    let (found, version) = process::settle_version(command, &version_args, VERSION_TIMEOUT);
    let (ok, broken) = (version.is_some(), found.is_some() && version.is_none());
    let detail = match &version {
        Some(version) => version.clone(),
        None if broken => tf("env.cannotRun", &[("command", &command)]),
        None => tf("env.missing", &[("command", &command)]),
    };
    Check {
        kind,
        agent: String::new(),
        install: String::new(),
        name: name.into(),
        ok,
        command: command.into(),
        version: version.unwrap_or_default(),
        detail,
        minimum: String::new(),
        app: String::new(),
        app_opens: false,
        part: String::new(),
        broken,
        location: String::new(),
        signed_in: None,
        can_install: false,
        can_update: false,
        updatable: false,
        can_sign_in: false,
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
        assert_eq!(version_in("2 updates available\n\ncopilot 1.0.121.\n").as_deref(), Some("1.0.121"));
        assert_eq!(version_in("Warning: old settings\n1.2.3\n").as_deref(), Some("1.2.3"));
        assert_eq!(version_in("2026.12.04-3564be9").as_deref(), Some("2026.12.04-3564be9"));
        assert_eq!(version_in("build 7\n").as_deref(), Some("7"));
        assert_eq!(version_in("Hermes Agent v0.21.0rc1\nPython: 3.11.9\n").as_deref(), Some("0.21.0rc1"));
    }

    #[test]
    fn editor_launchers_are_not_agent_commands() {
        let dir = tempfile::tempdir().unwrap();
        let (agents, _) = Registry::load(&Config::default(), dir.path());
        let excluded = |id: &str, file: &str| {
            let plugin = agents.get(&AgentKind(id.into())).unwrap();
            process::is_namesake(plugin.command(), Path::new(file))
        };
        assert!(excluded("copilot", r"C:\Code\copilot-shim\COPILOT.exe"));
        assert!(!excluded("copilot", r"C:\Tools\copilot.exe"));
        assert!(excluded("antigravity", r"C:\Program Files\Antigravity\bin\agy.cmd"));
        assert!(excluded("antigravity", "/Applications/Antigravity IDE.app/Contents/Resources/app/bin/agy"));
        assert!(excluded("antigravity", "/usr/share/antigravity/bin/agy"));
        assert!(!excluded("antigravity", r"C:\Users\me\AppData\Local\agy\bin\agy.exe"));
    }

    /// A launcher can otherwise report a cached upgrade that the actual start flags disable.
    #[cfg(unix)]
    #[test]
    fn version_probe_uses_the_release_that_will_run() {
        // macOS checks a file the first time it runs, longer than a version is waited for while others run new ones.
        let run_once = |file: &Path| drop(std::process::Command::new(file).output());
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("copilot");
        std::fs::write(
            &file,
            r#"#!/bin/sh
if [ "$1" != --no-auto-update ]; then echo 1.0.99; exit; fi
test "$2" = --version || exit 2
cat "${0%/*}/version" || exit 1
"#,
        )
        .unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        run_once(&file);
        let config = toml::from_str(&format!("[agents.copilot]\ncommand = {:?}", file.display().to_string())).unwrap();
        let (agents, _) = Registry::load(&config, dir.path());
        let kind = AgentKind("copilot".into());
        let plugin = agents.get(&kind).unwrap();
        let version = dir.path().join("version");
        std::fs::write(&version, "1.0.51").unwrap();
        let old = agent_check(&agents, &kind, &ChosenAccounts::new());
        assert!(!old.ok && old.version == "1.0.51" && old.minimum == "1.0.52");
        assert!(!agent_usable(plugin));
        std::fs::write(&version, "1.0.52").unwrap();
        // Just updated behind the same launcher.
        assert!(!agent_usable(plugin) && agent_usable_now(plugin));
        assert!(
            agent_check(&agents, &kind, &ChosenAccounts::new()).ok && agent_usable(plugin) && plugin.chat().is_none()
        );
        std::fs::remove_file(version).unwrap();
        let broken = agent_check(&agents, &kind, &ChosenAccounts::new());
        assert!(broken.broken && !broken.ok && !agent_usable(plugin));
        // Starting it asks too, and thinks the same of it.
        plugin.learn_version();
        assert!(!agent_usable(plugin));

        // Another program in its place isn't asked with Copilot's own flags.
        let wrapper = dir.path().join("gh");
        std::fs::write(&wrapper, "#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho gh version 2.60.1\n").unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        run_once(&wrapper);
        let config =
            toml::from_str(&format!("[agents.copilot]\ncommand = {:?}", wrapper.display().to_string())).unwrap();
        let (agents, _) = Registry::load(&config, dir.path());
        assert!(agent_check(&agents, &kind, &ChosenAccounts::new()).ok && agent_usable(agents.get(&kind).unwrap()));
    }

    /// A script whose Node is gone, a file that is no program: there, but not to be picked, and not "not found". One
    /// that only has no `--version` is fine; what couldn't look says nothing about the account.
    #[cfg(unix)]
    #[test]
    fn a_command_that_cannot_run_is_not_ready() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        process::add_search_dirs([dir.path().to_path_buf()]);
        let check = |name: &str, text: &str| {
            let file = dir.path().join(name);
            std::fs::write(&file, text).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            let check = command_check(CheckKind::Agent, "x", name, vec!["--version".into()]);
            let status = OneShot::from(vec![name.to_string(), "status".into()]);
            (check.ok, check.broken, signed_in(status))
        };
        assert_eq!(check("duolo-test-no-node", "#!/usr/bin/env duolo-no-such-node\n"), (false, true, None));
        assert_eq!(check("duolo-test-no-interpreter", "#!/duolo/no/such/node\n"), (false, true, None));
        assert_eq!(check("duolo-test-no-version", "#!/bin/sh\nexit 1\n"), (true, false, Some(false)));
        assert_eq!(check("duolo-test-usage", "#!/bin/sh\nexit 2\n"), (true, false, None));
        assert_eq!(check("duolo-test-fine", "#!/bin/sh\necho 1.2.3\n"), (true, false, Some(true)));

        // Past sessions aren't offered to continue with one that can't run, also when it could before.
        let toy_named = |command: &str| {
            let agent = dir.path().join("agents/toy");
            std::fs::create_dir_all(&agent).unwrap();
            let text = format!("schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"{command}\"\n");
            std::fs::write(agent.join("agent.toml"), text).unwrap();
            let (agents, _) = Registry::load(&Config::default(), &dir.path().join("agents"));
            agents.get(&AgentKind("toy".into())).unwrap().clone()
        };
        assert!(!agent_usable(&toy_named("duolo-test-no-node")));
        assert!(agent_usable(&toy_named("duolo-test-no-version")) && agent_usable(&toy_named("duolo-test-fine")));
        let unnumbered = toy_named("duolo-test-unnumbered");
        check(unnumbered.command(), "#!/bin/sh\necho unknown\n");
        let commands = process::slow_calls();
        let searches = process::searches();
        assert!(agent_usable(&unnumbered));
        assert_eq!(process::slow_calls() - commands, process::searches() - searches);
        let node = dir.path().join("duolo-test-node");
        std::os::unix::fs::symlink("/bin/sh", &node).unwrap();
        let script = format!("#!{}\necho 1.2.3\n", node.display());
        assert_eq!(check("duolo-test-lost-node", &script), (true, false, Some(true)));
        std::fs::remove_file(&node).unwrap();
        let args = ["--version".to_string()];
        assert!(command_check(CheckKind::Agent, "x", "duolo-test-lost-node", args.to_vec()).broken);
        assert!(!agent_usable(&toy_named("duolo-test-lost-node")));
        // The file the user chose instead is taken by the same check that finds the other can't be run.
        let mine = dir.path().join("mine");
        std::fs::copy(dir.path().join("duolo-test-fine"), &mine).unwrap();
        process::set_chosen("duolo-test-gone-node", Some(mine.clone()));
        assert!(check("duolo-test-gone-node", "#!/duolo/no/such/node\n").0);
        assert_eq!(process::chosen_in_use("duolo-test-gone-node"), Some(mine.clone()));
        process::set_chosen("duolo-test-gone-node", None);
        // Its Node is back, the script itself unchanged: it goes ahead again.
        process::set_chosen("duolo-test-lost-node", Some(mine.clone()));
        let again = || command_check(CheckKind::Agent, "x", "duolo-test-lost-node", args.to_vec());
        assert!(again().ok && process::chosen_in_use("duolo-test-lost-node") == Some(mine));
        std::os::unix::fs::symlink("/bin/sh", &node).unwrap();
        assert!(again().ok && process::chosen_in_use("duolo-test-lost-node").is_none());
        process::set_chosen("duolo-test-lost-node", None);

        // Neither can be run: both are tried again each time, and picking the other one again is enough on its own.
        let toy = toy_named("duolo-test-two-files");
        let (installed, picked) = (dir.path().join(toy.command()), dir.path().join("duolo-test-two-files-2"));
        check(toy.command(), "#!/duolo/no/such/node\n");
        let runs = dir.path().join("picked-runs");
        let other_node = dir.path().join("duolo-test-other-node");
        let script = format!("#!{}\necho x >> '{}'\necho 1.2.3\n", other_node.display(), runs.display());
        std::fs::write(&picked, script).unwrap();
        std::fs::set_permissions(&picked, std::fs::Permissions::from_mode(0o755)).unwrap();
        process::set_chosen(toy.command(), Some(picked.clone()));
        let again = || command_check(CheckKind::Agent, "x", toy.command(), args.to_vec());
        assert!(again().broken && process::find(toy.command()) == Some(installed.clone()));
        std::os::unix::fs::symlink("/bin/sh", &other_node).unwrap();
        assert_eq!(check_location(&toy, &picked), Ok(()));
        assert_eq!(process::find(toy.command()), Some(picked.clone()));
        assert!(again().ok);
        // Replaced by another file, the one picked before isn't run any more.
        std::fs::remove_file(&other_node).unwrap();
        assert!(again().broken);
        std::os::unix::fs::symlink("/bin/sh", &other_node).unwrap();
        let ran = std::fs::read_to_string(&runs).unwrap();
        process::set_chosen(toy.command(), Some(dir.path().join("duolo-test-fine")));
        assert!(again().ok && again().ok);
        assert_eq!(std::fs::read_to_string(&runs).unwrap(), ran);
        process::set_chosen(toy.command(), None);

        // One that doesn't answer is waited for once, not every time past sessions are opened.
        let runs = dir.path().join("runs");
        let silent = toy_named("duolo-test-silent");
        check(silent.command(), &format!("#!/bin/sh\necho x >> '{}'\nexit 1\n", runs.display()));
        let before = std::fs::read_to_string(&runs).unwrap();
        assert!(agent_usable(&silent) && agent_usable(&silent));
        assert_eq!(std::fs::read_to_string(&runs).unwrap(), before);
    }

    /// Asked about an account before any environment check: an old Claude Code would run the arguments as a prompt.
    #[cfg(unix)]
    #[test]
    fn a_version_without_a_sign_in_check_is_not_asked() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (file, asked) = (dir.path().join("old-toy"), dir.path().join("asked"));
        let script = "#!/bin/sh\n[ \"$1\" = --version ] && echo 2.1.39 || touch \"${0%/*}/asked\"\n";
        std::fs::write(&file, script).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let agent = dir.path().join("agents/toy");
        std::fs::create_dir_all(&agent).unwrap();
        let status = |since: &str| {
            let text = format!(
                "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = {:?}\n[account]\nstatus_args = [\"auth\"]\nstatus_since = \"{since}\"\n",
                file.display().to_string()
            );
            std::fs::write(agent.join("agent.toml"), text).unwrap();
            let (agents, _) = Registry::load(&Config::default(), &dir.path().join("agents"));
            let kind = AgentKind("toy".into());
            let account = duolo_agent::Account::default_account();
            let account = crate::accounts::account_status(&agents, &kind, &account, &UserEnv::default()).signed_in;
            (account, signed_in_as(&agents, agents.get(&kind).unwrap(), None), asked.exists())
        };
        assert_eq!(status("2.1.41"), (None, None, false));
        assert_eq!(status("2.1.39"), (Some(true), Some(true), true));
    }

    /// Every agent is checked as the app starts: no more looks through the PATH than running the command takes.
    #[test]
    fn a_check_looks_for_its_command_once() {
        let looked = |command: &str| {
            let before = process::searches();
            command_check(CheckKind::Agent, "x", command, vec!["--version".into()]);
            process::searches() - before
        };
        // Tests adding places to look in forget what was found: the best of a few tries.
        assert_eq!((0..5).map(|_| looked("duolo-no-such-command")).min(), Some(1));
        assert_eq!((0..5).map(|_| looked("git")).min(), Some(1));
    }

    #[test]
    fn missing_command() {
        let check = command_check(CheckKind::Agent, "x", "duolo-no-such-command", vec!["--version".into()]);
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
            let check = agent_check(&agents, &kind, &ChosenAccounts::new());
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
        let dir = tempfile::tempdir().unwrap();
        let version = ["--version".to_string()];
        let (agents, kind) = lone_agent(dir.path(), "sleep 30", None);
        let plugin = agents.get(&kind).unwrap();
        assert_eq!(
            process::ask(&dir.path().join("chat"), &version, Duration::from_millis(300)),
            process::Answer::TimedOut
        );
        assert!(plugin.is_installed() && plugin.chat_only());
        let other = tempfile::tempdir().unwrap();
        let (agents, kind) = lone_agent(other.path(), "exit 1", None);
        let plugin = agents.get(&kind).unwrap();
        assert_eq!(process::ask(&other.path().join("chat"), &version, VERSION_TIMEOUT), process::Answer::Refused);
        assert!(!plugin.is_installed() && !plugin.chat_only());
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
        assert!(agent_check(&agents, &kind, &ChosenAccounts::new()).ok, "the terminal works");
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
            agent_check(&agents, &AgentKind("half".into()), &ChosenAccounts::new())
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
        let args: Vec<String> = refuses[1..].iter().map(|arg| arg.to_string()).collect();
        let file = process::find(refuses[0]).unwrap();
        assert_eq!(process::ask_version(&file, &args, VERSION_TIMEOUT, true), Some(String::new()));
    }

    #[test]
    fn slow_command_does_not_hold_up_the_rest() {
        let slow = ["-c", "sleep 30"].map(String::from);
        let started = std::time::Instant::now();
        let version = process::ask_version(&process::find("sh").unwrap(), &slow, Duration::from_millis(300), true);
        assert_eq!(version, Some(String::new()), "installed, only its version wasn't waited for");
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
        let checks = check_environment(&config, &agents, &ChosenAccounts::new());
        let found: Vec<_> = checks.iter().map(|c| (c.agent.as_str(), c.ok)).collect();
        // Git first, the unknown writer, the reviewer, then every other agent; voice last (it uses Duolo's
        // server by default, so it counts as set up).
        let mut expected = vec![("", true), ("gone", false), ("codex", true)];
        expected.extend(ids.iter().filter(|id| *id != "codex").map(|id| (id.as_str(), false)));
        expected.push(("", true));
        assert_eq!(found, expected);
    }
}
