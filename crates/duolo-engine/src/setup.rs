//! 一键安装、升级 Agent，登录账号：在一个单独的终端里运行插件声明的命令（`[install]`、`[account]`）。
//!
//! 安装命令是一行 shell 脚本（官方的 `curl … | sh`、`irm … | iex`），交给用户的 shell（Windows 上是 PowerShell）；
//! 登录直接运行 Agent 自己的命令，它会打开浏览器，有时要用户把授权码粘贴回终端。
//! 做法参考 T3 Code：在终端里运行，结束后界面重新检查环境。

use anyhow::Result;
use std::path::Path;

use duolo_agent::{Account, Home, Registry, Start};
use duolo_core::{process, AgentKind, AgentRole, Permission, UserError};
use duolo_pty::{OutputSink, Rules, Session, SessionSpec, Size};

use crate::install::{npm_install, NpmInstall};

/// 做哪一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStep {
    Install,
    /// 太旧时用它自己的升级命令：照原来的安装方式（npm、Homebrew、安装脚本）升级，不会再装一份（参考 Orca）。
    Update,
    Login,
    /// Signs in the way a chat-mode agent offered when it refused to work (see `Engine::chat_login_command`).
    ChatLogin,
    /// Another agent on this computer installs it (see [`start_fix`]).
    Fix,
}

/// The plugin's install command when it is `npm install -g …`.
pub fn npm_install_of(agents: &Registry, kind: &AgentKind) -> Option<NpmInstall> {
    npm_install(agents.get(kind).ok()?.install_runnable()?)
}

/// 在终端里开始安装、升级或登录，输出交给 `sink`。
pub fn start_setup(
    agents: &Registry,
    kind: &AgentKind,
    step: SetupStep,
    account: Option<&Account>,
    size: Size,
    sink: OutputSink,
) -> Result<Session> {
    let plugin = agents.get(kind)?;
    let missing = || UserError::CommandNotFound { program: plugin.command().into() };
    // The one a desktop app carries is updated by installing the CLI of the user's own, which goes ahead of it; one
    // that says so is updated by installing it again.
    let step = if step == SetupStep::Update && plugin.updates_by_installing() { SetupStep::Install } else { step };
    let (program, args, env) = match step {
        SetupStep::Install => {
            let (program, args) = shell(plugin.install_runnable().ok_or_else(missing)?);
            (program, args, Vec::new())
        }
        SetupStep::Update => {
            let argv = plugin.update_command(plugin.version().as_deref()).ok_or_else(missing)?;
            (argv[0].clone(), argv[1..].to_vec(), plugin.start_env())
        }
        // 带着启动时的环境变量：登录到和平时运行时同一处，也不趁登录自动升级（Orca 的 loginEnv）。
        SetupStep::Login => {
            let args = plugin.login_args().ok_or_else(missing)?;
            (plugin.command().to_string(), args.to_vec(), plugin.start_env())
        }
        SetupStep::ChatLogin | SetupStep::Fix => return Err(missing().into()),
    };
    // 登录某个账号：在它的文件夹里登录（见 `accounts.rs`）。
    let env = env.into_iter().chain(account.map(|a| plugin.account_vars(a)).unwrap_or_default()).collect();
    let session = Session::spawn(SessionSpec {
        program,
        args,
        cwd: process::home_dir(),
        env,
        env_remove: agents.env_remove(),
        size,
        rules: Rules::default(),
        on_output: None,
    })?;
    session.attach(sink);
    Ok(session)
}

/// After an install or update that went well: brings the copy the program runs from to the version just installed
/// (`[install].copy`), output to `sink`. None when there is nothing to do. Runs the program to ask its version.
pub fn start_copy_update(agents: &Registry, kind: &AgentKind, size: Size, sink: OutputSink) -> Result<Option<Session>> {
    let plugin = agents.get(kind)?;
    let installed = crate::env::command_check(crate::CheckKind::Agent, plugin.name(), plugin.command()).version;
    let Some(argv) = plugin.copy_update(&installed) else { return Ok(None) };
    let session = Session::spawn(SessionSpec {
        program: argv[0].clone(),
        args: argv[1..].to_vec(),
        cwd: process::home_dir(),
        env: plugin.start_env(),
        env_remove: agents.env_remove(),
        size,
        rules: Rules::default(),
        on_output: None,
    })?;
    session.attach(sink);
    Ok(Some(session))
}

/// Agents on this computer that can install another: found, run in a terminal (not chat-only, which speaks ACP),
/// given their first message when started (not pasted in, which would need to watch its screen), and able to ask
/// before each step, as the window tells the user they will. The default writer first.
pub fn helpers(agents: &Registry, preferred: &AgentKind, except: &AgentKind) -> Vec<AgentKind> {
    let mut found: Vec<AgentKind> = agents
        .iter()
        .filter(|p| p.kind() != *except && !p.chat_only() && p.permissions().contains(&Permission::Ask))
        .filter(|p| p.takes_first_message() && p.is_installed())
        .map(|p| p.kind())
        .collect();
    found.sort_by_key(|k| k != preferred);
    found
}

/// Starts `helper` in the terminal with `prompt` (what to install and how it failed), asking before everything it
/// does: the user watches and answers in the same window. Runs in `dir`, an empty folder of Duolo's trusted for it
/// beforehand: started in the home folder, it would first ask the user to trust all of it.
pub fn start_fix(
    agents: &Registry,
    helper: &AgentKind,
    prompt: &str,
    dir: &Path,
    size: Size,
    sink: OutputSink,
) -> Result<Session> {
    let plugin = agents.get(helper)?;
    std::fs::create_dir_all(dir)?;
    // Not trusted when it can't be written down: then it asks, and still starts.
    let _ = plugin.trust(&Home::User.with_vars(plugin.start_env()), dir, dir);
    let launch = plugin.launch(Start {
        role: AgentRole::Writer,
        resume: false,
        session: None,
        hooks: None,
        prompt: Some(prompt),
        instructions: None,
        permission: Permission::Ask,
        args: &[],
        model: None,
    });
    if launch.paste.is_some() {
        return Err(UserError::CommandNotFound { program: plugin.command().into() }.into());
    }
    let session = Session::spawn(SessionSpec {
        program: launch.program,
        args: launch.args,
        cwd: dir.to_path_buf(),
        env: launch.env,
        env_remove: agents.env_remove(),
        size,
        rules: Rules::default(),
        on_output: None,
    })?;
    session.attach(sink);
    Ok(session)
}

/// Runs the command a chat-mode agent offered for signing in (`Engine::chat_login_command`), output to `sink`.
pub fn start_login_command(
    agents: &Registry,
    command: duolo_chat::LoginCommand,
    size: Size,
    sink: OutputSink,
) -> Result<Session> {
    let session = Session::spawn(SessionSpec {
        program: command.program,
        args: command.args,
        cwd: process::home_dir(),
        env: command.env,
        env_remove: agents.env_remove(),
        size,
        rules: Rules::default(),
        on_output: None,
    })?;
    session.attach(sink);
    Ok(session)
}

/// 现在登录了没有：登录时浏览器授权完，有的 CLI（Windows 上的 Codex）不会自己退出，界面靠这个判断已经好了。
/// 插件不知道怎么查、查不出来时为 None。要一小会儿，不要拿着引擎的锁调用。
pub fn signed_in(agents: &Registry, kind: &AgentKind) -> Option<bool> {
    let plugin = agents.get(kind).ok()?;
    if plugin.uses_own_provider(&duolo_agent::Account::default_account()) {
        return Some(true);
    }
    let status = plugin.account_status()?;
    crate::env::signed_in(duolo_core::process::OneShot { env_remove: agents.env_remove(), ..status })
}

/// 运行一行安装脚本的程序和参数。
fn shell(script: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        let args = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script];
        return ("powershell".into(), args.map(String::from).to_vec());
    }
    let fallback = if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/sh" };
    let shell = std::env::var("SHELL").unwrap_or_else(|_| fallback.into());
    (shell, vec!["-lc".into(), script.into()])
}

/// Installs through a real terminal (ConPTY on Windows): the user's npm in their shell, and an install npm refuses
/// for the user's Node, recognized from what the terminal showed.
#[cfg(test)]
#[test]
#[ignore = "runs npm, over the network"]
fn installs_through_a_terminal() {
    use crate::install::{diagnose, plain_text, Cause};
    use std::sync::{Arc, Mutex};
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("prefix");
    let write = |id: &str, install: &str| {
        let plugin = dir.path().join("agents").join(id);
        std::fs::create_dir_all(&plugin).unwrap();
        let toml = format!(
            "schema = 1\nid = \"{id}\"\nname = \"{id}\"\ncommand = \"cowsay\"\n\n[install]\ndefault = {install:?}\n"
        );
        std::fs::write(plugin.join("agent.toml"), toml).unwrap();
    };
    write("mine", &format!("npm install -g --prefix {} cowsay@1.6.0", prefix.display()));
    write("strict", &format!("npm install -g --prefix {} @deepseek-ai/dsh", prefix.display()));
    let (agents, problems) = Registry::load(&duolo_core::Config::default(), &dir.path().join("agents"));
    assert!(problems.is_empty(), "{problems:?}");
    let run = |kind: &str| {
        let printed = Arc::new(Mutex::new(Vec::new()));
        let sink = {
            let printed = Arc::clone(&printed);
            Box::new(move |bytes: &[u8]| printed.lock().unwrap().extend_from_slice(bytes))
        };
        let kind = AgentKind(kind.into());
        let mut session = start_setup(&agents, &kind, SetupStep::Install, None, Size::new(30, 120), sink).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(300);
        let exit = loop {
            if let Some(exit) = session.poll_exit() {
                break exit;
            }
            assert!(std::time::Instant::now() < end, "still running");
            std::thread::sleep(std::time::Duration::from_millis(200));
        };
        let text = plain_text(&printed.lock().unwrap());
        (exit.success, text)
    };
    // The user's npm, in PowerShell on Windows (whose npm.ps1 the execution policy may refuse).
    let (ok, text) = run("mine");
    assert!(ok, "{text}");
    assert!(prefix.exists());
    // Too old a Node for the package: npm says ETARGET, and Duolo knows why.
    let user_node = crate::install::user_node().unwrap();
    if !duolo_core::text::satisfies(&user_node, "^24.22.3 || >=26.13.1") {
        let (ok, text) = run("strict");
        assert!(!ok);
        assert_eq!(diagnose(&text), Some(Cause::NodeTooOld), "{text}");
    }
}

/// The copy dsh-TUI runs from, brought to the installed version: run with `DSH_HOME` at a folder where an older one
/// was launched, and `dsh`, `dsh-tui` and pnpm on the PATH.
#[cfg(test)]
#[test]
#[ignore = "runs dsh, over the network"]
fn updates_the_copy_dsh_tui_runs_from() {
    let (agents, kind) = (Registry::builtin(), AgentKind("dsh".into()));
    let update = || start_copy_update(&agents, &kind, Size::new(30, 120), Box::new(|_| {})).unwrap();
    let mut session = update().expect("the copy is older than the one installed");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let exit = loop {
        if let Some(exit) = session.poll_exit() {
            break exit;
        }
        assert!(std::time::Instant::now() < end, "still running");
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    assert!(exit.success);
    assert!(update().is_none(), "still older");
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// npm updates the installed package only: an older copy the program runs from is updated after it, once.
    #[test]
    fn an_older_copy_is_updated_after_an_install() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let program = |name: &str, script: &str| {
            std::fs::write(at(name), format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(at(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let copy = at("copy.json");
        let put = |version: &str| std::fs::write(&copy, format!("{{\"version\": \"{version}\"}}")).unwrap();
        program("tui", "echo '@x/tui 0.22.2 (launcher)'; echo 'profile: 0.22.1'");
        program("core", &format!("echo \"{{\\\"version\\\": \\\"$2\\\"}}\" > '{}'", copy.display()));
        std::fs::create_dir_all(at("agents/x")).unwrap();
        let text = format!(
            "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = {:?}\n[install]\ndefault = \"npm i -g x\"\n\
             copy = {{ package_json = [\"{{DUOLO_TEST_UNSET}}/no.json\", {:?}], update = [{:?}, \"add\", \"{{version}}\"] }}\n",
            at("tui"),
            copy,
            at("core")
        );
        std::fs::write(at("agents/x/agent.toml"), text).unwrap();
        let (agents, problems) = Registry::load(&duolo_core::Config::default(), &at("agents"));
        assert!(problems.is_empty(), "{problems:?}");
        let update =
            || start_copy_update(&agents, &AgentKind("x".into()), Size::new(10, 40), Box::new(|_| {})).unwrap();
        assert!(update().is_none(), "never launched: no copy yet");
        put("0.23.0");
        assert!(update().is_none(), "a newer copy stays");
        put("0.22.1");
        let mut session = update().expect("older than the one installed");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while session.poll_exit().is_none() {
            assert!(std::time::Instant::now() < end, "still running");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(std::fs::read_to_string(&copy).unwrap().contains("0.22.2"));
        assert!(update().is_none(), "done");
    }

    #[test]
    fn install_runs_in_the_users_shell() {
        let dir = tempfile::tempdir().unwrap();
        let (agents, _) = Registry::load(&duolo_core::Config::default(), dir.path());
        let (program, args) = shell("echo hi");
        assert!(program.ends_with("sh"), "{program}");
        assert_eq!(args, ["-lc", "echo hi"]);
        // 没有这个插件时什么也不运行。
        let size = Size::new(10, 40);
        assert!(
            start_setup(&agents, &AgentKind("gone".into()), SetupStep::Login, None, size, Box::new(|_| {})).is_err()
        );
    }

    /// The helping agent starts in the folder it is given, trusted before it starts.
    #[test]
    fn a_helper_starts_in_a_folder_it_trusts() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("toy.json"), "{}").unwrap();
        let plugin = dir.path().join("agents/helper");
        std::fs::create_dir_all(&plugin).unwrap();
        let toml = format!(
            "schema = 1\nid = \"helper\"\nname = \"Helper\"\ncommand = \"sh\"\n\n[start]\nargs = [\"-c\", \"pwd\"]\n\
             env = {{ TOY_HOME = {:?} }}\n\n[trust]\nformat = \"claude\"\nfile = \".toy.json\"\nenv = \"TOY_HOME\"\n\
             env_file = \"toy.json\"\nscope = \"worktree\"\n",
            config.display().to_string()
        );
        std::fs::write(plugin.join("agent.toml"), toml).unwrap();
        // Only one that can ask before each step is offered as a helper.
        let asker = dir.path().join("agents/asker");
        std::fs::create_dir_all(&asker).unwrap();
        std::fs::write(
            asker.join("agent.toml"),
            "schema = 1\nid = \"asker\"\nname = \"Asker\"\ncommand = \"sh\"\n\n[permissions]\nask = [\"--ask\"]\n",
        )
        .unwrap();
        let (agents, problems) = Registry::load(&duolo_core::Config::default(), &dir.path().join("agents"));
        assert!(problems.is_empty(), "{problems:?}");
        let gone = AgentKind("gone".into());
        let offered = helpers(&agents, &gone, &gone);
        assert!(offered.contains(&AgentKind("asker".into())) && !offered.contains(&AgentKind("helper".into())));
        let help = dir.path().join("duolo/setup-help");
        let printed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = {
            let printed = std::sync::Arc::clone(&printed);
            Box::new(move |bytes: &[u8]| printed.lock().unwrap().extend_from_slice(bytes))
        };
        let mut session =
            start_fix(&agents, &AgentKind("helper".into()), "install toy", &help, Size::new(10, 200), sink).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while session.poll_exit().is_none() {
            assert!(std::time::Instant::now() < end, "still running");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let trusted = std::fs::read_to_string(config.join("toy.json")).unwrap();
        let real = help.canonicalize().unwrap();
        assert!(trusted.contains(&*real.to_string_lossy()), "{trusted}");
        let printed = String::from_utf8_lossy(&printed.lock().unwrap()).to_string();
        assert!(printed.contains("duolo/setup-help"), "runs there: {printed}");
    }
}
