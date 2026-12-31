//! 插件的声明 `agent.toml`。

use std::path::{Component, Path};

use anyhow::{anyhow, bail, ensure, Result};
use serde::Deserialize;

use crate::transcript;

/// 这个版本认识的声明格式。
pub const SCHEMA: u32 = 1;

/// `resume_session_args` 里换成会话编号的占位符。
pub(crate) const SESSION: &str = "{session}";
/// `hooks.args` 里换成设置文件路径的占位符。
pub(crate) const SETTINGS: &str = "{settings}";
/// `instructions_args` 里换成给 Agent 的补充说明。
pub(crate) const INSTRUCTIONS: &str = "{instructions}";
/// Like [`INSTRUCTIONS`], quoted as a JSON string (also a TOML basic string), for an option that takes a value of
/// its own syntax (Codex's `-c key=value`).
pub(crate) const INSTRUCTIONS_JSON: &str = "{instructions_json}";
/// In `instructions_by_file`: the path of the file with the instructions.
pub(crate) const FILE: &str = "{file}";
/// Replaced by the model's id in `models.args`.
pub(crate) const MODEL: &str = "{model}";
/// Replaced by the chosen reasoning level in `models.effort_args`.
pub(crate) const EFFORT: &str = "{effort}";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// 声明格式的版本。
    pub schema: u32,
    /// 唯一的名字，保存在任务里，也是 config.toml 里 `[agents.<id>]` 的名字。
    pub id: String,
    /// 界面上显示的名字。
    pub name: String,
    /// 可执行文件，例如 `claude`。
    pub command: String,
    /// 图标的颜色；没有时跟随文字颜色。
    #[serde(default)]
    pub icon_color: Option<String>,
    /// 最低能用的版本（`--version` 打印的）。更旧的不能选，环境检查里提示升级；读不出版本时照样用。
    #[serde(default)]
    pub minimum_version: Option<String>,
    #[serde(default)]
    pub install: Install,
    #[serde(default)]
    pub start: StartSpec,
    /// 在终端里启动时，每种权限加的参数（见 `duolo_core::Permission`）。
    #[serde(default)]
    pub permissions: PermissionsSpec,
    /// Background reviews: run read-only in a copy of the worktree, the conclusion read from stdout. Without it the
    /// agent reviews in a hidden terminal, with its own tools; a chat-only one can't review.
    #[serde(default)]
    pub review: Option<HeadlessSpec>,
    /// 起分支名、整理口述这样的小事：快、便宜，不读写文件。
    #[serde(default)]
    pub quick: Option<HeadlessSpec>,
    #[serde(default)]
    pub screen: Screen,
    #[serde(default)]
    pub keys: Keys,
    #[serde(default)]
    pub transcript: Option<TranscriptSpec>,
    /// A history index separate from live transcript monitoring.
    #[serde(default)]
    pub history: Option<HistorySpec>,
    #[serde(default)]
    pub trust: Option<TrustSpec>,
    #[serde(default)]
    pub hooks: Option<HooksSpec>,
    /// What it downloads for itself the first time it starts.
    #[serde(default)]
    pub first_start: Option<FirstStart>,
    /// Its questions to the user as a form, answered by keys in its terminal (see the `ask` module).
    #[serde(default)]
    pub ask: Option<AskSpec>,
    #[serde(default)]
    pub session_list: Option<SessionListSpec>,
    #[serde(default)]
    pub env: EnvSpec,
    /// 聊天模式：通过结构化协议对话，界面由 Duolo 画。没有时只能在终端里用。
    #[serde(default)]
    pub chat: Option<ChatSpec>,
    /// 账号：查有没有登录、怎么登录，以及用同一个账号的桌面客户端。
    #[serde(default)]
    pub account: Option<AccountSpec>,
    /// Picking the model a task runs on (docs/design/task-models.md). None: it can't be picked in the terminal.
    #[serde(default)]
    pub models: Option<ModelsSpec>,
    /// Written by Settings → Agents (or its ACP Registry list), so it can be removed there.
    #[serde(default)]
    pub added_in_settings: bool,
}

/// 账号。装了用同一个账号的桌面客户端、却没装这个 CLI 时，界面提示可以一键装上，用同一个账号登录。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AccountSpec {
    /// 查有没有登录的参数：已登录时退出码为 0。没写时不查。
    pub status_args: Vec<String>,
    /// The first version with that check. An older one isn't asked: it may take the arguments for a prompt and run it
    /// on the user's quota (Claude Code before 2.1.41).
    pub status_since: Option<String>,
    /// Arguments that sign in. Run in a terminal: it opens the browser, and some want a code pasted back.
    pub login_args: Vec<String>,
    /// Arguments that sign out, on its own, nothing asked. Run as an account being removed, for a sign-in that is (or
    /// may be) in the system's credential store, where `sign_in` doesn't reach. Only when it leaves the sign-ins of the
    /// other accounts alone.
    pub logout_args: Vec<String>,
    /// The first version with `status_args`, `login_args` and `logout_args`: an older one, or one whose version is
    /// unknown, is not run with them (it could take them as a prompt).
    pub login_since: Option<String>,
    /// It signs in only from its own interface: the command the user types there (`/login`). Used without
    /// `login_args`: the sign-in window starts the agent and says what to type.
    pub login_command: Option<String>,
    /// 用同一个账号的桌面客户端。
    pub apps: Vec<AppSpec>,
    /// 多个账号：选账号的环境变量，指向账号的文件夹（例如 `CLAUDE_CONFIG_DIR`）。没写时只有默认账号。
    pub home_env: Option<String>,
    /// The folder it uses without `home_env` (`~` is the home folder): the default account's.
    pub home: Option<String>,
    /// Arguments that go right after the command, before any subcommand, on every run as another account than the
    /// default (`{home}`: the account's folder), for an agent that takes its folder as an option.
    pub home_args: Vec<String>,
    /// Variables set besides `home_env` on every run as another account than the default (one that keeps the sign-in
    /// in the folder instead of the system's credential store, say). `{home}` is the account's folder, `{default}` the
    /// default account's.
    pub home_vars: std::collections::BTreeMap<String, String>,
    /// Like `home_vars`, the ones that point it at the default account's conversations, so they go on after switching.
    /// One the user has set to a full path already is left alone. Not set from `own_sessions_since` on.
    pub shared_vars: std::collections::BTreeMap<String, String>,
    /// Like `home_vars`, set only from `own_sessions_since` on.
    pub own_vars: std::collections::BTreeMap<String, String>,
    /// From this version on (`0.0.0`: every one) an account can't go on with another's conversations: a task that
    /// changes accounts goes on in a new session, given a handoff. An unknown version counts as this new.
    pub own_sessions_since: Option<String>,
    /// Its folder can't be moved on Windows: only the default account there.
    pub not_windows: bool,
    /// Without `status_args`: the file in the account's folder that says whether it is signed in.
    pub login_file: Option<LoginFileSpec>,
    /// Linked from a new account's folder to the default one (conversations and so on, `/` for one deeper): after
    /// switching accounts, earlier conversations are still there to go on with.
    pub share: Vec<String>,
    /// Files a shared config names by a path relative to its folder: linked as well, or the agent looks for them in the
    /// account's folder and doesn't start.
    pub share_named: Option<ShareNamedSpec>,
    /// The files, or folders, in it that hold a sign-in and nothing the user would miss: removing the account deletes
    /// them. Everything else in the folder is kept (`removed-accounts/`), so one missing here leaves a sign-in behind,
    /// never loses data. An agent with several accounts declares this, `logout_args` or both.
    pub sign_in: Vec<String>,
    /// 别的软件里登录好的账号文件夹，路径里可以有一段 `*`（每个账号一个）。`name` 是软件名。
    pub import: Vec<AppSpec>,
    /// The kinds of error it reports (hooks, chat protocol) when the account ran out of usage: it can go on with
    /// another account.
    pub limit_errors: Vec<String>,
    /// Its failed turns don't say whether usage ran out ([`crate::HookEvent::TurnFailed`]): after one the account's
    /// usage is read, and only a window at its limit counts as run out.
    pub checks_usage: bool,
    /// The kinds of error it reports when the account's sign-in expired or was refused: it can go on with another
    /// account too, but waiting doesn't bring this one back.
    pub sign_in_errors: Vec<String>,
    /// Usage source id resolved against enabled providers. Missing sources leave the account usable.
    pub usage: Option<String>,
    /// What the user can save in Settings for reading the usage (an API key, a browser cookie), when the sign-in itself
    /// can't be read or says nothing of it. Never given to the agent.
    pub usage_keys: Vec<UsageKeySpec>,
    /// Its usage-limit resets are used from its own interface: the command that asks which one, sent as the first
    /// message of a session opened for it. For a provider Duolo can't ask itself ([`crate::UsageSource::reset`]).
    pub reset_command: Option<String>,
    /// The provider's own page for using them, for an account or version the command says no to.
    pub reset_page: Option<String>,
    /// A model provider of the user's own set in its config (an API key from an environment variable): then it
    /// needs no sign-in, and the sign-in check, which knows only its own accounts, is not asked.
    pub own_provider: Option<OwnProviderSpec>,
    /// How the user gives it a key of their own instead of the account's sign-in: `sign_in_errors` are then about that
    /// key, which every account shares, and nothing is switched.
    pub own_key: Option<OwnKeySpec>,
}

/// One value the user can save for an account's usage source, which reads it as the variable `env`
/// ([`crate::UsageLocation::env_var`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageKeySpec {
    pub env: String,
    pub kind: UsageKeyKind,
}

/// What it is, for its label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageKeyKind {
    ApiKey,
    Cookie,
    Group,
    Workspace,
    /// Which of the provider's sites the account is on: `global` or `china`.
    Region,
}

impl UsageKeyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "apiKey",
            Self::Cookie => "cookie",
            Self::Group => "group",
            Self::Workspace => "workspace",
            Self::Region => "region",
        }
    }
}

/// The JSON (or `.toml`) file an agent keeps its sign-in in. Only whether it holds one is read, and who it is: no token.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoginFileSpec {
    /// In the account's folder. Signed in when it is there and not empty (`{}`); a folder, when it has a file in it.
    pub file: String,
    /// Signed in only when this top-level key is there too, for a file that holds more than the sign-in.
    pub key: Option<String>,
    /// It can be signed in other ways too, which the file says nothing of (an API key): without it that is unknown.
    pub optional: bool,
    /// The first version that keeps its sign-in elsewhere: from then on the file says nothing.
    pub until: Option<String>,
    /// The file that says who is signed in (`file` when not given) and where in it (a JSON pointer).
    pub name_file: Option<String>,
    pub name: Option<String>,
}

/// See [`StartSpec::instructions_by_file`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InstructionsByFile {
    pub args: Vec<String>,
    /// The first version seen to read the file.
    pub since: String,
}

/// The strings at `keys` in the TOML `file` in the account's folder are paths of files. A key in a table is written with
/// dots, `*` for a table of any name: `agents.*.config_file`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShareNamedSpec {
    pub file: String,
    pub keys: Vec<String>,
}

/// Where the config names the model provider: a top-level `key` of the TOML `file` in the account's folder. A
/// value not in `builtin` is a provider of the user's own.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OwnProviderSpec {
    pub file: String,
    pub key: String,
    pub builtin: Vec<String>,
}

/// Where a key of the user's own comes from: one of `vars`, in the agent's environment or in the `env` object of the JSON
/// file `settings` in the account's folder, or that file's top-level `setting` (a command that prints the key). The same
/// in `folder_settings`, files it reads in the folder it runs in. `declined`: the user may have told it not to use one.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OwnKeySpec {
    pub vars: Vec<String>,
    pub settings: Option<String>,
    pub setting: Option<String>,
    pub folder_settings: Vec<String>,
    pub declined: Option<DeclinedKeySpec>,
}

/// In the terminal it asks once whether to use the key in `var`, and keeps the ends of those the user declined in the
/// JSON `file`, in the list at `list` (a JSON pointer). `file` is in the account's folder (`home_env`), or in the user's
/// home without one.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclinedKeySpec {
    pub var: String,
    pub file: String,
    pub list: String,
}

/// 一个桌面客户端：名字和各系统上可能装在哪里。路径里 `~` 是家目录，`{变量名}` 换成环境变量。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppSpec {
    pub name: String,
    pub macos: Vec<String>,
    pub windows: Vec<String>,
    pub linux: Vec<String>,
    /// With `[account].import`: the app's setting that names the account it uses now (the `*` of its folder), for
    /// moving over from that app.
    pub chosen: Option<String>,
}

impl AppSpec {
    /// 当前系统上可能的位置。
    pub fn paths(&self) -> &[String] {
        if cfg!(target_os = "macos") {
            &self.macos
        } else if cfg!(windows) {
            &self.windows
        } else {
            &self.linux
        }
    }
}

/// 没安装时提示用户运行的命令，各系统不同时分开写。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Install {
    pub default: String,
    pub macos: Option<String>,
    pub windows: Option<String>,
    pub linux: Option<String>,
    /// 官方安装脚本把命令放在哪些目录（`~` 是家目录）。脚本不一定把它们加进 shell 的 PATH，Duolo 自己也去找。
    pub bin_dirs: Vec<String>,
    /// The command inside desktop apps that carry it (full paths), used only when the user installed none of their
    /// own: found there, it needs no install. `{package:<family>}` is where that Microsoft Store app is installed.
    pub bundled: Vec<String>,
    /// Other programs that go by the command's name: parts of the paths they live at (`/` between folders, any case).
    /// One found there, linked to there or only starting a file there is passed over (an editor's launcher from
    /// before the agent took the name).
    pub namesakes: Vec<String>,
    /// How it is asked for its version, when not by `--version` alone: one that keeps newer copies of itself says the
    /// newest one's, not that of the one Duolo starts (Copilot without `--no-auto-update`).
    pub version_args: Vec<String>,
    /// 太旧时一键升级的参数（例如 `update`）：它自己的升级会照原来的安装方式（npm、Homebrew、安装脚本）来，
    /// 不会再装一份。没写时只能复制安装命令手动升级。
    pub update_args: Vec<String>,
    /// 从哪个版本起才有 `update_args`；更旧的只能手动升级。
    pub update_since: Option<String>,
    /// Updated by running the install command again, when its own updater needs what users may not have (dsh-TUI's
    /// needs pnpm) or can't repair what the install can. Takes the place of `update_args`.
    pub update_reinstalls: bool,
    /// 在 npm 上发布的包名，用来查最新版本（设置的"关于"里显示有没有新版本）。没写时不查。
    pub npm: Option<String>,
    /// A command of the same product that isn't enough for Duolo: when only it is found, the user hears what is
    /// missing rather than that nothing is installed.
    pub part: Option<String>,
    /// Two npm packages of the install command that are released apart: which version of one the other supports.
    pub matching: Option<MatchingSpec>,
    /// The program runs from a copy of its package that the install command doesn't reach.
    pub copy: Option<CopySpec>,
    /// Other commands it can't run without, which npm has too.
    pub needs: Vec<NeedSpec>,
}

/// A command of another product that the agent runs itself. One-click install and update put `package` into the `npm
/// install -g` when the user has no such command. One they have is left alone: npm wouldn't replace what Homebrew or
/// corepack put there, and the whole install would fail.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedSpec {
    pub command: String,
    /// As npm installs it, `name@tag`.
    pub package: String,
    /// The oldest version that does: with an older one the user is told, before anything is installed.
    #[serde(default)]
    pub minimum_version: Option<String>,
}

/// A copy of the npm package kept apart from the installed one, which is what runs: after a one-click install or
/// update, an older copy is brought to the installed version. There is none before the first launch, which makes it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopySpec {
    /// Where the copy's `package.json` is: the first path whose variables are set (`{VAR}`, `~`).
    pub package_json: Vec<String>,
    /// What updates it; `{version}` is the installed version.
    pub update: Vec<String>,
}

/// Before a one-click install or update, `package` in the install command gets the newest version that `with` (at its
/// own newest) declares support for in its `peerDependencies`, up to `package`'s `latest`. The version written in the
/// command is for when npm can't be asked, and for copying.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchingSpec {
    pub package: String,
    pub with: String,
    /// The entry of `peerDependencies` that tells, when it isn't `package` itself: one released in step with it.
    #[serde(default)]
    pub peer: Option<String>,
}

impl Install {
    /// Copy and one-click install must offer the same command on this platform.
    pub fn runnable(&self) -> Option<&str> {
        let command = self.command();
        (!command.is_empty()).then_some(command)
    }

    pub fn command(&self) -> &str {
        if cfg!(windows) {
            return self.windows_command();
        }
        let own = if cfg!(target_os = "macos") { &self.macos } else { &self.linux };
        own.as_deref().unwrap_or(&self.default)
    }

    fn windows_command(&self) -> &str {
        if let Some(command) = &self.windows {
            return command;
        }
        // Universal defaults such as npm work in PowerShell. Homebrew and POSIX installers do not.
        let mut stages = self.default.split('|').map(|s| s.split_whitespace().next());
        if stages.next() == Some(Some("brew")) || stages.any(|s| matches!(s, Some("sh" | "bash"))) {
            return "";
        }
        &self.default
    }
}

/// 第一句话怎么交给它。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptVia {
    /// 最后一个参数。
    #[default]
    Argument,
    /// `prompt_flag` 后面，例如 `--prompt=<第一句话>`。
    Flag,
    /// 等它准备好之后粘贴进输入框。
    Paste,
}

/// 在终端里启动。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StartSpec {
    /// 每次启动都带上的参数。config.toml 里的 `args` 会换掉它们。
    pub args: Vec<String>,
    /// 每次启动都带上、config.toml 换不掉的参数：关掉启动时的升级提示这类，换掉了会出问题的。
    pub always_args: Vec<String>,
    pub prompt: PromptVia,
    /// `prompt = "flag"` 时的参数，和第一句话拼成一个参数。
    pub prompt_flag: String,
    /// 放在第一句话前面的参数（一般是 `--`），这样它以 `-` 开头也不会被当成选项。
    pub separator: Option<String>,
    /// How an image sent with a message is named in the text typed into the terminal, `{path}` being its file.
    /// Unset: the path itself, which agents that take pasted or dropped image files attach.
    pub image_ref: Option<String>,
    /// 恢复这个目录里上一次会话的参数。
    pub resume_args: Vec<String>,
    /// Arguments to resume a specific session by id, replacing `{session}` with the recorded id.
    /// Falls back to `resume_args` when omitted or when no session id is known yet.
    pub resume_session_args: Vec<String>,
    /// Whether `resume_session_args` silently creates a new session when the id is missing.
    /// Imported sessions check that the original record still exists before starting such an agent.
    pub resume_creates_session: bool,
    /// 新开会话时指定会话编号的参数，`{session}` 换成 Duolo 生成的 UUID。写了就不用从会话记录里认编号。
    pub session_id_args: Vec<String>,
    /// Added when started as a reviewer, e.g. a read-only sandbox.
    pub review_args: Vec<String>,
    /// The first version whose terminal no longer takes `review_args` (OpenCode 2.0 dropped `--agent` from its TUI):
    /// from it on, it isn't offered as a reviewer in the terminal. Also while the version isn't known yet.
    pub review_until: Option<String>,
    /// Environment variables set when started as a reviewer, for agents whose read-only mode is set that way.
    pub review_env: std::collections::BTreeMap<String, String>,
    /// Options that give a writing agent Duolo's instructions, added to its system prompt rather than replacing it:
    /// `{instructions}` is the text, `{instructions_json}` the same text quoted as a JSON string. Passed at every
    /// start, resuming too. Left empty for an agent without such options, which then gets them another way.
    pub instructions_args: Vec<String>,
    /// The same with the instructions in a file of Duolo's, `{file}` being its path: what starts the agent then has
    /// nothing to trip over (see [`duolo_core::process::runs_through_cmd`]), nor does the text count for the length
    /// of the command line. Used instead of `instructions_args` by a version known to be `instructions_by_file.since`
    /// or later; `instructions_args` stay for the others.
    pub instructions_by_file: Option<InstructionsByFile>,
    /// An instructions file the agent reads from its working directory on its own (e.g. `AGENTS.md`, or a path
    /// under it like `.kimi-code/AGENTS.md`). Where `instructions_args` can't carry them and the folder is Duolo's
    /// own (Duolo Bot's), Duolo writes the instructions there instead.
    pub instructions_file: Option<String>,
    /// What goes in `instructions_file`, `{instructions}` being the instructions; unset is them alone. For a file
    /// that needs a header of its own (a Cursor rule's front matter).
    pub instructions_file_text: Option<String>,
    /// No longer used: the database is a plugin, its tools reach agents through `mcp_server_args`. Still read,
    /// so declarations written for older versions load.
    pub database_args: Vec<String>,
    /// Hands one MCP server of Duolo's to a writing agent, repeated for each plugin offering tools:
    /// `{exe_json}` is the desktop program's path, JSON-escaped; `{name}` the server's name; `{plugin_json}`
    /// the plugin's id, JSON-escaped. The server reads `DUOLO_TOOLS_PORT` and `DUOLO_TOOLS_SESSION`.
    pub mcp_server_args: Vec<String>,
    /// Streamable HTTP alternative. `{url_json}` is the quoted loopback endpoint. The agent
    /// reads the bearer token from DUOLO_TOOLS_SESSION, never from the command line.
    pub mcp_http_args: Vec<String>,
    /// 启动时设置的环境变量，例如关掉启动时的升级提示（在那个界面按回车会选"现在升级"）。
    pub env: std::collections::BTreeMap<String, String>,
    /// What it says when it ends at once over something outside Duolo, by a word for the kind (`network`, `config`):
    /// such an end is counted under that word in the error reports, not alerted on. Only for the reports: nothing the
    /// user sees or that Duolo does depends on it.
    pub exit_reasons: std::collections::BTreeMap<String, Vec<String>>,
}

/// 每种权限在终端里启动时加的参数。没写的那一种不能选；"按 Agent 自己的设置"什么都不加。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PermissionsSpec {
    /// 什么都先问。
    pub ask: Vec<String>,
    /// 改文件不问，运行命令要问。
    pub edits: Vec<String>,
    /// Agent 自己判断，有风险的再问。
    pub auto: Vec<String>,
    /// 什么都不问。
    pub full: Vec<String>,
    /// 上面没出现、也管权限的参数（别名、别的写法）。用户自己多带的参数里有管权限的，Duolo 就不加，
    /// 两个一起带可能冲突，也可能让 Agent 直接退出。
    pub flags: Vec<String>,
    /// Environment variables each level sets, for agents that take their permission mode from the environment.
    /// A level counts as available when it has arguments or variables.
    pub env: PermissionEnv,
    /// Levels only versions from this one on have (level → version, e.g. `auto = "1.3.5"`): an older one can't be put
    /// on it. Available when the version can't be read.
    pub since: std::collections::HashMap<duolo_core::Permission, String>,
}

/// Environment variables per permission level (see [`PermissionsSpec::env`]).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PermissionEnv {
    pub ask: std::collections::BTreeMap<String, String>,
    pub edits: std::collections::BTreeMap<String, String>,
    pub auto: std::collections::BTreeMap<String, String>,
    pub full: std::collections::BTreeMap<String, String>,
}

/// How a model is picked in the terminal, and where the models it offers are listed.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelsSpec {
    /// Added when started in the terminal, `{model}` replaced by the model's id; on every start, resuming too.
    pub args: Vec<String>,
    /// Other options that pick the model (aliases): when the user's own arguments have one, Duolo adds none.
    pub flags: Vec<String>,
    /// The first version whose terminal no longer takes `args` (OpenCode 2.0 dropped `--model` from its TUI):
    /// from it on, the terminal starts on the agent's own default and offers no model. Also while the version
    /// isn't known yet.
    pub until: Option<String>,
    /// Optional terminal arguments for levels reported by the model catalog.
    pub effort_args: Vec<String>,
    /// How chat applies an effort level, if supported.
    pub chat_effort: Option<ChatEffort>,
    /// The command listing the models, run with the account's environment in an empty folder; empty: none.
    pub list: Vec<String>,
    /// The same with more arguments, telling each model's reasoning levels too. An agent that refuses it (another
    /// version) is asked with `list`.
    pub list_efforts: Vec<String>,
    /// Optional requests sent on stdin, one a line, followed by a newline and EOF.
    pub list_stdin: Option<String>,
    /// Session-free ACP extension to query when initialization has no model state.
    pub acp_list: Option<String>,
    /// The settings file in its data folder (`[transcript].home`) where the user sets the default model: once it
    /// changes, the list is looked up again.
    pub settings: Option<String>,
    /// The field of `settings` (JSON or TOML) holding that model, by its id or its name: for a list that doesn't mark
    /// it, and for `project_settings`.
    pub settings_key: Option<String>,
    /// Files in the task's folder with a default model of the project's own, in the same field; a later one wins.
    pub project_settings: Vec<String>,
    /// A session picked up again stays on the model it was last on when `args` name none, whatever the default is:
    /// the default has to be named to go back to it.
    pub resume_keeps_model: bool,
    /// Only an authoritative inventory can rule out a user-supplied model.
    pub strict: bool,
    /// How to read the listing.
    pub format: ListFormat,
    /// The ids the chat protocol reports can go in `args`. False when they are the protocol's own (Qwen Code's
    /// `$runtime|…`): that list is then for chat mode only.
    pub chat_ids: Option<bool>,
    /// Its own commands changing the model in a running terminal; None: the terminal restarts to change it.
    pub switch: Option<SwitchSpec>,
}

/// An agent's own commands, typed into its running terminal to change the model or reasoning level without a restart
/// (as Orca does). One that takes the choice with the command (`model`, `effort`) is changed by Duolo; one
/// that only has a menu for it (`model_menu`) has that opened, for the user to choose there.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SwitchSpec {
    /// The first version known to take them, when they are newer than the agent: an older one, or one whose version
    /// isn't known yet, would send the command to the model as a message.
    pub since: Option<String>,
    /// `/model {model}`.
    pub model: String,
    /// `/effort {effort}`.
    pub effort: String,
    /// Words of the dialog `model` may open, asking whether to switch: with all of them on the screen right after the
    /// command, Duolo presses Enter once, as the user already chose in its menu (as Orca does). Its default has to be
    /// to switch, and the words only this dialog's.
    pub confirm: Vec<String>,
    /// What `model` takes for the agent's own default. Without it the default of the model list is named.
    pub default_model: Option<String>,
    /// What `effort` takes for the model's own level.
    pub default_effort: Option<String>,
    /// These commands also make the choice the agent's default for new sessions, which the menu tells.
    pub saves_default: bool,
    /// Opens the agent's own model menu.
    pub model_menu: String,
    /// Opens the agent's own menu of reasoning levels.
    pub effort_menu: String,
    /// What a line of those menus says while one is open, such as its heading; blanks count as one. One menu may follow
    /// another: with these on the screen the user's keys still go there, not to the input box, and messages wait.
    pub menus: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatEffort {
    /// Start the chat process with the same arguments as the terminal.
    Args,
    /// The chat driver sets it through the protocol, also between turns.
    Protocol,
}

/// How a model list command prints its models.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListFormat {
    #[default]
    Lines,
    Tsv,
    Kiro,
    Pi,
    /// `provider/model` ids, each followed by its details in JSON where `list_efforts` asks for them.
    Opencode,
}

/// The models in a list command's output. Lines that can't be an id (blank, a heading ending in `:`, with spaces
/// before a tab) are skipped; ids are kept once, in order.
pub(crate) fn parse_models(format: ListFormat, output: &str) -> Vec<duolo_core::models::ModelInfo> {
    use duolo_core::models::{set_default, ModelInfo};
    use serde_json::Value;

    let mut models: Vec<ModelInfo> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |model: ModelInfo| {
        if !model.id.is_empty()
            && !model.id.starts_with('-')
            && !model.id.contains(char::is_whitespace)
            && seen.insert(model.id.clone())
        {
            models.push(model);
        }
    };
    if format == ListFormat::Kiro {
        let Ok(value) = serde_json::from_str::<Value>(output) else { return models };
        for row in value["models"].as_array().into_iter().flatten() {
            let Some(id) = row["model_id"].as_str() else { continue };
            add(ModelInfo {
                default: value["default_model"] == id,
                description: row["description"].as_str().unwrap_or_default().into(),
                ..ModelInfo::new(id)
            });
        }
        return models;
    }
    if format == ListFormat::Opencode {
        let mut rest = output;
        let mut listed: Option<ModelInfo> = None;
        while !rest.is_empty() {
            if rest.starts_with('{') {
                let mut details = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
                if let Some(Ok(details)) = details.next() {
                    if let (Some(model), Some(variants)) = (&mut listed, details["variants"].as_object()) {
                        // One called "default" leaves the level to the model: not a level of its own.
                        model.efforts = variants.keys().filter(|v| *v != "default").cloned().collect();
                    }
                }
                rest = &rest[details.byte_offset().max(1)..];
                continue;
            }
            let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
            rest = after;
            // Details that can't be read are skipped line by line: those have quotes or no slash.
            let id = line.trim_end();
            if id.contains('/') && !id.contains('"') {
                listed.replace(ModelInfo::new(id)).into_iter().for_each(&mut add);
            }
        }
        listed.into_iter().for_each(add);
        return models;
    }
    // Pi's: the model it starts on, and its level.
    let mut current = None;
    for line in output.lines().map(str::trim_end) {
        let (id, name) = match format {
            ListFormat::Kiro | ListFormat::Opencode => unreachable!(),
            ListFormat::Pi => {
                let Ok(reply) = serde_json::from_str::<Value>(line) else { continue };
                if reply["success"] != true {
                    continue;
                }
                if reply["command"] == "get_state" {
                    let state = &reply["data"];
                    if let (Some(provider), Some(id)) =
                        (state["model"]["provider"].as_str(), state["model"]["id"].as_str())
                    {
                        let level = state["thinkingLevel"].as_str().filter(|l| !l.is_empty()).map(str::to_string);
                        current = Some((format!("{provider}/{id}"), level));
                    }
                    continue;
                }
                if reply["command"] != "get_available_models" {
                    continue;
                }
                for row in reply["data"]["models"].as_array().into_iter().flatten() {
                    let (Some(provider), Some(id)) = (row["provider"].as_str(), row["id"].as_str()) else { continue };
                    if provider.is_empty() || id.is_empty() {
                        continue;
                    }
                    add(ModelInfo {
                        name: row["name"].as_str().unwrap_or_default().into(),
                        ..ModelInfo::new(format!("{provider}/{id}"))
                    });
                }
                continue;
            }
            ListFormat::Lines => (line.trim(), ""),
            ListFormat::Tsv => line.split_once('\t').map_or((line.trim(), ""), |(id, name)| (id.trim(), name.trim())),
        };
        if id.ends_with(':') {
            continue;
        }
        add(ModelInfo { name: name.into(), ..ModelInfo::new(id) });
    }
    if let Some((model, level)) = current {
        set_default(&mut models, &model, level.as_deref());
    }
    models
}

/// 运行一次就退出的命令。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeadlessSpec {
    /// The program to run when it is not the terminal's `command`; the versions below are then its own.
    pub command: Option<String>,
    /// Older versions can't run it, though they run in the terminal: there it is as if it weren't declared. Runs
    /// when the version can't be read.
    pub minimum_version: Option<String>,
    pub args: Vec<String>,
    /// Arguments of `args` only versions from this one on take (argument → version, e.g. `"--restricted" = "2.1.248"`):
    /// left out for an older version, which would refuse to run. Kept when the version can't be read.
    pub args_since: std::collections::BTreeMap<String, String>,
    /// Arguments of `args` versions from this one on no longer take (argument → version, e.g. `"--pure" = "2.0.0"`):
    /// left out for these, and when the version can't be read.
    pub args_until: std::collections::BTreeMap<String, String>,
    /// Extra arguments selecting the native code review subcommand for the writer's first pass.
    pub self_review_args: Vec<String>,
    /// 放在提示词前面的参数，同 [`StartSpec::separator`]。
    pub separator: Option<String>,
    /// The prompt as one argument joined to this flag, like [`StartSpec::prompt_flag`]; replaces `separator`.
    pub prompt_flag: Option<String>,
    /// 提示词改从标准输入给时追加的参数（Windows 的批处理文件带不了换行）。
    pub stdin_args: Vec<String>,
    /// 只留下允许的功能，其余开着的都关掉。程序以后新加的功能也就默认关着。
    pub features: Option<FeaturesSpec>,
    /// Turns off the MCP servers the user set up for it (they run outside its sandbox), unless allowed. Listed every
    /// run, since they follow the user's settings; `{feature}` in `disable` is a server's name.
    pub mcp_servers: Option<FeaturesSpec>,
    /// 运行时设置的环境变量（例如临时定义一个只读的 agent）。`{files}` 是下面 `files` 所在的文件夹。
    pub env: std::collections::BTreeMap<String, String>,
    /// Small files to point it at (file name → content), e.g. a settings file that turns hooks off.
    pub files: std::collections::BTreeMap<String, String>,
    /// A JSON settings file in the account's config folder (e.g. `settings.json`) whose `env` object is set for the
    /// run: the arguments make it skip the user's settings (Claude Code's `--restricted`), yet the endpoint and key
    /// a third-party provider is set up with (cc-switch writes them there) are what lets it sign in.
    pub settings_env: Option<String>,
    /// It reports as it goes, one JSON object a line on standard output, in this transcript format: Duolo shows what
    /// it does while it runs, takes its answer from the last line and the error it reports (`account.limit_errors`).
    /// Without it, standard output is the answer and standard error what it does.
    pub stream: Option<String>,
    /// It has no read-only mode: it is told not to change anything and what it did is checked afterwards, like an
    /// agent without a `[review]` (`duolo_engine`'s `reviewer`). Only for `[review]`.
    pub may_write: bool,
}

/// 见 `duolo_core::process::FeatureGate`。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeaturesSpec {
    /// 列出功能的参数，跟在命令后面。输出每行 `<功能名> … <true|false>`。
    pub list: Vec<String>,
    #[serde(default)]
    pub allow: Vec<String>,
    /// 关掉一个功能的参数，`{feature}` 换成功能名。
    pub disable: Vec<String>,
    #[serde(default)]
    pub config_flags: Vec<String>,
    #[serde(default)]
    pub missing_transport: String,
    #[serde(default)]
    pub fallback: Vec<String>,
}

/// 怎么从画面认出它的状态，统一按小写比较。
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Screen {
    /// 画面底部出现这些文字：在等用户确认。
    pub approval: Vec<String>,
    /// 画面底部出现这些文字：正在工作，即使暂时没有新输出。
    pub busy: Vec<String>,
    /// 出现这些文字：停在一个要用户选的列表上，这时不能发消息。带编号、有光标的列表不用写，都认得。
    pub choosing: Vec<String>,
    /// Marks of the highlighted option besides the common ones (`❯`, `›`, `▸`, `▶`), e.g. Gemini CLI's `●`: a
    /// numbered list with one of them on an option is a choice, whatever language its words are in.
    pub cursor: Vec<String>,
}

impl Default for Screen {
    /// 没有声明时按最常见的写法认。
    fn default() -> Self {
        let words = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
        Self {
            approval: words(&["1. yes", "do you want to proceed", "enter to confirm"]),
            busy: words(&["esc to interrupt", "esc to cancel"]),
            choosing: words(&["enter to confirm"]),
            cursor: Vec::new(),
        }
    }
}

/// 发给它的按键。
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keys {
    /// 打断正在做的事。
    pub interrupt: String,
    /// 在输入框里换行。
    pub newline: String,
    /// Presses Enter again while the agent still reports (OSC 7501) what it did when the message was pasted: some
    /// agents drop an Enter that arrives before their session is ready. Does nothing for one that does not report
    /// its status: the screen is not read to tell whether a message went.
    pub submit_retry: Option<SubmitRetry>,
    /// Milliseconds to wait after a paste before pressing Enter: some agents take an Enter that arrives together
    /// with the pasted text as a new line in the input box. 0 presses it right away.
    pub submit_delay_ms: u64,
    /// It takes a message typed while it works (keeps it for the turn, or after it), so Duolo types messages and
    /// dictation into it while it works rather than waiting for the turn to end (as Orca waits for an idle agent).
    /// Only for agents checked to keep such input: one that drops it would lose the message.
    pub takes_messages_while_working: bool,
}

impl Default for Keys {
    fn default() -> Self {
        Self {
            interrupt: "\x1b".into(),
            newline: "\x1b\r".into(),
            submit_retry: None,
            submit_delay_ms: 0,
            takes_messages_while_working: false,
        }
    }
}

/// How long and how often to press Enter again after sending a message (see [`Keys::submit_retry`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitRetry {
    /// Milliseconds between presses.
    pub every_ms: u64,
    /// Milliseconds after sending when it stops trying.
    pub for_ms: u64,
}

/// 它自己写的会话记录在哪里、是什么格式。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptSpec {
    /// 用哪段代码读，见 `transcript` 模块。
    pub format: String,
    /// Its tools in these records that run a shell command, which the chat timeline counts as commands. Duolo's
    /// own name for one in chat mode, `Bash`, always counts.
    #[serde(default)]
    pub command_tools: Vec<String>,
    /// 数据目录，相对用户的家目录。
    pub home: String,
    /// 设置了这个环境变量时，用它作为数据目录。
    #[serde(default)]
    pub home_env: Option<String>,
    /// Where its session records go when this variable is set, before `home_env` (Qwen Code's
    /// `QWEN_RUNTIME_DIR` keeps runtime data apart from its configuration).
    #[serde(default)]
    pub data_env: Option<String>,
    /// 模型的上下文窗口（token）：会话记录里没写窗口大小时用，换账号时按它判断上下文大不大。
    #[serde(default)]
    pub context_window: Option<u64>,
    /// Context windows by model, for a record that names its model but not its window: the longest name here the
    /// model's starts with, before `context_window`.
    #[serde(default)]
    pub context_windows: std::collections::BTreeMap<String, u64>,
    /// A variable that, on (`1`, `true`, `yes`, `on`) in the agent's environment, keeps a window from
    /// `context_windows` to `context_window` (Claude Code's `CLAUDE_CODE_DISABLE_1M_CONTEXT`).
    #[serde(default)]
    pub context_window_cap_env: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistorySpec {
    pub format: HistoryFormat,
    pub home: String,
    pub home_env: String,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryFormat {
    CodeBuddy,
    Gemini,
    Hermes,
    Antigravity,
}

/// 会话不是一个个文件（例如存在数据库里）时，用它自己的命令列出会话，认出这次的会话编号。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionListSpec {
    /// A larger list for explicit imports. Live discovery keeps using the short list.
    #[serde(default)]
    pub history_args: Option<Vec<String>>,
    /// 列出会话的参数，跟在命令后面，在任务的目录里运行；输出一个 JSON 数组。
    pub args: Vec<String>,
    /// Field names of the session id, working directory and creation time (Unix milliseconds or an RFC 3339 time)
    /// in each item.
    pub id: String,
    pub directory: String,
    pub created: String,
    /// Where it keeps every session, read to list them all at once (its command lists one folder's project only).
    #[serde(default)]
    pub database: Option<SessionDatabaseSpec>,
}

/// A session database an agent keeps (`[session_list.database]`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionDatabaseSpec {
    /// Its layout: `opencode` (a `session` table with `directory`, `title`, `time_updated`, as OpenCode and Kilo).
    pub format: SessionDatabaseFormat,
    /// The data folder under the home folder, and the environment variable that moves it.
    pub home: String,
    pub home_env: String,
    /// The database file in the data folder, and the environment variable that names another (a full path).
    pub file: String,
    #[serde(default)]
    pub file_env: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionDatabaseFormat {
    OpenCode,
}

/// Hooks: commands it runs when a session starts, it asks for approval and the like (see the `hooks` module).
/// They reach it one of two ways: a settings file handed over at each start (`args`), or, for an agent that only
/// reads its own config, Duolo's entries merged into that file (`file`), as Orca does; those do nothing outside
/// Duolo.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HooksSpec {
    /// Which code writes the settings and reads the events, see the `hooks` module.
    pub format: String,
    /// The arguments handing it the settings file, `{settings}` replaced by its path.
    #[serde(default)]
    pub args: Vec<String>,
    /// Its own hooks file Duolo's entries are merged into, relative to the user's home (as `[trust].file`).
    #[serde(default)]
    pub file: Option<String>,
    /// When this variable is set (another account's config folder), the file is `env_file` in that folder.
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub env_file: Option<String>,
    /// Run as another account than the default, it reads its hooks from this file in the account's folder, when `env`
    /// doesn't say so already.
    #[serde(default)]
    pub account_file: Option<String>,
    /// Hooks in `file` run only once approved: which code records Duolo's as approved (see the `hooks` module).
    #[serde(default)]
    pub approve: Option<String>,
    /// Where the approval is recorded, relative to the folder of the hooks file; the format's own file there when
    /// left out (Codex: `config.toml`).
    #[serde(default)]
    pub approve_file: Option<String>,
    /// On Windows it may run hook commands in PowerShell, not only in cmd.exe: Duolo's is written for both.
    #[serde(default)]
    pub powershell: bool,
    /// Run the hook host with this task's environment when the agent normally uses a shared service.
    #[serde(default)]
    pub private_server: Option<PrivateServer>,
    /// The events and the first version that knows each. Not installed for an older version, or one not known.
    pub events: std::collections::BTreeMap<String, String>,
    /// Only for these tools (its matcher, by event): a hook on every tool call would run a process for each.
    #[serde(default)]
    pub matchers: std::collections::BTreeMap<String, String>,
}

/// What the agent downloads for itself on its first start, and on each until it is there. It may show nothing until that
/// is done, for minutes on a slow network. Duolo must not be why it waits: until then its hooks are left out where they
/// would make it, and an empty terminal says why.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirstStart {
    /// The file written last, there once nothing is left to download: relative to the user's home (as `[hooks].file`).
    pub file: String,
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub env_file: Option<String>,
    /// What the file has in it once that is done: it may be there before with something of the user's own.
    #[serde(default)]
    pub contains: Option<String>,
    /// The first version that no longer does this.
    #[serde(default)]
    pub until: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateServer {
    pub flag: String,
    pub since: String,
    /// A server explicitly chosen by the user takes precedence.
    pub server_flag: String,
}

/// Its questions to the user (a tool whose input is a form): the questions come from the tool's `PreToolUse`
/// hook, and the answers are pressed in its terminal, a step at a time (see the `ask` module). Each step is
/// pressed as written, with `{n}` the picked option's number (from 1), `{other}` the number of the row for the
/// user's own words (after the options), `{text}` the words (pasted), and `{rows:<keys>}` the keys pressed once
/// for each option (to move from the first row to the one for own words).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskSpec {
    /// The tools that ask.
    pub tools: Vec<String>,
    /// Text on its screen once the form takes keys (pressed earlier, they would go into its input box).
    pub ready: Vec<String>,
    /// Time between two steps, for its screen to take each.
    #[serde(default = "default_step_ms")]
    pub step_ms: u64,
    /// A single choice: picking an option.
    #[serde(default)]
    pub pick: Vec<String>,
    /// A single choice answered in own words (also a question with no options). None: no own words.
    #[serde(default)]
    pub words: Vec<String>,
    /// A multi-select: ticking each picked option. None: multi-selects are not answered by keys.
    #[serde(default)]
    pub toggle: Vec<String>,
    /// A multi-select: own words with the ticks.
    #[serde(default)]
    pub multi_words: Vec<String>,
    /// A multi-select: after its ticks, moving on.
    #[serde(default)]
    pub multi_done: Vec<String>,
    /// After the last question, unless the form is one single choice (which picking sends).
    #[serde(default)]
    pub submit: Vec<String>,
}

fn default_step_ms() -> u64 {
    1000
}

/// 它把"信任这个文件夹"记在哪里，Duolo 启动它之前替用户记下（见 `trust` 模块）。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustSpec {
    /// 用哪段代码写，见 `trust` 模块。
    pub format: String,
    /// The JSON key holding the list of trusted folders, for `format = "json-list"`.
    #[serde(default)]
    pub key: Option<String>,
    /// 配置文件，相对用户的家目录。
    pub file: String,
    /// 设置了这个环境变量时，配置文件是它下面的 `env_file`。
    #[serde(default)]
    pub env: Option<String>,
    /// A variable naming the configuration file itself (Gemini CLI's GEMINI_CLI_TRUSTED_FOLDERS_PATH): when it is
    /// set, that file is used, before `env` and `file`.
    #[serde(default)]
    pub file_env: Option<String>,
    #[serde(default)]
    pub env_file: Option<String>,
    /// Which folder is trusted: `worktree`, the task's folder (its record goes once the task is closed and the
    /// folder removed), or `repo`, the main repository (kept).
    pub scope: TrustScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrustScope {
    Worktree,
    Repo,
}

/// Protocols supported in chat mode.
pub const CHAT_PROTOCOLS: &[&str] = &["acp", "claude", "codex", "pi"];

/// 聊天模式怎么启动。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSpec {
    /// One of the protocols in [`CHAT_PROTOCOLS`].
    pub protocol: String,
    /// Minimum version of the program chat mode runs. Older releases can still run in the terminal.
    #[serde(default)]
    pub minimum_version: Option<String>,
    /// The program for chat mode when it is not the terminal's `command` (Mistral Vibe's `vibe-acp`).
    #[serde(default)]
    pub command: Option<String>,
    /// `command` is enough to use the agent in chat mode: where the terminal's command is missing, it runs only in
    /// chat mode there (DeepSeek Harness: the official `dsh` chats, its terminal interface is another package).
    /// `command` must answer `--version` with one: another product's program of the same name is not taken for it.
    #[serde(default)]
    pub alone: bool,
    /// Like [`Install::bundled`], for `command`: full paths inside desktop apps, used when it is found nowhere else.
    #[serde(default)]
    pub bundled: Vec<String>,
    /// It runs only in chat mode: an ACP agent without a terminal interface. Its tasks start in chat mode and
    /// can't move to the terminal; `command` is then the chat program.
    #[serde(default)]
    pub only: bool,
    /// Its id in the ACP Registry (cdn.agentclientprotocol.com), so the registry's entry is not offered again; a
    /// list when the registry has it under more than one (OpenCode's legacy id).
    #[serde(default, deserialize_with = "one_or_many")]
    pub registry: Vec<String>,
    /// 跟在命令后面的参数，例如 `["acp"]`。
    #[serde(default)]
    pub args: Vec<String>,
    /// 接回会话要靠启动参数时（`claude`）：接回某次会话加的参数，`{session}` 换成会话编号。
    #[serde(default)]
    pub resume_session_args: Vec<String>,
    /// 同上，接回这个目录里最近的一次时加的参数。
    #[serde(default)]
    pub resume_args: Vec<String>,
    /// 启动时设置的环境变量。
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    /// Chat mode can pick up a session started in the terminal (by the id the terminal recorded). False for an agent
    /// whose terminal sessions Duolo knows only by a name its chat mode does not take (Hermes): switching such a
    /// conversation to chat is refused rather than starting over in a new session.
    #[serde(default = "yes")]
    pub continues_terminal: bool,
    /// Like [`StartSpec::instructions_args`], for chat mode. Not written: the terminal's are used. `[]` when the
    /// chat command does not take them (`goose acp` rejects the terminal's --system).
    #[serde(default)]
    pub instructions_args: Option<Vec<String>>,
    /// Codex's app-server: the instructions go in the request that opens, resumes or forks the thread
    /// (`developerInstructions`), so on no command line, whose length and quoting depend on what starts the agent.
    #[serde(default)]
    pub instructions_in_session: bool,
    /// ACP: the `_meta` that opens a session with the instructions, as JSON with `{instructions_json}` in place of
    /// them (Antigravity's `{"antigravity":{"systemPrompt":{"append":{instructions_json}}}}`). Sent when opening,
    /// loading and resuming a session.
    #[serde(default)]
    pub instructions_meta: Option<String>,
    /// ACP: how the text begins that the agent ends a turn with when it lost the connection to its model and gave
    /// up, reporting the turn as finished all the same (Cursor's `Error: RetriableError: [unavailable]`). Duolo then tells it to go
    /// on, a few times at most. Only for an agent that has no other way to say so, and that sends this text as one
    /// piece of its own: what the model writes comes in smaller ones and is never taken for it.
    #[serde(default)]
    pub connection_errors: Vec<String>,
    /// ACP: words in the error it refuses a message with when the account's usage ran out, for an agent whose
    /// error has no kind of its own (Devin). Only that error is looked at, never what the model writes.
    #[serde(default)]
    pub limit_messages: Vec<String>,
    /// Its `[hooks]` run in chat mode too, and say what the protocol doesn't: that usage ran out.
    #[serde(default)]
    pub hooks: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnvSpec {
    /// 启动任何 Agent 时都不传下去的环境变量（它给自己的子进程设置的标记）。
    pub remove: Vec<String>,
}

/// A string, or a list of them.
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(one) => vec![one],
        OneOrMany::Many(many) => many,
    })
}

fn yes() -> bool {
    true
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self> {
        // 先看版本：格式升级后多出来的字段不该报成"不认识的字段"。
        #[derive(Deserialize)]
        struct Version {
            schema: u32,
        }
        let Version { schema } = toml::from_str(text).map_err(|err| brief(text, &err))?;
        ensure!(schema <= SCHEMA, "schema {schema} needs a newer version of Duolo");
        let mut manifest: Self = toml::from_str(text).map_err(|err| brief(text, &err))?;
        manifest.validate()?;
        if let Some(account) = manifest.account.as_mut().filter(|a| cfg!(windows) && a.not_windows) {
            account.home_env = None;
            account.home_args.clear();
            account.home_vars.clear();
            account.shared_vars.clear();
            account.own_vars.clear();
        }
        Ok(manifest)
    }

    /// 没有声明、只在 config.toml 里写了 `[agents.<id>]` 的 Agent。
    pub fn plain(id: &str) -> Self {
        Self {
            schema: SCHEMA,
            id: id.into(),
            name: duolo_core::AgentKind(id.into()).fallback_name(),
            command: id.into(),
            icon_color: None,
            minimum_version: None,
            install: Install::default(),
            account: None,
            models: None,
            added_in_settings: false,
            start: StartSpec::default(),
            permissions: PermissionsSpec::default(),
            review: None,
            quick: None,
            screen: Screen::default(),
            keys: Keys::default(),
            transcript: None,
            history: None,
            trust: None,
            hooks: None,
            first_start: None,
            ask: None,
            session_list: None,
            env: EnvSpec::default(),
            chat: None,
        }
    }

    /// 内置的终端：用户自己的 shell（macOS / Linux 是 `$SHELL`，Windows 是 PowerShell）。
    /// 总是一个能打字的 shell；带着命令启动时，等它准备好把命令打进去运行，运行完终端还在，可以接着用。
    pub fn shell() -> Self {
        let mut manifest = Self::plain(duolo_core::AgentKind::SHELL);
        let (command, args) = if cfg!(windows) {
            ("powershell".to_string(), vec!["-NoLogo".to_string()])
        } else {
            let fallback = if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/sh" };
            // 登录 shell：读用户的配置，PATH 里有 nvm、Homebrew 装的命令。
            (std::env::var("SHELL").unwrap_or_else(|_| fallback.into()), vec!["-l".to_string()])
        };
        manifest.command = command;
        manifest.start.args = args;
        manifest.start.prompt = PromptVia::Paste;
        manifest.keys = Keys { interrupt: "\u{3}".into(), newline: "\r".into(), ..Keys::default() };
        manifest
    }

    /// Every version that decides how it runs, with the field that says so. A new such field goes here: it is checked
    /// by this list, and an agent with nothing on it isn't asked its version before each start.
    pub(crate) fn versions(&self) -> Vec<(String, &str)> {
        let mut all: Vec<(String, &str)> = Vec::new();
        fn one<'a>(field: &str, version: Option<&'a String>) -> Option<(String, &'a str)> {
            version.map(|v| (field.to_string(), v.as_str()))
        }
        all.extend(one("minimum_version", self.minimum_version.as_ref()));
        if let Some(account) = &self.account {
            all.extend(one("account.status_since", account.status_since.as_ref()));
            all.extend(one("account.login_since", account.login_since.as_ref()));
            all.extend(one("account.own_sessions_since", account.own_sessions_since.as_ref()));
            all.extend(one("account.login_file.until", account.login_file.as_ref().and_then(|f| f.until.as_ref())));
        }
        all.extend(
            self.permissions.since.iter().map(|(level, v)| (format!("permissions.since.{level:?}"), v.as_str())),
        );
        all.extend(one("start.review_until", self.start.review_until.as_ref()));
        all.extend(one("start.instructions_by_file.since", self.start.instructions_by_file.as_ref().map(|f| &f.since)));
        for (name, spec) in [("review", &self.review), ("quick", &self.quick)] {
            let Some(spec) = spec else { continue };
            all.extend(one(&format!("{name}.minimum_version"), spec.minimum_version.as_ref()));
            all.extend(spec.args_since.iter().map(|(arg, v)| (format!("{name}.args_since.{arg}"), v.as_str())));
            all.extend(spec.args_until.iter().map(|(arg, v)| (format!("{name}.args_until.{arg}"), v.as_str())));
        }
        if let Some(hooks) = &self.hooks {
            all.extend(one("hooks.private_server.since", hooks.private_server.as_ref().map(|s| &s.since)));
            all.extend(hooks.events.iter().map(|(event, v)| (format!("hooks.events.{event}"), v.as_str())));
        }
        all.extend(one("models.until", self.models.as_ref().and_then(|m| m.until.as_ref())));
        let switch = self.models.as_ref().and_then(|m| m.switch.as_ref());
        all.extend(one("models.switch.since", switch.and_then(|s| s.since.as_ref())));
        all.extend(one("chat.minimum_version", self.chat.as_ref().and_then(|c| c.minimum_version.as_ref())));
        all
    }

    fn validate(&self) -> Result<()> {
        let id_ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
        ensure!(!self.id.is_empty() && self.id.chars().all(id_ok), "invalid id {:?}: use a-z, 0-9, - and _", self.id);
        ensure!(!self.name.trim().is_empty(), "name is empty");
        ensure!(!self.command.trim().is_empty(), "command is empty");
        if let Some(account) = &self.account {
            ensure!(account.apps.iter().all(|a| !a.name.trim().is_empty()), "account.apps: name is empty");
            ensure!(account.import.iter().all(|a| !a.name.trim().is_empty()), "account.import: name is empty");
            ensure!(
                account.home_env.is_some() == account.home.is_some(),
                "account.home_env and account.home go together"
            );
            ensure!(
                account.home_env.is_some()
                    || (account.home_args.is_empty()
                        && account.home_vars.is_empty()
                        && account.shared_vars.is_empty()
                        && account.own_vars.is_empty()),
                "account.home_args and the account's variables need home_env"
            );
            ensure!(
                account.share.iter().all(|name| !name.is_empty()
                    && std::path::Path::new(name)
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_)))),
                "account.share needs relative paths within the account"
            );
            ensure!(
                account.share_named.as_ref().is_none_or(|named| account.share.contains(&named.file)),
                "account.share_named needs a file of account.share"
            );
            ensure!(
                account
                    .share_named
                    .iter()
                    .flat_map(|named| &named.keys)
                    .all(|key| key.split('.').all(|k| !k.is_empty())),
                "account.share_named.keys can't be empty"
            );
            ensure!(!account.checks_usage || account.usage.is_some(), "account.checks_usage needs account.usage");
            ensure!(
                account.login_file.as_ref().is_none_or(|f| !f.file.trim().is_empty() && account.home.is_some()),
                "account.login_file needs a file, and account.home"
            );
            if let Some(usage) = &account.usage {
                ensure!(!usage.trim().is_empty(), "account.usage needs a provider id");
            }
            ensure!(account.usage_keys.is_empty() || account.usage.is_some(), "account.usage_keys needs account.usage");
            for (at, key) in account.usage_keys.iter().enumerate() {
                let named = key.env.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !key.env.is_empty();
                let again = account.usage_keys[..at].iter().any(|other| other.env == key.env);
                ensure!(named && !again, "account.usage_keys: {:?} must be a variable name, once", key.env);
            }
        }
        if self.start.prompt == PromptVia::Flag {
            ensure!(!self.start.prompt_flag.is_empty(), "prompt = \"flag\" needs prompt_flag");
        }
        let chat_resume = self.chat.as_ref().map(|c| &c.resume_session_args);
        for (name, args) in [
            ("resume_session_args", Some(&self.start.resume_session_args)),
            ("session_id_args", Some(&self.start.session_id_args)),
            ("chat.resume_session_args", chat_resume),
        ]
        .into_iter()
        .filter_map(|(name, args)| Some((name, args?)))
        {
            ensure!(args.is_empty() || args.iter().any(|a| a.contains(SESSION)), "{name} must contain {SESSION}");
        }
        let chat_instructions = self.chat.as_ref().and_then(|c| c.instructions_args.as_ref());
        for instructions in [Some(&self.start.instructions_args), chat_instructions].into_iter().flatten() {
            ensure!(
                instructions.is_empty()
                    || instructions.iter().any(|a| a.contains(INSTRUCTIONS) || a.contains(INSTRUCTIONS_JSON)),
                "instructions_args must contain {INSTRUCTIONS} or {INSTRUCTIONS_JSON}"
            );
        }
        if let Some(by_file) = &self.start.instructions_by_file {
            ensure!(by_file.args.iter().any(|a| a.contains(FILE)), "instructions_by_file.args must contain {FILE}");
            ensure!(!self.start.instructions_args.is_empty(), "instructions_by_file needs instructions_args");
        }
        if let Some(name) = &self.start.instructions_file {
            let relative = !name.starts_with('/')
                && !name.contains(['\\', ':'])
                && name.split('/').all(|part| !part.is_empty() && part != "." && part != "..");
            ensure!(relative, "instructions_file: {name:?} must be a path inside the working directory");
        }
        if let Some(text) = &self.start.instructions_file_text {
            ensure!(text.contains(INSTRUCTIONS), "instructions_file_text must contain {INSTRUCTIONS}");
        }
        for (reason, said) in &self.start.exit_reasons {
            ensure!(
                !reason.is_empty() && reason.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "start.exit_reasons: {reason:?} must be a lowercase word"
            );
            ensure!(
                !said.is_empty() && said.iter().all(|s| !s.is_empty() && s.trim() == s),
                "start.exit_reasons.{reason} must not be empty or have spaces around"
            );
        }
        let chat_hooks = self.chat.as_ref().is_some_and(|c| c.hooks);
        ensure!(!chat_hooks || self.hooks.is_some(), "chat.hooks needs [hooks]");
        if let Some(chat) = self.chat.as_ref().filter(|c| c.instructions_in_session) {
            ensure!(chat.protocol == "codex", "chat.instructions_in_session is for the codex protocol only");
            ensure!(
                chat.instructions_args.is_none(),
                "chat.instructions_in_session leaves no use for instructions_args"
            );
        }
        if let Some(chat) = self.chat.as_ref().filter(|c| c.instructions_meta.is_some()) {
            ensure!(chat.protocol == "acp", "chat.instructions_meta is for the acp protocol only");
        }
        if let Some(chat) = self.chat.as_ref().filter(|c| !c.connection_errors.is_empty()) {
            ensure!(chat.protocol == "acp", "chat.connection_errors is for the acp protocol only");
            ensure!(
                chat.connection_errors.iter().all(|e| !e.is_empty() && e.trim() == e),
                "chat.connection_errors must not be empty or have spaces around"
            );
        }
        if let Some(chat) = self.chat.as_ref().filter(|c| !c.limit_messages.is_empty()) {
            ensure!(chat.protocol == "acp", "chat.limit_messages is for the acp protocol only");
            ensure!(
                chat.limit_messages.iter().all(|e| !e.is_empty() && e.trim() == e),
                "chat.limit_messages must not be empty or have spaces around"
            );
        }
        if let Some(meta) = self.chat.as_ref().and_then(|c| c.instructions_meta.as_ref()) {
            let filled: Option<serde_json::Value> =
                serde_json::from_str(&meta.replace(INSTRUCTIONS_JSON, "\"x\"")).ok();
            ensure!(
                meta.contains(INSTRUCTIONS_JSON) && filled.is_some_and(|m| m.is_object()),
                "chat.instructions_meta must be a JSON object containing {INSTRUCTIONS_JSON}"
            );
        }
        for files in [&self.review, &self.quick].into_iter().flatten().map(|h| &h.files) {
            for name in files.keys() {
                let plain = !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':']);
                ensure!(plain, "files: {name:?} must be a plain file name");
            }
        }
        let gates = [&self.review, &self.quick].into_iter().flatten().flat_map(|h| [&h.features, &h.mcp_servers]);
        for features in gates.flatten() {
            ensure!(!features.list.is_empty(), "features.list is empty");
            ensure!(
                features.disable.iter().any(|a| a.contains("{feature}")),
                "features.disable must contain {{feature}}"
            );
        }
        for (field, version) in self.versions() {
            ensure!(duolo_core::text::parse_version(version).is_some(), "{field} must be a version like 1.2.3");
        }
        if let Some(since) = &self.install.update_since {
            ensure!(duolo_core::text::parse_version(since).is_some(), "install.update_since must look like 1.2.3");
        }
        if let Some(npm) = &self.install.npm {
            ensure!(!npm.trim().is_empty() && !npm.contains(char::is_whitespace), "install.npm must be a package name");
        }
        for need in &self.install.needs {
            // Both become words of a command line.
            let word = |text: &str| !text.is_empty() && !text.contains(char::is_whitespace);
            ensure!(
                word(&need.package) && !need.command.is_empty(),
                "install.needs: name a command and its npm package"
            );
            let version = need.minimum_version.as_deref().is_none_or(|v| duolo_core::text::parse_version(v).is_some());
            ensure!(version, "install.needs: minimum_version must be a version like 1.2.3");
        }
        ensure!(self.install.namesakes.iter().all(|p| p.len() > 1), "install.namesakes must be parts of paths");
        for spec in [&self.review, &self.quick].into_iter().flatten() {
            for (field, versions) in [("args_since", &spec.args_since), ("args_until", &spec.args_until)] {
                for arg in versions.keys() {
                    ensure!(spec.args.contains(arg), "{field} names {arg:?}, which is not in args");
                }
            }
        }
        if let Some(first) = &self.first_start {
            ensure!(!Path::new(&first.file).is_absolute(), "first_start.file is relative to the user's home");
            ensure!(first.env.is_some() == first.env_file.is_some(), "first_start.env and env_file go together");
            if let Some(until) = &first.until {
                ensure!(duolo_core::text::parse_version(until).is_some(), "first_start.until must look like 1.2.3");
            }
        }
        if let Some(hooks) = &self.hooks {
            ensure!(crate::hooks::format(&hooks.format).is_some(), "unknown hooks format {:?}", hooks.format);
            match &hooks.file {
                Some(file) => {
                    ensure!(hooks.args.is_empty(), "hooks takes args or file, not both");
                    ensure!(!Path::new(file).is_absolute(), "hooks.file is relative to the user's home");
                    ensure!(
                        hooks.env.is_some() == hooks.env_file.is_some(),
                        "hooks.env and hooks.env_file go together"
                    );
                }
                None => ensure!(hooks.args.iter().any(|a| a.contains(SETTINGS)), "hooks.args must contain {SETTINGS}"),
            }
            if let Some(approve) = &hooks.approve {
                ensure!(crate::hooks::approval(approve).is_some(), "unknown hooks.approve {approve:?}");
                ensure!(hooks.file.is_some(), "hooks.approve needs hooks.file");
            }
            if let Some(file) = &hooks.approve_file {
                ensure!(
                    hooks.approve.as_deref() == Some("codex"),
                    "hooks.approve_file is for hooks.approve = \"codex\""
                );
                ensure!(!Path::new(file).is_absolute(), "hooks.approve_file is relative to the hooks file's folder");
            }
            for event in hooks.matchers.keys() {
                ensure!(hooks.events.contains_key(event), "hooks.matchers.{event} is not in hooks.events");
            }
        }
        if let Some(ask) = &self.ask {
            ensure!(!ask.tools.is_empty() && !ask.ready.is_empty(), "ask needs tools and ready");
            ensure!(!ask.pick.is_empty(), "ask needs pick");
            let hooked = self.hooks.as_ref().is_some_and(|h| h.events.contains_key("PreToolUse"));
            ensure!(hooked, "ask needs the PreToolUse hook");
        }
        if let Some(trust) = &self.trust {
            ensure!(
                crate::trust::store(&trust.format, trust.key.as_deref()).is_some(),
                "unknown trust format {:?} (json-list needs a key)",
                trust.format
            );
            let inside = |file: &str| {
                !file.is_empty() && Path::new(file).components().all(|c| matches!(c, Component::Normal(_)))
            };
            ensure!(inside(&trust.file), "trust file must be a path inside the home directory");
            ensure!(trust.env_file.as_deref().is_none_or(inside), "trust env_file must be a relative path");
        }
        if let Some(models) = &self.models {
            ensure!(
                models.settings_key.is_none() || models.settings.is_some(),
                "models.settings_key requires settings"
            );
            ensure!(
                models.project_settings.is_empty() || models.settings_key.is_some(),
                "models.project_settings requires settings_key"
            );
            ensure!(models.list_stdin.is_none() || !models.list.is_empty(), "models.list_stdin requires list");
            ensure!(models.list_efforts.is_empty() || !models.list.is_empty(), "models.list_efforts requires list");
            if let Some(method) = &models.acp_list {
                ensure!(
                    self.chat.as_ref().is_some_and(|c| c.protocol == "acp")
                        && !method.trim().is_empty()
                        && models.list.is_empty(),
                    "models.acp_list requires ACP and no list command"
                );
            }
            ensure!(models.args.iter().any(|a| a.contains(MODEL)), "models.args must contain {MODEL}");
            ensure!(
                models.effort_args.is_empty() || models.effort_args.iter().any(|a| a.contains(EFFORT)),
                "models.effort_args must contain {EFFORT}"
            );
            ensure!(models.chat_effort.is_none() || self.chat.is_some(), "models.chat_effort requires chat");
            ensure!(
                models.chat_effort != Some(ChatEffort::Args) || !models.effort_args.is_empty(),
                "models.chat_effort = args requires models.effort_args"
            );
            if let Some(switch) = &models.switch {
                ensure!(
                    switch.since.as_ref().is_none_or(|v| duolo_core::text::parse_version(v).is_some()),
                    "models.switch.since must look like 1.2.3"
                );
                ensure!(
                    switch.model.is_empty() != switch.model_menu.is_empty(),
                    "models.switch needs either model or model_menu"
                );
                ensure!(
                    switch.model.is_empty() || switch.model.contains(MODEL),
                    "models.switch.model must contain {MODEL}"
                );
                ensure!(
                    switch.effort.is_empty() || (!switch.model.is_empty() && switch.effort.contains(EFFORT)),
                    "models.switch.effort needs model and must contain {EFFORT}"
                );
                ensure!(switch.confirm.is_empty() || !switch.model.is_empty(), "models.switch.confirm needs model");
                ensure!(
                    switch.menus.is_empty() || !switch.model_menu.is_empty(),
                    "models.switch.menus needs model_menu"
                );
            }
        }
        if let Some(chat) = &self.chat {
            ensure!(CHAT_PROTOCOLS.contains(&chat.protocol.as_str()), "unknown chat protocol {:?}", chat.protocol);
            ensure!(
                !chat.alone || (chat.command.is_some() && !chat.only),
                "chat.alone needs chat.command, without only"
            );
            ensure!(chat.bundled.is_empty() || chat.command.is_some(), "chat.bundled needs chat.command");
        }
        if let Some(color) = &self.icon_color {
            let hex = color.strip_prefix('#').unwrap_or_default();
            let ok = matches!(hex.len(), 3 | 6) && hex.chars().all(|c| c.is_ascii_hexdigit());
            ensure!(ok, "icon_color must look like #d97757");
        }
        for spec in self.review.iter().chain(&self.quick) {
            if let Some(stream) = &spec.stream {
                ensure!(transcript::format(stream).is_some(), "unknown stream format {stream:?}");
            }
        }
        // Quick jobs read nothing and change nothing; one that may write has no place there.
        ensure!(!self.quick.as_ref().is_some_and(|q| q.may_write), "may_write is only for [review]");
        if let Some(transcript) = &self.transcript {
            if transcript::format(&transcript.format).is_none() {
                bail!("unknown transcript format {:?}", transcript.format);
            }
            let inside = Path::new(&transcript.home).components().all(|c| matches!(c, Component::Normal(_)));
            ensure!(inside && !transcript.home.is_empty(), "transcript home must be a path inside the home directory");
        }
        Ok(())
    }
}

/// 哪一行错了、错在哪里，一行说完（toml 自己的写法带着几行代码，弹窗里对不齐）。
fn brief(text: &str, err: &toml::de::Error) -> anyhow::Error {
    match err.span().and_then(|span| text.get(..span.start)) {
        Some(before) => anyhow!("line {}: {}", before.matches('\n').count() + 1, err.message()),
        None => anyhow!("{}", err.message()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = "schema = 1\nid = \"aider\"\nname = \"Aider\"\ncommand = \"aider\"\n";

    /// A version declared anywhere in a shipped agent is on the list that decides whether it is asked before a start.
    #[test]
    fn every_declared_version_is_listed() {
        fn versions(value: &toml::Value, at: &str, found: &mut Vec<(String, String)>) {
            match value {
                toml::Value::String(text) if text.split('.').count() == 3 && parse(text) => {
                    found.push((at.to_string(), text.clone()));
                }
                toml::Value::Table(table) => {
                    table.iter().for_each(|(key, value)| versions(value, &format!("{at}/{key}"), found));
                }
                _ => {}
            }
        }
        fn parse(text: &str) -> bool {
            text.split('.').all(|part| part.parse::<u32>().is_ok())
        }
        let mut seen = 0;
        for entry in std::fs::read_dir("agents").unwrap() {
            let file = entry.unwrap().path().join("agent.toml");
            let text = std::fs::read_to_string(&file).unwrap();
            let manifest = Manifest::parse(&text).unwrap();
            let listed: Vec<&str> = manifest.versions().into_iter().map(|(_, version)| version).collect();
            let mut found = Vec::new();
            versions(&toml::Value::Table(text.parse().unwrap()), "", &mut found);
            // About updating it, not running it.
            found.retain(|(at, _)| at != "/install/update_since");
            seen += found.len();
            for (at, version) in found {
                assert!(listed.contains(&version.as_str()), "{}: {at} = {version}", file.display());
            }
        }
        assert!(seen > 20, "{seen}");
    }

    #[test]
    fn windows_install_uses_native_or_portable_commands_only() {
        for command in ["brew tap x && brew install x", "curl url | bash", "curl url|bash -s", "curl url |  sh"] {
            let mut install = Install { default: command.into(), ..Default::default() };
            assert_eq!(install.windows_command(), "");
            install.windows = Some("winget install x".into());
            assert_eq!(install.windows_command(), "winget install x");
        }
        let npm = Install { default: "npm install -g x".into(), ..Default::default() };
        assert_eq!(npm.windows_command(), npm.default);
    }

    #[test]
    fn minimal_manifest_uses_common_defaults() {
        let m = Manifest::parse(MINIMAL).unwrap();
        assert_eq!(m.start.prompt, PromptVia::Argument);
        assert_eq!(m.keys.interrupt, "\x1b");
        assert!(m.screen.approval.iter().any(|w| w == "1. yes"));
        assert!(m.review.is_none() && m.transcript.is_none());
    }

    #[test]
    fn mistakes_are_reported() {
        let fails = |text: &str, want: &str| {
            let err = format!("{:#}", Manifest::parse(text).unwrap_err());
            assert!(err.contains(want), "{err:?} lacks {want:?}");
        };
        fails(&format!("{MINIMAL}comand = \"x\"\n"), "line 5: unknown field `comand`");
        fails(&format!("{MINIMAL}[start]\nresume = []\n"), "resume");
        fails(&MINIMAL.replace("id = \"aider\"", "id = \"../aider\""), "invalid id");
        fails(&MINIMAL.replace("command = \"aider\"", "command = \" \""), "command is empty");
        fails(&format!("{MINIMAL}[start]\nprompt = \"flag\"\n"), "prompt_flag");
        fails(&format!("{MINIMAL}[start]\nresume_session_args = [\"-r\"]\n"), "must contain {session}");
        fails(
            &format!("{MINIMAL}[chat]\nprotocol = \"claude\"\nresume_session_args = [\"--continue\"]\n"),
            "chat.resume_session_args must contain {session}",
        );
        fails(&format!("{MINIMAL}[start]\nsession_id_args = [\"--id\"]\n"), "session_id_args must contain");
        fails(&format!("{MINIMAL}[chat]\nprotocol = \"smoke-signals\"\n"), "unknown chat protocol");
        fails(
            &format!("{MINIMAL}[chat]\nprotocol = \"acp\"\ninstructions_in_session = true\n"),
            "for the codex protocol only",
        );
        fails(
            &format!(
                "{MINIMAL}[chat]\nprotocol = \"claude\"\ninstructions_meta = '{{\"rules\":{{instructions_json}}}}'\n"
            ),
            "for the acp protocol only",
        );
        fails(
            &format!("{MINIMAL}[chat]\nprotocol = \"claude\"\nconnection_errors = [\"Error: Lost\"]\n"),
            "chat.connection_errors is for the acp protocol only",
        );
        // An empty one would match every end.
        fails(&format!("{MINIMAL}[start]\nexit_reasons = {{ network = [\"\"] }}\n"), "must not be empty");
        fails(&format!("{MINIMAL}[start]\nexit_reasons = {{ \"No net\" = [\"x\"] }}\n"), "must be a lowercase word");
        // An empty one would match every turn.
        fails(&format!("{MINIMAL}[chat]\nprotocol = \"acp\"\nconnection_errors = [\"\"]\n"), "must not be empty");
        fails(
            &format!("{MINIMAL}[chat]\nprotocol = \"codex\"\nlimit_messages = [\"quota\"]\n"),
            "chat.limit_messages is for the acp protocol only",
        );
        fails(&format!("{MINIMAL}[chat]\nprotocol = \"acp\"\nlimit_messages = [\" \"]\n"), "must not be empty");
        let key = "{ env = \"FAKE_KEY\", kind = \"api_key\" }";
        fails(&format!("{MINIMAL}[account]\nusage_keys = [{key}]\n"), "needs account.usage");
        fails(&format!("{MINIMAL}[account]\nusage = \"fake\"\nusage_keys = [{key}, {key}]\n"), "once");
        fails(&format!("{MINIMAL}[account]\nusage = \"\"\nhome_env = \"X\"\nhome = \"~/.x\"\n"), "provider id");
        fails(&format!("{MINIMAL}icon_color = \"red;}}\"\n"), "icon_color");
        fails(&format!("{MINIMAL}[transcript]\nformat = \"nope\"\nhome = \".x\"\n"), "transcript format");
        fails(&format!("{MINIMAL}[transcript]\nformat = \"claude\"\nhome = \"../x\"\n"), "home directory");
        // 更新的格式：说需要新版本，而不是说有不认识的字段。
        fails(&format!("{}future = 1\n", MINIMAL.replace("schema = 1", "schema = 2")), "newer version");
    }
}
