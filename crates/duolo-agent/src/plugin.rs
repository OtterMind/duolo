//! 一个可以用的 Agent：声明加上用户在 config.toml 里的修改。

use duolo_core::process::{self, FeatureGate, OneShot, VersionGate};
use duolo_core::{AgentKind, AgentOverride, AgentRole, Permission, Surface, UserEnv, UserError};

use std::path::{Path, PathBuf};

use duolo_core::paths::same_folder;
use duolo_core::text::{is_older, version_in};

use crate::accounts::{self, Account, RunAs};
use crate::hooks::{self, HookEvent};
use crate::manifest::{
    AskSpec, ChatEffort, HeadlessSpec, Keys, Manifest, OwnKeySpec, PromptVia, Screen, SwitchSpec, TrustScope,
    TrustSpec, EFFORT, FILE, INSTRUCTIONS, INSTRUCTIONS_JSON, MODEL, SESSION, SETTINGS,
};
use crate::transcript::{self, Home, Sessions, Watch};
use crate::trust;
use crate::usage::UsageLocation;

/// A change of model settings in a running terminal ([`Plugin::switch_commands`]). None: the agent's own default.
#[derive(Debug, Clone, Copy, Default)]
pub struct ModelSwitch<'a> {
    pub model: Option<&'a str>,
    pub model_changes: bool,
    pub effort: Option<&'a str>,
    pub effort_changes: bool,
    /// The default model as the agent's list has it, and the default level of the model changed to.
    pub listed_model: Option<&'a str>,
    pub listed_effort: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub struct Plugin {
    manifest: Manifest,
    icon: Option<String>,
    logo: Option<String>,
    package: Option<&'static str>,
    /// The version it has where it is about to run (None: it doesn't say there), when that may be another than the
    /// one asked for the whole computer: see [`Plugin::at_release`].
    release: Option<Option<String>>,
    /// The review command config.toml has in place of the plugin's.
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
    /// Instead of `instructions`: the options that name the file they are in ([`Plugin::instructions_by_file`]).
    pub instructions_by_file: Option<&'a [String]>,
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
pub fn named_after(file: &str, command: &str) -> bool {
    let (file, command) = (file.to_lowercase(), command.to_lowercase());
    let Some(rest) = file.strip_prefix(command.trim_end_matches(".exe")) else { return false };
    let mut words = rest.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    !rest.starts_with(char::is_alphanumeric)
        && words.all(|w| BUILD_WORDS.contains(&w) || w.contains(|c: char| c.is_ascii_digit()))
}

impl Plugin {
    pub(crate) fn new(manifest: Manifest, icon: Option<String>) -> Self {
        let phone_icon = icon
            .as_deref()
            .filter(|_| manifest.added_in_settings)
            .and_then(|svg| crate::icon::shapes(&manifest.id, svg));
        Self { manifest, icon, logo: None, package: None, release: None, review_command: None, phone_icon }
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
        if let Some(command) = &changes.command {
            // A program of another name (a wrapper, `gh` for Copilot) need not take what makes the plugin's own say its
            // version, and would look as if it couldn't be run. A build of it (`copilot-linux-x64`) does.
            let file = Path::new(command).file_name().unwrap_or_default().to_string_lossy();
            if !named_after(&file, &self.manifest.command) {
                self.manifest.install.version_args.clear();
            }
            self.manifest.command.clone_from(command);
            // One that is missing must not become another program, as in `Registry::load`.
            if let Some(chat) = &mut self.manifest.chat {
                chat.alone = false;
            }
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
        if changes.review_args.is_some() {
            // It is about the plugin's own arguments.
            self.manifest.start.review_until = None;
        }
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

    /// What an error record calls it: its id only where it ships with Duolo. Any other's is what the user called it.
    pub fn reported_id(&self) -> &str {
        self.package.map_or("custom", |_| self.id())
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

    /// Before it is started, where no environment check may have come first: how it is started depends on its version,
    /// which is only read from memory under the engine's lock. The same as that check does, so that both think the same
    /// of it: the first copy that runs is found, and asked. Nothing is run once its version is known, or once it was
    /// seen to run when nothing depends on its version, or right after it took too long to say. Not under that lock.
    pub fn learn_version(&self) {
        let enough = || {
            self.version().is_some()
                || !self.goes_by_version() && process::seen_to_run(self.command())
                || process::slow_to_answer(self.command(), &self.version_args())
        };
        if !self.kind().is_shell() && !enough() {
            process::settle_version(self.command(), &self.version_args(), std::time::Duration::from_secs(10));
        }
        // Whether chat mode is offered, also without the terminal's command, goes by its own program.
        let chat = self.chat_command();
        let asked = |args: &[String]| known_version(chat).is_some() || process::slow_to_answer(chat, args);
        if chat != self.command() && self.chat_minimum_version().is_some() && !asked(&standard_version_args()) {
            process::settle_version(chat, &standard_version_args(), std::time::Duration::from_secs(10));
        }
    }

    /// How it runs depends on its version.
    pub fn goes_by_version(&self) -> bool {
        !self.manifest.versions().is_empty()
    }

    /// The same agent where `version` of it runs: every decision by its version is then about that one.
    pub fn at_release(&self, version: Option<String>) -> Self {
        Self { release: Some(version), ..self.clone() }
    }

    /// Before [`Plugin::account_status`] where no environment check came first: a version too old for that check has to
    /// be known as such, or it would be asked. Runs it: not under the engine's lock.
    pub fn probe_status_version(&self) {
        if self.manifest.account.as_ref().is_some_and(|a| a.status_since.is_some() || a.login_since.is_some()) {
            self.learn_version();
        }
    }

    /// What makes it say its version (`[install].version_args`).
    pub fn version_args(&self) -> Vec<String> {
        match self.manifest.install.version_args.as_slice() {
            [] => standard_version_args(),
            args => args.to_vec(),
        }
    }

    /// The same for `program`, which may be another one it runs (`[chat].command`, `[review].command`).
    pub fn version_args_of(&self, program: &str) -> Vec<String> {
        if program == self.command() {
            self.version_args()
        } else {
            standard_version_args()
        }
    }

    /// Asks for the version when it says whether accounts share their conversations ([`Self::own_sessions`]) and isn't
    /// known: right after Duolo starts, or once the agent was updated. Runs it: not under the engine lock.
    pub fn probe_account_version(&self) {
        let since = self.manifest.account.as_ref().and_then(|a| a.own_sessions_since.as_deref());
        if since.is_some_and(|since| is_older("0.0.0", since)) {
            self.learn_version();
        }
    }

    /// Read the cached version without running a process under the engine lock.
    pub fn version(&self) -> Option<String> {
        if let Some(version) = &self.release {
            return version.clone();
        }
        process::probed(self.command(), &self.version_args()).and_then(|out| version_in(&out))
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
    /// config folder); run as another `account` than the default, they go into that account's folder when it reads them
    /// there (`hooks.account_file`). False when it takes them otherwise, or as for `hook_targets`, or while it still has
    /// to download what it needs (`[first_start]`): with a script of Duolo's there it would show nothing until that is
    /// done, so one an earlier start placed is taken out again.
    pub fn install_hooks(
        &self,
        program: &Path,
        version: Option<&str>,
        home: &Home,
        account: Option<&Account>,
        worktree: &Path,
    ) -> anyhow::Result<bool> {
        let Some(spec) = self.manifest.hooks.as_ref() else { return Ok(false) };
        let Some(file) = &spec.file else { return Ok(false) };
        let Some(events) = self.hook_targets(version) else { return Ok(false) };
        let Some(format) = hooks::format(&spec.format) else { return Ok(false) };
        let of_account = account.and_then(|a| a.dir.as_ref()).zip(spec.account_file.as_ref());
        let path = match of_account {
            Some((dir, file)) => dir.join(file),
            None => home.config_file(file, spec.env.as_deref(), spec.env_file.as_deref(), worktree),
        };
        if self.first_start_pending(version, home, worktree) {
            format.leave_out(&path)?;
            return Ok(false);
        }
        let placed = format.install(&path, &hooks::shared_command(program, spec.powershell), &events)?;
        if let Some(approval) = spec.approve.as_deref().and_then(hooks::approval) {
            let folder = path.parent().unwrap_or(Path::new("."));
            let record = spec.approve_file.as_ref().map(|name| folder.join(name));
            approval.approve(folder, &path, record.as_deref(), &placed)?;
        }
        Ok(true)
    }

    /// It has yet to download what it needs on its first start (`[first_start]`), or is doing so. Looks on the disk.
    pub fn first_start_pending(&self, version: Option<&str>, home: &Home, worktree: &Path) -> bool {
        let Some(first) = &self.manifest.first_start else { return false };
        if version.zip(first.until.as_deref()).is_some_and(|(version, until)| !is_older(version, until)) {
            return false;
        }
        let file = home.config_file(&first.file, first.env.as_deref(), first.env_file.as_deref(), worktree);
        match &first.contains {
            Some(text) => !std::fs::read_to_string(file).is_ok_and(|found| found.contains(text)),
            None => !file.exists(),
        }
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

    /// The command of that part, installed or not.
    pub fn part(&self) -> Option<&str> {
        self.manifest.install.part.as_deref()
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

    /// Other programs that go by its command's name, see `[install].namesakes`.
    pub fn namesakes(&self) -> &[String] {
        &self.manifest.install.namesakes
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

    /// Where desktop apps carry the command, as declared (`[install].bundled`).
    pub fn app_places(&self) -> &[String] {
        &self.manifest.install.bundled
    }

    /// Where desktop apps carry the command, see `[install].bundled`; those this system can't have are left out.
    pub fn app_commands(&self) -> Vec<std::path::PathBuf> {
        self.manifest.install.bundled.iter().map(|d| expand(d)).filter(|d| !d.as_os_str().is_empty()).collect()
    }

    /// The same for the program for chat mode (`[chat].bundled`).
    pub fn app_chat_places(&self) -> &[String] {
        self.manifest.chat.as_ref().map(|c| c.bundled.as_slice()).unwrap_or_default()
    }

    /// Where desktop apps carry the program for chat mode, as [`Plugin::app_commands`].
    pub fn app_chat_commands(&self) -> Vec<std::path::PathBuf> {
        self.app_chat_places().iter().map(|d| expand(d)).filter(|d| !d.as_os_str().is_empty()).collect()
    }

    /// Other commands it can't run without, see `[install].needs`.
    pub fn needs(&self) -> &[crate::manifest::NeedSpec] {
        &self.manifest.install.needs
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

    /// Whether the plugin declares a sign-in check, independent of the installed version.
    pub fn has_account_status(&self) -> bool {
        self.manifest.account.as_ref().is_some_and(|a| !a.status_args.is_empty())
    }

    /// The command that says whether it is signed in; None when the plugin declares none or this version lacks it.
    /// With the variables it starts with (no self-update, say), so it looks where a real run does.
    pub fn account_status(&self) -> Option<OneShot> {
        let spec = self.manifest.account.as_ref()?;
        // A gated check can be interpreted as a prompt: only a version known to support it runs it.
        // One that can't be read isn't known to.
        let old = |v: String, since: &str| duolo_core::text::parse_version(&v).is_none() || is_older(&v, since);
        if spec.status_since.as_ref().is_some_and(|since| self.version().is_none_or(|v| old(v, since))) {
            return None;
        }
        self.login_step(&spec.status_args)
    }

    /// The command that signs `account` out by itself; None when the plugin declares none or this version lacks it.
    pub fn sign_out(&self, account: &Account, set: &UserEnv) -> Option<OneShot> {
        Some(self.run_as(account, set).command(self.login_step(&self.manifest.account.as_ref()?.logout_args)?))
    }

    /// One of the commands about its sign-in that need no terminal.
    fn login_step(&self, args: &[String]) -> Option<OneShot> {
        (!args.is_empty() && self.has_login_commands()).then(|| OneShot {
            argv: std::iter::once(self.command().to_string()).chain(args.iter().cloned()).collect(),
            env: self.start_env(),
            ..Default::default()
        })
    }

    /// The installed version has the commands about its sign-in (see `[account].login_since`).
    fn has_login_commands(&self) -> bool {
        let since = self.manifest.account.as_ref().and_then(|a| a.login_since.as_deref());
        since.is_none_or(|since| self.version().is_some_and(|version| !is_older(&version, since)))
    }

    /// The account uses a model provider of the user's own (see `[account].own_provider`): it needs no sign-in.
    pub fn uses_own_provider(&self, account: &Account, set: &UserEnv) -> bool {
        let Some(spec) = self.manifest.account.as_ref().and_then(|a| a.own_provider.as_ref()) else { return false };
        let Some(folder) = self.account_folder(account, set) else { return false };
        let Ok(text) = std::fs::read_to_string(folder.join(&spec.file)) else { return false };
        let Ok(config) = text.parse::<toml::Table>() else { return false };
        config.get(&spec.key).and_then(toml::Value::as_str).is_some_and(|v| !spec.builtin.iter().any(|b| b == v))
    }

    /// A session of it runs on a provider or a key of the user's own, not on the account's sign-in
    /// (`[account].own_provider`, `own_key`). `home`: with the variables it was started with; `cwd`: where it runs;
    /// `chat`: in chat mode, where it can't ask whether to use a key it finds.
    pub fn uses_own_key(&self, home: &Home, account: &Account, set: &UserEnv, cwd: &Path, chat: bool) -> bool {
        if self.uses_own_provider(account, set) {
            return true;
        }
        let Some(spec) = self.manifest.account.as_ref().and_then(|a| a.own_key.as_ref()) else { return false };
        let declined = spec.declined.as_ref().filter(|_| !chat).map(|declined| {
            let env = self.manifest.account.as_ref().and_then(|a| a.home_env.as_deref());
            let kept = settings_json(&home.config_file(&declined.file, env, None, cwd));
            let ends = kept.as_ref().and_then(|kept| kept.pointer(&declined.list)?.as_array().cloned());
            (declined.var.as_str(), ends.unwrap_or_default())
        });
        let gives = |name: &str, value: &str| {
            let no = declined.as_ref().filter(|(var, _)| *var == name).is_some_and(|(_, ends)| {
                ends.iter().filter_map(|end| end.as_str()).any(|end| !end.is_empty() && value.trim().ends_with(end))
            });
            is_on(value) && !no
        };
        let own = self.own_settings(spec, home, account, set, cwd);
        let files = own.into_iter().chain(spec.folder_settings.iter().map(|file| cwd.join(file)));
        own_key_in_env(spec, home, &gives) || files.into_iter().any(|file| has_own_key(spec, &file, true, &gives))
    }

    /// The same for a review of it, in a copy of the task's folder. One given only the `env` of the user's settings
    /// (`[review].settings_env`) reads no others, so it doesn't run the command there that prints a key.
    pub fn review_uses_own_key(&self, home: &Home, account: &Account, set: &UserEnv, cwd: &Path) -> bool {
        if self.uses_own_provider(account, set) {
            return true;
        }
        let Some(spec) = self.manifest.account.as_ref().and_then(|a| a.own_key.as_ref()) else { return false };
        let env_only = self.review_command.is_none()
            && self.manifest.review.as_ref().is_some_and(|review| review.settings_env.is_some());
        let gives = |_: &str, value: &str| is_on(value);
        own_key_in_env(spec, home, &gives)
            || self
                .own_settings(spec, home, account, set, cwd)
                .is_some_and(|file| has_own_key(spec, &file, !env_only, &gives))
    }

    /// The settings file in the account's folder that may give a key of the user's own.
    fn own_settings(
        &self,
        spec: &OwnKeySpec,
        home: &Home,
        account: &Account,
        set: &UserEnv,
        cwd: &Path,
    ) -> Option<PathBuf> {
        Some(self.config_dir(home, account, set, cwd)?.join(spec.settings.as_deref()?))
    }

    /// The account's folder: its own, or for the default one where `home_env` points, in what the user set for the agent
    /// or else in the environment, or `home`.
    fn account_folder(&self, account: &Account, set: &UserEnv) -> Option<PathBuf> {
        if let Some(dir) = &account.dir {
            return Some(dir.clone());
        }
        let spec = self.manifest.account.as_ref()?;
        let given = |env: &str| {
            let set = set.iter().rev().find(|(name, value)| name == env && Path::new(value).is_absolute());
            set.map(|(_, value)| value.into()).or_else(|| process::var_os(env)).filter(|v| !v.is_empty())
        };
        let given = spec.home_env.as_deref().and_then(given);
        given.map(PathBuf::from).or_else(|| spec.home.as_deref().map(expand))
    }

    fn default_folder(&self, set: &UserEnv) -> PathBuf {
        self.account_folder(&Account::default_account(), set).unwrap_or_default()
    }

    /// 查某个账号有没有登录的命令。
    pub fn account_status_of(&self, account: &Account, set: &UserEnv) -> Option<OneShot> {
        Some(self.run_as(account, set).command(self.account_status()?))
    }

    /// Whether the account is signed in and who it is, from the file it keeps that in (`[account].login_file`).
    /// The default account may be signed in where Duolo doesn't look (an API key in a variable, the system's
    /// credential store), so without the file that is unknown; one added in Duolo has nothing else.
    pub fn login_on_file(&self, account: &Account, set: &UserEnv) -> (Option<bool>, Option<String>) {
        let spec = self.manifest.account.as_ref().and_then(|a| a.login_file.as_ref());
        let (Some(spec), Some(folder)) = (spec, self.account_folder(account, set)) else { return (None, None) };
        if spec.until.as_ref().is_some_and(|until| self.version().is_none_or(|v| !is_older(&v, until))) {
            return (None, None);
        }
        let read = |file: &str| {
            let text = std::fs::read_to_string(folder.join(file)).ok()?;
            if file.ends_with(".toml") {
                return toml::from_str::<serde_json::Value>(&text).ok();
            }
            serde_json::from_str::<serde_json::Value>(&crate::usage_sources::strip_jsonc(&text)).ok()
        };
        let found = read(&spec.file);
        let has_file = |dir: std::fs::ReadDir| dir.flatten().any(|entry| entry.path().is_file());
        let held = match (&found, &spec.key) {
            _ if folder.join(&spec.file).is_dir() => std::fs::read_dir(folder.join(&spec.file)).is_ok_and(has_file),
            (Some(login), Some(key)) => login.get(key).is_some_and(|v| !v.is_null()),
            (Some(login), None) => login.as_object().is_some_and(|o| !o.is_empty()),
            (None, _) => false,
        };
        if !held {
            return ((account.dir.is_some() && !spec.optional).then_some(false), None);
        }
        let named = spec.name_file.as_deref().map_or(found, read);
        let name = named.as_ref().zip(spec.name.as_deref()).and_then(|(v, at)| v.pointer(at)?.as_str());
        (Some(true), name.map(str::to_string).filter(|n| !n.is_empty()))
    }

    /// 启动时设置的环境变量（插件的 `[start].env`）。登录时也带上，免得它趁登录自动升级。
    pub fn start_env(&self) -> Vec<(String, String)> {
        self.manifest.start.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// The arguments that sign in; None when the plugin declares none or this version lacks them.
    pub fn login_args(&self) -> Option<&[String]> {
        let args = &self.manifest.account.as_ref()?.login_args;
        (!args.is_empty() && self.has_login_commands()).then_some(args.as_slice())
    }

    /// What the user types in the agent itself to sign in, when it has no command for it.
    pub fn login_command(&self) -> Option<&str> {
        let account = self.manifest.account.as_ref()?;
        account.login_command.as_deref().filter(|_| account.login_args.is_empty())
    }

    /// There is something to show or do about its account in Settings → AI accounts: a sign-in, a sign-in check or
    /// its usage.
    pub fn has_account(&self) -> bool {
        self.manifest.account.as_ref().is_some_and(|a| {
            !a.login_args.is_empty()
                || !a.status_args.is_empty()
                || a.login_command.is_some()
                || a.usage.is_some()
                || a.home_env.is_some()
        })
    }

    /// 选账号的环境变量；插件不支持多个账号时为 None。
    pub fn account_env(&self) -> Option<&str> {
        self.manifest.account.as_ref()?.home_env.as_deref()
    }

    /// The setting of the app `app` that names the account it uses for this agent (`[account].import`, `chosen`).
    pub fn import_choice(&self, app: &str) -> Option<&str> {
        self.manifest.account.as_ref()?.import.iter().find(|spec| spec.name == app)?.chosen.as_deref()
    }

    /// The accounts to choose from: the default one, those added in Duolo (under `own_root`) and those signed in to in
    /// other apps (when `home` is the user's own); only the default when it can't have several. Only looks at folders.
    pub fn accounts(&self, own_root: &Path, home: &Home, set: &UserEnv) -> Vec<Account> {
        self.one_per_login(self.account_folders(own_root, home), home, set)
    }

    /// One folder per login, preferring the default, then Duolo's, then other apps'.
    pub fn one_per_login(&self, mut found: Vec<Account>, home: &Home, set: &UserEnv) -> Vec<Account> {
        let mut logins = std::collections::HashSet::new();
        found.retain(|a| self.login(home, a, set).is_none_or(|login| logins.insert(login)));
        found
    }

    /// Who `account` is signed in as: the same in two folders with one login, which share its usage. None when not
    /// signed in or its provider can't tell.
    pub fn login(&self, home: &Home, account: &Account, set: &UserEnv) -> Option<String> {
        let source = crate::usage_source(self.usage_source()?)?;
        source.login(&self.usage_location(home, account, set)?)
    }

    /// Number the complete list before hiding removed accounts. A duplicate revealed by a removal gets a
    /// separate number after the complete list, as does the second folder of a login that is `in_use`: the numbers of
    /// the others don't depend on it. Read each folder's login only once.
    pub fn numbered_accounts(
        &self,
        folders: Vec<Account>,
        home: &Home,
        set: &UserEnv,
        removed: impl Fn(&Account) -> bool,
        in_use: impl Fn(&Account) -> bool,
    ) -> Vec<(Account, usize)> {
        let mut all = std::collections::HashSet::new();
        let mut visible = std::collections::HashSet::new();
        let mut count = 0;
        let mut rows = Vec::new();
        for (index, account) in folders.into_iter().enumerate() {
            let login = self.login(home, &account, set);
            let first = login.as_ref().is_none_or(|v| all.insert(v.clone()));
            let number = first.then_some(count);
            count += usize::from(first);
            if !removed(&account) && (login.is_none_or(|v| visible.insert(v)) || in_use(&account)) {
                rows.push((account, number, index));
            }
        }
        rows.into_iter().map(|(a, n, i)| (a, n.unwrap_or(count + i))).collect()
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

    /// What makes a command of this agent run as `account`.
    pub fn run_as(&self, account: &Account, set: &UserEnv) -> RunAs {
        let own = self.account_vars(account, set);
        let kept = set.iter().filter(|(name, _)| own.iter().all(|(other, _)| other != name));
        RunAs { vars: kept.chain(&own).cloned().collect(), args: self.account_args(account) }
    }

    /// Those of `set` that say where its conversations are, for a command line the user copies: the others may hold a
    /// key.
    pub fn data_vars(&self, set: &UserEnv) -> UserEnv {
        let manifest = &self.manifest;
        let mut names: Vec<&str> = Vec::new();
        if let Some(account) = &manifest.account {
            names.extend(account.home_env.as_deref());
            names.extend(account.shared_vars.keys().map(String::as_str));
        }
        if let Some(transcript) = &manifest.transcript {
            names.extend(transcript.home_env.as_deref().into_iter().chain(transcript.data_env.as_deref()));
        }
        names.extend(manifest.history.as_ref().map(|h| h.home_env.as_str()));
        if let Some(db) = manifest.session_list.as_ref().and_then(|list| list.database.as_ref()) {
            names.extend(std::iter::once(db.home_env.as_str()).chain(db.file_env.as_deref()));
        }
        set.only(|name| names.contains(&name))
    }

    /// The account's own variables; none for the default one. Where `set`, or the user's environment, already says where
    /// the shared conversations are, that stays.
    fn account_vars(&self, account: &Account, set: &UserEnv) -> Vec<(String, String)> {
        let (Some(spec), Some(env), Some(dir)) = (&self.manifest.account, self.account_env(), &account.dir) else {
            return Vec::new();
        };
        let default = self.default_folder(set).display().to_string();
        let home = dir.display().to_string();
        let own = self.own_sessions();
        let set = |name: &str| {
            let given = set.iter().rev().find(|(k, _)| k == name).map(|(_, value)| value.into());
            given.or_else(|| process::var_os(name)).is_some_and(|value| Path::new(&value).is_absolute())
        };
        let sessions = if own { &spec.own_vars } else { &spec.shared_vars };
        let more = spec.home_vars.iter().chain(sessions.iter().filter(|(name, _)| own || !set(name)));
        std::iter::once((env.to_string(), home.clone()))
            .chain(more.map(|(k, v)| (k.clone(), v.replace("{home}", &home).replace("{default}", &default))))
            .collect()
    }

    /// Its version keeps the conversations of each account apart (`[account].own_sessions_since`).
    pub fn own_sessions(&self) -> bool {
        let since = self.manifest.account.as_ref().and_then(|a| a.own_sessions_since.as_deref());
        since.is_some_and(|since| self.version().is_none_or(|version| !is_older(&version, since)))
    }

    /// An account may not go on with another's conversations: its version keeps them apart, or they are shared by links,
    /// which Duolo doesn't make on Windows (see [`accounts::prepare`]). Which account does: [`Self::keeps_apart`].
    pub fn sessions_apart(&self) -> bool {
        let linked = |a: &crate::manifest::AccountSpec| !a.share.is_empty() && a.shared_vars.is_empty();
        self.own_sessions() || (cfg!(windows) && self.manifest.account.as_ref().is_some_and(linked))
    }

    /// Whether `account` keeps conversations the default one can't open, and can't open the default one's; two accounts
    /// that don't can go on with each other's. The default one doesn't unless the agent's version keeps all apart. Where
    /// nothing says that Duolo linked its folders (another app's account, or Windows) they are looked at: Orca links
    /// its accounts' to the default ones unless told not to, on Windows too.
    pub fn keeps_apart(&self, account: &Account, set: &UserEnv) -> bool {
        if self.own_sessions() {
            return true;
        }
        let (Some(dir), Some(spec)) = (&account.dir, &self.manifest.account) else { return false };
        let looks = self.sessions_apart() || matches!(account.source, accounts::AccountSource::App(_));
        looks && !accounts::is_shared(dir, &self.default_folder(set), &spec.share)
    }

    /// The arguments every run as this account has right after the command (`[account].home_args`).
    fn account_args(&self, account: &Account) -> Vec<String> {
        let (Some(spec), Some(dir)) = (&self.manifest.account, &account.dir) else { return Vec::new() };
        spec.home_args.iter().map(|arg| arg.replace("{home}", &dir.display().to_string())).collect()
    }

    /// Prepares a new account's folder, see [`accounts::prepare`].
    pub fn prepare_account(&self, dir: &Path, set: &UserEnv) -> std::io::Result<()> {
        let spec = self.manifest.account.as_ref();
        let default = self.default_folder(set);
        // The agent creates its database but may not create its parent directory.
        let own = self.own_sessions();
        let (base, prefix) = if own { (dir, "{home}/") } else { (default.as_path(), "{default}/") };
        if let Some(account) = spec {
            let vars = if own { &account.own_vars } else { &account.shared_vars };
            for value in vars.values() {
                if let Some(folder) = value.strip_prefix(prefix).and_then(|file| Path::new(file).parent()) {
                    std::fs::create_dir_all(base.join(folder))?;
                }
            }
        }
        accounts::prepare(dir, &default, spec.map(|a| a.share.as_slice()).unwrap_or_default())
    }

    /// Links what the shared config names for `account`, when it is one of Duolo's own profiles. That may have changed
    /// since the account was added, by a tool that sets the agent up: before each run. Reads files: not under the
    /// engine's lock.
    #[cfg(not(unix))]
    pub fn share_named_files(&self, _: &Account, _: &UserEnv) {}

    #[cfg(unix)]
    pub fn share_named_files(&self, account: &Account, set: &UserEnv) {
        let Some(spec) = &self.manifest.account else { return };
        let (Some(named), Some(dir), accounts::AccountSource::Duolo) =
            (&spec.share_named, &account.dir, &account.source)
        else {
            return;
        };
        if let Err(err) = accounts::share_named(dir, &self.default_folder(set), named, &spec.sign_in) {
            eprintln!("cannot share what {} names in {}: {err}", named.file, dir.display());
            duolo_core::errors::failed_std("accounts.share", &err);
        }
    }

    /// [`Plugin::share_named_files`] for all the profiles in `own_root`.
    pub fn share_named_in(&self, own_root: &Path, set: &UserEnv) {
        if self.manifest.account.as_ref().is_some_and(|a| a.share_named.is_some()) {
            accounts::own(own_root).iter().for_each(|account| self.share_named_files(account, set));
        }
    }

    /// Older profiles may predate the first session. Only backfill explicitly shared directories in Duolo's
    /// own profiles, leaving optional files and externally managed accounts alone.
    #[cfg(unix)]
    pub fn repair_shared_directories(&self, own_root: &Path, set: &UserEnv) {
        let Some(spec) = &self.manifest.account else { return };
        let mut directories = spec.share.iter().filter(|name| name.ends_with('/')).peekable();
        if directories.peek().is_none() {
            return;
        }
        let default = self.default_folder(set);
        for dir in accounts::own(own_root).into_iter().filter_map(|a| a.dir).filter(|d| !d.is_symlink()) {
            for name in directories.clone() {
                if let Err(err) = accounts::share_path(&dir, &default, name) {
                    eprintln!("cannot restore shared directory in {}: {err}", dir.display());
                    duolo_core::errors::failed_std("accounts.share", &err);
                }
            }
        }
    }

    /// Duolo learns when an account ran out, from its errors (`[account].limit_errors`, `[chat].limit_messages`) or by
    /// reading the usage after a failed turn (`checks_usage`): another can then take over by itself.
    pub fn reports_limits(&self) -> bool {
        self.manifest.account.as_ref().is_some_and(|a| !a.limit_errors.is_empty())
            || !self.chat_limit_messages().is_empty()
            || self.checks_usage()
    }

    /// Another of its accounts can take over by itself: it can have several, and Duolo learns when one ran out or its
    /// sign-in expired (`[account].sign_in_errors`).
    pub fn switches_accounts(&self) -> bool {
        let expires = self.manifest.account.as_ref().is_some_and(|a| !a.sign_in_errors.is_empty());
        self.account_env().is_some() && (expires || self.reports_limits())
    }

    /// See [`crate::manifest::AccountSpec::checks_usage`].
    pub fn checks_usage(&self) -> bool {
        self.manifest.account.as_ref().is_some_and(|a| a.checks_usage)
    }

    /// Its hooks run in chat mode too (`[chat].hooks`).
    pub fn chat_hooks(&self) -> bool {
        self.manifest.chat.as_ref().is_some_and(|c| c.hooks)
    }

    /// Whether this error it reported means that usage ran out: one of `[account].limit_errors`, or the words of
    /// `[chat].limit_messages` the chat found.
    pub fn is_limit_error(&self, error: &str) -> bool {
        let kinds = self.manifest.account.as_ref().map_or(&[][..], |a| &a.limit_errors);
        kinds.iter().chain(self.chat_limit_messages()).any(|e| e == error)
    }

    /// Whether the error it reported means its account is signed out, see `[account].sign_in_errors`.
    pub fn is_sign_in_error(&self, error: &str) -> bool {
        self.manifest.account.as_ref().is_some_and(|a| a.sign_in_errors.iter().any(|e| e == error))
    }

    /// Identifier of the native provider selected by this agent's account declaration.
    pub fn usage_source(&self) -> Option<&str> {
        self.manifest.account.as_ref()?.usage.as_deref()
    }

    /// What the user can save in Settings for reading an account's usage.
    pub fn usage_keys(&self) -> &[crate::manifest::UsageKeySpec] {
        self.manifest.account.as_ref().map_or(&[], |a| &a.usage_keys)
    }

    /// Resolve the account location before the provider reads credentials outside the engine lock.
    pub fn usage_location(&self, home: &Home, account: &Account, set: &UserEnv) -> Option<UsageLocation> {
        let spec = self.manifest.account.as_ref()?;
        if matches!(home, Home::At(_)) {
            return None;
        }
        let home = self.home_with(home, set);
        let explicit = account.dir.clone().or_else(|| spec.home_env.as_deref().and_then(|var| home.env_dir(var)));
        let default = spec.home.as_deref().map(expand).unwrap_or_else(|| home.home());
        let (mut args, mut env) = (Vec::new(), self.start_env());
        self.run_as(account, set).launch(&mut args, &mut env);
        Some(UsageLocation {
            explicit,
            added: account.dir.is_some(),
            default,
            command: self.command().to_string(),
            args,
            env,
            env_remove: Vec::new(),
            saved: Vec::new(),
        })
    }

    /// The variables of the user's own its review runs with for `account`: those given in Duolo's Settings (`set`), then
    /// those of the agent's settings file (`[review] settings_env`). None for a review command of the user's own.
    pub fn review_user_env(&self, home: &Home, account: &Account, set: &UserEnv, cwd: &Path) -> Vec<(String, String)> {
        if self.review_command.is_some() {
            return Vec::new();
        }
        let file = self.manifest.review.as_ref().and_then(|s| s.settings_env.as_deref());
        let file = file.and_then(|file| Some(self.config_dir(home, account, set, cwd)?.join(file)));
        set.iter().cloned().chain(file.map(|file| settings_env(&file)).unwrap_or_default()).collect()
    }

    /// The account's config folder: its own, else the one the agent's variable names, else the default.
    fn config_dir(&self, home: &Home, account: &Account, set: &UserEnv, cwd: &Path) -> Option<PathBuf> {
        if let Some(dir) = &account.dir {
            return Some(dir.clone());
        }
        let spec = self.manifest.account.as_ref()?;
        if let Home::At(root) = home {
            return Some(root.clone());
        }
        let home = self.home_with(home, set);
        spec.home_env.as_deref().and_then(|var| home.env_path(var, cwd)).or_else(|| spec.home.as_deref().map(expand))
    }

    /// Where the agent keeps its data as `account` (its conversations, what it trusts). `home`: the user's, without
    /// anything of the agent's.
    pub fn home_for(&self, home: &Home, account: &Account, set: &UserEnv) -> Home {
        match self.account_vars(account, set) {
            vars if vars.is_empty() => self.home_with(home, set),
            vars => self.home_with(home, set).with_vars(vars),
        }
    }

    /// `home` as seen with the variables the agent starts with, before any account's.
    fn home_with(&self, home: &Home, set: &UserEnv) -> Home {
        home.with_vars(self.start_env().into_iter().chain(set.iter().cloned()))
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

    /// Its conversation isn't followed as it goes, but its database has it ([`Self::history`] gives a session's).
    pub fn keeps_conversation(&self) -> bool {
        !self.reads_conversation() && self.manifest.session_list.as_ref().is_some_and(|list| list.database.is_some())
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
        let old = |v: String| self.chat_minimum_version().is_some_and(|min| is_older(&v, min));
        !process::tells_no_version(command, &standard_version_args()) && !known_version(command).is_some_and(old)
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
        // A batch file goes through cmd.exe, which can't carry the text; the path of a file with it gets through.
        if let Some(by_file) = start.instructions_by_file {
            args.extend(by_file.iter().cloned());
        } else if let Some(text) = start.instructions.filter(|_| !batch) {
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
                // With what goes in front of it: the flag, or a space.
                (Some(prompt), _)
                    if batch || !process::fits_an_argument(&format!("{} {prompt}", spec.prompt_flag), &args) =>
                {
                    paste = Some(prompt.to_string())
                }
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
        if self.too_old_for(permission) {
            return &[];
        }
        match permission {
            Permission::Own => &[],
            Permission::Ask => &spec.ask,
            Permission::Edits => &spec.edits,
            Permission::Auto => &spec.auto,
            Permission::Full => &spec.full,
        }
    }

    /// The installed version doesn't have this level yet (`[permissions].since`).
    fn too_old_for(&self, permission: Permission) -> bool {
        self.older_than(self.manifest.permissions.since.get(&permission))
    }

    /// The installed version is known to be older than `minimum`.
    fn older_than(&self, minimum: Option<&String>) -> bool {
        minimum.is_some_and(|min| self.version().is_some_and(|v| is_older(&v, min)))
    }

    /// The same of `program`, which may be another one it runs.
    fn too_old_to_run(&self, program: &str, minimum: Option<&String>) -> bool {
        if program == self.command() {
            return self.older_than(minimum);
        }
        minimum.is_some_and(|min| known_version(program).is_some_and(|v| is_older(&v, min)))
    }

    fn too_old_for_headless(&self, spec: &HeadlessSpec) -> bool {
        self.too_old_to_run(spec.command.as_deref().unwrap_or(self.command()), spec.minimum_version.as_ref())
    }

    /// It can review in the terminal without changing anything: it declares how it is started read-only (`review_args`
    /// or `review_env`), and isn't known to be a version that no longer takes that ([`Self::takes_terminal_review`]),
    /// which a project may ask for another of. One that only chats here has no terminal to do it in.
    pub fn may_review_in_terminal(&self) -> bool {
        let start = &self.manifest.start;
        let declared = !start.review_args.is_empty() || !start.review_env.is_empty();
        let unsure = || self.version().is_none() || self.release.is_none() && process::picks_by_folder(self.command());
        declared && !self.chat_only() && (self.takes_terminal_review().is_ok() || unsure())
    }

    /// Its version still takes what starts it read-only in the terminal (`review_until`): asked before it is started
    /// so. Refused when the version isn't known; not being found (yet) is said as such, to be looked for again.
    pub fn takes_terminal_review(&self) -> Result<(), UserError> {
        let Some(until) = &self.manifest.start.review_until else { return Ok(()) };
        match self.version() {
            Some(version) if is_older(&version, until) => Ok(()),
            None if !self.known_installed() => Err(UserError::CommandNotFound { program: self.command().into() }),
            _ => Err(UserError::ReviewNotConfigured),
        }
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
        if self.too_old_for(permission) {
            return &NONE;
        }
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

    /// Its chat driver sets the level through the protocol and checks it against the session's model itself.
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
        if !is_effort_name(effort) {
            return Vec::new();
        }
        spec.effort_args.iter().map(|arg| arg.replace(EFFORT, effort)).collect()
    }

    /// Its own commands for changing the model in a running terminal (`[models.switch]`), when the installed version
    /// is known to take them.
    fn switch(&self) -> Option<&SwitchSpec> {
        let spec = self.manifest.models.as_ref()?.switch.as_ref()?;
        let known = match &spec.since {
            Some(since) => self.version().is_some_and(|v| !is_older(&v, since)),
            None => true,
        };
        (self.picks_model() && known).then_some(spec)
    }

    /// Its running terminal takes another model by a command ([`Self::switch_commands`]).
    pub fn switches_model(&self) -> bool {
        self.switch().is_some_and(|s| !s.model.is_empty())
    }

    /// Those commands make the choice its default for new sessions too.
    pub fn switch_saves_default(&self) -> bool {
        self.switch().is_some_and(|s| s.saves_default)
    }

    /// `screen` (its bottom rows) asks whether to switch the model as its command just said (`[models.switch].confirm`).
    pub fn asks_to_switch(&self, screen: &str) -> bool {
        // Without blanks: a dialog wraps where the terminal is narrow.
        let bare = |text: &str| text.split_whitespace().collect::<String>().to_lowercase();
        let screen = bare(screen);
        self.switch().is_some_and(|s| !s.confirm.is_empty() && s.confirm.iter().all(|w| screen.contains(&bare(w))))
    }

    /// Which of its own menus is on `screen`, by its place in `[models.switch].menus`.
    pub fn menu_on(&self, screen: &str) -> Option<usize> {
        let words = self.switch().map(|s| s.menus.as_slice()).filter(|words| !words.is_empty())?;
        screen.lines().find_map(|line| {
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
            words.iter().position(|w| !w.is_empty() && line.contains(w.as_str()))
        })
    }

    /// The command opening its own menu of models, or of reasoning levels, in a running terminal: for one that takes
    /// no choice with a command.
    pub fn switch_menu(&self, effort: bool) -> Option<&str> {
        let spec = self.switch()?;
        let command = if effort { &spec.effort_menu } else { &spec.model_menu };
        (!command.is_empty()).then_some(command.as_str())
    }

    /// Its running terminal has a command for the reasoning level.
    pub fn switch_sets_effort(&self) -> bool {
        self.switch().is_some_and(|s| !s.effort.is_empty())
    }

    /// That command has a word for the model's own level.
    pub fn switch_names_default_effort(&self) -> bool {
        self.switch_sets_effort() && self.switch().is_some_and(|s| s.default_effort.is_some())
    }

    /// What to type into its running terminal for `change`, in order; empty when nothing changes. None when it can't
    /// be said: it has no such command, or its default has to be named and isn't known.
    pub fn switch_commands(&self, change: &ModelSwitch<'_>) -> Option<Vec<String>> {
        let spec = self.switch().filter(|s| !s.model.is_empty())?;
        let named = |chosen: Option<&str>, word: &Option<String>, listed: Option<&str>| {
            chosen.or(word.as_deref()).or(listed).map(str::to_string)
        };
        let model = || {
            let id = named(change.model, &spec.default_model, change.listed_model)?;
            is_model_name(&id).then_some(id)
        };
        let mut commands = Vec::new();
        if change.model_changes {
            commands.push(spec.model.replace(MODEL, &model()?));
        }
        if change.effort_changes {
            if spec.effort.is_empty() {
                return None;
            }
            let level = named(change.effort, &spec.default_effort, change.listed_effort)?;
            commands.push(spec.effort.replace(EFFORT, Some(level.as_str()).filter(|e| is_effort_name(e))?));
        }
        Some(commands)
    }

    /// The ids its chat protocol reports can be passed in the terminal too (`[models].chat_ids`). An agent without
    /// `[models]` has no terminal use for them.
    pub fn chat_model_ids(&self) -> bool {
        self.manifest.models.as_ref().is_some_and(|m| m.chat_ids.unwrap_or(true))
    }

    /// The command listing its models (`[models].list`), with its start environment; None when it has none.
    pub fn model_list(&self) -> Option<OneShot> {
        self.model_command(&self.manifest.models.as_ref()?.list)
    }

    /// The same telling the models' reasoning levels too (`[models].list_efforts`), which some versions refuse.
    pub fn model_list_efforts(&self) -> Option<OneShot> {
        self.model_command(&self.manifest.models.as_ref()?.list_efforts)
    }

    fn model_command(&self, args: &[String]) -> Option<OneShot> {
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
    pub fn strict_models(&self, account: &Account, set: &UserEnv) -> bool {
        self.manifest.models.as_ref().is_some_and(|m| m.strict) && !self.uses_own_provider(account, set)
    }

    /// The models in what [`Plugin::model_list`] printed.
    pub fn parse_models(&self, output: &str) -> Vec<duolo_core::models::ModelInfo> {
        let format = self.manifest.models.as_ref().map(|m| m.format).unwrap_or_default();
        crate::manifest::parse_models(format, output)
    }

    /// Whether `output`, in which [`Plugin::parse_models`] found none, says that there are none.
    pub fn lists_no_models(&self, output: &str) -> bool {
        let format = self.manifest.models.as_ref().map(|m| m.format).unwrap_or_default();
        crate::manifest::lists_no_models(format, output)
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

    /// The options that give it Duolo's instructions in `file` (`[start].instructions_by_file`), in chat mode (`chat`)
    /// or in its terminal. None where they go another way: it declares none, its version is unknown or doesn't read a
    /// file yet, chat mode has options of its own, the user's (`own_args`, or `args` in config.toml)
    /// have the option for a file (theirs would be overridden) or for the text (Claude Code 2.1.40 doesn't start with
    /// both), or the path itself would not get through cmd.exe.
    pub fn instructions_by_file(&self, file: &str, chat: bool, own_args: &[String]) -> Option<Vec<String>> {
        let spec = self.manifest.start.instructions_by_file.as_ref()?;
        let program = if chat { self.chat_command() } else { self.command() };
        if chat
            && self.manifest.chat.as_ref().is_none_or(|c| c.instructions_args.is_some() || c.instructions_in_session)
        {
            return None;
        }
        let version = if program == self.command() { self.version() } else { known_version(program) };
        let options = [self.instructions_option(), self.instructions_file_option()];
        let names = |arg: &String| options.contains(&arg.split('=').next());
        if !version.is_some_and(|v| duolo_core::text::reaches(&v, &spec.since))
            || self.manifest.start.args.iter().chain(own_args).any(names)
        {
            return None;
        }
        let args: Vec<String> = spec.args.iter().map(|a| a.replace(FILE, file)).collect();
        (!process::trips_cmd(&args) || !process::runs_through_cmd(program)).then_some(args)
    }

    /// The option of [`Plugin::instructions_by_file`], like [`Plugin::instructions_option`].
    pub fn instructions_file_option(&self) -> Option<&str> {
        option_name(&self.manifest.start.instructions_by_file.as_ref()?.args, FILE)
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
            _ if chat && self.instructions_in_session() => InstructionsVia::Session,
            _ if !args.is_empty()
                && (!process::known_through_cmd(self.command())
                    || self.instructions_by_file("file", chat, &[]).is_some()) =>
            {
                InstructionsVia::Options
            }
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

    /// The request that opens its session in chat mode carries the instructions (`[chat].instructions_in_session`).
    pub fn instructions_in_session(&self) -> bool {
        self.manifest.chat.as_ref().is_some_and(|c| c.instructions_in_session)
    }

    /// The `_meta` that opens an ACP session with the instructions (`[chat].instructions_meta`).
    pub fn chat_instructions_meta(&self, text: &str) -> Option<serde_json::Value> {
        let meta = self.manifest.chat.as_ref()?.instructions_meta.as_ref()?;
        serde_json::from_str(&meta.replace(INSTRUCTIONS_JSON, &serde_json::Value::from(text).to_string())).ok()
    }

    /// Why it ended at once, going by what it `said` (`[start].exit_reasons`); None when it isn't one of those known.
    pub fn exit_reason(&self, said: &str) -> Option<&str> {
        let mut known = self.manifest.start.exit_reasons.iter();
        known.find(|(_, words)| words.iter().any(|w| said.contains(w.as_str()))).map(|(reason, _)| reason.as_str())
    }

    /// How the text begins that ends a turn cut short by a lost connection (`[chat].connection_errors`).
    pub fn chat_connection_errors(&self) -> &[String] {
        self.manifest.chat.as_ref().map_or(&[], |chat| &chat.connection_errors)
    }

    /// Words in a refused message's error that mean usage ran out (`[chat].limit_messages`).
    pub fn chat_limit_messages(&self) -> &[String] {
        self.manifest.chat.as_ref().map_or(&[], |chat| &chat.limit_messages)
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
        if self.too_old_to_run(self.chat_command(), spec.minimum_version.as_ref()) {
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

    /// It names an entry of the ACP Registry: one added from there, which Duolo downloads and makes the command of.
    pub fn in_acp_registry(&self) -> bool {
        self.manifest.chat.as_ref().is_some_and(|c| !c.registry.is_empty())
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
    /// written. Empty where the session's request carries them, and through cmd.exe, which cannot carry the text
    /// ([`process::runs_through_cmd`]).
    pub fn chat_instructions_args(&self, text: &str) -> Vec<String> {
        let Some(spec) = &self.manifest.chat else { return Vec::new() };
        if spec.instructions_in_session || process::runs_through_cmd(self.chat_command()) {
            return Vec::new();
        }
        let args = spec.instructions_args.as_ref().unwrap_or(&self.manifest.start.instructions_args);
        fill_instructions(args, text)
    }

    /// Its read-only background review command, as declared: whether the release that runs takes it is known only once
    /// that is asked where the review runs ([`Plugin::review_minimum`]). None: it reviews without one (`duolo_engine`'s
    /// `reviewer`).
    pub fn review(&self) -> Option<OneShot> {
        match &self.review_command {
            Some(argv) => Some(OneShot::from(argv.clone())),
            None => self.manifest.review.as_ref().map(|spec| self.headless(spec)),
        }
    }

    /// A review command ([`Plugin::review`], [`Plugin::self_review`]) run as `account`: with its variables (the user's go
    /// before the review's own, see [`Plugin::review_user_env`]), and its arguments unless the command is the user's own,
    /// which may run another program.
    pub fn review_as(&self, command: OneShot, account: &Account, set: &UserEnv) -> OneShot {
        let mut run = self.run_as(account, set);
        run.vars = self.account_vars(account, set);
        if self.review_command.is_some() {
            run.args.clear();
        }
        run.command(command)
    }

    /// [`Plugin::review`] is a command of the user's own (`review_command`): the agent's version says nothing of it.
    pub fn reviews_by_own_command(&self) -> bool {
        self.review_command.is_some()
    }

    /// The program its review command declares (`[review].command`), when it isn't the terminal's: the versions declared
    /// for the agent say nothing of that one.
    pub fn review_program(&self) -> Option<&str> {
        let spec = self.manifest.review.as_ref().filter(|_| self.review_command.is_none())?;
        spec.command.as_deref().filter(|program| *program != self.command())
    }

    /// The first version that can run [`Plugin::review`], when it says so.
    pub fn review_minimum(&self) -> Option<&str> {
        self.manifest.review.as_ref().filter(|_| self.review_command.is_none())?.minimum_version.as_deref()
    }

    /// It has a review command, which the version of the whole computer isn't known to be too old for: what to say of
    /// it before a review.
    fn has_review_command(&self) -> bool {
        self.review_command.is_some() || self.manifest.review.is_some() && !self.too_old_to_review()
    }

    fn too_old_to_review(&self) -> bool {
        self.manifest.review.as_ref().is_some_and(|spec| self.too_old_for_headless(spec))
    }

    /// Its review command can only be asked not to change anything (`[review] may_write`), or is one of the user's own,
    /// which Duolo can't tell reads only.
    pub fn review_may_write(&self) -> bool {
        self.review_command.is_some() || self.manifest.review.as_ref().is_some_and(|s| s.may_write)
    }

    /// It can review: with its review command, or in a terminal (`duolo_engine`'s `reviewer`), which a chat-only one
    /// doesn't have. Not the built-in shell, which would run the prompt as commands.
    pub fn reviews(&self) -> bool {
        self.has_review_command() || self.reviews_as_it_is()
    }

    /// It can review in a terminal, without a review command.
    pub fn reviews_as_it_is(&self) -> bool {
        !(self.chat_only() || self.kind().is_shell())
    }

    /// It reviews with a read-only command; otherwise it is told not to change anything and checked afterwards.
    pub fn reviews_read_only(&self) -> bool {
        self.has_review_command() && !self.review_may_write()
    }

    /// An overridden review command need not understand the plugin's native subcommand.
    pub fn supports_self_review(&self) -> bool {
        !self.too_old_to_review() && self.self_review().is_some()
    }

    /// As declared, like [`Plugin::review`].
    pub fn self_review(&self) -> Option<OneShot> {
        let spec = self.manifest.review.as_ref().filter(|_| self.review_command.is_none())?;
        let mut command = self.headless(spec);
        command.argv.extend(spec.self_review_args.iter().cloned());
        (!spec.self_review_args.is_empty()).then_some(command)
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
        let spec = self.manifest.quick.as_ref().filter(|spec| !self.too_old_for_headless(spec))?;
        Some(self.headless(spec))
    }

    fn headless(&self, spec: &HeadlessSpec) -> OneShot {
        let program = spec.command.as_deref().unwrap_or(self.command());
        let mut argv = vec![program.to_string()];
        argv.extend(spec.args.iter().cloned());
        let by_version = !spec.args_since.is_empty() || !spec.args_until.is_empty();
        let versions = by_version.then(|| VersionGate {
            ask: self.version_args_of(program),
            since: spec.args_since.clone(),
            until: spec.args_until.clone(),
        });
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
            versions,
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

    /// Whether nothing is left of session `id` in `home`; None when that can't be told, which must not be taken for
    /// gone: starting over gives the agent its request again. Looks through folders: not under the engine's lock.
    pub fn session_gone(&self, cwd: &Path, home: &Home, id: &str) -> Option<bool> {
        if !transcript::is_session_id(id) {
            return None;
        }
        let spec = self.manifest.transcript.as_ref();
        let kept = spec.and_then(|spec| Some((spec, transcript::format(&spec.format).filter(|f| f.watches())?)));
        if let Some((spec, format)) = kept {
            let data = home.data_dir(&spec.home, &transcript_envs(spec), cwd);
            if format.session_path(&data, cwd, id).is_some() {
                return Some(self.session_file_missing(cwd, home, id));
            }
            if std::fs::read_dir(&data).is_err_and(|err| err.kind() != std::io::ErrorKind::NotFound) {
                return None;
            }
            let real = duolo_core::paths::real(cwd);
            return Some(![Some(cwd), real.as_deref()].into_iter().flatten().any(|dir| format.keeps(&data, dir, id)));
        }
        if let Some(spec) = &self.manifest.history {
            let data = home.data_dir(&spec.home, &[&spec.home_env], cwd);
            return transcript::indexed_history(spec.format, &data, cwd, Some(id)).ok().map(|rows| rows.is_empty());
        }
        transcript::session_database_one(&self.session_database(home)?, id).ok().map(|found| found.is_none())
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
        self.supports_history()
            && transcript::is_session_id(id)
            && self.finds_record(cwd, home, id).unwrap_or_else(|| self.manifest.transcript.is_none())
    }

    /// The record of session `id` is seen in `home`: false also when this agent's can't be looked for.
    pub fn holds_session(&self, cwd: &Path, home: &Home, id: &str) -> bool {
        transcript::is_session_id(id) && self.finds_record(cwd, home, id) == Some(true)
    }

    /// Whether `home` has a record of session `id`; None when there is no way to look for one.
    fn finds_record(&self, cwd: &Path, home: &Home, id: &str) -> Option<bool> {
        if let Some(spec) = &self.manifest.transcript {
            let format = transcript::format(&spec.format)?;
            let data = home.data_dir(&spec.home, &transcript_envs(spec), cwd);
            return Some(transcript::has_file_session(format, &data, cwd, id));
        }
        let spec = self.manifest.history.as_ref()?;
        let data = home.data_dir(&spec.home, &[&spec.home_env], cwd);
        Some(transcript::indexed_history(spec.format, &data, cwd, Some(id)).is_ok_and(|rows| !rows.is_empty()))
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

    /// Deletes the sign-in (`[account].sign_in`) in `folder`, a removed account's. What can't be deleted stays.
    pub fn delete_sign_in(&self, folder: &Path) {
        let Some(spec) = &self.manifest.account else { return };
        for name in &spec.sign_in {
            if let Err(err) = accounts::delete_in(folder, name) {
                eprintln!("cannot delete {name} of a removed {} account: {err}", self.id());
                duolo_core::errors::failed_std("accounts.delete", &err);
            }
        }
    }

    fn session_database(&self, home: &Home) -> Option<PathBuf> {
        let db = self.manifest.session_list.as_ref()?.database.as_ref()?;
        let named = db.file_env.as_deref().and_then(|var| home.env_dir(var)).filter(|file| file.is_absolute());
        let file = named.unwrap_or_else(|| home.data_dir(&db.home, &[&db.home_env], &home.home()).join(&db.file));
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
    /// The request that opens the session, in a field made for them (`[chat].instructions_in_session`).
    Session,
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

/// A reasoning level as a catalog names it: never an extra option, a structured configuration value or more words.
fn is_effort_name(effort: &str) -> bool {
    !effort.is_empty()
        && !effort.starts_with('-')
        && effort.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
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
    if path == "~" {
        return process::home_dir();
    }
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
    settings_json(path).map(|settings| env_in(&settings)).unwrap_or_default()
}

/// A variable that switches a key or a provider on.
fn is_on(value: &str) -> bool {
    !matches!(value.trim(), "" | "0" | "false")
}

/// A variable the agent starts with gives a key of the user's own: `gives` tells by its name and value.
fn own_key_in_env(spec: &OwnKeySpec, home: &Home, gives: &dyn Fn(&str, &str) -> bool) -> bool {
    spec.vars.iter().any(|name| home.env_dir(name).is_some_and(|v| gives(name, &v.to_string_lossy())))
}

/// The JSON settings in `file` do: in their `env`, or with a command that prints one when it runs that (`setting`).
fn has_own_key(spec: &OwnKeySpec, file: &Path, setting: bool, gives: &dyn Fn(&str, &str) -> bool) -> bool {
    let Some(settings) = settings_json(file) else { return false };
    let command = spec.setting.as_deref().filter(|_| setting);
    command.is_some_and(|key| settings.get(key).is_some_and(|v| !v.is_null()))
        || env_in(&settings).iter().any(|(name, value)| spec.vars.contains(name) && gives(name, value))
}

fn settings_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn env_in(settings: &serde_json::Value) -> Vec<(String, String)> {
    let Some(env) = settings.get("env").and_then(serde_json::Value::as_object) else { return Vec::new() };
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

/// The version `program`, one of an agent's other than its own command, told when last asked.
fn known_version(program: &str) -> Option<String> {
    process::probed(program, &standard_version_args()).and_then(|out| version_in(&out))
}

fn standard_version_args() -> Vec<String> {
    vec!["--version".to_string()]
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

    fn set(vars: &[(&str, &str)]) -> UserEnv {
        let mut settings = duolo_core::Settings::default();
        settings.agent_env.insert("x".into(), vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
        settings.env_for("x")
    }

    /// `--gemini_dir` belongs to Antigravity's own program, not to what a command of the user's runs.
    #[test]
    fn an_accounts_arguments_go_on_the_agents_own_review_command_only() {
        let account = Account { dir: Some("/accounts/1".into()), source: crate::AccountSource::Duolo };
        let argv = |config: &str| {
            let config: duolo_core::Config = toml::from_str(config).unwrap();
            let (agents, _) = crate::Registry::load(&config, Path::new("/none"));
            let plugin = agents.get(&AgentKind("antigravity".into())).unwrap().clone();
            let command = plugin.review().unwrap_or_else(|| OneShot::from(vec!["agy".to_string(), "-p".to_string()]));
            plugin.review_as(command, &account, &UserEnv::default()).argv
        };
        assert!(argv("").iter().any(|a| a == "--gemini_dir"));
        let own = argv("[agents.antigravity]\nreview_command = [\"sh\", \"-c\", \"agy -p\"]\n");
        assert_eq!(own, ["sh", "-c", "agy -p"]);
    }

    /// An error about the user's own key isn't the account's: no other account would help.
    #[test]
    fn knows_when_it_runs_on_a_key_of_the_users_own() {
        let dir = tempfile::tempdir().unwrap();
        let claude = crate::Registry::builtin().get(&AgentKind("claude".into())).unwrap().clone();
        let account = Account { dir: Some(dir.path().to_path_buf()), source: accounts::AccountSource::Duolo };
        let own = |settings: &str, vars: &[(&str, &str)]| {
            std::fs::write(dir.path().join("settings.json"), settings).unwrap();
            // Set to nothing unless given, whatever the environment the tests run in has.
            let none = claude.manifest.account.as_ref().unwrap().own_key.as_ref().unwrap().vars.iter();
            let none = none.map(|name| (name.clone(), String::new()));
            let given = vars.iter().map(|(k, v)| (k.to_string(), v.to_string()));
            let home = Home::User.with_vars(none.chain(given));
            let session = |chat| claude.uses_own_key(&home, &account, &UserEnv::default(), dir.path(), chat);
            assert_eq!(session(false), session(true));
            (session(false), claude.review_uses_own_key(&home, &account, &UserEnv::default(), dir.path()))
        };
        let (none, both) = ((false, false), (true, true));
        assert_eq!(own(r#"{"theme": "dark", "env": {"DISABLE_TELEMETRY": "1"}}"#, &[]), none);
        assert_eq!(own("{}", &[("CLAUDE_CODE_USE_BEDROCK", "0")]), none);
        assert_eq!(own("{}", &[("ANTHROPIC_API_KEY", "k")]), both);
        assert_eq!(own(r#"{"env": {"ANTHROPIC_AUTH_TOKEN": "k"}}"#, &[]), both);
        // A review is given only the `env` of these settings.
        assert_eq!(own(r#"{"apiKeyHelper": "print-key"}"#, &[]), (true, false));

        // Only in the project it works in, shared or the user's own there.
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join(".claude")).unwrap();
        std::fs::write(dir.path().join("settings.json"), "{}").unwrap();
        let vars = claude.manifest.account.as_ref().unwrap().own_key.as_ref().unwrap().vars.clone();
        let home = |key: &str| {
            let vars = vars.iter().map(|name| (name.clone(), String::new()));
            let given =
                [("ANTHROPIC_API_KEY", key.to_string()), ("CLAUDE_CONFIG_DIR", dir.path().display().to_string())];
            Home::User.with_vars(vars.chain(given.map(|(k, v)| (k.to_string(), v))))
        };
        let own =
            |key: &str, chat| claude.uses_own_key(&home(key), &account, &UserEnv::default(), project.path(), chat);
        assert!(!own("", false));
        for file in ["settings.json", "settings.local.json"] {
            let file = project.path().join(".claude").join(file);
            std::fs::write(&file, r#"{"env": {"ANTHROPIC_AUTH_TOKEN": "k"}}"#).unwrap();
            assert!(own("", false) && own("", true), "{}", file.display());
            assert!(!claude.review_uses_own_key(&home(""), &account, &UserEnv::default(), project.path()));
            std::fs::write(&file, r#"{"env": {"ANTHROPIC_AUTH_TOKEN": ""}, "model": "opus"}"#).unwrap();
            assert!(!own("", false), "{}", file.display());
        }

        // Declined when it asked in the terminal: it uses the account's sign-in there. Chat mode and reviews can't ask.
        let declined = r#"{"customApiKeyResponses": {"approved": [], "rejected": ["", "the-end-of-one-key"]}}"#;
        std::fs::write(dir.path().join(".claude.json"), declined).unwrap();
        assert!(!own("sk-the-end-of-one-key", false) && own("sk-the-end-of-one-key", true));
        assert!(own("sk-another-key", false));
        let review = home("sk-the-end-of-one-key");
        assert!(claude.review_uses_own_key(&review, &account, &UserEnv::default(), project.path()));
    }

    #[test]
    fn switches_accounts_when_it_says_that_usage_or_the_sign_in_is_over() {
        let plugin = |more: &str| {
            let toy = "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"toy\"\n[account]\n";
            Plugin::new(crate::manifest::Manifest::parse(&format!("{toy}{more}")).unwrap(), None)
        };
        let home = "home_env = \"TOY_HOME\"\nhome = \"~/.toy\"\n";
        assert!(!plugin(home).switches_accounts());
        assert!(plugin(&format!("{home}limit_errors = [\"limit\"]")).switches_accounts());
        assert!(plugin(&format!("{home}sign_in_errors = [\"expired\"]")).switches_accounts());
        assert!(!plugin("sign_in_errors = [\"expired\"]").switches_accounts(), "only one account");
    }

    #[test]
    fn a_running_terminal_is_told_the_model_in_its_agents_own_words() {
        let registry = crate::Registry::builtin();
        let plugin = |id: &str, version: &str| {
            let mut plugin = registry.get(&AgentKind(id.into())).unwrap().clone();
            plugin.manifest.command = format!("switch-test-{id}-{version}");
            process::remember(plugin.command(), &["--version".into()], version);
            plugin
        };
        let both = ModelSwitch { model_changes: true, effort_changes: true, ..Default::default() };
        let to = ModelSwitch { model: Some("m"), effort: Some("high"), ..both };
        let says = |plugin: &Plugin, change: ModelSwitch<'_>| plugin.switch_commands(&change);
        let commands = |all: &[&str]| Some(all.iter().map(|c| c.to_string()).collect::<Vec<_>>());

        let claude = plugin("claude", "2.1.345");
        assert_eq!(says(&claude, to), commands(&["/model m", "/effort high"]));
        assert_eq!(says(&claude, both), commands(&["/model default", "/effort auto"]));
        assert_eq!(says(&claude, ModelSwitch { effort_changes: false, ..to }), commands(&["/model m"]));
        assert_eq!(says(&claude, ModelSwitch::default()), commands(&[]));
        assert!(claude.switch_saves_default());

        let dialog = "Switch model?\n This conversation is cached for the\n  current model. Switching to Sonnet";
        assert!(claude.asks_to_switch(dialog));
        assert!(!claude.asks_to_switch("Switch model?\n1. Yes"), "only that dialog");
        assert!(!plugin("claude", "2.1.0").switches_model(), "it would get the command as a message");

        let grok = plugin("grok", "1.0.121");
        assert_eq!(says(&grok, ModelSwitch { effort_changes: false, ..to }), commands(&["/model m"]));
        assert_eq!(says(&grok, to), None, "no command for the level");
        assert_eq!(says(&grok, ModelSwitch { model_changes: true, ..Default::default() }), None, "default not known");
        let listed = ModelSwitch { model_changes: true, listed_model: Some("d"), ..Default::default() };
        assert_eq!(says(&grok, listed), commands(&["/model d"]));
        let more = ModelSwitch { effort: Some("high --yolo"), ..to };
        assert_eq!(says(&claude, more), None, "a level is one word");
        assert!(plugin("cursor-cli", "1").switches_model());

        for menu in ["codex", "gemini", "antigravity"] {
            let plugin = plugin(menu, "1.0.0");
            assert!(!plugin.switches_model());
            assert_eq!((plugin.switch_menu(false), plugin.switch_menu(true)), (Some("/model"), None), "{menu}");
        }
        for footer in ["  enter select · esc back", "  enter default · s session · esc back"] {
            assert!(plugin("codex", "1.0.0").menu_on(footer).is_some(), "{footer}");
        }
        assert!(plugin("gemini", "0.74.1").menu_on("│ (Press Esc to close)   │").is_some());
        for esc in ["Go Back", "Clear search"] {
            let footer = format!("Keyboard: ↑/↓ Navigate  ←/→ Effort  enter Select  esc {esc}");
            assert!(plugin("antigravity", "1.6.5").menu_on(&footer).is_some(), "{footer}");
        }
        let opencode = plugin("opencode", "1.19.6");
        assert!(!opencode.switches_model());
        assert_eq!((opencode.switch_menu(false), opencode.switch_menu(true)), (Some("/models"), Some("/variants")));
        assert!(opencode.menu_on("  Build · GPT\n   Select variant               esc   Context\n  Search").is_some());
        assert!(opencode.menu_on("I'd select variant two.\nesc interrupt").is_none());
        assert_eq!(plugin("opencode", "2.0.21").switch_menu(false), None);
        assert_eq!(claude.switch_menu(false), None);
    }

    #[test]
    fn review_takes_the_provider_from_the_accounts_settings() {
        let dir = tempfile::tempdir().unwrap();
        let settings = r#"{"env": {"ANTHROPIC_BASE_URL": "https://relay.example", "ANTHROPIC_AUTH_TOKEN": "k",
            "API_TIMEOUT_MS": 600000, "DISABLE_TELEMETRY": true, "nested": {}}, "theme": "dark"}"#;
        std::fs::write(dir.path().join("settings.json"), settings).unwrap();
        let claude = crate::Registry::builtin().get(&AgentKind("claude".into())).unwrap().clone();
        let account = Account { dir: Some(dir.path().to_path_buf()), source: accounts::AccountSource::Duolo };
        let mut env = claude.review_user_env(&Home::User, &account, &UserEnv::default(), dir.path());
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
        assert!(
            custom.review_user_env(&Home::User, &account, &UserEnv::default(), dir.path()).is_empty(),
            "not for the user's command"
        );
        let empty = Account { dir: Some(dir.path().join("missing")), source: accounts::AccountSource::Duolo };
        assert!(claude.review_user_env(&Home::User, &empty, &UserEnv::default(), dir.path()).is_empty());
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

    /// A build of the plugin's own program is asked its version the way it is started; another program isn't.
    #[test]
    fn a_renamed_build_is_asked_its_version_as_the_plugin_says() {
        let copilot = crate::Registry::builtin().get(&AgentKind("copilot".into())).unwrap().clone();
        let args = |command: &str| {
            copilot.clone().with(&AgentOverride { command: Some(command.into()), ..Default::default() }).version_args()
        };
        let own = copilot.version_args();
        assert_ne!(own, ["--version"]);
        for build in ["/opt/bin/copilot", "/opt/bin/copilot-linux-x64", "copilot-darwin-arm64"] {
            assert_eq!(args(build), own, "{build}");
        }
        assert_eq!(args("/usr/bin/gh"), ["--version"]);
        assert_eq!(args("copilot-wrapper"), ["--version"]);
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
    fn review_paths() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = opencode_listing(dir.path(), None);
        process::remember(plugin.command(), &["--version".into()], "2.0.0");
        let account = Account { dir: Some(dir.path().join("other")), source: crate::AccountSource::Duolo };
        let default = dir.path().join("shared.db");
        let other = dir.path().join("other/opencode/opencode.db");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        for (path, id) in [(&default, "ses_default"), (&other, "ses_other")] {
            let db = rusqlite::Connection::open(path).unwrap();
            db.execute_batch("CREATE TABLE session(id TEXT, parent_id TEXT, directory TEXT, title TEXT, time_created INTEGER, time_updated INTEGER)").unwrap();
            db.execute("INSERT INTO session VALUES (?1,NULL,'/shop','Orders',1000,2000)", [id]).unwrap();
        }
        let home = Home::With(vec![("OPENCODE_DB".into(), default.clone().into())]);
        let selected = plugin.home_for(&home, &account, &UserEnv::default());
        let rows =
            plugin.history_everywhere(&|| panic!("unexpected fallback"), &|_| true, 10, &selected, vec![]).unwrap().0;
        assert_eq!(rows[0].1.id, "ses_other");
        assert_eq!(selected.env_dir("OPENCODE_DB"), Some(other));
        assert_eq!(home.env_dir("OPENCODE_DB"), Some(default));
    }

    #[test]
    #[cfg(unix)]
    fn review_paths_pi_late_session() {
        let dir = tempfile::tempdir().unwrap();
        let mut plugin = crate::Registry::builtin().get(&AgentKind("pi".into())).unwrap().clone();
        let default = dir.path().join("default");
        let spec = plugin.manifest.account.as_mut().unwrap();
        spec.home = Some(default.display().to_string());
        spec.home_env = Some("DUOLO_TEST_PI_LATE".into());
        let own = dir.path().join("other");
        plugin.prepare_account(&own, &UserEnv::default()).unwrap();
        std::fs::create_dir_all(default.join("sessions/--shop--")).unwrap();
        std::fs::write(
            default.join("sessions/--shop--/1700_ses_old.jsonl"),
            r#"{"type":"session","id":"ses_old","cwd":"/shop"}"#,
        )
        .unwrap();
        for folder in [default, own] {
            let home = Home::With(vec![("PI_CODING_AGENT_DIR".into(), folder.into())]);
            assert!(plugin.session_exists(Path::new("/shop"), &home, "ses_old"));
        }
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

    /// Codex compresses old records and moves archived ones: those aren't gone, though Duolo doesn't read them.
    #[test]
    fn a_session_is_gone_only_when_nothing_is_left_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::At(dir.path().join("home"));
        let cwd = dir.path().join("work");
        let codex_home = dir.path().join("home/.codex");
        let day = codex_home.join("sessions/2026/12/01");
        let archived = codex_home.join("archived_sessions");
        for folder in [&cwd, &day, &archived] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(day.join("rollout-2026-12-01-plain.jsonl"), "").unwrap();
        std::fs::write(day.join("rollout-2026-12-01-packed.jsonl.zst"), "").unwrap();
        std::fs::write(archived.join("rollout-2026-12-01-put-away.jsonl"), "").unwrap();
        let registry = crate::Registry::builtin();
        let gone = |kind: &str, id: &str| registry.get(&AgentKind(kind.into())).unwrap().session_gone(&cwd, &home, id);
        for id in ["plain", "packed", "put-away"] {
            assert_eq!(gone("codex", id), Some(false), "{id}");
        }
        assert_eq!(gone("codex", "never-was"), Some(true));
        assert_eq!(gone("claude", "never-was"), Some(true));
        // No way to look for these: not known to be gone.
        assert_eq!(gone("goose", "20261201_1"), None);
        assert_eq!(gone("codex", "../plain"), None);
    }

    #[test]
    fn codex_ending_over_the_network_or_its_config_is_told_apart() {
        let registry = crate::Registry::builtin();
        let codex = registry.get(&AgentKind("codex".into())).unwrap();
        let said = "Error loading configuration: Failed to load cloud config bundle (workspace-managed policies).";
        assert_eq!(codex.exit_reason(said), Some("network"));
        assert_eq!(codex.exit_reason("Error loading config.toml: invalid type"), Some("config"));
        assert_eq!(codex.exit_reason("thread 'main' panicked at src/main.rs"), None);
        assert_eq!(registry.get(&AgentKind("claude".into())).unwrap().exit_reason(said), None);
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
        let opencode = registry.get(&AgentKind("opencode".into())).unwrap();
        assert!(opencode.chat_checks_effort());
        let other = plugin("[models]\nargs = [\"--model\", \"{model}\"]");
        for chat in [false, true] {
            assert!(claude.picks_effort(chat));
            assert!(codex.picks_effort(chat));
            assert!(!other.picks_effort(chat));
            assert_eq!(opencode.picks_effort(chat), chat, "its TUI has no option for the level");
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

    /// As `opencode models` and `opencode models --verbose` (1.19.6) print them.
    #[test]
    fn opencode_lists_each_models_levels_with_its_details() {
        use crate::manifest::{parse_models, ListFormat};
        let listed = |out: &str| -> Vec<_> {
            parse_models(ListFormat::Opencode, out).into_iter().map(|m| (m.id, m.efforts)).collect()
        };
        let none: [&str; 0] = [];
        let levels = |id: &str, levels: &[&str]| (id.to_string(), levels.iter().map(|l| l.to_string()).collect());
        assert_eq!(listed("a/one\na/two\n"), [levels("a/one", &none), levels("a/two", &none)]);
        let verbose = r#"a/one
{
  "id": "one",
  "api": {
    "url": "https://example.com/v1"
  },
  "variants": {
    "low": {},
    "high": {
      "reasoningEffort": "high"
    },
    "default": {}
  }
}
a/two
{
  "variants": {}
}
a/b/three
{"variants": {"max": {}}}
"#;
        let expected = [levels("a/one", &["low", "high"]), levels("a/two", &none), levels("a/b/three", &["max"])];
        assert_eq!(listed(verbose), expected);
        assert_eq!(listed(&verbose.replace('\n', "\r\n")), expected);
        // Details cut off, or of another shape, still leave the ids.
        assert_eq!(listed("a/one\n{\n  \"url\": \"x/y\",\n"), [levels("a/one", &none)]);
        assert_eq!(listed("a/one\n{\"variants\": [1]}\na/two"), [levels("a/one", &none), levels("a/two", &none)]);
        assert!(listed("Unrecognized flag: --verbose\n").is_empty());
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
        assert!(with_effort("list_efforts = [\"models\", \"--verbose\"]").is_err());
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
        let codex = crate::Registry::builtin().get(&AgentKind("codex".into())).unwrap().clone();
        assert!(codex.chat_instructions_args("hi").is_empty(), "in the thread's request instead");
        assert!(!codex.instructions_args("hi").is_empty());
        assert_eq!(chat("instructions_args = [\"--append\", \"{instructions}\"]"), ["--append", "hi"]);
    }

    /// Only a version known to read one is given the file, and only where the text would have gone in options.
    #[test]
    fn instructions_go_by_file_from_the_version_that_reads_it() {
        let plugin = |version: Option<&str>, extra: &str| {
            let text = format!(
                "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[start]\n\
                 instructions_args = [\"--system\", \"{{instructions}}\"]\n\
                 instructions_by_file = {{ args = [\"--system-file\", \"{{file}}\"], since = \"2.1.0\" }}\n{extra}"
            );
            let mut plugin = Plugin::new(Manifest::parse(&text).unwrap(), None);
            plugin.release = Some(version.map(str::to_string));
            plugin
        };
        let acp = "[chat]\nprotocol = \"acp\"\n";
        let new = plugin(Some("2.1.0"), acp);
        let file_args = vec!["--system-file".to_string(), "/d/i.md".to_string()];
        let by_file = Some(file_args.clone());
        assert_eq!(new.instructions_by_file("/d/i.md", false, &[]), by_file);
        assert_eq!(new.instructions_by_file("/d/i.md", true, &[]), by_file);
        assert_eq!(new.instructions_file_option(), Some("--system-file"));
        for old in [Some("2.0.9"), Some("2.0.0rc1"), None] {
            assert_eq!(plugin(old, acp).instructions_by_file("/d/i.md", false, &[]), None, "{old:?}");
        }
        for own in ["--system", "--system=mine", "--system-file", "--system-file=/me.md"] {
            assert_eq!(new.instructions_by_file("/d/i.md", false, &[own.into()]), None, "{own}");
        }
        assert_eq!(plugin(Some("2.1.0"), "").instructions_by_file("/d/i.md", true, &[]), None, "it has no chat mode");
        let apart = plugin(Some("2.1.0"), &format!("{acp}instructions_args = []"));
        assert_eq!(apart.instructions_by_file("/d/i.md", true, &[]), None, "its chat command takes none");

        let start = Start { instructions: Some("a|b"), instructions_by_file: Some(&file_args), ..write("go") };
        assert_eq!(new.launch_as(start, false).args, ["--system-file", "/d/i.md", "go"]);
        assert_eq!(new.launch_as(start, true).args, ["--system-file", "/d/i.md"], "a path gets through cmd.exe");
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
        let session = "[chat]\nprotocol = \"codex\"\ninstructions_in_session = true";
        assert_eq!(surface(args, session), (Surface::Chat, Session));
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
            instructions_by_file: None,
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
            instructions_by_file: None,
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
            instructions_by_file: None,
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
            instructions_by_file: None,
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
            instructions_by_file: None,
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
            instructions_by_file: None,
            permission: Permission::Own,
            args: &[],
            model: None,
        };
        assert_eq!(p.launch_as(start, false).args, ["--append", "use duolo", "--", "go"]);
        assert!(!p.launch_as(start, true).args.contains(&"use duolo".to_string()), "批处理文件不带");
        assert!(plugin("").instructions_args("x").is_empty());
    }

    /// An old release is asked only for what it has; one whose version can't be read, for everything.
    #[test]
    fn an_old_antigravity_runs_without_what_came_later() {
        let shipped = include_str!("../agents/antigravity/agent.toml");
        let text = shipped.replace("command = \"agy\"", "command = \"duolo-test-agy\"");
        let p = Plugin::new(Manifest::parse(&text).unwrap(), None);
        let has = |version: &str| {
            process::remember(p.command(), &["--version".to_owned()], version);
            let auto = p.permissions().contains(&Permission::Auto);
            assert_eq!(auto, !p.permission_args(Permission::Auto).is_empty());
            assert!(p.reviews() && p.permissions().contains(&Permission::Full), "{version}");
            (auto, p.reviews_read_only(), p.chat().is_some())
        };
        assert_eq!(has("1.1.0"), (false, false, false));
        assert_eq!(has("1.3.5"), (true, false, false));
        assert_eq!(has("1.4.10"), (true, true, false));
        assert_eq!(has("1.5.0"), (true, true, true));
        assert_eq!(has("unknown"), (true, true, true));
    }

    /// Floors that were once those of the whole agent hold only what needs them, as in Orca.
    #[test]
    fn old_agents_run_in_the_terminal_without_what_came_later() {
        let shipped = |id: &str| std::fs::read_to_string(format!("agents/{id}/agent.toml")).unwrap();
        let at = |id: &str, version: &str| {
            let text = shipped(id).replacen("\ncommand = \"", "\ncommand = \"duolo-test-old-", 1);
            let p = Plugin::new(Manifest::parse(&text).unwrap(), None);
            process::remember(p.command(), &p.version_args(), version);
            assert_eq!(p.version().as_deref(), Some(version), "{id}");
            assert!(p.minimum_version().is_none_or(|min| !is_older(version, min)), "{id} {version}");
            (p.permissions().contains(&Permission::Auto), p.chat().is_some())
        };
        assert_eq!(at("codex", "0.146.1"), (false, true));
        assert_eq!(at("codex", "0.147.0"), (true, true));
        assert_eq!(at("qwen", "0.13.0"), (false, false));
        assert_eq!(at("qwen", "0.16.0"), (true, true));
        assert!(!at("copilot", "1.0.52").1 && at("copilot", "1.0.88").1);
        assert!(!at("hermes", "0.21.0").1 && at("hermes", "0.23.0").1);
        // Chats run dsh itself, whatever dsh-TUI's version.
        assert!(at("dsh", "0.17.0").1);
        // Claude Code before 2.1.41 would answer "auth status" as a prompt.
        let text = shipped("claude").replacen("\ncommand = \"", "\ncommand = \"duolo-test-old-", 1);
        let claude = Plugin::new(Manifest::parse(&text).unwrap(), None);
        for (version, asked) in [("2.1.39", false), ("2.1.41", true), ("unknown", false), ("2.1.x", false)] {
            process::remember(claude.command(), &claude.version_args(), version);
            assert_eq!(claude.account_status().is_some(), asked, "{version}");
        }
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
            instructions_by_file: None,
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
        assert_eq!(expand("~"), process::home_dir());
        // 没写 [account] 的：不查登录，也不认客户端。
        assert!(plugin("").installed_app().is_none() && plugin("").account_status().is_none());
    }

    #[test]
    fn ways_to_sign_in() {
        let of = |account: &str| {
            let text =
                format!("schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"duolo-test-none\"\n[account]\n{account}\n");
            Plugin::new(Manifest::parse(&text).unwrap(), None)
        };
        let inside = of("login_command = \"/login\"");
        assert!(inside.has_account() && inside.login_args().is_none());
        assert_eq!(inside.login_command(), Some("/login"));
        // Its version isn't known (not installed): the commands a newer one brought aren't risked.
        let newer = of("status_args = [\"login\", \"--status\"]\nlogin_args = [\"login\"]\nlogin_since = \"1.5.28\"");
        assert!(newer.has_account() && newer.login_args().is_none() && newer.account_status().is_none());
        assert!(of("usage = \"codex\"").has_account());
        assert!(!of("apps = [{ name = \"Toy\" }]").has_account(), "only a desktop app to recognize");
        assert!(!plugin("").has_account());
    }

    #[test]
    fn an_account_can_be_given_by_option_and_read_from_its_file() {
        let of = |more: &str| {
            let text = format!(
                "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[account]\nhome_env = \"X_HOME\"\n\
                 home = \"~/.duolo-test-none\"\n{more}\n"
            );
            Plugin::new(Manifest::parse(&text).unwrap(), None)
        };
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().display().to_string();
        let own = Account { dir: Some(dir.path().to_path_buf()), source: crate::AccountSource::Duolo };
        let default = Account::default_account();

        let p = of("status_args = [\"login\", \"--status\"]\nhome_args = [\"--dir\", \"{home}\"]\n\
                    home_vars = { X_FILE = \"1\" }");
        let status = p.account_status_of(&own, &UserEnv::default()).unwrap();
        assert_eq!(status.argv, ["x", "--dir", folder.as_str(), "login", "--status"], "before the subcommand");
        assert_eq!(status.env, [("X_HOME".to_string(), folder), ("X_FILE".into(), "1".into())]);
        assert_eq!(p.account_status_of(&default, &UserEnv::default()).unwrap().argv, ["x", "login", "--status"]);
        assert!(p.account_vars(&default, &UserEnv::default()).is_empty(), "the default account runs as it always did");

        let p = of("login_file = { file = \"a.json\", key = \"user\", name = \"/user/login\" }");
        assert_eq!(p.login_on_file(&own, &UserEnv::default()), (Some(false), None));
        assert_eq!(p.login_on_file(&default, &UserEnv::default()), (None, None), "it may be signed in elsewhere");
        std::fs::write(dir.path().join("a.json"), "// state\n{\"other\": 1}").unwrap();
        assert_eq!(p.login_on_file(&own, &UserEnv::default()), (Some(false), None));
        std::fs::write(dir.path().join("a.json"), "// state\n{\"user\": {\"login\": \"octo\"}}").unwrap();
        assert_eq!(p.login_on_file(&own, &UserEnv::default()), (Some(true), Some("octo".into())));

        let p = of("login_file = { file = \"auth.json\" }");
        std::fs::write(dir.path().join("auth.json"), "{}").unwrap();
        assert_eq!(p.login_on_file(&own, &UserEnv::default()), (Some(false), None), "made empty before any sign-in");
        std::fs::write(dir.path().join("auth.json"), "{\"openai\": {}}").unwrap();
        assert_eq!(p.login_on_file(&own, &UserEnv::default()), (Some(true), None));

        let p = of("login_file = { file = \"google.json\", optional = true }");
        assert_eq!(p.login_on_file(&own, &UserEnv::default()), (None, None), "it may be signed in another way");

        let p = of("login_file = { file = \"credentials\" }");
        std::fs::create_dir(dir.path().join("credentials")).unwrap();
        assert_eq!(p.login_on_file(&own, &UserEnv::default()), (Some(false), None));
        std::fs::write(dir.path().join("credentials/x.json"), "{}").unwrap();
        assert_eq!(p.login_on_file(&own, &UserEnv::default()), (Some(true), None));

        assert!(Manifest::parse(
            "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[account]\nhome_args = [\"a\"]"
        )
        .is_err());
    }

    /// Linked as Orca does it: on Windows by a junction, which needs no permission as symbolic links do.
    #[test]
    fn an_account_whose_folders_are_linked_keeps_nothing_apart() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("DUOLO_TEST_LINKED", dir.path());
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"duolo-no-such\"\n[account]\n\
                    home_env = \"DUOLO_TEST_NO_LINKED\"\nhome = \"{DUOLO_TEST_LINKED}/default\"\n\
                    share = [\"sessions/\", \"history.jsonl\"]";
        let plugin = Plugin::new(Manifest::parse(text).unwrap(), None);
        let apart = |account: &Account| plugin.keeps_apart(account, &UserEnv::default());
        let (home, own) = (dir.path().join("default").join("sessions"), dir.path().join("1"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(own.join("sessions")).unwrap();
        let app = Account { dir: Some(own.clone()), source: crate::AccountSource::App("Orca".into()) };
        let duolo = Account { source: crate::AccountSource::Duolo, ..app.clone() };
        assert!(apart(&app));
        assert_eq!(apart(&duolo), cfg!(windows), "linked by Duolo elsewhere");
        assert!(!apart(&Account::default_account()));

        std::fs::remove_dir(own.join("sessions")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&home, own.join("sessions")).unwrap();
        #[cfg(windows)]
        {
            let link = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .args([&own.join("sessions"), &home])
                .output()
                .unwrap();
            assert!(link.status.success(), "{link:?}");
        }
        assert!(!apart(&app) && !apart(&duolo));
    }

    #[cfg(unix)]
    #[test]
    fn a_run_as_another_account_finds_what_the_config_names() {
        let dir = tempfile::tempdir().unwrap();
        let (home, own) = (dir.path().join("default"), dir.path().join("1"));
        std::fs::create_dir_all(&home).unwrap();
        let codex = crate::Registry::builtin().get(&AgentKind("codex".into())).unwrap().clone();
        let mut settings = duolo_core::Settings::default();
        let vars = [("CODEX_HOME".to_string(), home.display().to_string())];
        settings.agent_env.insert("codex".into(), vars.into_iter().collect());
        let set = settings.env_for("codex");
        std::fs::write(home.join("config.toml"), "model = \"m\"\n").unwrap();
        codex.prepare_account(&own, &set).unwrap();
        // A tool sets Codex up after the account was added.
        std::fs::write(home.join("config.toml"), "model_catalog_json = \"tool-models.json\"\n").unwrap();
        std::fs::write(home.join("tool-models.json"), "{}").unwrap();
        let account = |source| Account { dir: Some(own.clone()), source };
        codex.share_named_files(&account(crate::AccountSource::App("Orca".into())), &set);
        assert!(!own.join("tool-models.json").exists(), "another app's");
        codex.share_named_in(dir.path(), &set);
        assert!(own.join("tool-models.json").is_file());

        // Its sign-in stays the account's own, whatever the config says.
        std::fs::write(home.join("auth.json"), "default's").unwrap();
        std::os::unix::fs::symlink(home.join("auth.json"), home.join("alias.json")).unwrap();
        std::fs::hard_link(home.join("auth.json"), home.join("same.json")).unwrap();
        std::fs::write(home.join("env.json"), "a server's").unwrap();
        let config = "model_catalog_json = \"auth.json\"\nmodel_instructions_file = \"alias.json\"\n\
                      experimental_compact_prompt_file = \"same.json\"\n\
                      [mcp_servers.local.env]\nconfig_file = \"env.json\"\n";
        std::fs::write(home.join("config.toml"), config).unwrap();
        codex.share_named_in(dir.path(), &set);
        for name in ["auth.json", "alias.json", "same.json", "env.json"] {
            assert!(own.join(name).symlink_metadata().is_err(), "{name}");
        }
    }

    #[test]
    fn an_account_shares_the_conversations_until_its_version_keeps_them_apart() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("DUOLO_TEST_SHARED", dir.path());
        let plugin = |since: &str| {
            let text = format!(
                "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"duolo-no-such\"\n[account]\nhome_env = \"DUOLO_TEST_NO_HOME\"\n\
                 home = \"{{DUOLO_TEST_SHARED}}/default\"\nhome_vars = {{ USER = \"{{default}}\" }}\n\
                 shared_vars = {{ DB = \"{{default}}/app/x.db\" }}\nown_vars = {{ STATE = \"{{home}}/state\" }}\n{since}"
            );
            Plugin::new(Manifest::parse(&text).unwrap(), None)
        };
        let own = dir.path().join("1");
        let account = Account { dir: Some(own.clone()), source: crate::AccountSource::Duolo };
        let default = dir.path().join("default");
        let vars = |p: &Plugin| -> Vec<(String, PathBuf)> {
            p.account_vars(&account, &UserEnv::default()).into_iter().map(|(k, v)| (k, PathBuf::from(v))).collect()
        };
        let shared = plugin("");
        let folder = ("DUOLO_TEST_NO_HOME".to_string(), own.clone());
        let user = ("USER".to_string(), default.clone());
        assert_eq!(vars(&shared), [folder.clone(), user.clone(), ("DB".into(), default.join("app/x.db"))]);
        let elsewhere = dir.path().join("mine.db").display().to_string();
        let names = |db: &str| -> Vec<String> {
            shared.account_vars(&account, &set(&[("DB", db)])).into_iter().map(|(name, _)| name).collect()
        };
        assert_eq!(names(&elsewhere), ["DUOLO_TEST_NO_HOME", "USER"], "the user's own place for them stays");
        assert_eq!(names("mine.db"), ["DUOLO_TEST_NO_HOME", "USER", "DB"], "one in each account's folder doesn't");
        let given = set(&[("DB", &elsewhere), ("KEY", "secret")]);
        let run = shared.run_as(&account, &given);
        assert_eq!(run.vars.iter().filter(|(name, _)| name == "DB").collect::<Vec<_>>(), [&given[0]]);
        assert!(run.vars.contains(&given[1]));
        assert_eq!(shared.data_vars(&given), set(&[("DB", &elsewhere)]), "a copied command line holds no key");
        // The default account keeps its data where the user set it: the others go to the same place.
        let moved = set(&[("DUOLO_TEST_NO_HOME", &dir.path().join("moved").display().to_string())]);
        let db = shared.account_vars(&account, &moved).into_iter().find(|(name, _)| name == "DB").unwrap().1;
        assert_eq!(PathBuf::from(db), dir.path().join("moved/app/x.db"));
        shared.prepare_account(&dir.path().join("2"), &moved).unwrap();
        assert!(dir.path().join("moved/app").is_dir());
        assert!(!shared.sessions_apart());
        shared.prepare_account(&own, &UserEnv::default()).unwrap();
        assert!(default.join("app").is_dir(), "the agent makes the database, not its folder");
        // Its version can't be read: as new as any.
        let apart = plugin("own_sessions_since = \"2.0.0\"\n");
        assert_eq!(vars(&apart), [folder, user, ("STATE".into(), own.join("state"))]);
        assert!(apart.sessions_apart());
        assert!(apart.account_vars(&Account::default_account(), &UserEnv::default()).is_empty());
    }

    #[test]
    fn a_provider_of_the_users_own_needs_no_sign_in() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[account]\nhome_env = \"X_HOME\"\nhome = \"~/.x\"\n\
                    own_provider = { file = \"config.toml\", key = \"model_provider\", builtin = [\"openai\"] }\n";
        let p = Plugin::new(Manifest::parse(text).unwrap(), None);
        let dir = tempfile::tempdir().unwrap();
        let account = Account { dir: Some(dir.path().to_path_buf()), source: crate::AccountSource::Duolo };
        assert!(!p.uses_own_provider(&account, &UserEnv::default()), "no config yet");
        std::fs::write(dir.path().join("config.toml"), "model_provider = \"openai\"\n").unwrap();
        assert!(!p.uses_own_provider(&account, &UserEnv::default()));
        std::fs::write(dir.path().join("config.toml"), "model = \"m\"\nmodel_provider = \"azure\"\n[x]\n").unwrap();
        assert!(p.uses_own_provider(&account, &UserEnv::default()));
        assert!(!plugin("").uses_own_provider(&account, &UserEnv::default()), "not declared");
        // The default account's folder is where the user's settings say, for this as for running it.
        let moved = set(&[("X_HOME", &dir.path().display().to_string())]);
        assert!(p.uses_own_provider(&Account::default_account(), &moved));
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
        let ids: Vec<String> = p.accounts(&own, &Home::User, &UserEnv::default()).iter().map(Account::id).collect();
        // Alice's second folder goes; Bob's and the one not signed in stay.
        let folder = |n: &str| own.join(n).display().to_string();
        assert_eq!(ids, ["".to_string(), folder("2"), folder("3")]);
        let rows = |removed: &dyn Fn(&Account) -> bool, in_use: &dyn Fn(&Account) -> bool| {
            let folders = p.account_folders(&own, &Home::User);
            let rows = p.numbered_accounts(folders, &Home::User, &UserEnv::default(), removed, in_use);
            rows.into_iter().map(|(a, n)| (a.id(), n)).collect::<Vec<_>>()
        };
        let second = (folder("1"), 4);
        assert_eq!(rows(&|a| a.dir.is_none(), &|_| false), [second.clone(), (folder("2"), 1), (folder("3"), 2)]);
        // In use, it is listed besides the first, and nobody else's number changes.
        let all = [(String::new(), 0), second, (folder("2"), 1), (folder("3"), 2)];
        assert_eq!(rows(&|_| false, &|a| a.id() == folder("1")), all);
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

    /// With a program of its own for reviews, that one is asked its version, as programs usually are.
    #[test]
    fn the_program_that_reviews_is_asked_its_version() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"duolo-test-toy-tui\"\n\
                    [install]\nversion_args = [\"--quiet\", \"--version\"]\n[review]\n\
                    command = \"duolo-test-toy-core\"\nminimum_version = \"2.0.0\"\n\
                    args = [\"-p\", \"--restricted\"]\nargs_since = { \"--restricted\" = \"2.1.0\" }\n";
        let plugin = Plugin::new(Manifest::parse(text).unwrap(), None);
        process::remember("duolo-test-toy-tui", &plugin.version_args(), "1.0.0");
        process::remember("duolo-test-toy-core", &standard_version_args(), "2.0.5");
        assert!(plugin.reviews_read_only(), "the terminal's version doesn't matter");
        let review = plugin.review().unwrap();
        assert_eq!(review.program(), "duolo-test-toy-core");
        assert_eq!(review.versions.unwrap().ask, standard_version_args());
        process::remember("duolo-test-toy-core", &standard_version_args(), "1.9.0");
        assert!(!plugin.reviews_read_only());
    }

    /// The arguments of `command` that `version` is started with.
    fn args_for(command: &process::OneShot, version: Option<&str>) -> Vec<String> {
        let gate = command.versions.as_ref().unwrap();
        command.argv[1..].iter().filter(|a| gate.takes(a, version)).cloned().collect()
    }

    /// An argument only newer versions take is left out for an older one, which would refuse to run with it; kept
    /// when the version is unknown.
    #[test]
    fn arguments_an_older_version_lacks_are_left_out() {
        let text = "schema = 1\nid = \"x\"\nname = \"X\"\ncommand = \"x\"\n[review]\n\
                    args = [\"-p\", \"--restricted\"]\nargs_since = { \"--restricted\" = \"2.1.248\" }\n";
        let review = Plugin::new(Manifest::parse(text).unwrap(), None).review().unwrap();
        assert_eq!(args_for(&review, Some("2.1.81")), ["-p"]);
        assert_eq!(args_for(&review, Some("2.1.248")), ["-p", "--restricted"]);
        assert_eq!(args_for(&review, None), ["-p", "--restricted"]);
        // Naming an argument that isn't there is a mistake in the declaration.
        assert!(Manifest::parse(&text.replace("[\"-p\", \"--restricted\"]", "[\"-p\"]")).is_err());
        let until = text.replace("args_since", "args_until");
        assert!(Manifest::parse(&until).is_ok());
        assert!(Manifest::parse(&until.replace("[\"-p\", \"--restricted\"]", "[\"-p\"]")).is_err());
        assert!(Manifest::parse(&until.replace("2.1.248", "new")).is_err());
    }

    /// OpenCode 2 refuses to run with `--pure`, and finds the read-only agent only on a server of its own.
    #[test]
    fn opencode_2_reviews_and_answers_without_the_options_it_dropped() {
        let registry = crate::Registry::builtin();
        let plugin = registry.get(&AgentKind("opencode".into())).unwrap();
        for (command, agent) in [(plugin.review(), "duolo-review"), (plugin.quick(), "duolo-quick")] {
            let command = command.unwrap();
            assert_eq!(args_for(&command, Some("1.19.6")), ["run", "--pure", "--agent", agent]);
            for version in [Some("2.0.0"), Some("2.6.7"), None] {
                assert_eq!(args_for(&command, version), ["run", "--standalone", "--agent", agent]);
            }
        }
    }

    #[test]
    fn opencode_2_is_no_reviewer_in_the_terminal() {
        let registry = crate::Registry::builtin();
        let own = AgentOverride { command: Some("duolo-test-opencode-review".into()), ..Default::default() };
        let plugin = registry.get(&AgentKind("opencode".into())).unwrap().clone().with(&own);
        let version = |v| process::remember(plugin.command(), &["--version".into()], v);
        // Offered before its version is known, but not started: it might refuse the option. Not found yet is said so.
        let missing = UserError::CommandNotFound { program: plugin.command().into() };
        assert!(plugin.may_review_in_terminal() && plugin.takes_terminal_review() == Err(missing));
        version("1.19.6");
        assert!(plugin.may_review_in_terminal() && plugin.takes_terminal_review().is_ok());
        version("opencode v2.6.7");
        assert!(!plugin.may_review_in_terminal());
        assert_eq!(plugin.takes_terminal_review(), Err(UserError::ReviewNotConfigured));
        assert!(plugin.reviews_read_only(), "it still reviews in the background");
        // The user's own arguments are theirs to get right.
        let own = AgentOverride { review_args: Some(vec!["--x".into()]), ..Default::default() };
        assert!(plugin.with(&own).may_review_in_terminal());
    }
}
