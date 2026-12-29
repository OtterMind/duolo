//! 一个可以用的 Agent：声明加上用户在 config.toml 里的修改。

use duolo_core::process::{self, FeatureGate, OneShot};
use duolo_core::{AgentKind, AgentOverride, AgentRole, Permission, Surface};

use std::path::{Path, PathBuf};

use duolo_core::paths::same_folder;
use duolo_core::text::{is_older, version_in};

use crate::accounts::{self, Account};
use crate::hooks::{self, HookEvent};
use crate::manifest::{
    AskSpec, ChatEffort, HeadlessSpec, Keys, Manifest, PromptVia, Screen, TrustScope, TrustSpec, EFFORT, INSTRUCTIONS,
    INSTRUCTIONS_JSON, SESSION, SETTINGS,
};
use crate::transcript::{self, Home, Sessions, Watch};
use crate::trust;
use crate::usage::UsageLocation;

#[derive(Debug, Clone)]
pub struct Plugin {
    manifest: Manifest,
    icon: Option<String>,
    logo: Option<String>,
    package: Option<&'static str>,
    /// config.toml 里整条换掉的审阅命令。
    review_command: Option<Vec<String>>,
    /// An agent added in Settings: its icon as phones draw it (they have only the built-in ones).
    phone_icon: Option<duolo_core::wire::AgentIconOverview>,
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
    /// The model a writer runs on (`[models].args`); None: its own default.
    pub model: Option<&'a str>,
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
        let phone_icon = icon
            .as_deref()
            .filter(|_| manifest.added_in_settings)
            .and_then(|svg| crate::icon::shapes(&manifest.id, svg));
        Self { manifest, icon, logo: None, package: None, review_command: None, phone_icon }
    }

    pub(crate) fn with_logo(mut self, logo: Option<String>) -> Self {
        self.logo = logo;
        self
    }

    /// 套用 config.toml 里 `[agents.<id>]` 的修改，没写的沿用原来的。
    pub(crate) fn with(mut self, changes: &AgentOverride) -> Self {
        fn set<T: Clone>(target: &mut T, value: &Option<T>) {
            if let Some(value) = value {
                target.clone_from(value);
            }
        }
        set(&mut self.manifest.command, &changes.command);
        // A command the user named that is missing must not become another program, as in `Registry::load`.
        if let (true, Some(chat)) = (changes.command.is_some(), &mut self.manifest.chat) {
            chat.alone = false;
        }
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
            // The versions in it are the user's choice.
            own.matching = None;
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
        if self.manifest.hooks.is_some() || self.manifest.chat.as_ref().is_some_and(|c| c.minimum_version.is_some()) {
            process::probe(self.command(), &["--version".into()], std::time::Duration::from_secs(10));
        }
        if let Some(command) = self.lone_chat_command() {
            process::probe(command, &["--version".into()], std::time::Duration::from_secs(10));
        }
    }

    /// Read the cached version without running a process under the engine lock.
    pub fn version(&self) -> Option<String> {
        known_version(self.command())
    }

    /// The hook events `version` knows, each with the tools it is for. None without hooks, when the version can't
    /// be read (an older one refuses a whole settings file with an event it doesn't know) or it knows none.
    fn hook_targets(&self, version: Option<&str>) -> Option<Vec<hooks::HookTarget<'_>>> {
        let spec = self.manifest.hooks.as_ref()?;
        let version = version?;
        let events: Vec<_> = spec
            .events
            .iter()
            .filter(|(_, since)| !is_older(version, since))
            .map(|(e, _)| (e.as_str(), spec.matchers.get(e).map(String::as_str)))
            .collect();
        (!events.is_empty()).then_some(events)
    }

    /// The hook settings handed over at its start (`hooks.args`): running `command` on the events `version` knows.
    /// None when its hooks go into its own file instead (see [`Self::install_hooks`]), or as for `hook_targets`.
    pub fn hook_settings(&self, command: &str, version: Option<&str>) -> Option<String> {
        let spec = self.manifest.hooks.as_ref().filter(|s| s.file.is_none())?;
        let events = self.hook_targets(version)?;
        hooks::format(&spec.format).map(|f| f.settings(command, &events))
    }

    /// Its hooks go into its own hooks file (`hooks.file`): merges Duolo's in, running `program` (and records them
    /// as approved, `hooks.approve`). `home` is the agent's, with the variables it starts with (another account's
    /// config folder). False when it takes them otherwise, or as for `hook_targets`.
    pub fn install_hooks(
        &self,
        program: &Path,
        version: Option<&str>,
        home: &Home,
        worktree: &Path,
    ) -> anyhow::Result<bool> {
        let Some(spec) = self.manifest.hooks.as_ref() else { return Ok(false) };
        let Some(file) = &spec.file else { return Ok(false) };
        let Some(events) = self.hook_targets(version) else { return Ok(false) };
        let Some(format) = hooks::format(&spec.format) else { return Ok(false) };
        let path = home.config_file(file, spec.env.as_deref(), spec.env_file.as_deref(), worktree);
        let placed = format.install(&path, &hooks::shared_command(program), &events)?;
        if let Some(approval) = spec.approve.as_deref().and_then(hooks::approval) {
            let folder = path.parent().unwrap_or(Path::new("."));
            let record = spec.approve_file.as_ref().map(|name| folder.join(name));
            approval.approve(folder, &path, record.as_deref(), &placed)?;
        }
        Ok(true)
    }

    /// What Duolo uses from a hook event. An approval asked for a tool of `[ask]` (Qwen Code asks one before its
    /// question tool) is that form itself, shown as such: not an approval.
    pub fn hook_event(&self, event: &serde_json::Value) -> Option<HookEvent> {
        let found = hooks::format(&self.manifest.hooks.as_ref()?.format)?.parse(event)?;
        let asks = |tool: &str| self.ask().is_some_and(|a| a.tools.iter().any(|t| t == tool));
        match &found {
            HookEvent::Approval { tool, .. } if asks(tool) => None,
            _ => Some(found),
        }
    }

    /// Its questions to the user in its terminal (`[ask]`), answered by keys.
    pub fn ask(&self) -> Option<&AskSpec> {
        self.manifest.ask.as_ref()
    }

    /// The form a tool call asks (its input, from its `PreToolUse` hook), when it is one the keys can answer.
    pub fn form(&self, tool: &str, input: &serde_json::Value) -> Option<Vec<duolo_core::Question>> {
        let spec = self.ask().filter(|a| a.tools.iter().any(|t| t == tool))?;
        crate::ask::questions(spec, input)
    }

    /// Its screen shows a form that takes keys.
    pub fn form_ready(&self, screen: &str) -> bool {
        self.ask().is_some_and(|a| crate::ask::ready(a, screen))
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

    /// The part of the product found on this computer when its own command isn't, see `[install].part`. Looks through
    /// the PATH: not under the engine's lock.
    pub fn installed_part(&self) -> Option<&str> {
        // One that is enough for chat mode and still doesn't count is too old, or another product's.
        let other = |part: &str| self.lone_chat_command() == Some(part) && !self.recognizes_chat(part);
        self.manifest.install.part.as_deref().filter(|part| process::find(part).is_some() && !other(part))
    }

    /// The folders official install scripts put the command in; one naming a variable this system lacks is left out.
    /// On Windows also as the registry has the variable now: an installer run since Duolo started may have used it.
    pub fn bin_dirs(&self) -> Vec<std::path::PathBuf> {
        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        for dir in &self.manifest.install.bin_dirs {
            let now = expand_with(dir, |name| registry_var(name).or_else(|| own_var(name)));
            for dir in [expand(dir), now] {
                if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        dirs
    }

    /// Its command is the one a desktop app carries (found nowhere else): updating it there isn't the user's to do,
    /// and installing the CLI of their own puts a newer one ahead of it (as Orca does).
    pub fn runs_from_app(&self) -> bool {
        self.has_app_commands() && process::found_in_app(self.command())
    }

    /// Updated by installing it again rather than with its own updater: the command a desktop app carries (the
    /// user's own CLI goes ahead of it), or one that says so (`[install].update_reinstalls`).
    pub fn updates_by_installing(&self) -> bool {
        (self.manifest.install.update_reinstalls && self.install_runnable().is_some()) || self.runs_from_app()
    }

    /// Desktop apps may carry the command, see `[install].bundled`.
    pub fn has_app_commands(&self) -> bool {
        !self.manifest.install.bundled.is_empty()
    }

    /// Where desktop apps carry the command, see `[install].bundled`; those this system can't have are left out.
    pub fn app_commands(&self) -> Vec<std::path::PathBuf> {
        self.manifest.install.bundled.iter().map(|d| expand(d)).filter(|d| !d.as_os_str().is_empty()).collect()
    }

    /// Where desktop apps carry the program for chat mode, see `[chat].bundled`, as [`Plugin::app_commands`].
    pub fn app_chat_commands(&self) -> Vec<std::path::PathBuf> {
        let bundled = self.manifest.chat.as_ref().map(|c| c.bundled.as_slice()).unwrap_or_default();
        bundled.iter().map(|d| expand(d)).filter(|d| !d.as_os_str().is_empty()).collect()
    }

    /// The packages of its install command to match with each other, see `[install].matching`.
    pub fn matching(&self) -> Option<&crate::manifest::MatchingSpec> {
        self.manifest.install.matching.as_ref()
    }

    /// The command that brings the copy it runs from to `installed`, the version just installed
    /// (`[install].copy`); None when it has no copy, or one as new. Reads a file.
    pub fn copy_update(&self, installed: &str) -> Option<Vec<String>> {
        let spec = self.manifest.install.copy.as_ref()?;
        let file = spec.package_json.iter().map(|p| expand(p)).find(|p| !p.as_os_str().is_empty())?;
        let package: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        let older = is_older(package.get("version")?.as_str()?, installed);
        older.then(|| spec.update.iter().map(|arg| arg.replace("{version}", installed)).collect())
    }

    /// The same agent, installed with `command`.
    pub(crate) fn installed_with(&self, command: String) -> Self {
        let mut plugin = self.clone();
        let install = &mut plugin.manifest.install;
        install.default = command;
        (install.macos, install.windows, install.linux) = (None, None, None);
        plugin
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

    /// The account uses a model provider of the user's own (see `[account].own_provider`): it needs no sign-in.
    pub fn uses_own_provider(&self, account: &Account) -> bool {
        let Some(spec) = self.manifest.account.as_ref().and_then(|a| a.own_provider.as_ref()) else { return false };
        let Some(folder) = self.account_folder(account) else { return false };
        let Ok(text) = std::fs::read_to_string(folder.join(&spec.file)) else { return false };
        let Ok(config) = text.parse::<toml::Table>() else { return false };
        config.get(&spec.key).and_then(toml::Value::as_str).is_some_and(|v| !spec.builtin.iter().any(|b| b == v))
    }

    /// The account's folder: its own, or for the default one where `home_env` points, else `home`.
    fn account_folder(&self, account: &Account) -> Option<std::path::PathBuf> {
        if let Some(dir) = &account.dir {
            return Some(dir.clone());
        }
        let spec = self.manifest.account.as_ref()?;
        let from_env = spec.home_env.as_deref().and_then(process::var_os).filter(|v| !v.is_empty());
        from_env.map(std::path::PathBuf::from).or_else(|| spec.home.as_deref().map(expand))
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
        let mut found = self.account_folders(own_root, home);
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

    /// Every folder it is signed in from, the default first, each once: unlike [`Plugin::accounts`], one login in
    /// two folders is two, for what is kept in each folder rather than shared by the login (its sessions).
    pub fn account_folders(&self, own_root: &Path, home: &Home) -> Vec<Account> {
        let mut found = vec![Account::default_account()];
        let Some(spec) = self.manifest.account.as_ref().filter(|a| a.home_env.is_some()) else { return found };
        found.extend(accounts::own(own_root));
        if matches!(home, Home::User) {
            for app in &spec.import {
                found.extend(accounts::imported(app, expand));
            }
        }
        // The same folder once (an imported path that is also one of Duolo's own).
        let mut seen = std::collections::HashSet::new();
        found.retain(|a| seen.insert(a.id()));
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
        let default = spec.home.as_deref().map(expand).unwrap_or_else(|| home.home());
        let mut env = self.start_env();
        env.extend(home.vars());
        env.extend(self.account_vars(account));
        Some(UsageLocation { explicit, default, command: self.command().to_string(), env, env_remove: Vec::new() })
    }

    /// The variables its review runs with from the user's settings file (`[review] settings_env`) for `account`:
    /// none for a review command of the user's own, or when the file is missing or unreadable.
    pub fn review_settings_env(&self, home: &Home, account: &Account, cwd: &Path) -> Vec<(String, String)> {
        let Some(file) = self.manifest.review.as_ref().and_then(|s| s.settings_env.as_deref()) else {
            return Vec::new();
        };
        if self.review_command.is_some() {
            return Vec::new();
        }
        let Some(dir) = self.config_dir(home, account, cwd) else { return Vec::new() };
        settings_env(&dir.join(file))
    }

    /// The account's config folder: its own, else the one the agent's variable names, else the default.
    fn config_dir(&self, home: &Home, account: &Account, cwd: &Path) -> Option<PathBuf> {
        if let Some(dir) = &account.dir {
            return Some(dir.clone());
        }
        let spec = self.manifest.account.as_ref()?;
        if let Home::At(root) = home {
            return Some(root.clone());
        }
        spec.home_env.as_deref().and_then(|var| home.env_path(var, cwd)).or_else(|| spec.home.as_deref().map(expand))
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

    /// Where that desktop app can be started from: a `.app` on macOS, a program elsewhere. None when only its folder
    /// says it is installed (a Windows Store app's `Packages` folder), which opening would only show.
    pub fn installed_app_path(&self) -> Option<std::path::PathBuf> {
        let apps = &self.manifest.account.as_ref()?.apps;
        let opens = |p: &std::path::Path| if cfg!(target_os = "macos") { p.exists() } else { p.is_file() };
        apps.iter().flat_map(|app| app.paths().iter().map(|p| expand(p))).find(|p| opens(p))
    }

    /// 单色的 SVG 图标。
    pub fn icon(&self) -> Option<&str> {
        self.icon.as_deref()
    }

    /// Optional multicolor SVG logo used on desktop surfaces.
    pub fn logo(&self) -> Option<&str> {
        self.logo.as_deref()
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
    /// does not know it. A setting passed through a general option (Codex's `-c developer_instructions=…`) is named
    /// by its key: the general option is refused for other reasons too.
    pub fn instructions_option(&self) -> Option<&str> {
        option_name(&self.manifest.start.instructions_args, "{instructions")
    }

    /// Its command is found on this computer (it may still not run), or the program that is enough for chat mode.
    pub fn is_installed(&self) -> bool {
        process::find(self.command()).is_some()
            || self.lone_chat_command().is_some_and(|c| process::find(c).is_some() && self.recognizes_chat(c))
    }

    /// [`Plugin::is_installed`] as last looked up (`process::find_known`): for every agent at once, or under the
    /// engine's lock.
    pub fn known_installed(&self) -> bool {
        process::find_known(self.command()).is_some() || self.chats_alone()
    }

    /// The program chat mode runs.
    pub fn chat_command(&self) -> &str {
        self.manifest.chat.as_ref().and_then(|c| c.command.as_deref()).unwrap_or(self.command())
    }

    /// The program that is enough to use it in chat mode without the terminal's command, see `[chat].alone`.
    pub fn lone_chat_command(&self) -> Option<&str> {
        self.manifest.chat.as_ref().filter(|c| c.alone)?.command.as_deref()
    }

    /// On this computer it only chats: the terminal's command is missing, the program for chat mode is there
    /// (`[chat].alone`). As last looked up, like [`Plugin::known_installed`].
    pub fn chats_alone(&self) -> bool {
        self.lone_chat_command().is_some_and(|c| {
            process::find_known(self.command()).is_none() && process::find_known(c).is_some() && self.recognizes_chat(c)
        })
    }

    /// `command` isn't known to be too old for chat mode, or another product's of the same name (FreeSurfer has a
    /// `dsh` too): one that was asked and told no version. One not asked yet passes.
    fn recognizes_chat(&self, command: &str) -> bool {
        let minimum = self.chat_minimum_version();
        process::probed(command, &["--version".to_string()])
            .is_none_or(|out| version_in(&out).is_some_and(|v| minimum.is_none_or(|min| !is_older(&v, min))))
    }

    /// The oldest version of [`Plugin::chat_command`] that works, see `[chat].minimum_version`.
    pub fn chat_minimum_version(&self) -> Option<&str> {
        self.manifest.chat.as_ref()?.minimum_version.as_deref()
    }

    /// The programs that tell whether it is installed.
    pub fn commands(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.command()).chain(self.lone_chat_command())
    }

    /// Its first message goes in as it starts (an argument or an option), not pasted once its screen is ready.
    pub fn takes_first_message(&self) -> bool {
        self.manifest.start.prompt != PromptVia::Paste && !process::runs_through_cmd(self.command())
    }

    /// 在终端里启动它的命令。
    pub fn launch(&self, start: Start<'_>) -> Launch {
        // A Windows batch file goes through cmd.exe, which cannot carry line breaks and mangles special characters
        // (an npm shim does not: node is started directly).
        self.launch_as(start, process::runs_through_cmd(self.command()))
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
        // The user's own arguments that pick a model win, as with the permission.
        if let Some(model) = start.model.filter(|_| start.role == AgentRole::Writer && !self.sets_model(start.args)) {
            args.extend(self.model_args(model));
        }
        // 批处理文件经过 cmd.exe，带不了长句子，不带。
        if let Some(text) = start.instructions.filter(|_| !batch) {
            args.extend(self.instructions_args(text));
        }
        if let (Some(file), Some(spec)) = (start.hooks, &self.manifest.hooks) {
            args.extend(spec.args.iter().map(|a| a.replace(SETTINGS, file)));
            if let Some(server) = &spec.private_server {
                let selected = args.iter().any(|arg| {
                    let flag = arg.split('=').next().unwrap_or(arg);
                    flag == server.flag || flag == server.server_flag
                });
                if !selected && self.version().is_some_and(|v| !is_older(&v, &server.since)) {
                    args.push(server.flag.clone());
                }
            }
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
    /// (`review_args` or `review_env`), and has a terminal interface here.
    pub fn reviews_in_terminal(&self) -> bool {
        let start = &self.manifest.start;
        (!start.review_args.is_empty() || !start.review_env.is_empty()) && !self.chat_only()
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

    /// Its tools that run a shell command, as its records name them (`[transcript].command_tools`).
    pub fn command_tools(&self) -> &[String] {
        self.manifest.transcript.as_ref().map_or(&[], |t| &t.command_tools)
    }

    /// It can be started on a chosen model in the terminal (`[models]`).
    pub fn picks_model(&self) -> bool {
        self.manifest.models.as_ref().is_some_and(|spec| match &spec.until {
            // Until its version is known (read at startup, in the background) none is passed: an agent that refuses
            // the option exits on it, one that takes it only starts on its default this once.
            Some(until) => self.version().is_some_and(|v| is_older(&v, until)),
            None => true,
        })
    }

    /// The arguments starting it on `model` in the terminal; empty when it can't pick one there.
    pub fn model_args(&self, model: &str) -> Vec<String> {
        if !self.picks_model() || !is_model_name(model) {
            return Vec::new();
        }
        let args = self.manifest.models.iter().flat_map(|m| &m.args);
        args.map(|a| a.replace(crate::manifest::MODEL, model)).collect()
    }

    /// The user's own arguments already pick a model (`[models].args` or `flags`).
    pub fn sets_model(&self, args: &[String]) -> bool {
        let Some(spec) = &self.manifest.models else { return false };
        let known: Vec<&str> =
            spec.args.iter().chain(&spec.flags).map(String::as_str).filter(|a| a.starts_with('-')).collect();
        args.iter().any(|a| known.contains(&a.split('=').next().unwrap_or(a)))
    }

    /// A session picked up again stays on its last model unless one is named (`[models].resume_keeps_model`).
    pub fn resume_keeps_model(&self) -> bool {
        self.manifest.models.as_ref().is_some_and(|m| m.resume_keeps_model)
    }

    /// The settings file that sets its default model (`[models].settings`), with its data in `home`.
    pub fn model_settings_file(&self, home: &Home) -> Option<std::path::PathBuf> {
        let file = self.manifest.models.as_ref()?.settings.as_deref()?;
        let spec = self.manifest.transcript.as_ref()?;
        Some(home.data_dir(&spec.home, &transcript_envs(spec), &home.home()).join(file))
    }

    /// The model a settings file names in `[models].settings_key`. Reads the file.
    fn model_in(&self, file: &Path) -> Option<String> {
        let key = self.manifest.models.as_ref()?.settings_key.as_deref()?;
        let text = std::fs::read_to_string(file).ok()?;
        let model = if file.extension().is_some_and(|e| e == "toml") {
            text.parse::<toml::Table>().ok()?.get(key)?.as_str().map(str::to_string)
        } else {
            serde_json::from_str::<serde_json::Value>(&text).ok()?[key].as_str().map(str::to_string)
        };
        model.filter(|m| !m.is_empty())
    }

    /// Marks the model set in the settings file `file` as the default of `models`, where the agent's list doesn't
    /// (`[models].settings_key`). Reads the file.
    pub fn mark_configured_model(&self, file: &Path, models: &mut Vec<duolo_core::models::ModelInfo>) {
        if models.iter().any(|m| m.default) {
            return;
        }
        let Some(set) = self.model_in(file) else { return };
        // A name it doesn't list says nothing: it can't be told from an id.
        if let Some(id) = models.iter().find(|m| m.id == set || m.name == set).map(|m| m.id.clone()) {
            duolo_core::models::set_default(models, &id, None);
        }
    }

    /// The default model the project in `folder` sets for itself (`[models].project_settings`). Reads the files.
    pub fn project_model(&self, folder: &Path) -> Option<String> {
        let files = &self.manifest.models.as_ref()?.project_settings;
        files.iter().rev().find_map(|file| self.model_in(&folder.join(file))).filter(|m| is_model_name(m))
    }

    /// The selected surface can use the effort levels listed for a model.
    pub fn picks_effort(&self, chat: bool) -> bool {
        let Some(spec) = &self.manifest.models else { return false };
        if chat {
            spec.chat_effort.is_some()
        } else {
            !spec.effort_args.is_empty()
        }
    }

    /// Its chat driver sends the level with each turn and checks it against the session's model itself.
    pub fn chat_checks_effort(&self) -> bool {
        self.manifest.models.as_ref().is_some_and(|spec| spec.chat_effort == Some(ChatEffort::Protocol))
    }

    /// An explicit level wins. For a general configuration flag, match only the key it sets.
    pub fn sets_effort(&self, args: &[String]) -> bool {
        let Some(spec) = &self.manifest.models else { return false };
        let Some(name) = option_name(&spec.effort_args, EFFORT) else { return false };
        if name.starts_with('-') {
            return args.iter().any(|a| a.split('=').next() == Some(name));
        }
        let short = spec.effort_args.iter().find(|a| a.starts_with('-') && a.len() == 2);
        args.iter().any(|a| {
            // Accept a separate key=value, --option=key=value and -okey=value.
            let value = match a.split_once('=') {
                Some((flag, rest)) if flag.starts_with('-') && rest.contains('=') => rest,
                _ => short.and_then(|flag| a.strip_prefix(flag)).unwrap_or(a),
            };
            value.split_once('=').is_some_and(|(key, _)| key.trim() == name)
        })
    }

    /// Arguments to add before the prompt or resume subcommand. Some chat protocols take effort per turn.
    pub fn effort_args(&self, effort: &str, extra_args: &[String], chat: bool) -> Vec<String> {
        let Some(spec) = &self.manifest.models else { return Vec::new() };
        if (chat && spec.chat_effort != Some(ChatEffort::Args)) || self.sets_effort(extra_args) {
            return Vec::new();
        }
        // A catalog token must never become an extra option or a structured configuration value.
        if effort.is_empty()
            || effort.starts_with('-')
            || !effort.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return Vec::new();
        }
        spec.effort_args.iter().map(|arg| arg.replace(EFFORT, effort)).collect()
    }

    /// The ids its chat protocol reports can be passed in the terminal too (`[models].chat_ids`). An agent without
    /// `[models]` has no terminal use for them.
    pub fn chat_model_ids(&self) -> bool {
        self.manifest.models.as_ref().is_some_and(|m| m.chat_ids.unwrap_or(true))
    }

    /// The command listing its models (`[models].list`), with its start environment; None when it has none.
    pub fn model_list(&self) -> Option<OneShot> {
        let args = &self.manifest.models.as_ref()?.list;
        (!args.is_empty()).then(|| OneShot {
            argv: std::iter::once(self.command().to_string()).chain(args.iter().cloned()).collect(),
            env: self.start_env(),
            ..Default::default()
        })
    }

    pub fn model_list_input(&self) -> Option<&str> {
        self.manifest.models.as_ref()?.list_stdin.as_deref()
    }

    pub fn acp_model_list(&self) -> Option<&str> {
        self.manifest.models.as_ref()?.acp_list.as_deref()
    }

    /// A provider configured by the user may serve models absent from the built-in catalog.
    pub fn strict_models(&self, account: &Account) -> bool {
        self.manifest.models.as_ref().is_some_and(|m| m.strict) && !self.uses_own_provider(account)
    }

    /// The models in what [`Plugin::model_list`] printed.
    pub fn parse_models(&self, output: &str) -> Vec<duolo_core::models::ModelInfo> {
        let format = self.manifest.models.as_ref().map(|m| m.format).unwrap_or_default();
        crate::manifest::parse_models(format, output)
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
        fill_instructions(&self.manifest.start.instructions_args, text)
    }

    /// The instructions file it reads from its working directory (`[start].instructions_file`).
    pub fn instructions_file(&self) -> Option<&str> {
        self.manifest.start.instructions_file.as_deref()
    }

    /// How Duolo's instructions reach it in chat mode (`chat`) or in its terminal, by what it declares. An
    /// instructions file counts only where the folder is Duolo's own (Duolo Bot's). Options don't count through a
    /// Windows batch file, which carries none (see [`Plugin::launch`]).
    pub fn instructions_via(&self, chat: bool) -> InstructionsVia {
        let args = match (&self.manifest.chat, chat) {
            (Some(spec), true) => spec.instructions_args.as_ref().unwrap_or(&self.manifest.start.instructions_args),
            _ => &self.manifest.start.instructions_args,
        };
        let meta = chat && self.manifest.chat.as_ref().is_some_and(|c| c.instructions_meta.is_some());
        match () {
            _ if !args.is_empty() && !process::known_through_cmd(self.command()) => InstructionsVia::Options,
            _ if meta => InstructionsVia::Meta,
            _ if self.instructions_file().is_some() => InstructionsVia::File,
            _ => InstructionsVia::Message,
        }
    }

    /// How it runs as Duolo Bot, which works from the instructions it is given: where they reach it best (chat
    /// mode on a tie), and how they do.
    pub fn bot_surface(&self) -> (Surface, InstructionsVia) {
        let chat = self.chat().is_some().then(|| (Surface::Chat, self.instructions_via(true)));
        let terminal = (!self.chat_only()).then(|| (Surface::Terminal, self.instructions_via(false)));
        match (chat, terminal) {
            (Some(chat), Some(terminal)) if terminal.1 < chat.1 => terminal,
            (Some(chat), _) => chat,
            (None, terminal) => terminal.unwrap_or((Surface::Terminal, InstructionsVia::Message)),
        }
    }

    /// The `_meta` that opens an ACP session with the instructions (`[chat].instructions_meta`).
    pub fn chat_instructions_meta(&self, text: &str) -> Option<serde_json::Value> {
        let meta = self.manifest.chat.as_ref()?.instructions_meta.as_ref()?;
        serde_json::from_str(&meta.replace(INSTRUCTIONS_JSON, &serde_json::Value::from(text).to_string())).ok()
    }

    /// How the text begins that ends a turn cut short by a lost connection (`[chat].connection_errors`).
    pub fn chat_connection_errors(&self) -> &[String] {
        self.manifest.chat.as_ref().map_or(&[], |chat| &chat.connection_errors)
    }

    /// What Duolo writes in [`Plugin::instructions_file`]: `text` in `instructions_file_text`, or alone.
    pub fn instructions_file_text(&self, text: &str) -> String {
        match &self.manifest.start.instructions_file_text {
            Some(template) => template.replace(INSTRUCTIONS, text),
            None => text.to_string(),
        }
    }

    /// 在聊天模式下启动它的命令；只能在终端里用时为 None。
    pub fn chat(&self) -> Option<ChatLaunch> {
        let spec = self.manifest.chat.as_ref()?;
        let version = known_version(self.chat_command());
        if spec.minimum_version.as_ref().is_some_and(|min| version.is_some_and(|v| is_older(&v, min))) {
            return None;
        }
        Some(ChatLaunch {
            protocol: spec.protocol.clone(),
            program: self.chat_command().to_string(),
            args: spec.args.clone(),
            resume_session_args: spec.resume_session_args.clone(),
            resume_args: spec.resume_args.clone(),
            env: spec.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        })
    }

    /// It runs only in chat mode: it has no terminal interface (`[chat].only`), or not on this computer
    /// ([`Plugin::chats_alone`]).
    pub fn chat_only(&self) -> bool {
        self.manifest.chat.as_ref().is_some_and(|c| c.only) || self.chats_alone()
    }

    /// It stands for the ACP Registry's agent `id` (`[chat].registry`).
    pub fn stands_for(&self, id: &str) -> bool {
        self.manifest.chat.as_ref().is_some_and(|c| c.registry.iter().any(|r| r == id))
    }

    /// Added in Settings → Agents (or from the ACP Registry there), so it can be removed there.
    pub fn is_custom(&self) -> bool {
        self.manifest.added_in_settings
    }

    /// The icon of an agent added in Settings, for phones; none for a built-in one (they have it) or one they
    /// couldn't draw alike.
    pub fn phone_icon(&self) -> Option<&duolo_core::wire::AgentIconOverview> {
        self.phone_icon.as_ref()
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
    /// written. Empty through a Windows batch file other than an npm shim, which cannot carry the multi-line text.
    pub fn chat_instructions_args(&self, text: &str) -> Vec<String> {
        let Some(spec) = &self.manifest.chat else { return Vec::new() };
        if process::runs_through_cmd(self.chat_command()) {
            return Vec::new();
        }
        let args = spec.instructions_args.as_ref().unwrap_or(&self.manifest.start.instructions_args);
        fill_instructions(args, text)
    }

    /// Its read-only background review command. None: it reviews without one (`duolo_engine`'s `reviewer`).
    pub fn review(&self) -> Option<OneShot> {
        match &self.review_command {
            Some(argv) => Some(OneShot::from(argv.clone())),
            None => self.manifest.review.as_ref().map(|spec| self.headless(spec)),
        }
    }

    /// [`Plugin::review`] is some, without putting the command together (that reads the agent's version).
    fn has_review_command(&self) -> bool {
        self.review_command.is_some() || self.manifest.review.is_some()
    }

    /// Its review command can only be asked not to change anything (`[review] may_write`), or is one of the user's own,
    /// which Duolo can't tell reads only.
    pub fn review_may_write(&self) -> bool {
        self.review_command.is_some() || self.manifest.review.as_ref().is_some_and(|s| s.may_write)
    }

    /// It can review: with its review command, or in a terminal (`duolo_engine`'s `reviewer`), which a chat-only one
    /// doesn't have. Not the built-in shell, which would run the prompt as commands.
    pub fn reviews(&self) -> bool {
        self.has_review_command() || !(self.chat_only() || self.kind().is_shell())
    }

    /// It reviews with a read-only command; otherwise it is told not to change anything and checked afterwards.
    pub fn reviews_read_only(&self) -> bool {
        self.has_review_command() && !self.review_may_write()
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
        let program = spec.command.as_deref().unwrap_or(self.command());
        let mut argv = vec![program.to_string()];
        argv.extend(headless_args(spec, known_version(program).as_deref()));
        let gate = |f: &crate::manifest::FeaturesSpec| FeatureGate {
            list: f.list.clone(),
            allow: f.allow.clone(),
            disable: f.disable.clone(),
            config_flags: f.config_flags.clone(),
            missing_transport: f.missing_transport.clone(),
            fallback: f.fallback.clone(),
        };
        let features = spec.features.as_ref().map(gate);
        let mcp_servers = spec.mcp_servers.as_ref().map(gate);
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
    /// main repository (`scope = "repo"`; only the gone folder's own record goes, there one for a folder in no
    /// repository): those are the user's.
    pub fn forget_trust(&self, home: &Home, worktree: &Path) -> anyhow::Result<()> {
        let Some((spec, store)) = self.trust_store() else { return Ok(()) };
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
        missing(worktree) && duolo_core::paths::real(worktree).is_some_and(|real| real == worktree || missing(&real))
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

    /// Where its sessions are kept with each of `homes` (its accounts'), for counting the tokens it used; None when
    /// its records don't say how many it used. A data folder set to a relative path is in each of `cwds` (the folders
    /// it was started in: the tasks') and the home folder.
    pub fn token_source(&self, homes: &[Home], cwds: &[PathBuf]) -> Option<crate::tokens::TokenSource> {
        let spec = self.manifest.transcript.as_ref()?;
        let format = transcript::format(&spec.format)?;
        let mut roots: Vec<PathBuf> = homes
            .iter()
            .flat_map(|home| {
                let user = home.home();
                std::iter::once(user.as_path())
                    .chain(cwds.iter().map(PathBuf::as_path))
                    .map(|cwd| home.data_dir(&spec.home, &transcript_envs(spec), cwd))
                    .collect::<Vec<_>>()
            })
            .flat_map(|data| format.usage_roots(&data))
            .collect();
        roots.sort();
        roots.dedup();
        crate::tokens::source(self.id(), &spec.format, roots)
    }

    pub fn supports_history(&self) -> bool {
        self.manifest.start.resume_session_args.iter().any(|arg| arg.contains(SESSION))
            && (self.finds_session() || self.manifest.history.is_some())
    }

    /// Whether `resume_session_args` silently creates a new session when the target session id is gone.
    pub fn resume_creates_session(&self) -> bool {
        self.manifest.start.resume_creates_session
    }

    /// Fast local check that a previously imported session record still exists for `cwd`.
    pub fn session_exists(&self, cwd: &Path, home: &Home, id: &str) -> bool {
        if !self.supports_history() || !transcript::is_session_id(id) {
            return false;
        }
        if let Some(spec) = &self.manifest.transcript {
            let Some(format) = transcript::format(&spec.format) else { return false };
            let data = home.data_dir(&spec.home, &transcript_envs(spec), cwd);
            return transcript::has_file_session(format, &data, cwd, id);
        }
        if let Some(spec) = &self.manifest.history {
            let data = home.data_dir(&spec.home, &[&spec.home_env], cwd);
            return transcript::indexed_history(spec.format, &data, cwd, Some(id)).is_ok_and(|rows| !rows.is_empty());
        }
        true
    }

    /// Explicit user request only. The id is looked up again on import, never used as a path from the UI.
    pub fn history(
        &self,
        cwd: &Path,
        home: &Home,
        env_remove: Vec<String>,
        wanted: Option<&str>,
    ) -> anyhow::Result<Vec<transcript::HistoricalSession>> {
        anyhow::ensure!(
            self.supports_history() && wanted.is_none_or(transcript::is_session_id),
            duolo_core::UserError::SessionUnavailable
        );
        let database = wanted.and_then(|id| Some((id, self.session_database(home)?)));
        let mut rows = if let Some(spec) = &self.manifest.history {
            let data = home.data_dir(&spec.home, &[&spec.home_env], cwd);
            transcript::indexed_history(spec.format, &data, cwd, wanted)?
        } else if let Some((id, file)) = database {
            // Looked up by id: its command lists only the newest sessions.
            let real = duolo_core::paths::real(cwd);
            let here = |dir: &Path| [Some(cwd), real.as_deref()].into_iter().flatten().any(|d| same_folder(d, dir));
            let found = transcript::session_database_one(&file, id)?;
            found.filter(|(dir, _)| here(dir)).map(|(_, row)| row).into_iter().collect()
        } else if let Some(list) = &self.manifest.session_list {
            let args = list.history_args.as_ref().unwrap_or(&list.args);
            let command = self.list_command(args, home, env_remove);
            transcript::list_history(&command, list, cwd)?
        } else {
            let spec = self.manifest.transcript.as_ref().ok_or(duolo_core::UserError::HistoryUnavailable)?;
            let format = transcript::format(&spec.format).ok_or(duolo_core::UserError::HistoryUnavailable)?;
            let data = home.data_dir(&spec.home, &transcript_envs(spec), cwd);
            transcript::file_history(format, &data, cwd, wanted)
        };
        rows.retain(|row| transcript::is_session_id(&row.id) && wanted.is_none_or(|id| id == row.id));
        rows.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
        let mut seen = std::collections::HashSet::new();
        rows.retain(|row| seen.insert(row.id.clone()));
        Ok(rows)
    }

    /// The session database it keeps (`[session_list.database]`), when there is one on this computer.
    fn session_database(&self, home: &Home) -> Option<PathBuf> {
        let db = self.manifest.session_list.as_ref()?.database.as_ref()?;
        let file = home.data_dir(&db.home, &[&db.home_env], &home.home()).join(&db.file);
        file.is_file().then_some(file)
    }

    /// Every session its records hold, whatever the folder, as `(folder it works in, session)`, newest first, and
    /// whether more than `limit` were found (only the newest `limit` are read). `keep` picks the folders. Records that
    /// don't say the folder (and an agent listing them with a command that only knows the folder it runs in, when
    /// it keeps no database to read) are looked for in `folders` only: it is called only then, since finding them
    /// walks the projects' folders.
    pub fn history_everywhere(
        &self,
        folders: &dyn Fn() -> Vec<PathBuf>,
        keep: &dyn Fn(&Path) -> bool,
        limit: usize,
        home: &Home,
        env_remove: Vec<String>,
    ) -> anyhow::Result<(Vec<(PathBuf, transcript::HistoricalSession)>, bool)> {
        anyhow::ensure!(self.supports_history(), duolo_core::UserError::SessionUnavailable);
        let anchor = home.home();
        let (mut rows, more) = if let Some(spec) = &self.manifest.history {
            let data = home.data_dir(&spec.home, &[&spec.home_env], &anchor);
            transcript::indexed_history_all(spec.format, &data, keep, limit)?
        } else if let Some(list) = &self.manifest.session_list {
            let listed = match self.session_database(home) {
                Some(file) => transcript::session_database_all(&file)?,
                // No database (an older version, or kept elsewhere): its command, in each folder.
                None => {
                    let args = list.history_args.as_ref().unwrap_or(&list.args);
                    let command = self.list_command(args, home, env_remove);
                    // The home folder only when its sessions are kept (every folder, not one project's).
                    let mut places: Vec<PathBuf> = keep(&anchor).then(|| anchor.clone()).into_iter().collect();
                    places.extend(folders().into_iter().filter(|f| !same_folder(f, &anchor)));
                    list_in_folders(&command, list, &places)?
                }
            };
            let mut listed: Vec<_> = listed.into_iter().filter(|(dir, _)| keep(dir)).collect();
            listed.sort_by_key(|(_, session)| std::cmp::Reverse(session.updated));
            let more = listed.len() > limit;
            listed.truncate(limit);
            (listed, more)
        } else {
            let spec = self.manifest.transcript.as_ref().ok_or(duolo_core::UserError::HistoryUnavailable)?;
            let format = transcript::format(&spec.format).ok_or(duolo_core::UserError::HistoryUnavailable)?;
            let data = home.data_dir(&spec.home, &transcript_envs(spec), &anchor);
            match transcript::file_history_all(format, &data, keep, limit) {
                Some(found) => found,
                None => {
                    let folders = folders();
                    let rows = transcript::file_history_many(format, &data, &folders);
                    let rows = rows.into_iter().map(|(i, row)| (folders[i].clone(), row));
                    (rows.filter(|(dir, _)| keep(dir)).collect(), false)
                }
            }
        };
        rows.retain(|(_, row)| transcript::is_session_id(&row.id));
        rows.sort_by(|(a_at, a), (b_at, b)| {
            b.updated.cmp(&a.updated).then_with(|| a_at.cmp(b_at)).then_with(|| a.id.cmp(&b.id))
        });
        let mut seen = std::collections::HashSet::new();
        rows.retain(|(dir, row)| seen.insert((dir.clone(), row.id.clone())));
        Ok((rows, more))
    }

    /// The command that resumes session `id`, for the user to run themselves: the program and its arguments, with
    /// the arguments every start has (`args`, `always_args`, such as goose's `session` or Hermes' `chat --tui`).
    pub fn resume_command(&self, id: &str) -> Option<Vec<String>> {
        let spec = &self.manifest.start;
        (!spec.resume_session_args.is_empty() && transcript::is_session_id(id)).then(|| {
            std::iter::once(self.command().to_string())
                .chain(spec.args.iter().chain(&spec.always_args).cloned())
                .chain(spec.resume_session_args.iter().map(|a| a.replace(SESSION, id)))
                .collect()
        })
    }

    fn list_command(&self, args: &[String], home: &Home, env_remove: Vec<String>) -> OneShot {
        let mut argv = vec![self.command().to_string()];
        argv.extend_from_slice(args);
        OneShot { argv, env: home.vars(), env_remove, ..Default::default() }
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
            if sessions.pinned {
                return None;
            }
            let command = self.list_command(&list.args, home, env_remove);
            return Some(Watch::start_listing(command, list.clone(), worktree, sessions));
        }
        let spec = self.manifest.transcript.as_ref()?;
        let format = transcript::format(&spec.format)?;
        if !format.watches() || (sessions.pinned && !format.has_entries()) {
            return None;
        }
        Some(Watch::start(format, worktree, home.data_dir(&spec.home, &transcript_envs(spec), worktree), sessions))
    }
}

/// How Duolo's instructions reach an agent, the surest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum InstructionsVia {
    /// Options that add them to its system prompt (`instructions_args`).
    Options,
    /// The `_meta` of the ACP session (`[chat].instructions_meta`).
    Meta,
    /// A file it reads from its working directory (`instructions_file`).
    File,
    /// None of these: Duolo Bot is asked to read them in the conversation.
    Message,
}

/// A model id that can go in a launch argument: not an option of its own (`-…`), no blanks or control characters.
/// Ids look like `opus`, `provider/model` or `glm-5.3-flash[1m]`.
pub fn is_model_name(model: &str) -> bool {
    !model.is_empty() && !model.starts_with('-') && !model.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The flag or configuration key carrying a placeholder in a launch template.
fn option_name<'a>(args: &'a [String], placeholder: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a.contains(placeholder))?;
    let name = args[at].split_once('=').map(|(name, _)| name).filter(|name| !name.contains('{'));
    name.or_else(|| args[..at].iter().rev().find(|a| a.starts_with('-')).map(String::as_str))
}

/// `args` with the instructions in place of `{instructions}`, and quoted as a JSON string in place of
/// `{instructions_json}`. Each arg is read once, so a placeholder in the text itself stays as it is.
fn fill_instructions(args: &[String], text: &str) -> Vec<String> {
    let json = serde_json::Value::from(text).to_string();
    args.iter()
        .map(|arg| {
            let mut filled = String::new();
            let mut rest = arg.as_str();
            while let Some(at) = rest.find(INSTRUCTIONS_JSON).into_iter().chain(rest.find(INSTRUCTIONS)).min() {
                let (placeholder, value) = match rest[at..].starts_with(INSTRUCTIONS_JSON) {
                    true => (INSTRUCTIONS_JSON, json.as_str()),
                    false => (INSTRUCTIONS, text),
                };
                filled.push_str(&rest[..at]);
                filled.push_str(value);
                rest = &rest[at + placeholder.len()..];
            }
            filled + rest
        })
        .collect()
}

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

/// A declared path: `~` is the home folder, `{VAR}` an environment variable, `{package:<family>}` where that
/// Microsoft Store app is installed. Empty when one of them isn't there.
fn expand(path: &str) -> std::path::PathBuf {
    expand_with(path, own_var)
}

fn own_var(name: &str) -> Option<String> {
    process::var_os(name).and_then(|value| value.into_string().ok())
}

/// The variable as the Windows registry has it now, which this process's environment may be older than.
fn registry_var(name: &str) -> Option<String> {
    #[cfg(windows)]
    return duolo_core::win_registry::environment(name).into_iter().next();
    #[cfg(not(windows))]
    {
        let _ = name;
        None
    }
}

fn expand_with(path: &str, var: impl Fn(&str) -> Option<String>) -> std::path::PathBuf {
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
        let name = &rest[start + 1..start + len];
        let value = match name.strip_prefix("package:") {
            Some(family) => process::store_package_root(family).map(|dir| dir.display().to_string()),
            None => var(name),
        };
        match value {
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

/// The `env` object of the JSON settings file `path`, its strings, numbers and booleans as text.
fn settings_env(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let Some(env) = value.get("env").and_then(serde_json::Value::as_object) else { return Vec::new() };
    env.iter()
        .filter(|(name, _)| !name.is_empty())
        .filter_map(|(name, value)| {
            let text = match value {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                _ => return None,
            };
            Some((name.clone(), text))
        })
        .collect()
}

/// The version `program` told when last asked, see [`Plugin::version`].
fn known_version(program: &str) -> Option<String> {
    process::probed(program, &["--version".to_string()]).and_then(|out| version_in(&out))
}

/// `spec.args` as `version` takes them: without the ones it is too old for (`args_since`).
fn headless_args(spec: &HeadlessSpec, version: Option<&str>) -> Vec<String> {
    let too_old =
        |arg: &String| spec.args_since.get(arg).is_some_and(|since| version.is_some_and(|v| is_older(v, since)));
    spec.args.iter().filter(|a| !too_old(a)).cloned().collect()
}

/// What an agent's list command finds in each of `places`, run a few at a time (each can take up to its timeout).
/// A folder it fails in is skipped; failing in all of them is an error, not an empty list.
fn list_in_folders(
    command: &OneShot,
    list: &crate::manifest::SessionListSpec,
    places: &[PathBuf],
) -> anyhow::Result<Vec<(PathBuf, transcript::HistoricalSession)>> {
    /// Commands run at once.
    const AT_ONCE: usize = 8;
    let mut found = Vec::new();
    let mut ok = false;
    for chunk in places.chunks(AT_ONCE) {
        let results: Vec<_> = std::thread::scope(|scope| {
            let runs: Vec<_> = chunk
                .iter()
                .map(|place| scope.spawn(move || transcript::list_history_all(command, list, place)))
                .collect();
            runs.into_iter().map(|run| run.join().ok().and_then(Result::ok)).collect()
        });
        for rows in results.into_iter().flatten() {
            ok = true;
            found.extend(rows);
        }
    }
    anyhow::ensure!(ok || places.is_empty(), duolo_core::UserError::HistoryUnavailable);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_takes_the_provider_from_the_accounts_settings() {
        let dir = tempfile::tempdir().unwrap();
        let settings = r#"{"env": {"ANTHROPIC_BASE_URL": "https://relay.example", "ANTHROPIC_AUTH_TOKEN": "k",
            "API_TIMEOUT_MS": 600000, "DISABLE_TELEMETRY": true, "nested": {}}, "theme": "dark"}"#;
        std::fs::write(dir.path().join("settings.json"), settings).unwrap();
        let claude = crate::Registry::builtin().get(&AgentKind("claude".into())).unwrap().clone();
        let account = Account { dir: Some(dir.path().to_path_buf()), source: accounts::AccountSource::Duolo };
        let mut env = claude.review_settings_env(&Home::User, &account, dir.path());
        env.sort();
        let expected = [
            ("ANTHROPIC_AUTH_TOKEN", "k"),
            ("ANTHROPIC_BASE_URL", "https://relay.example"),
            ("API_TIMEOUT_MS", "600000"),
            ("DISABLE_TELEMETRY", "true"),
        ];
        assert_eq!(env, expected.map(|(k, v)| (k.to_string(), v.to_string())));

        let custom = claude
            .clone()
            .with(&AgentOverride { review_command: Some(vec!["my-review".into()]), ..Default::default() });
        assert!(custom.review_settings_env(&Home::User, &account, dir.path()).is_empty(), "not for the user's command");
        let empty = Account { dir: Some(dir.path().join("missing")), source: accounts::AccountSource::Duolo };
        assert!(claude.review_settings_env(&Home::User, &empty, dir.path()).is_empty());
    }

    #[test]
    fn resume_command_keeps_the_arguments_every_start_has() {
        let registry = crate::Registry::builtin();
        let command = |id: &str| registry.get(&AgentKind(id.into())).unwrap().resume_command("s-1").unwrap();
        assert_eq!(command("goose"), ["goose", "session", "--resume", "--session-id", "s-1"]);
        assert_eq!(command("hermes"), ["hermes", "chat", "--tui", "--resume", "s-1"]);
        assert_eq!(command("cline"), ["cline", "--tui", "--id", "s-1"]);
        assert_eq!(command("codex"), ["codex", "-c", "check_for_update_on_startup=false", "resume", "s-1"]);
        assert!(registry.get(&AgentKind("codex".into())).unwrap().resume_command("--last").is_none());
    }

    /// OpenCode with its command replaced by a script printing `listing` (or failing when None).
    #[cfg(unix)]
    fn opencode_listing(dir: &Path, listing: Option<&str>) -> Plugin {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join(format!("opencode-{}", listing.map_or(0, str::len)));
        let body = match listing {
            Some(listing) => format!("#!/bin/sh\ncat <<'EOF'\n{listing}\nEOF\n"),
            None => "#!/bin/sh\nexit 3\n".into(),
        };
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let opencode = crate::Registry::builtin().get(&AgentKind("opencode".into())).unwrap().clone();
        opencode.with(&AgentOverride { command: Some(script.display().to_string()), ..Default::default() })
    }

    #[test]
    #[cfg(unix)]
    fn opencode_sessions_come_from_its_database_by_id_or_from_its_command_without_one() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::At(dir.path().into());
        let every = |_: &Path| true;
        let unwalked = || -> Vec<PathBuf> { panic!("folders walked") };

        // No database (an older version): its command lists them; failing everywhere is an error, not "none".
        let listing = r#"[{"id":"ses_cmd","directory":"/shop","created":2000}]"#;
        let walked = std::cell::Cell::new(false);
        let folders = || {
            walked.set(true);
            vec![dir.path().join("shop")]
        };
        let (rows, _) = opencode_listing(dir.path(), Some(listing))
            .history_everywhere(&folders, &every, 10, &home, vec![])
            .unwrap();
        assert!(walked.get());
        assert_eq!(rows.iter().map(|(_, r)| (r.id.as_str(), r.empty)).collect::<Vec<_>>(), [("ses_cmd", false)]);
        let broken = opencode_listing(dir.path(), None);
        let err = broken.history_everywhere(&folders, &every, 10, &home, vec![]).unwrap_err();
        assert_eq!(err.downcast_ref::<duolo_core::UserError>(), Some(&duolo_core::UserError::HistoryUnavailable));

        // With its database: read directly (the broken command isn't run, the folders aren't walked).
        let file = dir.path().join(".local/share/opencode/opencode.db");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute_batch(
            r#"CREATE TABLE session(id TEXT, parent_id TEXT, directory TEXT, title TEXT, time_created INTEGER,
                 time_updated INTEGER);
               CREATE TABLE message(id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
               CREATE TABLE part(id TEXT, message_id TEXT, session_id TEXT, data TEXT);
               INSERT INTO session VALUES('ses_old',NULL,'/shop',NULL,1000,5000);
               INSERT INTO message VALUES('m1','ses_old',1,'{"role":"user"}'),('m2','ses_old',2,'{"role":"assistant"}');
               INSERT INTO part VALUES('p1','m1','ses_old','{"type":"text","text":"Fix tax"}'),
                 ('p2','m2','ses_old','{"type":"tool","tool":"bash"}'),
                 ('p3','m2','ses_old','{"type":"text","text":"Done"}');"#,
        )
        .unwrap();
        let (rows, _) = broken.history_everywhere(&unwalked, &every, 10, &home, vec![]).unwrap();
        // No title, but not known to be empty: still listed when empty sessions are hidden.
        assert_eq!(
            rows.iter().map(|(d, r)| (d.to_str().unwrap(), r.id.as_str(), r.empty)).collect::<Vec<_>>(),
            [("/shop", "ses_old", false)]
        );
        // Resuming and its details look it up by id, past what its command lists.
        let found = broken.history(Path::new("/shop"), &home, vec![], Some("ses_old")).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].messages,
            [transcript::Entry::User("Fix tax".into()), transcript::Entry::Agent("Done".into())]
        );
        assert!(broken.history(Path::new("/elsewhere"), &home, vec![], Some("ses_old")).unwrap().is_empty());
        assert!(broken.history(Path::new("/shop"), &home, vec![], Some("ses_none")).unwrap().is_empty());
    }

    /// A command run in the home folder only when its sessions are kept: in one project's folders, one that
    /// works only there doesn't hide that it fails in all of them.
    #[test]
    #[cfg(unix)]
    fn a_listing_command_runs_in_the_home_folder_only_when_its_sessions_are_kept() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home_dir = dir.path().canonicalize().unwrap();
        let shop = home_dir.join("shop");
        std::fs::create_dir(&shop).unwrap();
        let script = home_dir.join("opencode-home-only");
        let body = format!(
            "#!/bin/sh\nif [ \"$(pwd -P)\" = '{}' ]; then echo '[{{\"id\":\"ses_home\",\"directory\":\"{0}\"}}]'; else exit 3; fi\n",
            home_dir.display()
        );
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let opencode = crate::Registry::builtin().get(&AgentKind("opencode".into())).unwrap().clone();
        let opencode =
            opencode.with(&AgentOverride { command: Some(script.display().to_string()), ..Default::default() });
        let home = Home::At(home_dir.clone());
        let folders = || vec![shop.clone()];

        let in_shop = |dir: &Path| dir.starts_with(&shop);
        let err = opencode.history_everywhere(&folders, &in_shop, 10, &home, vec![]).unwrap_err();
        assert_eq!(err.downcast_ref::<duolo_core::UserError>(), Some(&duolo_core::UserError::HistoryUnavailable));

        let every = |_: &Path| true;
        let (rows, _) = opencode.history_everywhere(&folders, &every, 10, &home, vec![]).unwrap();
        assert_eq!(rows.iter().map(|(_, r)| r.id.as_str()).collect::<Vec<_>>(), ["ses_home"]);
    }

    #[test]
    fn an_approval_for_the_question_tool_is_not_one() {
        let registry = crate::Registry::builtin();
        let qwen = registry.get(&AgentKind("qwen".into())).unwrap();
        let ask = |tool: &str| serde_json::json!({"hook_event_name": "PermissionRequest", "tool_name": tool, "tool_input": {"command": "ls"}});
        assert_eq!(qwen.hook_event(&ask("ask_user_question")), None);
        assert_eq!(
            qwen.hook_event(&ask("run_shell_command")),
            Some(HookEvent::Approval { tool: "run_shell_command".into(), target: "ls".into() })
        );
    }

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
            .session_path(&dir.path().join("home/.claude"), &duolo_core::paths::real(&worktree).unwrap(), "empty")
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
            command_tools: Vec::new(),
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

    #[test]
    fn a_chosen_model_starts_the_writer_unless_its_own_arguments_pick_one() {
        let p = plugin("prompt = \"argument\"\n[models]\nargs = [\"--model\", \"{model}\"]\nflags = [\"-m\"]");
        let start = |role, args, resume| Start { role, args, resume, model: Some("opus"), ..write("fix it") };
        assert_eq!(p.launch(start(AgentRole::Writer, &[], false)).args, ["--model", "opus", "fix it"]);
        // Picked up again on the same model: the agent may not keep it with the session.
        assert_eq!(p.launch(start(AgentRole::Writer, &[], true)).args, ["--model", "opus"]);
        // The user's own arguments that pick one win, also by an alias or as `--x=y`.
        let own = ["-m".to_string(), "haiku".to_string()];
        assert_eq!(p.launch(start(AgentRole::Writer, &own, false)).args, ["-m", "haiku", "fix it"]);
        let own = ["--model=haiku".to_string()];
        assert_eq!(p.launch(start(AgentRole::Writer, &own, false)).args, ["--model=haiku", "fix it"]);
        // Only the writer: a reviewer runs on its own.
        assert_eq!(p.launch(start(AgentRole::Reviewer, &[], false)).args, ["fix it"]);
        // An agent that can't be given one in the terminal is started without it.
        assert_eq!(plugin("prompt = \"argument\"").launch(start(AgentRole::Writer, &[], false)).args, ["fix it"]);
    }

    #[test]
    fn agents_declare_the_tools_that_run_commands_in_their_records() {
        let registry = crate::Registry::builtin();
        let tools = |id: &str| registry.get(&AgentKind(id.into())).unwrap().command_tools().to_vec();
        assert!(tools("codex").contains(&"exec_command".to_string()));
        assert_eq!(tools("gemini"), ["run_shell_command"]);
        assert_eq!(tools("antigravity"), ["run_command"]);
        assert!(tools("claude").is_empty(), "its Bash is Duolo's own name for one");
    }

    #[test]
    fn a_model_id_never_becomes_an_option_of_its_own() {
        let p = plugin("[models]\nargs = [\"--model\", \"{model}\"]");
        assert_eq!(p.model_args("provider/glm-5.3-flash[1m]"), ["--model", "provider/glm-5.3-flash[1m]"]);
        for bad in ["--dangerously-skip-permissions", "-p", "a b", "a\nb", ""] {
            assert!(p.model_args(bad).is_empty(), "{bad:?}");
        }
    }

    #[test]
    fn effort_follows_the_surface_and_respects_explicit_options() {
        let registry = crate::Registry::builtin();
        let claude = registry.get(&AgentKind("claude".into())).unwrap();
        let codex = registry.get(&AgentKind("codex".into())).unwrap();
        let other = plugin("[models]\nargs = [\"--model\", \"{model}\"]");
        for chat in [false, true] {
            assert!(claude.picks_effort(chat));
            assert!(codex.picks_effort(chat));
            assert!(!other.picks_effort(chat));
            assert!(other.effort_args("high", &[], chat).is_empty());
            assert_eq!(claude.effort_args("high", &[], chat), ["--effort", "high"]);
            assert!(claude.effort_args("high", &["--effort=low".into()], chat).is_empty());
            assert!(claude.effort_args("high", &["--effort".into(), "low".into()], chat).is_empty());
            assert!(claude.effort_args("--help", &[], chat).is_empty());
        }
        assert!(codex.effort_args("high", &[], true).is_empty(), "sent by the chat protocol");
        let own = ["-c".into(), "something_else=false".into()];
        assert_eq!(codex.effort_args("xhigh", &own, false), ["-c", "model_reasoning_effort=xhigh"]);
        for args in [
            vec!["-c".into(), "model_reasoning_effort=low".into()],
            vec!["--config".into(), "model_reasoning_effort = low".into()],
            vec!["--config=model_reasoning_effort=low".into()],
            vec!["-cmodel_reasoning_effort=low".into()],
        ] {
            assert!(codex.effort_args("high", &args, false).is_empty());
        }
    }

    #[test]
    fn structured_listings_keep_the_launch_id_and_ignore_unrelated_rows() {
        use crate::manifest::{parse_models, ListFormat};
        let kiro = parse_models(
            ListFormat::Kiro,
            r#"{"default_model":"auto","models":[{"model_id":"auto","description":"Automatic"},{"model_id":"auto"},{}]}"#,
        );
        assert_eq!(kiro.len(), 1);
        assert!(kiro[0].default);
        assert_eq!(kiro[0].description, "Automatic");
        let pi = parse_models(
            ListFormat::Pi,
            r#"starting up
{"type":"event","data":{"models":[{"provider":"x","id":"no"}]}}
{"command":"get_available_models","success":true,"data":{"models":[{"id":"a","name":"Alpha","provider":"one"},{"id":"a","provider":"two"},{"id":"b"}]}}
{"command":"get_state","success":true,"data":{"model":{"id":"a","provider":"two"},"thinkingLevel":"high"}}"#,
        );
        assert_eq!(pi.len(), 2);
        assert_eq!(pi[0].id, "one/a");
        assert_eq!(pi[0].name, "Alpha");
        assert_eq!(pi[1].id, "two/a");
        assert_eq!((pi[0].default, pi[1].default), (false, true), "the one it starts on");
        assert_eq!(pi[1].default_effort.as_deref(), Some("high"));
        assert!(parse_models(ListFormat::Kiro, "Sign in first").is_empty());
    }

    #[test]
    fn a_list_without_a_default_takes_the_one_in_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let registry = crate::Registry::builtin();
        let antigravity = registry.get(&AgentKind("antigravity".into())).unwrap();
        let listed = || antigravity.parse_models("neon-high\tNeon (High)\nneon-low\tNeon (Low)\n");
        let default = |settings: &str| {
            std::fs::write(&file, settings).unwrap();
            let mut models = listed();
            antigravity.mark_configured_model(&file, &mut models);
            assert_eq!(models.len(), 2);
            models.into_iter().find(|m| m.default).map(|m| m.id)
        };
        assert_eq!(default(r#"{"model": "Neon (Low)"}"#).as_deref(), Some("neon-low"), "by its name");
        assert_eq!(default(r#"{"model": "neon-high"}"#).as_deref(), Some("neon-high"));
        assert_eq!(default(r#"{"model": "Gone"}"#), None);
        assert_eq!(default("not json"), None);
    }

    #[test]
    fn a_project_can_set_a_default_of_its_own() {
        let registry = crate::Registry::builtin();
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| {
            let file = dir.path().join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        let model = |id: &str| registry.get(&AgentKind(id.into())).unwrap().project_model(dir.path());
        assert_eq!((model("claude"), model("codex")), (None, None));
        write(".codex/config.toml", "model = \"gpt-x\"\n");
        write(".claude/settings.json", r#"{"model": "haiku"}"#);
        assert_eq!((model("claude").as_deref(), model("codex").as_deref()), (Some("haiku"), Some("gpt-x")));
        write(".claude/settings.local.json", r#"{"permissions": {}}"#);
        assert_eq!(model("claude").as_deref(), Some("haiku"));
        write(".claude/settings.local.json", r#"{"model": "opus"}"#);
        assert_eq!(model("claude").as_deref(), Some("opus"), "the user's own for the project wins");
        write(".claude/settings.local.json", r#"{"model": "--yolo"}"#);
        assert_eq!(model("claude"), None, "never an option");
    }

    #[test]
    fn model_lists_are_read_by_their_format() {
        use crate::manifest::{parse_models, ListFormat};
        let ids = |format, out| parse_models(format, out).into_iter().map(|m| (m.id, m.name)).collect::<Vec<_>>();
        let lines = "anthropic/claude-opus\n\nopenai/gpt-6\nanthropic/claude-opus\nProviders:\nnot an id\n";
        assert_eq!(
            ids(ListFormat::Lines, lines),
            [("anthropic/claude-opus".into(), String::new()), ("openai/gpt-6".into(), String::new())]
        );
        let tsv = "fable-5\tFable 5\r\nhaiku\tHaiku 5.5\n";
        assert_eq!(
            ids(ListFormat::Tsv, tsv),
            [("fable-5".into(), "Fable 5".into()), ("haiku".into(), "Haiku 5.5".into())]
        );
        let manifest =
            |models: &str| Manifest::parse(&format!("schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n{models}"));
        assert!(manifest("[models]\nargs = [\"--model\"]").is_err(), "args without {{model}}");
        assert!(manifest("[models]\nargs = [\"--model\", \"{model}\"]\nlist = [\"models\"]\nformat = \"tsv\"").is_ok());
        assert!(manifest("[models]\nargs = [\"--model\", \"{model}\"]\nformat = \"csv\"").is_err());
        let with_effort = |s: &str| manifest(&format!("[models]\nargs = [\"--model\", \"{{model}}\"]\n{s}"));
        assert!(with_effort("effort_args = [\"--effort\"]").is_err());
        assert!(with_effort("chat_effort = \"protocol\"").is_err());
        assert!(with_effort("chat_effort = \"args\"\n[chat]\nprotocol = \"claude\"").is_err());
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

    /// An agent trusting repositories: the main repository's record stays when a task closes; one made for a task
    /// folder in no repository (given as its own repository) goes once the folder is gone.
    #[test]
    fn a_repository_record_stays_and_a_gone_folders_own_goes() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n\
                    [trust]\nformat = \"trust-levels\"\nfile = \".x/trusted.json\"\n\
                    file_env = \"X_TRUSTED_PATH\"\nscope = \"repo\"\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let dir = tempfile::tempdir().unwrap();
        let named = dir.path().join("trusted.json");
        let home = Home::User.with_vars([("X_TRUSTED_PATH".to_string(), named.display().to_string())]);
        let read = || std::fs::read_to_string(&named).unwrap();
        let (repo, worktree, folder) = (dir.path().join("shop"), dir.path().join("1-x"), dir.path().join("2-y"));
        for d in [&repo, &worktree, &folder] {
            std::fs::create_dir_all(d).unwrap();
        }
        p.trust(&home, &worktree, &repo).unwrap();
        p.trust(&home, &folder, &folder).unwrap();
        assert!(read().contains("shop") && read().contains("2-y"), "{}", read());
        std::fs::remove_dir(&worktree).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        p.forget_trust(&home, &worktree).unwrap();
        p.forget_trust(&home, &folder).unwrap();
        assert!(read().contains("shop") && !read().contains("2-y"), "{}", read());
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

    /// `{instructions_json}` quotes the text, so an option of its own syntax (Codex's `-c`) reads it whole.
    #[test]
    fn instructions_json_quotes_the_text() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[start]\n\
                    instructions_args = [\"-c\", \"developer_instructions={instructions_json}\"]\n";
        let plugin = Plugin::new(Manifest::parse(text).unwrap(), None);
        assert_eq!(
            plugin.instructions_args("say \"hi\"\nthen go"),
            ["-c", r#"developer_instructions="say \"hi\"\nthen go""#]
        );
        // A placeholder in the text is text: the quoted value stays whole.
        assert_eq!(
            plugin.instructions_args("run \"{instructions}\""),
            ["-c", r#"developer_instructions="run \"{instructions}\"""#]
        );
        // Its other settings go through `-c` too: a refused one is not the instructions'.
        assert_eq!(plugin.instructions_option(), Some("developer_instructions"));
        let claude =
            Plugin::new(
                Manifest::parse(&text.replace(
                    "\"-c\", \"developer_instructions={instructions_json}\"",
                    "\"--append\", \"{instructions}\"",
                ))
                .unwrap(),
                None,
            );
        assert_eq!(claude.instructions_option(), Some("--append"));
        assert!(Manifest::parse(
            "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[start]\ninstructions_args = [\"-c\"]\n"
        )
        .is_err());
    }

    /// Duolo Bot runs where the agent gets its instructions best: options, then the session's `_meta`, then an
    /// instructions file, then the conversation; chat mode on a tie.
    #[test]
    fn bot_surface_is_where_the_instructions_get_through_best() {
        use InstructionsVia::*;
        let surface = |start: &str, chat: &str| {
            let text = format!("schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[start]\n{start}\n{chat}");
            Plugin::new(Manifest::parse(&text).unwrap(), None).bot_surface()
        };
        let args = "instructions_args = [\"--system\", \"{instructions}\"]";
        let acp = "[chat]\nprotocol = \"acp\"";
        let meta = format!("{acp}\ninstructions_meta = '{{\"rules\":{{instructions_json}}}}'");
        assert_eq!(surface(args, acp), (Surface::Chat, Options));
        assert_eq!(surface(args, &format!("{acp}\ninstructions_args = []")), (Surface::Terminal, Options));
        assert_eq!(surface(args, ""), (Surface::Terminal, Options));
        assert_eq!(surface("instructions_file = \"AGENTS.md\"", acp), (Surface::Chat, File));
        assert_eq!(surface("instructions_file = \"AGENTS.md\"", &meta), (Surface::Chat, Meta));
        assert_eq!(surface("", acp), (Surface::Chat, Message));
        assert_eq!(surface("", ""), (Surface::Terminal, Message));
        assert_eq!(surface("", &format!("{acp}\nonly = true")), (Surface::Chat, Message));
    }

    #[test]
    fn instructions_meta_and_file_text_carry_the_instructions() {
        let plugin = |start: &str, chat: &str| {
            let text = format!(
                "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[start]\n{start}\n[chat]\nprotocol = \"acp\"\n{chat}"
            );
            Manifest::parse(&text).map(|m| Plugin::new(m, None))
        };
        let meta = plugin("", "instructions_meta = '{\"a\":{\"append\":{instructions_json}}}'").unwrap();
        assert_eq!(meta.chat_instructions_meta("say \"hi\""), Some(serde_json::json!({"a": {"append": "say \"hi\""}})));
        assert!(plugin("", "instructions_meta = '{\"a\":1}'").is_err(), "no instructions in it");
        assert!(plugin("", "instructions_meta = '[{instructions_json}]'").is_err(), "not an object");

        let file = "instructions_file = \".cursor/rules/bot.mdc\"\ninstructions_file_text = \"---\\nalwaysApply: true\\n---\\n{instructions}\"";
        let cursor = plugin(file, "").unwrap();
        assert_eq!(cursor.instructions_file(), Some(".cursor/rules/bot.mdc"));
        assert_eq!(cursor.instructions_file_text("Hi"), "---\nalwaysApply: true\n---\nHi");
        assert_eq!(plugin("instructions_file = \"AGENTS.md\"", "").unwrap().instructions_file_text("Hi"), "Hi");
        for outside in ["../x", "/x", "a/../x", "a//x", "C:x", "a\\\\x"] {
            assert!(plugin(&format!("instructions_file = \"{outside}\""), "").is_err(), "{outside}");
        }
        assert!(plugin("instructions_file = \"x\"\ninstructions_file_text = \"no\"", "").is_err());
    }

    /// Its ACP Registry entry: one id, or several.
    #[test]
    fn it_stands_for_its_registry_ids() {
        let plugin = |registry: &str| {
            let text = format!(
                "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[chat]\nprotocol = \"acp\"\n{registry}"
            );
            Plugin::new(Manifest::parse(&text).unwrap(), None)
        };
        assert!(!plugin("").stands_for("x"));
        assert!(plugin("registry = \"x\"").stands_for("x"));
        let both = plugin("registry = [\"x\", \"x-v2\"]");
        assert!(both.stands_for("x") && both.stands_for("x-v2") && !both.stands_for("y"));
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
            model: None,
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
            model: None,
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
            model: None,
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
            model: None,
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
            model: None,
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
            model: None,
        };
        assert_eq!(p.launch_as(start, false).args, ["--append", "use duolo", "--", "go"]);
        assert!(!p.launch_as(start, true).args.contains(&"use duolo".to_string()), "批处理文件不带");
        assert!(plugin("").instructions_args("x").is_empty());
    }

    #[test]
    fn an_old_cli_can_still_run_in_the_terminal() {
        let text = r#"schema = 1
id = "x"
name = "X"
command = "duolo-test-chat-version"
[chat]
protocol = "pi"
minimum_version = "0.80.4"
"#;
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let args = ["--version".to_owned()];
        process::remember(p.command(), &args, "0.80.3");
        assert!(p.chat().is_none());
        assert!(p.minimum_version().is_none());
        process::remember(p.command(), &args, "0.80.4");
        assert!(p.chat().is_some());
    }

    #[test]
    fn opencode_2_starts_on_its_default_model_in_the_terminal() {
        let registry = crate::Registry::builtin();
        let plugin = registry
            .get(&AgentKind("opencode".into()))
            .unwrap()
            .clone()
            .with(&AgentOverride { command: Some("duolo-test-opencode-models".into()), ..Default::default() });
        let version = |v| process::remember(plugin.command(), &["--version".into()], v);
        let start = Start { model: Some("anthropic/claude"), ..write("go") };
        assert!(!plugin.picks_model(), "its version not known yet: it might refuse the option");
        assert_eq!(plugin.launch(start).args, ["--prompt=go"]);
        version("1.19.6");
        assert!(plugin.picks_model());
        assert_eq!(plugin.launch(start).args, ["--model", "anthropic/claude", "--prompt=go"]);
        version("opencode v2.6.6");
        assert!(!plugin.picks_model(), "its TUI refuses --model");
        assert_eq!(plugin.launch(start).args, ["--prompt=go"]);
    }

    #[test]
    fn opencode_uses_a_private_server_only_for_v2_terminal_hooks() {
        let registry = crate::Registry::builtin();
        let plugin = registry
            .get(&AgentKind("opencode".into()))
            .unwrap()
            .clone()
            .with(&AgentOverride { command: Some("duolo-test-opencode-hooks".into()), ..Default::default() });
        let version = |v| process::remember(plugin.command(), &["--version".into()], v);
        let start = Start { hooks: Some("events"), ..write("go") };
        version("1.19.6");
        assert_eq!(plugin.launch(start).args, ["--prompt=go"]);
        version("opencode v2.6.6");
        assert_eq!(plugin.launch(start).args, ["--standalone", "--prompt=go"]);
        assert_eq!(plugin.launch(write("go")).args, ["--prompt=go"]);
        let resume = Start { resume: true, session: Some("s"), ..start };
        assert_eq!(plugin.launch(resume).args, ["--standalone", "--session", "s"]);
        for arg in ["--standalone", "--server=http://localhost:4096"] {
            assert_eq!(plugin.launch(Start { args: &[arg.into()], ..start }).args, [arg, "--prompt=go"]);
        }
        let args = ["--server".into(), "http://localhost:4096".into()];
        assert_eq!(
            plugin.launch(Start { args: &args, ..start }).args,
            ["--server", "http://localhost:4096", "--prompt=go"]
        );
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
            model: None,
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
        assert!(custom.review_may_write(), "the user's own command may do anything");
        assert!(!Plugin::new(Manifest::shell(), None).reviews(), "the shell would run the prompt");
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
    fn a_provider_of_the_users_own_needs_no_sign_in() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[account]\nhome_env = \"X_HOME\"\nhome = \"~/.x\"\n\
                    own_provider = { file = \"config.toml\", key = \"model_provider\", builtin = [\"openai\"] }\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let dir = tempfile::tempdir().unwrap();
        let account = Account { dir: Some(dir.path().to_path_buf()), source: crate::AccountSource::Duolo };
        assert!(!p.uses_own_provider(&account), "no config yet");
        std::fs::write(dir.path().join("config.toml"), "model_provider = \"openai\"\n").unwrap();
        assert!(!p.uses_own_provider(&account));
        std::fs::write(dir.path().join("config.toml"), "model = \"m\"\nmodel_provider = \"azure\"\n[x]\n").unwrap();
        assert!(p.uses_own_provider(&account));
        assert!(!plugin("").uses_own_provider(&account), "not declared");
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
                    bin_dirs = [\"~/.x/bin\", \"{DUOLO_NO_SUCH_VAR}/x/bin\"]\nupdate_args = [\"update\"]\nupdate_since = \"1.2.0\"\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        assert_eq!(p.update_command(Some("1.3.0")).unwrap(), ["x", "update"]);
        assert!(p.update_command(Some("1.1.9")).is_none(), "更旧的还没有这个命令");
        assert!(p.update_command(None).is_none(), "读不出版本时不冒险");
        assert_eq!(p.bin_dirs(), [process::home_dir().join(".x/bin")]);
        // `| sh` 写法在 Windows 上不能一键运行。
        assert_eq!(p.install_runnable().is_some(), !cfg!(windows));
        assert_eq!(p.install(), p.install_runnable().unwrap_or_default());
        // 自己在 config.toml 里写的安装命令：装到哪、怎么升级还是插件说的。
        let changed = p.with(&AgentOverride { install: Some("npm i -g x".into()), ..Default::default() });
        assert_eq!(changed.install_runnable(), Some("npm i -g x"));
        assert_eq!(changed.update_command(Some("1.3.0")).unwrap(), ["x", "update"]);
        let brew = changed.with(&AgentOverride { install: Some("brew install x".into()), ..Default::default() });
        assert_eq!(brew.install_runnable().is_some(), !cfg!(windows), "no Homebrew on Windows");
    }

    #[test]
    fn an_agent_can_be_updated_by_installing_it_again() {
        let manifest = |extra: &str| {
            let text = format!(
                "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[install]\ndefault = \"npm install -g x\"\n{extra}"
            );
            Plugin::new(Manifest::parse(&text).unwrap(), None)
        };
        assert!(manifest("update_reinstalls = true\n").updates_by_installing());
        assert!(!manifest("update_args = [\"update\"]\n").updates_by_installing(), "its own updater");
        // Nothing to run again where the install can only be copied.
        let piped = "default = \"curl -fsSL https://x.dev/i.sh | sh\"\nupdate_reinstalls = true\n";
        let text = format!("schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[install]\n{piped}");
        assert_eq!(Plugin::new(Manifest::parse(&text).unwrap(), None).updates_by_installing(), !cfg!(windows));
        // The built-in DeepSeek Harness: its own updater needs pnpm.
        let builtin = crate::Registry::builtin();
        assert!(builtin.get(&duolo_core::model::AgentKind("dsh".into())).unwrap().updates_by_installing());
    }

    /// With a program of its own for reviews, that one's version counts, not the terminal's.
    #[test]
    fn review_arguments_fit_the_program_that_reviews() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"duolo-test-toy-tui\"\n[review]\n\
                    command = \"duolo-test-toy-core\"\nargs = [\"-p\", \"--restricted\"]\n\
                    args_since = { \"--restricted\" = \"2.0.0\" }\n";
        let plugin = Plugin::new(Manifest::parse(text).unwrap(), None);
        let version = ["--version".to_string()];
        process::remember("duolo-test-toy-tui", &version, "3.0.0");
        process::remember("duolo-test-toy-core", &version, "1.5.0");
        let argv = plugin.review().unwrap().argv;
        assert!(!argv.contains(&"--restricted".to_string()), "{argv:?}");
    }

    /// An argument only newer versions take is left out for an older one, which would refuse to run with it; kept
    /// when the version is unknown.
    #[test]
    fn arguments_an_older_version_lacks_are_left_out() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[review]\n\
                    args = [\"-p\", \"--restricted\"]\nargs_since = { \"--restricted\" = \"2.1.248\" }\n";
        let spec = Manifest::parse(text).unwrap().review.unwrap();
        assert_eq!(super::headless_args(&spec, Some("2.1.81")), ["-p"]);
        assert_eq!(super::headless_args(&spec, Some("2.1.248")), ["-p", "--restricted"]);
        assert_eq!(super::headless_args(&spec, None), ["-p", "--restricted"]);
        // Naming an argument that isn't there is a mistake in the declaration.
        assert!(Manifest::parse(&text.replace("[\"-p\", \"--restricted\"]", "[\"-p\"]")).is_err());
    }
}
