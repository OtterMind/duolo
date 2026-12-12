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
    /// 后台审阅：在任务的 worktree 里只读运行，结论从 stdout 读取。没有时不能用来审阅。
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
    #[serde(default)]
    pub trust: Option<TrustSpec>,
    #[serde(default)]
    pub hooks: Option<HooksSpec>,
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
}

/// 账号。装了用同一个账号的桌面客户端、却没装这个 CLI 时，界面提示可以一键装上，用同一个账号登录。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AccountSpec {
    /// 查有没有登录的参数：已登录时退出码为 0。没写时不查。
    pub status_args: Vec<String>,
    /// 登录的参数。在终端里运行：它会打开浏览器，有时要用户把授权码粘贴回来。
    pub login_args: Vec<String>,
    /// 用同一个账号的桌面客户端。
    pub apps: Vec<AppSpec>,
    /// 多个账号：选账号的环境变量，指向账号的文件夹（例如 `CLAUDE_CONFIG_DIR`）。没写时只有默认账号。
    pub home_env: Option<String>,
    /// 不设 `home_env` 时它用的文件夹（`~` 是家目录），也就是默认账号的。
    pub home: Option<String>,
    /// 新账号的文件夹里链接到默认文件夹的（对话记录等）：换了账号，以前的对话还在，能接着做。
    pub share: Vec<String>,
    /// 别的软件里登录好的账号文件夹，路径里可以有一段 `*`（每个账号一个）。`name` 是软件名。
    pub import: Vec<AppSpec>,
    /// 额度用完时它报的错误类型（钩子、聊天协议里的），遇到时可以换个账号接着做。
    pub limit_errors: Vec<String>,
    /// Usage source id resolved against enabled providers. Missing sources leave the account usable.
    pub usage: Option<String>,
}

/// 一个桌面客户端：名字和各系统上可能装在哪里。路径里 `~` 是家目录，`{变量名}` 换成环境变量。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppSpec {
    pub name: String,
    pub macos: Vec<String>,
    pub windows: Vec<String>,
    pub linux: Vec<String>,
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
    /// 太旧时一键升级的参数（例如 `update`）：它自己的升级会照原来的安装方式（npm、Homebrew、安装脚本）来，
    /// 不会再装一份。没写时只能复制安装命令手动升级。
    pub update_args: Vec<String>,
    /// 从哪个版本起才有 `update_args`；更旧的只能手动升级。
    pub update_since: Option<String>,
    /// 在 npm 上发布的包名，用来查最新版本（设置的"关于"里显示有没有新版本）。没写时不查。
    pub npm: Option<String>,
}

impl Install {
    /// 一键运行的安装命令：Windows 上只用专门写的（默认的一般是 `curl … | sh` 这样的 shell 写法，PowerShell 跑不了），
    /// 除非默认的本来就不分系统（例如 `npm install -g …`）。没有时为 None，只能复制。
    pub fn runnable(&self) -> Option<&str> {
        let command = self.command();
        let posix_only = command.contains("| sh") || command.contains("| bash") || command.contains("|sh");
        let shell_only_here = cfg!(windows) && self.windows.is_none() && posix_only;
        (!command.is_empty() && !shell_only_here).then_some(command)
    }

    /// 当前系统的安装命令。
    pub fn command(&self) -> &str {
        let own = if cfg!(target_os = "macos") {
            &self.macos
        } else if cfg!(windows) {
            &self.windows
        } else {
            &self.linux
        };
        own.as_deref().unwrap_or(&self.default)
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
    /// 按编号恢复某一次会话的参数，`{session}` 换成会话编号（从会话记录里读到的）。
    /// 没写或者还不知道编号时用 `resume_args`。
    pub resume_session_args: Vec<String>,
    /// 新开会话时指定会话编号的参数，`{session}` 换成 Duolo 生成的 UUID。写了就不用从会话记录里认编号。
    pub session_id_args: Vec<String>,
    /// 作为审阅者启动时追加的参数，例如只读沙箱。
    pub review_args: Vec<String>,
    /// Environment variables set when started as a reviewer, for agents whose read-only mode is set that way.
    pub review_env: std::collections::BTreeMap<String, String>,
    /// 写代码时给 Agent 补充说明的参数（追加到它的系统提示里，不替换），`{instructions}` 换成说明。
    /// 每次启动（包括恢复会话）都带上。没有这样的参数的不写，Agent 就不知道 Duolo 的命令。
    pub instructions_args: Vec<String>,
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

/// 运行一次就退出的命令。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeadlessSpec {
    pub args: Vec<String>,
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
    /// It reports as it goes, one JSON object a line on standard output, in this transcript format: Duolo shows what
    /// it does while it runs, takes its answer from the last line and the error it reports (`account.limit_errors`).
    /// Without it, standard output is the answer and standard error what it does.
    pub stream: Option<String>,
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
}

impl Default for Keys {
    fn default() -> Self {
        Self { interrupt: "\x1b".into(), newline: "\x1b\r".into(), submit_retry: None, submit_delay_ms: 0 }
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

/// 会话不是一个个文件（例如存在数据库里）时，用它自己的命令列出会话，认出这次的会话编号。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionListSpec {
    /// 列出会话的参数，跟在命令后面，在任务的目录里运行；输出一个 JSON 数组。
    pub args: Vec<String>,
    /// Field names of the session id, working directory and creation time (Unix milliseconds or an RFC 3339 time)
    /// in each item.
    pub id: String,
    pub directory: String,
    pub created: String,
}

/// 钩子：它在会话开始、请求授权这些时候运行 Duolo 给的命令（见 `hooks` 模块）。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HooksSpec {
    /// 用哪段代码拼设置、读事件，见 `hooks` 模块。
    pub format: String,
    /// 把设置文件交给它的参数，`{settings}` 换成文件路径。
    pub args: Vec<String>,
    /// 要的事件和最早支持它的版本。装的版本更旧、或者读不出版本时，不装这个事件。
    pub events: std::collections::BTreeMap<String, String>,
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

/// 聊天模式认识的协议。
pub const CHAT_PROTOCOLS: &[&str] = &["acp", "claude", "codex"];

/// 聊天模式怎么启动。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSpec {
    /// 协议：`acp`（Agent Client Protocol）、`claude`（Claude Code 的 stream-json）、`codex`（Codex 的 app-server）。
    pub protocol: String,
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
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnvSpec {
    /// 启动任何 Agent 时都不传下去的环境变量（它给自己的子进程设置的标记）。
    pub remove: Vec<String>,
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
        let manifest: Self = toml::from_str(text).map_err(|err| brief(text, &err))?;
        manifest.validate()?;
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
            start: StartSpec::default(),
            permissions: PermissionsSpec::default(),
            review: None,
            quick: None,
            screen: Screen::default(),
            keys: Keys::default(),
            transcript: None,
            trust: None,
            hooks: None,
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
            if let Some(usage) = &account.usage {
                ensure!(!usage.trim().is_empty(), "account.usage needs a provider id");
                ensure!(account.home.is_some(), "account.usage needs account.home");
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
                instructions.is_empty() || instructions.iter().any(|a| a.contains(INSTRUCTIONS)),
                "instructions_args must contain {INSTRUCTIONS}"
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
        if let Some(minimum) = &self.minimum_version {
            ensure!(duolo_core::text::parse_version(minimum).is_some(), "minimum_version must look like 1.2.3");
        }
        if let Some(since) = &self.install.update_since {
            ensure!(duolo_core::text::parse_version(since).is_some(), "install.update_since must look like 1.2.3");
        }
        if let Some(npm) = &self.install.npm {
            ensure!(!npm.trim().is_empty() && !npm.contains(char::is_whitespace), "install.npm must be a package name");
        }
        if let Some(hooks) = &self.hooks {
            ensure!(crate::hooks::format(&hooks.format).is_some(), "unknown hooks format {:?}", hooks.format);
            ensure!(hooks.args.iter().any(|a| a.contains(SETTINGS)), "hooks.args must contain {SETTINGS}");
            for (event, since) in &hooks.events {
                ensure!(
                    duolo_core::text::parse_version(since).is_some(),
                    "hooks.events.{event} must be a version like 1.2.3"
                );
            }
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
        if let Some(chat) = &self.chat {
            ensure!(CHAT_PROTOCOLS.contains(&chat.protocol.as_str()), "unknown chat protocol {:?}", chat.protocol);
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
        fails(&format!("{MINIMAL}[account]\nusage = \"\"\nhome_env = \"X\"\nhome = \"~/.x\"\n"), "provider id");
        fails(&format!("{MINIMAL}[account]\nusage = \"claude\"\n"), "needs account.home");
        fails(&format!("{MINIMAL}icon_color = \"red;}}\"\n"), "icon_color");
        fails(&format!("{MINIMAL}[transcript]\nformat = \"nope\"\nhome = \".x\"\n"), "transcript format");
        fails(&format!("{MINIMAL}[transcript]\nformat = \"claude\"\nhome = \"../x\"\n"), "home directory");
        // 更新的格式：说需要新版本，而不是说有不认识的字段。
        fails(&format!("{}future = 1\n", MINIMAL.replace("schema = 1", "schema = 2")), "newer version");
    }
}
