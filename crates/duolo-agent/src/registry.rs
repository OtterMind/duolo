//! 可用的 Agent：内置的、用户装在 `~/.duolo/agents/` 的，以及只在 config.toml 里写了一段的。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use anyhow::{ensure, Context, Result};
use duolo_core::process::OneShot;
use duolo_core::{AgentKind, Config, UserError};

use crate::manifest::Manifest;
use crate::plugin::Plugin;

macro_rules! builtin_logo {
    ($id:literal) => {
        None
    };
    ($id:literal, logo) => {
        Some(include_str!(concat!("../agents/", $id, "/logo.svg")))
    };
    ($id:literal, logo($shared:literal)) => {
        Some(include_str!(concat!("../agents/", $shared, "/logo.svg")))
    };
}

/// A shipped agent: id, package, manifest, icon, logo.
type Shipped = (&'static str, &'static str, &'static str, &'static str, Option<&'static str>);

/// 内置插件。界面按这个顺序列出；起名、整理这样的小事用第一个装了的，所以快的在前面。
macro_rules! builtin {
    ($($id:literal $(+ $logo:ident $(($shared:literal))?)?),* $(,)?) => {
        const BUILTIN: &[Shipped] = &[$((
            $id,
            concat!("duolo.agent-", $id),
            include_str!(concat!("../agents/", $id, "/agent.toml")),
            include_str!(concat!("../agents/", $id, "/icon.svg")),
            builtin_logo!($id $(, $logo $(($shared))?)?),
        )),*];
    };
}
builtin!(
    "claude" + logo,
    "codex",
    "opencode",
    "pi",
    "grok",
    "antigravity" + logo,
    "dsh" + logo,
    "hermes",
    "qwen" + logo,
    "kilo" + logo,
    "goose",
    "copilot",
    "gemini" + logo,
    "kimi",
    "codebuddy" + logo,
    "cline",
    "trae",
    // Basic adapters (docs/agents.md): launch, first message and permissions, without screens or transcripts.
    "cursor-cli",
    "droid",
    "kiro" + logo,
    "qoder" + logo,
    "qoder-cn" + logo("qoder"),
    "auggie",
    "devin" + logo,
    "amp" + logo,
    "aider",
    "crush" + logo,
    "openclaude" + logo,
    "omp" + logo,
    "mimo",
    "minimax" + logo,
    "mistral-vibe" + logo,
    "muse" + logo,
    "zcode",
    "rovo" + logo,
    "command-code",
    "continue-cli",
    "codebuff",
    "freebuff",
    "ante",
    "autohand",
    "prime-agent",
    "reasonix" + logo,
    "jcode",
    "openclaw" + logo
);

/// 复制很便宜，可以带到别的线程用。
#[derive(Debug, Clone, Default)]
pub struct Registry {
    plugins: Vec<Arc<Plugin>>,
    /// Excluded by a package switch, so diagnostics can still report genuinely unknown config entries.
    excluded: Vec<String>,
    /// 内置的终端（用户自己的 shell）。能按 `shell` 找到、启动，但不是 AI，不在 [`Registry::iter`] 里：
    /// 不出现在选 Agent、环境检查、审阅这些地方。
    shell: Option<Arc<Plugin>>,
}

impl Registry {
    /// 内置插件，加上 `dir`（`~/.duolo/agents`）里的（同名的换掉内置的），再套用 `config` 里的修改。
    /// 写错的插件跳过，第二项是要告诉用户的问题。
    ///
    /// 只从用户自己的目录读，不从项目里读：插件能指定要运行的命令，打开别人的仓库不能就运行它的命令。
    pub fn load(config: &Config, dir: &Path) -> (Self, Vec<UserError>) {
        let mut problems = Vec::new();
        let mut found = Self::builtin();
        for path in plugin_dirs(dir) {
            match read(&path) {
                Ok(plugin) => found.put(plugin),
                Err(err) => problems.push(UserError::AgentPluginInvalid {
                    path: path.join("agent.toml").display().to_string(),
                    detail: format!("{err:#}").trim().to_string(),
                }),
            }
        }
        for (id, changes) in &config.agents {
            let base = match found.find(id) {
                Some(plugin) => plugin.as_ref().clone(),
                None => Plugin::new(Manifest::plain(id), None),
            };
            found.put(base.with(changes));
        }
        // 官方安装脚本放命令的目录不一定在 PATH 里（脚本不一定改 shell 配置），也去那里找。
        duolo_core::process::add_search_dirs(found.iter().flat_map(|p| p.bin_dirs()));
        // What a desktop app carries, only when found nowhere else; looked for when asked (the app may come later).
        // Not for a command the user named instead: one missing must not run the app's own (ChatGPT's codex).
        let renamed = |p: &Plugin| config.agents.get(p.id()).is_some_and(|c| c.command.is_some());
        // By command, not by plugin: an agent the user added may run the same one as a built-in agent.
        let mut namesakes: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for plugin in found.iter().filter(|p| !renamed(p)) {
            namesakes.entry(plugin.command()).or_default().extend(plugin.namesakes().iter().cloned());
            if let Some(part) = plugin.part() {
                namesakes.entry(part).or_default();
            }
        }
        for (command, paths) in namesakes {
            duolo_core::process::set_namesakes(command, paths);
        }
        for plugin in found.iter().filter(|p| p.has_app_commands() && !renamed(p)) {
            let owned = plugin.clone();
            let declared = plugin.app_places().to_vec();
            duolo_core::process::set_fallback(plugin.command(), declared, move || owned.app_commands());
        }
        for plugin in found.iter().filter(|p| !p.app_chat_places().is_empty() && !renamed(p)) {
            let owned = plugin.clone();
            let declared = plugin.app_chat_places().to_vec();
            duolo_core::process::set_fallback(plugin.chat_command(), declared, move || owned.app_chat_commands());
        }
        (found, problems)
    }

    /// Adapters compiled from the shipped agent manifests in display order. Read once: they don't change, and the
    /// agents are read again with every change in Settings.
    pub fn builtin() -> Self {
        static BUILT: LazyLock<Registry> = LazyLock::new(|| Registry::compiled(BUILTIN));
        BUILT.clone()
    }

    /// A manifest with a mistake costs only its own agent, in every build: Duolo and the other agents still start.
    /// The test `every_builtin_manifest_is_valid` keeps one from shipping.
    fn compiled(shipped: &[Shipped]) -> Self {
        let mut registry = Self { shell: Some(Arc::new(Plugin::new(Manifest::shell(), None))), ..Self::default() };
        for (id, package, manifest, icon, logo) in shipped {
            match Manifest::parse(manifest) {
                Ok(manifest) => registry.put(
                    Plugin::new(manifest, Some((*icon).to_string()))
                        .with_logo(logo.map(str::to_string))
                        .bundled(package),
                ),
                Err(err) => eprintln!("built-in agent {id} skipped: {err:#}"),
            }
        }
        registry
    }

    fn put(&mut self, plugin: Plugin) {
        let plugin = Arc::new(plugin);
        // config.toml 里的 `[agents.shell]` 改的是内置的终端（例如换一个 shell），它照旧不算 Agent。
        if plugin.id() == AgentKind::SHELL {
            self.shell = Some(plugin);
            return;
        }
        match self.plugins.iter_mut().find(|p| p.id() == plugin.id()) {
            Some(slot) => *slot = plugin,
            None => self.plugins.push(plugin),
        }
    }

    fn find(&self, id: &str) -> Option<&Arc<Plugin>> {
        if id == AgentKind::SHELL {
            return self.shell.as_ref();
        }
        self.plugins.iter().find(|p| p.id() == id)
    }

    /// A snapshot for discovering available commands. Historical lookups use the original registry.
    pub fn selecting(&self, enabled: impl Fn(&Plugin) -> bool) -> Self {
        let mut selected = self.clone();
        selected.plugins.retain(|plugin| {
            if enabled(plugin) {
                true
            } else {
                selected.excluded.push(plugin.id().to_string());
                false
            }
        });
        selected
    }

    pub fn excluded(&self, kind: &AgentKind) -> bool {
        self.excluded.contains(&kind.0)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Plugin> {
        self.plugins.iter().map(Arc::as_ref)
    }

    /// Looks for the agents' commands not looked for yet, which can take seconds: before taking the engine's lock, so
    /// that what is asked of them under it is known (`process::find_known`).
    pub fn look_up_commands(&self) {
        duolo_core::process::look_up(self.iter().flat_map(Plugin::commands));
    }

    /// [`Registry::look_up_commands`] has nothing left to look for.
    pub fn commands_known(&self) -> bool {
        duolo_core::process::all_known(self.iter().flat_map(Plugin::commands))
    }

    pub fn get(&self, kind: &AgentKind) -> Result<&Plugin, UserError> {
        self.find(&kind.0).map(Arc::as_ref).ok_or_else(|| UserError::UnknownAgent { kind: kind.0.clone() })
    }

    /// The same agents, with `kind` installed by `command`.
    pub fn installing_with(&self, kind: &AgentKind, command: String) -> Self {
        let mut agents = self.clone();
        if let Some(plugin) = self.find(&kind.0).map(|p| p.installed_with(command)) {
            agents.put(plugin);
        }
        agents
    }

    /// 界面上显示的名字；插件已经不在了（任务是以前建的）时用它的 id。
    pub fn name(&self, kind: &AgentKind) -> String {
        if kind.is_shell() {
            return duolo_core::t("agent.shell");
        }
        self.find(&kind.0).map_or_else(|| kind.fallback_name(), |p| p.name().to_string())
    }

    /// 启动任何 Agent 时都不传下去的环境变量。
    pub fn env_remove(&self) -> Vec<String> {
        self.iter().flat_map(|p| p.env_remove().iter().cloned()).collect()
    }

    /// The command for small jobs, and whose it is: the first agent installed that isn't known to be too old for it.
    /// Not tied to who writes: it should be quick, and the built-in ones are in that order.
    pub fn quick(&self) -> Option<(&Plugin, OneShot)> {
        let (plugin, command) = self.iter().filter(|p| p.is_installed()).find_map(|p| Some((p, p.quick()?)))?;
        Some((plugin, self.clean(command)))
    }

    /// 去掉不该传给 Agent 的环境变量。
    pub fn clean(&self, mut command: OneShot) -> OneShot {
        command.env_remove = self.env_remove();
        command
    }
}

/// `dir` 里有 `agent.toml` 的文件夹，按名字排序。
fn plugin_dirs(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("agent.toml").is_file())
        .collect();
    dirs.sort();
    dirs
}

fn read(dir: &Path) -> Result<Plugin> {
    let text = std::fs::read_to_string(dir.join("agent.toml")).context("cannot read agent.toml")?;
    let manifest = Manifest::parse(&text)?;
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    ensure!(manifest.id == name, "id is {:?} but the folder is {name:?}", manifest.id);
    Ok(Plugin::new(manifest, std::fs::read_to_string(dir.join("icon.svg")).ok())
        .with_logo(std::fs::read_to_string(dir.join("logo.svg")).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_command_the_user_named_never_falls_back_to_the_apps_own() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app-cli");
        std::fs::write(&app, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o755)).unwrap();
        let plugins = dir.path().join("agents");
        std::fs::create_dir_all(plugins.join("toyapp")).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"toyapp\"\nname = \"Toy\"\ncommand = \"duolo-test-toyapp\"\n\
             [install]\ndefault = \"npm i -g toy@1 toy-tui\"\nbundled = [{0:?}]\n\
             matching = {{ package = \"toy\", with = \"toy-tui\" }}\n\
             [chat]\nprotocol = \"acp\"\ncommand = \"duolo-test-toyapp-chat\"\nalone = true\nbundled = [{0:?}]\n",
            app.display().to_string()
        );
        std::fs::write(plugins.join("toyapp/agent.toml"), manifest).unwrap();
        // Nor does its program for chat mode, which nothing gave a place yet.
        let renamed = config("[agents.toyapp]\ncommand = \"duolo-test-toyapp-renamed\"\n");
        Registry::load(&renamed, &plugins);
        assert_eq!(duolo_core::process::find("duolo-test-toyapp-renamed"), None);
        assert_eq!(duolo_core::process::find("duolo-test-toyapp-chat"), None);
        let (agents, _) = Registry::load(&Config::default(), &plugins);
        assert_eq!(duolo_core::process::find("duolo-test-toyapp"), Some(app.clone()));
        assert_eq!(duolo_core::process::find("duolo-test-toyapp-chat"), Some(app.clone()));
        assert!(agents.find("toyapp").unwrap().matching().is_some());
        // The versions in an install command of the user's own stay.
        let own = config("[agents.toyapp]\ninstall = \"npm i -g toy@0.9 toy-tui@0.9\"\n");
        assert!(Registry::load(&own, &plugins).0.find("toyapp").unwrap().matching().is_none());
    }

    fn install(dir: &Path, name: &str, manifest: &str) {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("agent.toml"), manifest).unwrap();
    }

    fn ids(registry: &Registry) -> Vec<&str> {
        registry.iter().map(Plugin::id).collect()
    }

    #[test]
    fn codex_checks_mcp_with_the_run_settings() {
        let registry = Registry::builtin();
        let codex = registry.get(&AgentKind("codex".into())).unwrap();
        for run in [codex.review(), codex.quick(), codex.self_review()] {
            let gate = run.unwrap().mcp_servers.unwrap();
            assert_eq!(gate.list, ["mcp", "list", "--json"]);
            assert_eq!(gate.config_flags, ["-c", "--disable"]);
            assert_eq!(gate.disable, ["-c", "mcp_servers.{feature}.enabled=false"]);
            assert_eq!(gate.missing_transport, "invalid transport in `mcp_servers.{feature}`");
            assert_eq!(gate.fallback, ["-c", r#"mcp_servers.{feature}.command="false""#]);
        }
    }

    /// On a computer with the Codex (or ChatGPT) desktop app: the Codex CLI inside it is found, a Store app's too.
    #[test]
    #[ignore = "needs the Codex desktop app installed"]
    fn finds_codex_inside_its_desktop_app() {
        let registry = Registry::builtin();
        let codex = registry.get(&AgentKind("codex".into())).unwrap();
        let found: Vec<_> = codex.app_commands().into_iter().filter(|p| p.is_file()).collect();
        assert!(!found.is_empty(), "{:?}", codex.app_commands());
        println!("found {found:?}");
    }

    /// Queued messages go mid-turn only to agents checked to keep them; any other one waits for its turn to end.
    #[test]
    fn only_checked_agents_take_messages_while_working() {
        let taking: Vec<&str> = super::BUILTIN
            .iter()
            .filter(|(_, _, text, _, _)| super::Manifest::parse(text).unwrap().keys.takes_messages_while_working)
            .map(|(id, ..)| *id)
            .collect();
        assert_eq!(taking, ["claude", "codex", "trae"]);
    }

    #[test]
    fn builtins_declare_an_install_command() {
        for (id, _, text, _, _) in super::BUILTIN {
            let install = super::Manifest::parse(text).unwrap().install;
            assert!(!install.default.is_empty(), "{id} has no default install command");
        }
    }

    /// Built-in plugins in the order they are registered.
    fn builtin() -> Vec<&'static str> {
        super::BUILTIN.iter().map(|b| b.0).collect()
    }

    const TOY: &str = "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"toy\"\n";

    /// 内置的终端能按 `shell` 找到、启动，但不算 Agent；config.toml 能换它的命令。
    #[cfg(unix)]
    #[test]
    fn the_shell_is_found_but_not_listed() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = Registry::load(&Config::default(), &dir.path().join("none"));
        assert!(!ids(&registry).contains(&"shell"));
        let shell = registry.get(&AgentKind::shell()).unwrap();
        let start = |prompt| crate::Start {
            role: duolo_core::AgentRole::Writer,
            resume: false,
            session: None,
            hooks: None,
            prompt,
            instructions: None,
            instructions_by_file: None,
            permission: duolo_core::Permission::Own,
            args: &[],
            model: None,
        };
        // 总是一个能打字的 shell，命令等它准备好再打进去。
        let launch = shell.launch(start(Some("pnpm dev")));
        assert_eq!(
            (launch.args.as_slice(), launch.paste.as_deref()),
            (["-l".to_string()].as_slice(), Some("pnpm dev"))
        );
        assert_eq!(shell.launch(start(None)).args, ["-l"]);

        let (registry, _) =
            Registry::load(&config("[agents.shell]\ncommand = \"/bin/bash\"\n"), &dir.path().join("none"));
        assert!(!ids(&registry).contains(&"shell"));
        assert_eq!(registry.get(&AgentKind::shell()).unwrap().command(), "/bin/bash");
    }

    #[test]
    fn builtin_plugins_come_first() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, problems) = Registry::load(&Config::default(), &dir.path().join("none"));
        assert_eq!(ids(&registry)[..2], ["claude", "codex"], "the fast ones first");
        assert_eq!(ids(&registry), builtin());
        assert!(problems.is_empty());
    }

    /// Claude takes Duolo's MCP bridge as JSON, Codex as config overrides; both name the plugin's server.
    #[test]
    fn tools_reach_claude_and_codex_as_mcp_servers() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = Registry::load(&Config::default(), &dir.path().join("none"));
        let exe = std::path::Path::new("/Apps/Duo \"lo\"/duolo");
        let claude = registry.get(&AgentKind("claude".into())).unwrap().mcp_server_args(exe, "acme_x", "acme.x", None);
        assert_eq!(claude[0], "--mcp-config");
        let config: serde_json::Value = serde_json::from_str(&claude[1]).unwrap();
        let server = &config["mcpServers"]["acme_x"];
        assert_eq!(server["command"], "/Apps/Duo \"lo\"/duolo");
        assert_eq!(server["args"], serde_json::json!(["__cli", "tool", "mcp", "acme.x"]));
        let codex = registry.get(&AgentKind("codex".into())).unwrap().mcp_server_args(exe, "acme_x", "acme.x", None);
        assert!(codex.contains(&r#"mcp_servers.acme_x.args=["__cli","tool","mcp","acme.x"]"#.to_string()), "{codex:?}");
    }

    #[test]
    fn http_servers_reference_the_token_in_the_environment() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "toy", &format!("{TOY}[start]\nmcp_server_args = ['stdio', '{{name}}']\n"));
        let (registry, _) = Registry::load(&Config::default(), dir.path());
        let args = |id: &str| {
            registry.get(&AgentKind(id.into())).unwrap().mcp_server_args(
                dir.path(),
                "acme_x",
                "acme.x",
                Some("http://127.0.0.1:1234/mcp/acme.x"),
            )
        };
        let claude = args("claude");
        let config: serde_json::Value = serde_json::from_str(&claude[1]).unwrap();
        assert_eq!(
            config["mcpServers"]["acme_x"],
            serde_json::json!({
                "type":"http", "url":"http://127.0.0.1:1234/mcp/acme.x",
                "headers":{"Authorization":"Bearer ${DUOLO_TOOLS_SESSION}"}
            })
        );
        assert_eq!(
            args("codex"),
            [
                "-c",
                r#"mcp_servers.acme_x.url="http://127.0.0.1:1234/mcp/acme.x""#,
                "-c",
                r#"mcp_servers.acme_x.bearer_token_env_var="DUOLO_TOOLS_SESSION""#
            ]
        );
        assert_eq!(args("toy"), ["stdio", "acme_x"]);
    }

    #[test]
    fn user_plugins_and_config_are_added() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "toy", TOY);
        std::fs::create_dir(dir.path().join("not-a-plugin")).unwrap();
        let config = config("[agents.zed-ai]\ncommand = \"zed-ai\"\n[agents.toy]\nargs = [\"--dark\"]\n");
        let (registry, problems) = Registry::load(&config, dir.path());
        assert_eq!(ids(&registry), [builtin(), vec!["toy", "zed-ai"]].concat());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(registry.name(&AgentKind("zed-ai".into())), "Zed-ai");
        assert_eq!(registry.name(&AgentKind("removed-one".into())), "Removed-one");
        assert!(matches!(registry.get(&AgentKind("nope".into())), Err(UserError::UnknownAgent { .. })));
    }

    #[test]
    fn only_overrides_of_the_bundled_manifest_share_its_switch() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = config("[agents.codex]\ncommand = 'custom-codex'\n[agents.mine]\ncommand = 'my-agent'");
        let kind = AgentKind("codex".into());
        let (registry, _) = Registry::load(&cfg, dir.path());
        let bundled = registry.get(&kind).unwrap();
        assert_eq!(bundled.package(), Some("duolo.agent-codex"));
        assert_eq!(bundled.command(), "custom-codex");
        let selected = registry.selecting(|p| p.package() != bundled.package());
        assert!(selected.get(&kind).is_err() && selected.excluded(&kind));
        assert!(selected.get(&AgentKind("mine".into())).unwrap().package().is_none());

        install(dir.path(), "codex", "schema = 1\nid = 'codex'\nname = 'Local Codex'\ncommand = 'codex'");
        let (local, _) = Registry::load(&cfg, dir.path());
        let replacement = local.get(&kind).unwrap();
        assert_eq!(replacement.package(), None);
        assert_eq!(replacement.command(), "custom-codex");
        assert_eq!(replacement.name(), "Local Codex");
    }

    #[test]
    fn every_builtin_manifest_is_valid() {
        for (id, _, manifest, ..) in BUILTIN {
            let parsed = Manifest::parse(manifest).unwrap_or_else(|err| panic!("{id}: {err:#}"));
            assert_eq!(parsed.id, *id);
        }
    }

    /// Removing an account keeps its folder and deletes the sign-in, which only the declaration tells.
    #[test]
    fn every_builtin_with_several_accounts_says_where_their_sign_in_is() {
        for (id, _, manifest, ..) in BUILTIN {
            let Some(account) = Manifest::parse(manifest).unwrap().account.filter(|a| a.home_env.is_some()) else {
                continue;
            };
            assert!(!account.sign_in.is_empty() || !account.logout_args.is_empty(), "{id}");
            if let Some(login) = account.login_file {
                assert!(account.sign_in.contains(&login.file), "{id}: {} says it is signed in", login.file);
            }
        }
    }

    #[test]
    fn a_broken_builtin_costs_only_itself() {
        let mut shipped = BUILTIN[..3].to_vec();
        shipped[1].2 = "schema = 1\nid = ";
        let registry = Registry::compiled(&shipped);
        assert_eq!(ids(&registry), [BUILTIN[0].0, BUILTIN[2].0]);
        assert!(registry.get(&AgentKind::shell()).is_ok());
    }

    #[test]
    fn whichever_builtin_is_broken_all_others_stay() {
        for broken in 0..BUILTIN.len() {
            let mut shipped = BUILTIN.to_vec();
            shipped[broken].2 = "schema = 1\nid = ";
            let others: Vec<&str> = BUILTIN.iter().map(|b| b.0).filter(|id| *id != BUILTIN[broken].0).collect();
            assert_eq!(ids(&Registry::compiled(&shipped)), others, "with {} broken", BUILTIN[broken].0);
        }
    }

    /// An agent of the user's own with a built-in one's command leaves what that command is mistaken for as it is.
    #[test]
    fn agents_sharing_a_command_share_its_namesakes() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "toy", &TOY.replace("command = \"toy\"", "command = \"goose\""));
        let (registry, problems) = Registry::load(&Config::default(), dir.path());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(registry.get(&AgentKind("toy".into())).unwrap().command(), "goose");
        let other = Path::new("/opt/homebrew/Cellar/goose/3.0/bin/goose");
        assert!(duolo_core::process::is_namesake("goose", other));
    }

    #[test]
    fn broken_plugins_are_skipped_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "toy", TOY);
        install(dir.path(), "broken", "schema = 1\nid = ");
        install(dir.path(), "other-name", TOY);
        let (registry, problems) = Registry::load(&Config::default(), dir.path());
        assert_eq!(ids(&registry), [builtin(), vec!["toy"]].concat());
        assert_eq!(problems.len(), 2);
        assert!(problems.iter().all(|p| p.code() == "agentPluginInvalid"), "{problems:?}");
    }

    #[test]
    fn user_plugin_can_replace_a_builtin_one() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "codex", "schema = 1\nid = \"codex\"\nname = \"My Codex\"\ncommand = \"my-codex\"\n");
        let (registry, _) = Registry::load(&Config::default(), dir.path());
        assert_eq!(ids(&registry), builtin(), "换掉内置的，不是多一个");
        assert_eq!(registry.name(&AgentKind("codex".into())), "My Codex");
    }

    #[test]
    fn user_plugin_loads_optional_logo_svg() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "toy", TOY);
        let logo = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6\" fill=\"#2bd17e\"/></svg>";
        std::fs::write(dir.path().join("toy/logo.svg"), logo).unwrap();
        let (registry, problems) = Registry::load(&Config::default(), dir.path());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(registry.get(&AgentKind("toy".into())).unwrap().logo(), Some(logo));
    }

    #[test]
    fn small_jobs_use_an_installed_agent() {
        let dir = tempfile::tempdir().unwrap();
        // `sh` 一定装了，其他两个换成不存在的命令。
        let config = config(
            "[agents.claude]\ncommand = \"duolo-no-such-command\"\n[agents.codex]\ncommand = \"sh\"\n\
             [agents.plain]\ncommand = \"sh\"\n",
        );
        let (registry, _) = Registry::load(&config, dir.path());
        let (_, quick) = registry.quick().unwrap();
        assert_eq!(quick.argv[0], "sh", "没装的、做不了小事的都跳过");
        assert!(quick.env_remove.iter().any(|v| v == "CLAUDECODE"));
    }
}
