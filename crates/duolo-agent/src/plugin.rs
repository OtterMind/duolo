//! 一个可以用的 Agent：声明加上用户在 config.toml 里的修改。

use duolo_core::process::{self, FeatureGate, OneShot};
use duolo_core::{AgentKind, AgentOverride, AgentRole, Permission};

use std::path::Path;

use duolo_core::text::{is_older, version_in};

use crate::accounts::{self, Account};
use crate::hooks::{self, HookEvent};
use crate::manifest::{
    HeadlessSpec, Keys, Manifest, PromptVia, Screen, TrustScope, TrustSpec, INSTRUCTIONS, SESSION, SETTINGS,
};
use crate::transcript::{self, Home, Sessions, Watch};
use crate::trust;
use crate::usage::UsageLocation;

#[derive(Debug, Clone)]
pub struct Plugin {
    manifest: Manifest,
    icon: Option<String>,
    package: Option<&'static str>,
    /// config.toml 里整条换掉的审阅命令。
    review_command: Option<Vec<String>>,
}

/// 在终端里启动它要知道的事。
#[derive(Debug, Clone, Copy)]
pub struct Start<'a> {
    pub role: AgentRole,
    /// 恢复上一次会话；这时不带 `prompt`。
    pub resume: bool,
    /// 恢复时：要恢复的会话编号，不知道时恢复这个目录里最近的一次。
    /// 新开时：Duolo 给它定的会话编号（见 [`Plugin::assigns_session`]）。
    pub session: Option<&'a str>,
    /// 钩子设置文件（见 [`Plugin::hook_settings`]）；不装钩子时为 None。
    pub hooks: Option<&'a str>,
    pub prompt: Option<&'a str>,
    /// 给 Agent 的补充说明（例如怎么用 `duolo` 命令），插件声明了 `instructions_args` 时带上，每次启动都带。
    pub instructions: Option<&'a str>,
    /// 写代码时不问你能做多少事（审阅者总是只读，不看它）。
    pub permission: Permission,
    /// 用户在设置里给这种 Agent 多带的参数。
    pub args: &'a [String],
}

/// 启动它的命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    /// 要等它准备好之后再粘贴过去的第一句话。
    pub paste: Option<String>,
    /// 要设置的环境变量。
    pub env: Vec<(String, String)>,
}

/// 在聊天模式下启动它的命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatLaunch {
    /// 协议，见 [`crate::manifest::CHAT_PROTOCOLS`]。
    pub protocol: String,
    pub program: String,
    pub args: Vec<String>,
    pub resume_session_args: Vec<String>,
    pub resume_args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl Plugin {
    pub(crate) fn new(manifest: Manifest, icon: Option<String>) -> Self {
        Self { manifest, icon, package: None, review_command: None }
    }

    /// 套用 config.toml 里 `[agents.<id>]` 的修改，没写的沿用原来的。
    pub(crate) fn with(mut self, changes: &AgentOverride) -> Self {
        fn set<T: Clone>(target: &mut T, value: &Option<T>) {
            if let Some(value) = value {
                target.clone_from(value);
            }
        }
        set(&mut self.manifest.command, &changes.command);
        set(&mut self.manifest.start.args, &changes.args);
        set(&mut self.manifest.start.resume_args, &changes.resume_args);
        // 自己改了怎么恢复会话、又没说按编号怎么恢复：按编号的也不用插件的了，免得和改过的对不上。
        match &changes.resume_session_args {
            Some(args) => self.manifest.start.resume_session_args.clone_from(args),
            None if changes.resume_args.is_some() => self.manifest.start.resume_session_args.clear(),
            None => {}
        }
        set(&mut self.manifest.start.session_id_args, &changes.session_id_args);
        set(&mut self.manifest.start.review_args, &changes.review_args);
        if let Some(install) = &changes.install {
            // 自己写的安装命令不分系统；装到哪、怎么升级还是插件说的。
            let own = &mut self.manifest.install;
            own.default.clone_from(install);
            (own.macos, own.windows, own.linux) = (None, None, None);
        }
        self.review_command = changes.review_command.clone().filter(|argv| !argv.is_empty());
        self
    }

    pub(crate) fn bundled(mut self, id: &'static str) -> Self {
        self.package = Some(id);
        self
    }

    /// The built-in package backing this adapter, including local configuration overrides.
    pub fn package(&self) -> Option<&'static str> {
        self.package
    }

    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    pub fn kind(&self) -> AgentKind {
        AgentKind(self.manifest.id.clone())
    }

    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    pub fn command(&self) -> &str {
        &self.manifest.command
    }

    /// Prime the version cache before a headless host starts sessions without an environment check.
    pub fn probe_hook_version(&self) {
        if self.manifest.hooks.is_some() {
            process::probe(self.command(), &["--version".into()], std::time::Duration::from_secs(10));
        }
    }

    /// Read the cached version without running a process under the engine lock.
    pub fn version(&self) -> Option<String> {
        process::probed(self.command(), &["--version".to_string()]).and_then(|out| version_in(&out))
    }

    /// 启动时交给它的钩子设置：它要的事件里，`version` 已经支持的那些发生时运行 `command`。
    /// 不支持钩子、读不出版本（旧版遇到不认识的事件会拒绝整个设置）、一个事件都用不了时为 None。
    pub fn hook_settings(&self, command: &str, version: Option<&str>) -> Option<String> {
        let spec = self.manifest.hooks.as_ref()?;
        let version = version?;
        let events: Vec<&str> =
            spec.events.iter().filter(|(_, since)| !is_older(version, since)).map(|(e, _)| e.as_str()).collect();
        (!events.is_empty()).then(|| hooks::format(&spec.format)).flatten().map(|f| f.settings(command, &events))
    }

    /// 一个钩子事件里 Duolo 用得上的。
    pub fn hook_event(&self, event: &serde_json::Value) -> Option<HookEvent> {
        hooks::format(&self.manifest.hooks.as_ref()?.format)?.parse(event)
    }

    /// 最低能用的版本，见 [`Manifest::minimum_version`]。
    pub fn minimum_version(&self) -> Option<&str> {
        self.manifest.minimum_version.as_deref()
    }

    /// 没安装时提示用户运行的命令。
    pub fn install(&self) -> &str {
        self.manifest.install.command()
    }

    /// 能一键运行的安装命令，见 [`crate::manifest::Install::runnable`]。
    pub fn install_runnable(&self) -> Option<&str> {
        self.manifest.install.runnable()
    }

    /// 在 npm 上发布的包名（查最新版本用），见 `[install].npm`。
    pub fn npm_package(&self) -> Option<&str> {
        self.manifest.install.npm.as_deref()
    }

    /// 官方安装脚本放命令的目录。
    pub fn bin_dirs(&self) -> Vec<std::path::PathBuf> {
        self.manifest.install.bin_dirs.iter().map(|d| expand(d)).collect()
    }

    /// 太旧时一键升级的命令：`version` 是装的版本，比 `update_since` 还旧（或读不出来）时为 None。
    pub fn update_command(&self, version: Option<&str>) -> Option<Vec<String>> {
        let install = &self.manifest.install;
        if install.update_args.is_empty() {
            return None;
        }
        if let Some(since) = &install.update_since {
            if version.is_none_or(|v| is_older(v, since)) {
                return None;
            }
        }
        Some(std::iter::once(self.command().to_string()).chain(install.update_args.iter().cloned()).collect())
    }

    /// 查有没有登录的命令；插件没写时为 None。带着启动时的环境变量（例如关掉自动升级），和真正运行时查的是同一处。
    pub fn account_status(&self) -> Option<OneShot> {
        let args = &self.manifest.account.as_ref()?.status_args;
        (!args.is_empty()).then(|| OneShot {
            argv: std::iter::once(self.command().to_string()).chain(args.iter().cloned()).collect(),
            env: self.start_env(),
            ..Default::default()
        })
    }

    /// 查某个账号有没有登录的命令。
    pub fn account_status_of(&self, account: &Account) -> Option<OneShot> {
        let mut status = self.account_status()?;
        status.env.extend(self.account_vars(account));
        Some(status)
    }

    /// 启动时设置的环境变量（插件的 `[start].env`）。登录时也带上，免得它趁登录自动升级。
    pub fn start_env(&self) -> Vec<(String, String)> {
        self.manifest.start.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// 登录的参数；插件没写时为 None。
    pub fn login_args(&self) -> Option<&[String]> {
        let args = &self.manifest.account.as_ref()?.login_args;
        (!args.is_empty()).then_some(args.as_slice())
    }

    /// 选账号的环境变量；插件不支持多个账号时为 None。
    pub fn account_env(&self) -> Option<&str> {
        self.manifest.account.as_ref()?.home_env.as_deref()
    }

    /// 能用的账号：默认的、在 Duolo 里添加的（`own_root` 下）、别的软件里登录好的（`home` 是用户的家目录时）。
    /// 不支持多个账号时只有默认的。只看文件夹，很快。
    pub fn accounts(&self, own_root: &Path, home: &Home) -> Vec<Account> {
        let mut found = vec![Account::default_account()];
        let Some(spec) = self.manifest.account.as_ref().filter(|a| a.home_env.is_some()) else { return found };
        found.extend(accounts::own(own_root));
        if matches!(home, Home::User) {
            for app in &spec.import {
                found.extend(accounts::imported(app, expand));
            }
        }
        // 同一个文件夹只算一次（例如导入的路径和自己的重了）。
        let mut seen = std::collections::HashSet::new();
        found.retain(|a| seen.insert(a.id()));
        // The same login in another folder (the default one, signed in to again in Orca) is the same account with the
        // same quota: listed once, as the first found (the default, then Duolo's, then other apps').
        if let Some(source) = self.usage_source().and_then(crate::usage_source) {
            let mut logins = std::collections::HashSet::new();
            found.retain(|a| match self.usage_location(home, a).and_then(|at| source.login(&at)) {
                Some(login) => logins.insert(login),
                None => true,
            });
        }
        found
    }

    /// 用这个账号启动时要设的环境变量。
    pub fn account_vars(&self, account: &Account) -> Vec<(String, String)> {
        match (self.account_env(), &account.dir) {
            (Some(env), Some(dir)) => vec![(env.to_string(), dir.display().to_string())],
            _ => Vec::new(),
        }
    }

    /// 准备新账号的文件夹，见 [`accounts::prepare`]。
    pub fn prepare_account(&self, dir: &Path) -> std::io::Result<()> {
        let spec = self.manifest.account.as_ref();
        let home = spec.and_then(|a| a.home.as_deref()).map(expand).unwrap_or_default();
        accounts::prepare(dir, &home, spec.map(|a| a.share.as_slice()).unwrap_or_default())
    }

    /// 它报的这个错误是不是额度用完了，见 `[account].limit_errors`。
    pub fn is_limit_error(&self, error: &str) -> bool {
        self.manifest.account.as_ref().is_some_and(|a| a.limit_errors.iter().any(|e| e == error))
    }

    /// Identifier of the native provider selected by this agent's account declaration.
    pub fn usage_source(&self) -> Option<&str> {
        self.manifest.account.as_ref()?.usage.as_deref()
    }

    /// Resolve the account location before the provider reads credentials outside the engine lock.
    pub fn usage_location(&self, home: &Home, account: &Account) -> Option<UsageLocation> {
        let spec = self.manifest.account.as_ref()?;
        if matches!(home, Home::At(_)) {
            return None;
        }
        let explicit = account.dir.clone().or_else(|| spec.home_env.as_deref().and_then(|var| home.env_dir(var)));
        Some(UsageLocation { explicit, default: expand(spec.home.as_deref()?) })
    }

    /// 用某个账号时的数据目录（读会话记录、写信任）。
    pub fn home_for(&self, home: &Home, account: &Account) -> Home {
        match (home, self.account_env(), &account.dir) {
            (Home::At(_), _, _) => home.clone(),
            (_, Some(var), Some(dir)) => home.with_vars([(var.to_string(), dir.display().to_string())]),
            _ => home.clone(),
        }
    }

    /// 本机装了的、用同一个账号的桌面客户端的名字。
    pub fn installed_app(&self) -> Option<&str> {
        let apps = &self.manifest.account.as_ref()?.apps;
        apps.iter().find(|app| app.paths().iter().any(|p| expand(p).exists())).map(|app| app.name.as_str())
    }

    /// 单色的 SVG 图标。
    pub fn icon(&self) -> Option<&str> {
        self.icon.as_deref()
    }

    pub fn icon_color(&self) -> Option<&str> {
        self.manifest.icon_color.as_deref()
    }

    pub fn screen(&self) -> &Screen {
        &self.manifest.screen
    }

    pub fn keys(&self) -> &Keys {
        &self.manifest.keys
    }

    pub(crate) fn env_remove(&self) -> &[String] {
        &self.manifest.env.remove
    }

    /// A message for the terminal: the text, then each image as [`crate::manifest::StartSpec::image_ref`] names it.
    pub fn with_image_refs(&self, text: &str, images: &[std::path::PathBuf]) -> String {
        let refs = images.iter().map(|path| {
            let path = path.display().to_string();
            match &self.manifest.start.image_ref {
                Some(template) => template.replace("{path}", &path),
                None => path,
            }
        });
        std::iter::once(text.trim().to_string()).chain(refs).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
    }

    /// 能按编号接回某一次会话。
    pub fn resumes_session(&self) -> bool {
        !self.manifest.start.resume_session_args.is_empty()
    }

    /// 读得到它的对话记录（会话记录文件）。
    pub fn reads_conversation(&self) -> bool {
        let format = self.manifest.transcript.as_ref().and_then(|t| transcript::format(&t.format));
        format.is_some_and(|f| f.has_entries())
    }

    /// 能恢复上一次会话：知道会话编号时按编号，否则看有没有"恢复这个目录里最近一次"的参数。
    /// 有的 Agent 的"最近一次"不分 worktree（会接到同一个仓库里别的任务的会话），插件就不写 `resume_args`。
    pub fn can_resume(&self, session: Option<&str>) -> bool {
        let start = &self.manifest.start;
        !start.resume_args.is_empty() || (session.is_some() && !start.resume_session_args.is_empty())
    }

    /// 新开会话时可以由 Duolo 指定会话编号。
    pub fn assigns_session(&self) -> bool {
        !self.manifest.start.session_id_args.is_empty()
    }

    /// 指定会话编号的那个选项（例如 `--session-id`），用来认出它不认得这个选项的报错。
    pub fn session_id_option(&self) -> Option<&str> {
        self.manifest.start.session_id_args.iter().find(|a| a.starts_with('-')).map(String::as_str)
    }

    /// The option that carries the extra instructions (e.g. `--append-system-prompt`), to recognize an agent that
    /// does not know it.
    pub fn instructions_option(&self) -> Option<&str> {
        self.manifest.start.instructions_args.iter().find(|a| a.starts_with('-')).map(String::as_str)
    }

    /// 本机找得到它的命令（不保证能运行）。
    pub fn is_installed(&self) -> bool {
        process::find(self.command()).is_some()
    }

    /// 在终端里启动它的命令。
    pub fn launch(&self, start: Start<'_>) -> Launch {
        // Windows 上 npm 装的命令是批处理文件，要经过 cmd.exe，带不了换行，也容易被特殊字符打乱。
        self.launch_as(start, process::is_batch_file(process::resolve(self.command())))
    }

    fn launch_as(&self, start: Start<'_>, batch: bool) -> Launch {
        let spec = &self.manifest.start;
        // 放在 `args` 后面：用户在 config.toml 里换成的命令（例如包了一层的脚本）先拿到自己的参数。
        let mut args = spec.args.clone();
        args.extend(spec.always_args.iter().cloned());
        let mut paste = None;
        // 用户自己的参数里管权限的说了算；审阅者带了管权限的参数就可能不再只读，那就都不带。
        let own_permission = self.sets_permission(start.args);
        match start.role {
            AgentRole::Writer if !own_permission => {
                args.extend(self.permission_args(start.permission).iter().cloned());
                args.extend(start.args.iter().cloned());
            }
            AgentRole::Reviewer if own_permission => {}
            _ => args.extend(start.args.iter().cloned()),
        }
        if start.role == AgentRole::Reviewer {
            args.extend(spec.review_args.iter().cloned());
        }
        // 批处理文件经过 cmd.exe，带不了长句子，不带。
        if let Some(text) = start.instructions.filter(|_| !batch) {
            args.extend(self.instructions_args(text));
        }
        if let (Some(file), Some(spec)) = (start.hooks, &self.manifest.hooks) {
            args.extend(spec.args.iter().map(|a| a.replace(SETTINGS, file)));
        }
        if start.resume {
            match start.session.filter(|_| !spec.resume_session_args.is_empty()) {
                Some(id) => args.extend(spec.resume_session_args.iter().map(|a| a.replace(SESSION, id))),
                None => args.extend(spec.resume_args.iter().cloned()),
            }
        } else {
            if let Some(id) = start.session.filter(|_| self.assigns_session()) {
                args.extend(spec.session_id_args.iter().map(|a| a.replace(SESSION, id)));
            }
            match (start.prompt, spec.prompt) {
                (None, _) => {}
                (Some(prompt), _) if batch => paste = Some(prompt.to_string()),
                (Some(prompt), PromptVia::Paste) => paste = Some(prompt.to_string()),
                (Some(prompt), PromptVia::Flag) => args.push(format!("{}{prompt}", spec.prompt_flag)),
                (Some(prompt), PromptVia::Argument) => {
                    args.extend(process::prompt_args(spec.separator.as_deref(), prompt))
                }
            }
        }
        let mut env: Vec<(String, String)> = spec.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let role_env = match start.role {
            AgentRole::Writer if !own_permission => Some(self.permission_env(start.permission)),
            AgentRole::Reviewer => Some(&spec.review_env),
            _ => None,
        };
        env.extend(role_env.into_iter().flatten().map(|(k, v)| (k.clone(), v.clone())));
        Launch { program: self.command().to_string(), args, paste, env }
    }

    /// 在终端里启动时这种权限加的参数；不能选的、按 Agent 自己设置的为空。
    pub fn permission_args(&self, permission: Permission) -> &[String] {
        let spec = &self.manifest.permissions;
        match permission {
            Permission::Own => &[],
            Permission::Ask => &spec.ask,
            Permission::Edits => &spec.edits,
            Permission::Auto => &spec.auto,
            Permission::Full => &spec.full,
        }
    }

    /// It can review in the terminal without changing anything: it declares how it is started read-only
    /// (`review_args` or `review_env`).
    pub fn reviews_in_terminal(&self) -> bool {
        !self.manifest.start.review_args.is_empty() || !self.manifest.start.review_env.is_empty()
    }

    /// Arguments always passed in the terminal (`[start].always_args`).
    pub fn always_args(&self) -> &[String] {
        &self.manifest.start.always_args
    }

    /// Environment variables set when started as a reviewer in the terminal (`[start].review_env`).
    pub fn review_env(&self) -> Vec<(String, String)> {
        self.manifest.start.review_env.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// Environment variables a permission level sets in the terminal (see [`Plugin::permission_args`]).
    pub fn permission_env(&self, permission: Permission) -> &std::collections::BTreeMap<String, String> {
        static NONE: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        let env = &self.manifest.permissions.env;
        match permission {
            Permission::Own => &NONE,
            Permission::Ask => &env.ask,
            Permission::Edits => &env.edits,
            Permission::Auto => &env.auto,
            Permission::Full => &env.full,
        }
    }

    /// 在终端里能选的权限（"按 Agent 自己的设置"总能选）。
    pub fn permissions(&self) -> Vec<Permission> {
        let declared = |p| !self.permission_args(p).is_empty() || !self.permission_env(p).is_empty();
        Permission::ALL.into_iter().filter(|&p| p == Permission::Own || declared(p)).collect()
    }

    /// 这些参数里有没有管权限的（插件声明的权限参数和别名，`--x=y` 的写法也认）。
    pub fn sets_permission(&self, args: &[String]) -> bool {
        let spec = &self.manifest.permissions;
        let known: Vec<&str> = [&spec.ask, &spec.edits, &spec.auto, &spec.full, &spec.flags]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .filter(|a| a.starts_with('-'))
            .collect();
        args.iter().any(|a| known.contains(&a.split('=').next().unwrap_or(a)))
    }

    /// Prefer direct HTTP for agents that declare it. Older declarations keep their stdio bridge.
    pub fn mcp_server_args(&self, exe: &Path, name: &str, plugin: &str, http_url: Option<&str>) -> Vec<String> {
        let http = &self.manifest.start.mcp_http_args;
        if let Some(url) = http_url.filter(|_| !http.is_empty()) {
            let url = serde_json::Value::from(url).to_string();
            return http.iter().map(|arg| arg.replace("{name}", name).replace("{url_json}", &url)).collect();
        }
        let exe = serde_json::Value::from(exe.to_string_lossy().as_ref()).to_string();
        let plugin = serde_json::Value::from(plugin).to_string();
        let args = self.manifest.start.mcp_server_args.iter();
        args.map(|arg| arg.replace("{exe_json}", &exe).replace("{name}", name).replace("{plugin_json}", &plugin))
            .collect()
    }

    /// 带上补充说明的参数（`instructions_args` 里的 `{instructions}` 换成 `text`）；没声明时为空。
    pub fn instructions_args(&self, text: &str) -> Vec<String> {
        self.manifest.start.instructions_args.iter().map(|a| a.replace(INSTRUCTIONS, text)).collect()
    }

    /// 在聊天模式下启动它的命令；只能在终端里用时为 None。
    pub fn chat(&self) -> Option<ChatLaunch> {
        let spec = self.manifest.chat.as_ref()?;
        Some(ChatLaunch {
            protocol: spec.protocol.clone(),
            program: self.command().to_string(),
            args: spec.args.clone(),
            resume_session_args: spec.resume_session_args.clone(),
            resume_args: spec.resume_args.clone(),
            env: spec.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        })
    }

    /// Duolo comes to know the session of a conversation in the terminal: it picks the id, or finds it in the
    /// agent's session records or session list (possibly a few seconds after the start).
    pub fn learns_session(&self) -> bool {
        self.assigns_session() || self.finds_session()
    }

    /// It finds the session of a conversation in the terminal on its own (session records or session list),
    /// without Duolo picking the id.
    pub fn finds_session(&self) -> bool {
        self.manifest.transcript.is_some() || self.manifest.session_list.is_some()
    }

    /// Chat mode can continue a conversation started in the terminal (see `[chat].continues_terminal`).
    pub fn chat_continues_terminal(&self) -> bool {
        self.manifest.chat.as_ref().is_some_and(|c| c.continues_terminal)
    }

    /// [`Plugin::instructions_args`] for chat mode: `[chat].instructions_args`, or the terminal's when that is not
    /// written. Empty through a Windows batch file, which cannot carry the multi-line text.
    pub fn chat_instructions_args(&self, text: &str) -> Vec<String> {
        let Some(spec) = &self.manifest.chat else { return Vec::new() };
        if process::is_batch_file(process::resolve(self.command())) {
            return Vec::new();
        }
        let args = spec.instructions_args.as_ref().unwrap_or(&self.manifest.start.instructions_args);
        args.iter().map(|a| a.replace(INSTRUCTIONS, text)).collect()
    }

    /// 后台审阅的命令；不支持审阅时为 None。
    pub fn review(&self) -> Option<OneShot> {
        match &self.review_command {
            Some(argv) => Some(OneShot::from(argv.clone())),
            None => self.manifest.review.as_ref().map(|spec| self.headless(spec)),
        }
    }

    /// An overridden review command need not understand the plugin's native subcommand.
    pub fn supports_self_review(&self) -> bool {
        self.review_command.is_none() && self.manifest.review.as_ref().is_some_and(|s| !s.self_review_args.is_empty())
    }

    pub fn self_review(&self) -> Option<OneShot> {
        if !self.supports_self_review() {
            return None;
        }
        let spec = self.manifest.review.as_ref()?;
        let mut command = self.headless(spec);
        command.argv.extend(spec.self_review_args.iter().cloned());
        Some(command)
    }

    /// Reads its review's output as it goes, when it declares how (`[review] stream`); not for a review command of
    /// the user's own.
    pub fn review_stream(&self) -> Option<crate::Stream> {
        if self.review_command.is_some() {
            return None;
        }
        crate::Stream::named(self.manifest.review.as_ref()?.stream.as_deref()?)
    }

    /// 做小事（起分支名、整理口述）的命令。
    pub fn quick(&self) -> Option<OneShot> {
        self.manifest.quick.as_ref().map(|spec| self.headless(spec))
    }

    fn headless(&self, spec: &HeadlessSpec) -> OneShot {
        let mut argv = vec![self.command().to_string()];
        argv.extend(spec.args.iter().cloned());
        let gate = |f: &crate::manifest::FeaturesSpec, fresh: bool| FeatureGate {
            list: f.list.clone(),
            allow: f.allow.clone(),
            disable: f.disable.clone(),
            fresh,
        };
        let features = spec.features.as_ref().map(|f| gate(f, false));
        let mcp_servers = spec.mcp_servers.as_ref().map(|f| gate(f, true));
        OneShot {
            argv,
            separator: spec.separator.clone(),
            prompt_flag: spec.prompt_flag.clone(),
            stdin_args: spec.stdin_args.clone(),
            env_remove: Vec::new(),
            env: spec.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            features,
            mcp_servers,
            files: spec.files.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        }
    }

    /// 启动前替用户记下信任任务的目录（`repo` 是任务所在的主仓库），免得它先停在"信任这个文件夹吗"上。
    /// 没声明时什么也不做；写不了时它照样会问，不影响启动。
    pub fn trust(&self, home: &Home, worktree: &Path, repo: &Path) -> anyhow::Result<()> {
        let Some((spec, store)) = self.trust_store() else { return Ok(()) };
        let dir = match spec.scope {
            TrustScope::Worktree => worktree,
            TrustScope::Repo => repo,
        };
        let file = trust_file(spec, home, worktree);
        trust::retrying(|| store.grant(&file, &trust::real_path(dir)))
    }

    /// Removes the record for a task's folder once the folder is gone (the task was closed and its worktree
    /// removed). A folder that is still there (a task run in the project folder) keeps its record, as does the
    /// main repository (`scope = "repo"`): those are the user's.
    pub fn forget_trust(&self, home: &Home, worktree: &Path) -> anyhow::Result<()> {
        let Some((spec, store)) = self.trust_store().filter(|(spec, _)| spec.scope == TrustScope::Worktree) else {
            return Ok(());
        };
        if worktree.exists() {
            return Ok(());
        }
        let file = trust_file(spec, home, worktree);
        trust::retrying(|| store.forget(&file, &trust::real_path(worktree)))
    }

    fn trust_store(&self) -> Option<(&TrustSpec, Box<dyn trust::Store>)> {
        let spec = self.manifest.trust.as_ref()?;
        Some((spec, trust::store(&spec.format, spec.key.as_deref())?))
    }

    /// A missing record can explain an id reported before the first turn. An unknown
    /// location or a filesystem error is inconclusive, so keep the id in those cases.
    pub fn session_file_missing(&self, worktree: &Path, home: &Home, session: &str) -> bool {
        let Some(spec) = &self.manifest.transcript else { return false };
        let Some(format) = transcript::format(&spec.format) else { return false };
        let data = home.data_dir(&spec.home, &transcript_envs(spec), worktree);
        let missing = |path: &Path| {
            format.session_path(&data, path, session).is_some_and(|file| matches!(file.try_exists(), Ok(false)))
        };
        missing(worktree) && worktree.canonicalize().is_ok_and(|real| real == worktree || missing(&real))
    }

    /// How large session `session`'s context is now. A window the record doesn't say is the declared one: by the model
    /// that answered (`context_windows`, at most `context_window` while the agent's `context_window_cap_env` is on),
    /// else `context_window`. None when the usage or the window can't be read, and when the context is past a declared
    /// window, which then isn't the one it has (a 1M window chosen with `[1m]`). Reads only the end of the session file.
    pub fn context(&self, worktree: &std::path::Path, home: &Home, session: &str) -> Option<transcript::Context> {
        let spec = self.manifest.transcript.as_ref()?;
        let format = transcript::format(&spec.format)?;
        let data = home.data_dir(&spec.home, &transcript_envs(spec), worktree);
        let (found, model) = transcript::context_of(format, &data, worktree, session)?;
        let capped = spec.context_window_cap_env.as_deref().is_some_and(|name| home.var_on(name));
        let window = window_for(spec, found, model.as_deref(), capped)?;
        Some(transcript::Context { window: Some(window), ..found })
    }

    /// 开始跟着它在 `worktree` 里的会话记录；读不了它的记录时为 None。
    /// `env_remove`: the variables the agent is started without (see `Registry::env_remove`), which its session
    /// list goes without too.
    pub fn watch(
        &self,
        worktree: &std::path::Path,
        home: &Home,
        sessions: Sessions,
        env_remove: Vec<String>,
    ) -> Option<Watch> {
        if let Some(list) = &self.manifest.session_list {
            let mut argv = vec![self.command().to_string()];
            argv.extend(list.args.iter().cloned());
            // Run with the variables the agent runs with (e.g. KIMI_CODE_HOME set for it in the settings).
            let command = process::OneShot { argv, env: home.vars(), env_remove, ..Default::default() };
            return Some(Watch::start_listing(command, list.clone(), worktree, sessions));
        }
        let spec = self.manifest.transcript.as_ref()?;
        let format = transcript::format(&spec.format)?;
        Some(Watch::start(format, worktree, home.data_dir(&spec.home, &transcript_envs(spec), worktree), sessions))
    }
}

/// 客户端的路径：`~` 换成家目录，`{变量名}` 换成环境变量（没有这个变量时整个路径不算）。
/// The window of a context `found` answered by `model` (see [`Plugin::context`]): the record's own, else the declared
/// one while the context isn't past it. `capped`: the agent's `context_window_cap_env` is on.
fn window_for(
    spec: &crate::manifest::TranscriptSpec,
    found: transcript::Context,
    model: Option<&str>,
    capped: bool,
) -> Option<u64> {
    let by_model = model.and_then(|model| window_of(&spec.context_windows, model)).map(|w| {
        match spec.context_window.filter(|_| capped) {
            Some(cap) => w.min(cap),
            None => w,
        }
    });
    let declared = by_model.or(spec.context_window).filter(|w| *w >= found.tokens);
    found.window.filter(|w| *w > 0).or(declared).filter(|w| *w > 0)
}

/// The window of the longest model name in `windows` that `model` starts with.
fn window_of(windows: &std::collections::BTreeMap<String, u64>, model: &str) -> Option<u64> {
    windows
        .iter()
        .filter(|(name, _)| model.starts_with(name.as_str()))
        .max_by_key(|(name, _)| name.len())
        .map(|(_, w)| *w)
}

fn expand(path: &str) -> std::path::PathBuf {
    let mut out = String::new();
    let mut rest = path;
    if let Some(tail) = rest.strip_prefix("~/").or_else(|| rest.strip_prefix("~\\")) {
        out.push_str(&process::home_dir().display().to_string());
        out.push('/');
        rest = tail;
    }
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else { break };
        out.push_str(&rest[..start]);
        match process::var_os(&rest[start + 1..start + len]).and_then(|value| value.into_string().ok()) {
            Some(value) => out.push_str(&value),
            None => return std::path::PathBuf::new(),
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out.into()
}

/// The variables that move a transcript's data folder, the one that wins first.
fn transcript_envs(spec: &crate::manifest::TranscriptSpec) -> Vec<&str> {
    [spec.data_env.as_deref(), spec.home_env.as_deref()].into_iter().flatten().collect()
}

/// The file the agent keeps folder trust in: the one a variable names (read as the agent reads it, relative to
/// the task's folder where it runs), else its default.
fn trust_file(spec: &TrustSpec, home: &Home, worktree: &Path) -> std::path::PathBuf {
    let named = spec.file_env.as_deref().and_then(|var| home.env_path(var, worktree));
    named.unwrap_or_else(|| home.config_file(&spec.file, spec.env.as_deref(), spec.env_file.as_deref(), worktree))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_session_requires_a_known_path_and_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let registry = crate::Registry::builtin();
        let claude = registry.get(&AgentKind("claude".into())).unwrap();
        let home = Home::At(dir.path().join("home"));
        let worktree = dir.path().join("shop");
        std::fs::create_dir(&worktree).unwrap();
        assert!(claude.session_file_missing(&worktree, &home, "empty"));
        let name = crate::transcript::format("claude")
            .unwrap()
            .session_path(&dir.path().join("home/.claude"), &worktree.canonicalize().unwrap(), "empty")
            .unwrap();
        std::fs::create_dir_all(name.parent().unwrap()).unwrap();
        std::fs::write(name, "{}\n").unwrap();
        assert!(!claude.session_file_missing(&worktree, &home, "empty"));
        assert!(!registry.get(&AgentKind("codex".into())).unwrap().session_file_missing(&worktree, &home, "unknown"));
    }

    /// Claude's record names the model, not its window: the window is the model's, the declared one for a model
    /// not listed, and not known once the context is past it.
    #[test]
    fn claudes_window_is_its_models() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = crate::Registry::load(&duolo_core::Config::default(), &dir.path().join("none"));
        let claude = registry.get(&duolo_core::AgentKind("claude".into())).unwrap();
        let home = Home::At(dir.path().join("home"));
        let worktree = std::path::Path::new("/w/shop/1-x");
        let sessions = dir.path().join("home/.claude/projects/-w-shop-1-x");
        std::fs::create_dir_all(&sessions).unwrap();
        let window = |model: &str, tokens: u64| {
            let reply = format!(
                r#"{{"type":"assistant","message":{{"model":"{model}","usage":{{"input_tokens":{tokens}}}}}}}"#
            );
            std::fs::write(sessions.join("s.jsonl"), reply + "\n").unwrap();
            claude.context(worktree, &home, "s").and_then(|c| c.window)
        };
        assert_eq!(window("claude-opus-5-5", 243_000), Some(1_000_000));
        assert_eq!(window("claude-opus-4-7", 30_000), Some(1_000_000));
        assert_eq!(window("claude-opus-4-5-20251101", 30_000), Some(200_000));
        assert_eq!(window("claude-sonnet-4-20250514", 30_000), Some(200_000));
        assert_eq!(window("some-other-model", 30_000), Some(200_000));
        // Given a 1M window with `[1m]`, which the record doesn't say.
        assert_eq!(window("claude-sonnet-4-5", 243_000), None);
    }

    /// The window a record gives stays, past it or not; Claude Code's switch to keep to 200k caps the model's.
    #[test]
    fn a_recorded_window_stays_and_the_cap_applies_to_declared_ones() {
        let spec = crate::manifest::TranscriptSpec {
            format: "claude".into(),
            home: ".claude".into(),
            home_env: None,
            data_env: None,
            context_window: Some(200_000),
            context_windows: [("claude-opus-5".to_string(), 1_000_000)].into(),
            context_window_cap_env: Some("X_DISABLE_1M".into()),
        };
        let context = |tokens, window| transcript::Context { tokens, window };
        assert_eq!(window_for(&spec, context(259_000, Some(258_400)), None, false), Some(258_400));
        assert_eq!(window_for(&spec, context(60_000, None), Some("claude-opus-5-5"), false), Some(1_000_000));
        assert_eq!(window_for(&spec, context(60_000, None), Some("claude-opus-5-5"), true), Some(200_000));
        assert_eq!(window_for(&spec, context(259_000, None), Some("other"), false), None);
        let on = |value: &str| Home::With(vec![("X_DISABLE_1M".into(), value.into())]).var_on("X_DISABLE_1M");
        assert!(on("1") && on("TRUE") && on(" yes") && !on("0") && !on(""));
    }

    #[test]
    fn permission_and_own_args_come_before_the_prompt() {
        let p = plugin(
            "prompt = \"argument\"\nseparator = \"--\"\nreview_args = [\"--plan\"]\n\
             [permissions]\nask = [\"--mode\", \"ask\"]\nfull = [\"--yolo\"]\nflags = [\"--approve\"]",
        );
        assert_eq!(p.permissions(), [Permission::Own, Permission::Ask, Permission::Full]);
        let model = ["--model".to_string(), "m".to_string()];
        let start = |role, permission, args| Start { role, permission, args, ..write("fix it") };
        let launch = p.launch(start(AgentRole::Writer, Permission::Full, &model));
        assert_eq!(launch.args, ["--yolo", "--model", "m", "--", "fix it"]);
        // 不能选的、按它自己设置的：什么都不加。
        assert_eq!(p.launch(start(AgentRole::Writer, Permission::Auto, &[])).args, ["--", "fix it"]);
        // 自己的参数里管权限的说了算（`--x=y` 也认）。
        let own = ["--mode=ask".to_string()];
        assert_eq!(p.launch(start(AgentRole::Writer, Permission::Full, &own)).args, ["--mode=ask", "--", "fix it"]);
        // 审阅者不加权限参数；带了管权限的参数时连用户的参数也不带，保证只读。
        assert_eq!(
            p.launch(start(AgentRole::Reviewer, Permission::Full, &model)).args,
            ["--model", "m", "--plan", "--", "fix it"]
        );
        let approve = ["--approve".to_string()];
        assert_eq!(p.launch(start(AgentRole::Reviewer, Permission::Full, &approve)).args, ["--plan", "--", "fix it"]);
    }

    /// A variable naming the trust file itself is followed, in both directions: the user's distrust there stays,
    /// and a new folder is trusted there (not in the default file the agent would not read).
    #[test]
    fn trust_follows_a_variable_naming_the_file() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n\
                    [trust]\nformat = \"trust-levels\"\nfile = \".x/trusted.json\"\n\
                    file_env = \"X_TRUSTED_PATH\"\nscope = \"worktree\"\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let dir = tempfile::tempdir().unwrap();
        let named = dir.path().join("elsewhere.json");
        let home = Home::User.with_vars([("X_TRUSTED_PATH".to_string(), named.display().to_string())]);
        let repo = dir.path().join("repo");
        let read = || std::fs::read_to_string(&named).unwrap();
        // Distrusted by the user in the named file: nothing is added.
        let parent = dir.path().join("w");
        let worktree = parent.join("1-x");
        std::fs::create_dir_all(&worktree).unwrap();
        // The folder as it is recorded (on Windows without `\\?\`), and JSON written by serde, not by hand.
        let distrusted = serde_json::json!({ trust::real_path(&parent).display().to_string(): "DO_NOT_TRUST" });
        std::fs::write(&named, distrusted.to_string()).unwrap();
        p.trust(&home, &worktree, &repo).unwrap();
        let after: serde_json::Value = serde_json::from_str(&read()).unwrap();
        assert_eq!(after, distrusted, "the user's distrust is kept as it was, nothing added");
        // A new task folder elsewhere: trusted in the named file.
        let other = dir.path().join("v/2-y");
        std::fs::create_dir_all(&other).unwrap();
        p.trust(&home, &other, &repo).unwrap();
        assert!(read().contains("2-y"), "{}", read());
        // Closed: only once the folder is gone is its record removed, from the named file too.
        p.forget_trust(&home, &other).unwrap();
        assert!(read().contains("2-y"), "still there: {}", read());
        std::fs::remove_dir(&other).unwrap();
        p.forget_trust(&home, &other).unwrap();
        assert!(!read().contains("2-y"), "{}", read());
    }

    /// A relative path in that variable is read from the task's folder, where the agent runs, not from where
    /// Duolo runs.
    #[test]
    fn a_relative_trust_file_is_the_one_in_the_task_folder() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n\
                    [trust]\nformat = \"trust-levels\"\nfile = \".x/trusted.json\"\n\
                    file_env = \"X_TRUSTED_PATH\"\nscope = \"worktree\"\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let name = format!("duolo-test-trusted-{}.json", std::process::id());
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("1-x");
        std::fs::create_dir_all(&worktree).unwrap();
        let here = std::env::current_dir().unwrap().join(&name);
        std::fs::write(&here, "{}").unwrap();
        std::fs::write(worktree.join(&name), "{}").unwrap();
        let home = Home::User.with_vars([("X_TRUSTED_PATH".to_string(), name.clone())]);
        let granted = p.trust(&home, &worktree, dir.path());
        let untouched = std::fs::read_to_string(&here).unwrap();
        std::fs::remove_file(&here).unwrap();
        granted.unwrap();
        assert_eq!(untouched, "{}", "the file next to Duolo is not the agent's");
        assert!(std::fs::read_to_string(worktree.join(&name)).unwrap().contains("1-x"));
    }

    /// The session list runs with the agent's own variables (where it keeps its sessions).
    #[cfg(unix)]
    #[test]
    fn the_session_list_runs_with_the_agents_variables() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("1-x");
        std::fs::create_dir_all(&worktree).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
        let listing =
            serde_json::json!([{"id": "s-1", "dir": worktree.display().to_string(), "at": now as u64 + 1000}]);
        let elsewhere = dir.path().join("sessions.json");
        std::fs::write(&elsewhere, listing.to_string()).unwrap();
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"sh\"\n\
                    [session_list]\nargs = [\"-c\", \"cat \\\"$X_HOME/sessions.json\\\"\"]\n\
                    id = \"id\"\ndirectory = \"dir\"\ncreated = \"at\"\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let home = Home::User.with_vars([("X_HOME".to_string(), dir.path().display().to_string())]);
        let watch = p.watch(&worktree, &home, Sessions::default(), Vec::new()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while watch.session().is_none() {
            assert!(std::time::Instant::now() < deadline, "the list was not read with X_HOME");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(watch.session().as_deref(), Some("s-1"));
    }

    /// The variables the agent is started without are not passed to its session list either (HOME here, which
    /// the test's own environment has: the list answers only without it).
    #[cfg(unix)]
    #[test]
    fn the_session_list_goes_without_the_removed_variables() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("1-x");
        std::fs::create_dir_all(&worktree).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
        let listing =
            serde_json::json!([{"id": "s-1", "dir": worktree.display().to_string(), "at": now as u64 + 1000}]);
        std::fs::write(dir.path().join("sessions.json"), listing.to_string()).unwrap();
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"sh\"\n\
                    [session_list]\nargs = [\"-c\", \"test -z \\\"$HOME\\\" && cat \\\"$X_HOME/sessions.json\\\"\"]\n\
                    id = \"id\"\ndirectory = \"dir\"\ncreated = \"at\"\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let home = Home::User.with_vars([("X_HOME".to_string(), dir.path().display().to_string())]);
        let watch = p.watch(&worktree, &home, Sessions::default(), vec!["HOME".into()]).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while watch.session().is_none() {
            assert!(std::time::Instant::now() < deadline, "the list still had HOME");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Chat mode passes the terminal's instructions unless `[chat]` says otherwise.
    #[test]
    fn chat_instructions_follow_the_terminal_unless_declared() {
        let chat = |extra: &str| {
            let text = format!(
                "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[start]\n\
                 instructions_args = [\"--system\", \"{{instructions}}\"]\n[chat]\nprotocol = \"acp\"\n{extra}"
            );
            Plugin::new(Manifest::parse(&text).unwrap(), None).chat_instructions_args("hi")
        };
        assert_eq!(chat(""), ["--system", "hi"]);
        assert!(chat("instructions_args = []").is_empty());
        assert_eq!(chat("instructions_args = [\"--append\", \"{instructions}\"]"), ["--append", "hi"]);
    }

    /// An agent that reads its permission mode from the environment (DeepSeek Harness).
    #[test]
    fn permission_levels_can_set_the_environment() {
        let p = plugin(
            "review_env = { MODE = \"read-only\" }\nenv = { QUIET = \"1\" }\n\
             [permissions.env]\nask = { MODE = \"workspace-write\" }\nfull = { MODE = \"danger-full-access\" }",
        );
        assert_eq!(p.permissions(), [Permission::Own, Permission::Ask, Permission::Full]);
        let start = |role, permission| Start { role, permission, ..write("fix it") };
        let env = |role, permission| p.launch(start(role, permission)).env;
        let pair = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(env(AgentRole::Writer, Permission::Full), [pair("QUIET", "1"), pair("MODE", "danger-full-access")]);
        assert_eq!(env(AgentRole::Writer, Permission::Own), [pair("QUIET", "1")]);
        assert_eq!(env(AgentRole::Reviewer, Permission::Full), [pair("QUIET", "1"), pair("MODE", "read-only")]);
    }

    fn plugin(start: &str) -> Plugin {
        let text = format!("schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[start]\n{start}");
        Plugin::new(Manifest::parse(&text).unwrap(), None)
    }

    #[test]
    fn images_in_terminal_messages_go_as_declared() {
        let images = [std::path::PathBuf::from("/d/a.png"), std::path::PathBuf::from("/d/b.jpg")];
        assert_eq!(plugin("").with_image_refs(" Look ", &images), "Look /d/a.png /d/b.jpg");
        assert_eq!(plugin("image_ref = \"@{path}\"").with_image_refs("", &images[..1]), "@/d/a.png");
    }

    fn write(prompt: &str) -> Start<'_> {
        Start {
            role: AgentRole::Writer,
            resume: false,
            session: None,
            hooks: None,
            prompt: Some(prompt),
            instructions: None,
            permission: Permission::Own,
            args: &[],
        }
    }

    #[test]
    fn prompts_are_never_read_as_options() {
        let args = |start: &str, prompt: &str| plugin(start).launch_as(write(prompt), false).args;
        assert_eq!(args("separator = \"--\"", "- fix it"), ["--", "- fix it"]);
        // 不支持 `--` 的：前面加个空格，意思不变，也不会被当成选项。
        assert_eq!(args("", "- fix it"), [" - fix it"]);
        assert_eq!(args("", "fix it"), ["fix it"]);
        assert_eq!(args("prompt = \"flag\"\nprompt_flag = \"--prompt=\"", "- fix it"), ["--prompt=- fix it"]);
    }

    #[test]
    fn prompt_can_be_pasted_instead() {
        let pasted = plugin("prompt = \"paste\"\nargs = [\"-v\"]").launch_as(write("a\nb"), false);
        assert_eq!(
            pasted,
            Launch { program: "x".into(), args: vec!["-v".into()], paste: Some("a\nb".into()), env: Vec::new() }
        );
        // 批处理文件带不了换行，不管声明怎么写。
        for start in ["separator = \"--\"", "prompt = \"flag\"\nprompt_flag = \"--prompt=\""] {
            let batch = plugin(start).launch_as(write("a\nb"), true);
            assert_eq!((batch.args.len(), batch.paste.as_deref()), (0, Some("a\nb")));
        }
    }

    #[test]
    fn resuming_does_not_repeat_the_prompt() {
        let p = plugin("resume_args = [\"-c\"]\nreview_args = [\"--ro\"]");
        let start = Start {
            role: AgentRole::Reviewer,
            resume: true,
            session: None,
            hooks: None,
            prompt: Some("again"),
            instructions: None,
            permission: Permission::Own,
            args: &[],
        };
        assert_eq!(p.launch_as(start, false).args, ["--ro", "-c"]);
    }

    #[test]
    fn resumes_the_known_session() {
        let p = plugin("resume_args = [\"-c\"]\nresume_session_args = [\"-r\", \"{session}\"]");
        let start = |session| Start {
            role: AgentRole::Writer,
            resume: true,
            session,
            hooks: None,
            prompt: None,
            instructions: None,
            permission: Permission::Own,
            args: &[],
        };
        assert_eq!(p.launch_as(start(Some("ab-12")), false).args, ["-r", "ab-12"]);
        assert_eq!(p.launch_as(start(None), false).args, ["-c"], "还不知道编号时恢复最近的");
        // 没写按编号怎么恢复的插件，有编号也只能恢复最近的。
        assert_eq!(plugin("resume_args = [\"-c\"]").launch_as(start(Some("ab-12")), false).args, ["-c"]);
        // config.toml 里只改了 resume_args：按编号的不再用插件的。
        let changed = p.with(&AgentOverride { resume_args: Some(vec!["--last".into()]), ..Default::default() });
        assert_eq!(changed.launch_as(start(Some("ab-12")), false).args, ["--last"]);
    }

    #[test]
    fn fresh_start_can_take_our_session_id() {
        let p = plugin("separator = \"--\"\nsession_id_args = [\"--session-id\", \"{session}\"]");
        let start = Start {
            role: AgentRole::Writer,
            resume: false,
            session: Some("u-1"),
            hooks: None,
            prompt: Some("- fix"),
            instructions: None,
            permission: Permission::Own,
            args: &[],
        };
        assert_eq!(p.launch_as(start, false).args, ["--session-id", "u-1", "--", "- fix"]);
        assert!(p.assigns_session() && !plugin("").assigns_session());
        let off = p.with(&AgentOverride { session_id_args: Some(Vec::new()), ..Default::default() });
        assert_eq!(off.launch_as(start, false).args, ["--", "- fix"], "config.toml 里可以关掉");
    }

    #[test]
    fn some_args_cannot_be_replaced() {
        let p = plugin("always_args = [\"--quiet\"]\nargs = [\"-v\"]");
        let start = Start {
            role: AgentRole::Writer,
            resume: false,
            session: None,
            hooks: None,
            prompt: None,
            instructions: None,
            permission: Permission::Own,
            args: &[],
        };
        assert_eq!(p.launch_as(start, false).args, ["-v", "--quiet"]);
        let changed = p.with(&AgentOverride { args: Some(vec!["--model".into(), "x".into()]), ..Default::default() });
        assert_eq!(changed.launch_as(start, false).args, ["--model", "x", "--quiet"], "config.toml 的 args 换不掉它");
    }

    #[test]
    fn instructions_go_before_the_prompt() {
        let p = plugin("instructions_args = [\"--append\", \"{instructions}\"]\nseparator = \"--\"");
        let start = Start {
            role: AgentRole::Writer,
            resume: false,
            session: None,
            hooks: None,
            prompt: Some("go"),
            instructions: Some("use duolo"),
            permission: Permission::Own,
            args: &[],
        };
        assert_eq!(p.launch_as(start, false).args, ["--append", "use duolo", "--", "go"]);
        assert!(!p.launch_as(start, true).args.contains(&"use duolo".to_string()), "批处理文件不带");
        assert!(plugin("").instructions_args("x").is_empty());
    }

    #[test]
    fn hooks_follow_the_version() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n\
                    [hooks]\nformat = \"claude\"\nargs = [\"--settings\", \"{settings}\"]\n\
                    events = { SessionStart = \"1.0.62\", PermissionRequest = \"2.0.45\" }\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let events = |version| {
            let settings: serde_json::Value = serde_json::from_str(&p.hook_settings("h", Some(version))?).ok()?;
            Some(settings["hooks"].as_object()?.keys().cloned().collect::<Vec<_>>())
        };
        assert_eq!(events("2.1.0").unwrap(), ["PermissionRequest", "SessionStart"]);
        assert_eq!(events("1.0.70").unwrap(), ["SessionStart"], "旧版不认识的事件不装");
        assert_eq!(events("1.0.1"), None);
        assert_eq!(p.hook_settings("h", None), None, "读不出版本时不装");
        let start = Start {
            role: AgentRole::Writer,
            resume: false,
            session: None,
            hooks: Some("/h/s.json"),
            prompt: Some("go"),
            instructions: None,
            permission: Permission::Own,
            args: &[],
        };
        assert_eq!(p.launch_as(start, false).args, ["--settings", "/h/s.json", "go"]);
    }

    #[test]
    fn native_review_keeps_the_sandbox_and_respects_a_custom_command() {
        let text = r#"schema = 1
id = "x"
name = "X"
command = "x"
[review]
args = ["run", "--read-only"]
self_review_args = ["inspect"]
stream = "codex"
[review.features]
list = ["list"]
allow = []
disable = ["--disable", "{feature}"]
"#;
        let base = Plugin::new(Manifest::parse(text).unwrap(), None);
        let mut expected = base.review().unwrap();
        expected.argv.push("inspect".to_owned());
        assert!(expected.features.is_some());
        assert_eq!(base.self_review(), Some(expected));
        let custom = base.with(&AgentOverride { review_command: Some(vec!["other".into()]), ..Default::default() });
        assert!(!custom.supports_self_review());
        assert!(custom.self_review().is_none());
        assert!(custom.review_stream().is_none());
    }

    #[test]
    fn changing_one_setting_keeps_the_rest() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n\
                    [start]\nresume_args = [\"-c\"]\nseparator = \"--\"\n[review]\nargs = [\"-p\"]\n[install]\ndefault = \"i\"\n";
        let base = Plugin::new(Manifest::parse(text).unwrap(), None);
        let moved = base.clone().with(&AgentOverride { command: Some("/opt/x".into()), ..Default::default() });
        assert_eq!(moved.manifest.start.resume_args, ["-c"]);
        assert_eq!(moved.review().unwrap().argv, ["/opt/x", "-p"], "审阅也用换过的命令");
        assert_eq!(moved.install(), "i");

        let custom = base.with(&AgentOverride {
            resume_args: Some(Vec::new()),
            review_command: Some(vec!["my-review".into()]),
            ..Default::default()
        });
        assert!(custom.manifest.start.resume_args.is_empty(), "写成空的就是空的");
        assert_eq!(custom.review().unwrap(), OneShot::from(vec!["my-review".to_string()]));
    }

    #[test]
    fn account_and_desktop_apps() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Toy.app");
        std::fs::create_dir(&app).unwrap();
        std::env::set_var("DUOLO_TEST_APPS", dir.path());
        let paths = "[\"/nowhere/Toy.app\", \"{DUOLO_TEST_APPS}/Toy.app\", \"{DUOLO_NO_SUCH_VAR}/Toy.app\"]";
        let text = format!(
            "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[account]\nstatus_args = [\"auth\", \"status\"]\n\
             login_args = [\"login\"]\napps = [{{ name = \"Toy\", macos = {paths}, windows = {paths}, linux = {paths} }}]\n"
        );
        let p = Plugin::new(Manifest::parse(&text).unwrap(), None);
        assert_eq!(p.installed_app(), Some("Toy"));
        assert_eq!(p.account_status().unwrap().argv, ["x", "auth", "status"]);
        assert_eq!(p.login_args().unwrap(), ["login"]);
        assert_eq!(expand("{DUOLO_NO_SUCH_VAR}/a"), std::path::PathBuf::new(), "没有这个变量时整个路径不算");
        assert!(expand("~/Apps/Toy.app").starts_with(process::home_dir()));
        // 没写 [account] 的：不查登录，也不认客户端。
        assert!(plugin("").installed_app().is_none() && plugin("").account_status().is_none());
    }

    #[test]
    fn the_same_login_in_two_folders_is_listed_once() {
        use base64::Engine as _;
        let dir = tempfile::tempdir().unwrap();
        let sign_in = |folder: &Path, user: &str| {
            std::fs::create_dir_all(folder).unwrap();
            let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!("{{\"sub\":\"{user}\"}}"));
            let auth = format!("{{\"tokens\":{{\"account_id\":\"team\",\"id_token\":\"x.{claims}.y\"}}}}");
            std::fs::write(folder.join("auth.json"), auth).unwrap();
        };
        let own = dir.path().join("own");
        sign_in(&dir.path().join("default"), "alice");
        sign_in(&own.join("1"), "alice");
        sign_in(&own.join("2"), "bob");
        std::fs::create_dir_all(own.join("3")).unwrap();
        std::env::set_var("DUOLO_TEST_LOGINS", dir.path());
        let text =
            "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[account]\nhome_env = \"DUOLO_TEST_NO_HOME\"\n\
                    home = \"{DUOLO_TEST_LOGINS}/default\"\nusage = \"codex\"\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let ids: Vec<String> = p.accounts(&own, &Home::User).iter().map(Account::id).collect();
        // Alice's second folder goes; Bob's and the one not signed in stay.
        let folder = |n: &str| own.join(n).display().to_string();
        assert_eq!(ids, ["".to_string(), folder("2"), folder("3")]);
    }

    #[test]
    fn update_follows_its_own_updater() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[install]\ndefault = \"curl -fsSL https://x.dev/i.sh | sh\"\n\
                    bin_dirs = [\"~/.x/bin\"]\nupdate_args = [\"update\"]\nupdate_since = \"1.2.0\"\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        assert_eq!(p.update_command(Some("1.3.0")).unwrap(), ["x", "update"]);
        assert!(p.update_command(Some("1.1.9")).is_none(), "更旧的还没有这个命令");
        assert!(p.update_command(None).is_none(), "读不出版本时不冒险");
        assert_eq!(p.bin_dirs(), [process::home_dir().join(".x/bin")]);
        // `| sh` 写法在 Windows 上不能一键运行。
        assert_eq!(p.install_runnable().is_some(), !cfg!(windows));
        // 自己在 config.toml 里写的安装命令：装到哪、怎么升级还是插件说的。
        let changed = p.with(&AgentOverride { install: Some("npm i -g x".into()), ..Default::default() });
        assert_eq!(changed.install_runnable(), Some("npm i -g x"));
        assert_eq!(changed.update_command(Some("1.3.0")).unwrap(), ["x", "update"]);
    }
}
