//! 界面里修改的偏好设置，保存在 `~/.duolo/settings.json`。
//!
//! 和 `config.toml` 分开：`config.toml` 由用户手写，程序只读不写；这里的内容由界面修改。

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::dispatch::{Autonomy, Risk};
use crate::model::{AgentKind, Permission};
use crate::store::{load_json, save_json};

/// 跟随系统语言。
pub const LANGUAGE_AUTO: &str = "auto";

/// What the user set for one account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountNote {
    /// The name it goes by; empty for who is signed in.
    pub name: String,
    /// Left out when switching automatically; the user can still pick it.
    pub paused: bool,
    /// Taken off Duolo's list, for a sign-in that isn't Duolo's to delete (this computer's own, another app's).
    pub removed: bool,
    /// Which values the user saved for reading its usage, by variable name. The values themselves are in the system's
    /// credential store, never here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub usage_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 界面语言：`auto` 跟随系统，或者语言代码（`en`、`zh-CN`、`ja` 等，见 `app/src/i18n`）。
    pub language: String,
    /// 说完后是否整理成指令；没有设置过时用 `config.toml` 里的 `voice.organize`。
    pub voice_organize: Option<bool>,
    /// 语音输入要认准的词（产品名、库名、人名……），识别时当热词发给服务器。
    #[serde(default)]
    pub voice_words: Vec<String>,
    /// 上次叫来审阅的 Agent（插件 id）。任务自己没选过时用它，再没有就用 `config.toml` 的 `reviewer`。
    pub reviewer: Option<String>,
    /// 上次选的运行方式（`terminal` / `chat`），新任务的 Agent 支持的话照着用。
    pub surface: Option<crate::Surface>,
    /// 每种 Agent（插件 id）用哪个账号：账号文件夹的路径，没有记录时用默认账号（不设插件的 `[account].home_env`）。
    pub accounts: BTreeMap<String, String>,
    #[serde(default)]
    pub account_version: String,
    /// What the user set for accounts, by agent (plugin id), then account (its folder, empty for the default one).
    pub account_notes: BTreeMap<String, BTreeMap<String, AccountNote>>,
    /// An agent's accounts in the order the user gave them, which is also the one they are switched in. Those not in it
    /// come after, in the order they were added.
    pub account_order: BTreeMap<String, Vec<String>>,
    /// 一个账号的额度用完时自动换下一个账号接着做；没有设置过时开着。
    pub auto_switch_account: Option<bool>,
    /// 自动换账号时，上下文太大就开新会话接着做，不接回原来的会话；没有设置过时开着。
    #[serde(default)]
    pub fresh_session_on_switch: Option<bool>,
    /// 任务等你确认、回答问题或出错时发系统通知；没有设置过时开着。
    #[serde(default)]
    pub notify_needs_you: Option<bool>,
    /// 任务写完、审完时发系统通知；没有设置过时开着。
    #[serde(default)]
    pub notify_done: Option<bool>,
    /// 在后台自动检查 Duolo 的新版本；没有设置过时开着。
    #[serde(default)]
    pub auto_check_updates: Option<bool>,
    /// Check in the background for newer releases of the installed agents; on when never set.
    #[serde(default)]
    pub check_agent_updates: Option<bool>,
    /// Send error records to Duolo's developers ([`crate::reports`]); on when never set.
    #[serde(default)]
    pub error_reports: Option<bool>,
    /// Whether the user answered the notice of 0.2.53, which sent nothing before that; still written so that such a
    /// version doesn't show it again.
    #[serde(default)]
    pub error_reports_told: Option<bool>,
    /// 配好对的手机能不能打开这台电脑本机的网页（localhost 预览）；没有设置过时开着。
    #[serde(default)]
    pub phone_localhost: Option<bool>,
    /// Whether paired phones can see the tasks' terminals and type into them; on when never set.
    #[serde(default)]
    pub phone_terminal: Option<bool>,
    /// 所有 Agent 不问你能做多少事；没有设置过时什么都不问（[`Permission::Full`]）。
    #[serde(default)]
    pub permission: Option<Permission>,
    /// 单独设了的 Agent（插件 id）。
    #[serde(default)]
    pub agent_permissions: BTreeMap<String, Permission>,
    /// 每种 Agent 在终端里启动时多带的参数，照用户写的原样保存（按 shell 的写法拆开，见 [`Settings::args_for`]）。
    #[serde(default)]
    pub agent_args: BTreeMap<String, String>,
    /// 每种 Agent 启动时多设的环境变量（终端和聊天模式都设）。
    #[serde(default)]
    pub agent_env: BTreeMap<String, BTreeMap<String, String>>,
    /// Where the user said an agent's program is, by plugin id, for one Duolo doesn't find by itself.
    #[serde(default)]
    pub agent_locations: BTreeMap<String, std::path::PathBuf>,
    /// 侧边栏的项目按你最近动过的排；没有设置过时按你拖好的顺序。
    #[serde(default)]
    pub projects_by_recent: Option<bool>,
    /// The theme, as `<plugin id>/<theme id>`, or `auto` to follow the system with `theme_light` and
    /// `theme_dark`. Unset keeps the default dark theme (see `duolo_plugin_host::themes`).
    #[serde(default)]
    pub theme: Option<String>,
    /// The theme used in light mode when `theme` is `auto`.
    #[serde(default)]
    pub theme_light: Option<String>,
    /// The theme used in dark mode when `theme` is `auto`.
    #[serde(default)]
    pub theme_dark: Option<String>,
    /// Contrast of borders and secondary text, in percent; unset is
    /// [`Settings::DEFAULT_APPEARANCE_CONTRAST`].
    #[serde(default)]
    pub appearance_contrast: Option<u8>,
    /// How solid floating surfaces (dialogs, menus, dropdowns) are, in percent; unset is
    /// [`Settings::DEFAULT_GLASS_OPACITY`].
    #[serde(default)]
    pub glass_opacity: Option<u8>,
    /// 每天几点把定时任务的结果汇总给调度 bot（0–23，这台电脑的时区）；没有设置过时早上 9 点。
    #[serde(default)]
    pub automation_digest_hour: Option<u8>,
    /// 定时任务建的、结果正常又没改代码的任务，过几天自动归档；0 表示不归档，没有设置过时 3 天。
    #[serde(default)]
    pub automation_archive_days: Option<u32>,
    /// The task toolbar as the user arranged it (right-click on the toolbar).
    #[serde(default)]
    pub task_toolbar: TaskToolbar,
    /// Volume of plugin sounds (0–100); unset is [`Settings::DEFAULT_SOUND_VOLUME`].
    #[serde(default)]
    pub sound_volume: Option<u8>,
    /// Plugin sounds are off; unset means on.
    #[serde(default)]
    pub sound_muted: Option<bool>,
    /// Voice input is on; unset means on (see [`Settings::migrate_voice_switch`] for where it used to live).
    #[serde(default)]
    pub voice_enabled: Option<bool>,
    /// The voice shortcut (`alt-space`, `ctrl-alt-space` or `mod-shift-space`); unset is ⌥Space / Alt+Space.
    #[serde(default)]
    pub voice_shortcut: Option<String>,
    /// The dispatch bot is on; unset means on (see [`Settings::migrate_dispatch_switch`] for where it used to
    /// live).
    #[serde(default)]
    pub dispatch_enabled: Option<bool>,
    /// Whether each risk level needs your approval before the bot acts; only changed ones are stored, others follow
    /// [`Settings::bot_autonomy`]. Choosing an autonomy level clears these.
    #[serde(default)]
    pub bot_approval: BTreeMap<Risk, bool>,
    /// How much the bot may do on its own; unset means [`Autonomy::Auto`].
    #[serde(default)]
    pub bot_autonomy: Option<Autonomy>,
    /// The agent Duolo Bot runs on; unset means the default writing agent when it can take the bot's
    /// instructions.
    #[serde(default)]
    pub bot_agent: Option<AgentKind>,
    /// Whether each patrol is on, by patrol id; missing ones are on.
    #[serde(default)]
    pub patrols: BTreeMap<String, bool>,
    /// The home has asked whether to turn on patrols (answered "OK" or "Turn off").
    #[serde(default)]
    pub patrols_asked: Option<bool>,
    /// The hour patrols run (0–23, local time); when unset, the same hour as the automation digest.
    #[serde(default)]
    pub patrol_hour: Option<u8>,
    /// Directory names that count as build output (they must also be git-ignored); [`DEFAULT_BUILD_DIRS`] when unset.
    #[serde(default)]
    pub build_dirs: Option<Vec<String>>,
    /// How long a task must be idle before cleaning is suggested (hours); 24 when unset.
    #[serde(default)]
    pub patrol_idle_hours: Option<u32>,
    /// How much space (MB) must be freeable in total before telling the bot; 1024 when unset.
    #[serde(default)]
    pub patrol_min_mb: Option<u64>,
    /// Plugin catalogs to search (URLs or paths of an `index.json`); [`DEFAULT_PLUGIN_CATALOG`] when unset.
    #[serde(default)]
    pub plugin_catalogs: Option<Vec<String>>,
    /// What quitting Duolo (⌘Q, or closing the window on Windows / Linux) does, see [`Settings::on_quit`]: `true`
    /// keeps it running in the background, `false` quits; asks each time when unset
    /// (docs/design/background-service.md).
    #[serde(default)]
    pub quit_to_background: Option<bool>,
    /// Quitting leaves the agents that can go on without Duolo running (docs/design/agents-outlive-app.md); otherwise
    /// it stops them all.
    #[serde(default)]
    pub quit_leaves_agents: bool,
    /// Whether we already asked about starting in the background at login (asked once, after the first phone pairs).
    #[serde(default)]
    pub login_asked: Option<bool>,
    /// Set by a successful first pairing, so an offer can wait for the window across restarts.
    #[serde(default)]
    pub login_offer_pending: bool,
    /// Keep the computer from idle sleep while an agent is working; on when unset.
    #[serde(default)]
    pub keep_awake: Option<bool>,
    /// A new task gets a git worktree and a branch of its own; on when unset. Off: the task runs in the repository's
    /// own folder, on the branch checked out there (see `Task::in_place`).
    #[serde(default)]
    pub worktree_for_new_tasks: Option<bool>,
    /// Share usage statistics (`duolo_host::stats`): the days Duolo was used and the tokens its tasks used; on when never
    /// set (see [`Self::shares_usage`]).
    #[serde(default)]
    pub share_usage: Option<bool>,
    /// The first-run guide, where usage statistics can be turned off before any are sent: false while it is open, also
    /// when Duolo quit during it; true once it was left, or wasn't needed; unset before the UI first started.
    #[serde(default)]
    pub first_run_over: Option<bool>,
    /// Where new worktrees, quick tasks, projects and clones go (see [`crate::storage`]). Unset: the usual places, and
    /// Duolo may pick a folder; empty: the usual places, as the user chose.
    #[serde(default)]
    pub storage_dir: Option<std::path::PathBuf>,
    /// The folders `storage_dir` named before: tasks made there still have their worktrees in them.
    #[serde(default)]
    pub earlier_storage_dirs: Vec<std::path::PathBuf>,
}

/// Common build-output and dependency directory names. Directories with `CACHEDIR.TAG` count too (see `duolo_git::build_dirs`).
/// The official plugin catalog: the index of a public repository where adding a plugin is a reviewed pull request
/// (docs/plugin-design.md).
pub const DEFAULT_PLUGIN_CATALOG: &str = "https://raw.githubusercontent.com/OtterMind/duolo-plugins/main/index.json";

pub const DEFAULT_BUILD_DIRS: [&str; 12] = [
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".turbo",
    ".svelte-kit",
    ".parcel-cache",
    ".gradle",
    "__pycache__",
    "DerivedData",
];

/// Which toolbar buttons the user hid and the order they put them in, by button id. Ids that no longer exist
/// (a plugin was removed) are kept, so the button comes back where it was when the plugin returns.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskToolbar {
    pub hidden: Vec<String>,
    pub order: Vec<String>,
}

/// More ids than any toolbar will ever have; a bound keeps a damaged file from growing without end.
const TOOLBAR_MAX_IDS: usize = 256;

impl TaskToolbar {
    /// Without duplicates or empty ids, and within a sane size.
    pub fn normalized(mut self) -> Self {
        for list in [&mut self.hidden, &mut self.order] {
            let mut seen = std::collections::BTreeSet::new();
            list.retain(|id| !id.trim().is_empty() && seen.insert(id.clone()));
            list.truncate(TOOLBAR_MAX_IDS);
        }
        self
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: LANGUAGE_AUTO.into(),
            voice_organize: None,
            voice_words: Vec::new(),
            reviewer: None,
            surface: None,
            account_version: String::new(),
            accounts: Default::default(),
            account_notes: Default::default(),
            account_order: Default::default(),
            auto_switch_account: None,
            fresh_session_on_switch: None,
            notify_needs_you: None,
            notify_done: None,
            auto_check_updates: None,
            error_reports: None,
            error_reports_told: None,
            check_agent_updates: None,
            phone_localhost: None,
            phone_terminal: None,
            permission: None,
            agent_permissions: BTreeMap::new(),
            agent_args: BTreeMap::new(),
            agent_env: BTreeMap::new(),
            agent_locations: BTreeMap::new(),
            projects_by_recent: None,
            theme: None,
            theme_light: None,
            theme_dark: None,
            appearance_contrast: None,
            glass_opacity: None,
            automation_digest_hour: None,
            automation_archive_days: None,
            task_toolbar: TaskToolbar::default(),
            sound_volume: None,
            sound_muted: None,
            voice_enabled: None,
            voice_shortcut: None,
            dispatch_enabled: None,
            bot_approval: BTreeMap::new(),
            bot_autonomy: None,
            bot_agent: None,
            patrols: BTreeMap::new(),
            patrols_asked: None,
            patrol_hour: None,
            build_dirs: None,
            patrol_idle_hours: None,
            patrol_min_mb: None,
            plugin_catalogs: None,
            quit_to_background: None,
            quit_leaves_agents: false,
            login_asked: None,
            login_offer_pending: false,
            keep_awake: None,
            worktree_for_new_tasks: None,
            share_usage: None,
            first_run_over: None,
            storage_dir: None,
            earlier_storage_dirs: Vec::new(),
        }
    }
}

/// What quitting Duolo does with the agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnQuit {
    /// Duolo stays, without a window.
    Background,
    /// Duolo ends; agents in terminals go on, the others resume when it is opened again.
    Leave,
    /// Everything ends.
    Stop,
}

impl Settings {
    /// A damaged file is as good as none, except for what may be sent (see [`Self::lost`]); the next change writes a
    /// good one.
    pub fn load(path: &Path) -> Result<Self> {
        match load_json(path) {
            Err(err) if err.chain().any(|e| e.is::<serde_json::Error>()) => Ok(Self::lost()),
            result => result,
        }
    }

    /// The defaults, for when what the user chose can't be known: they may have turned off what is sent to Duolo's
    /// developers, so that is off.
    pub fn lost() -> Self {
        Self { error_reports: Some(false), share_usage: Some(false), ..Self::default() }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        save_json(path, self)
    }

    /// Serialize read-modify-write across windows, background callbacks and CLI processes.
    pub fn update(path: &Path, change: impl FnOnce(&mut Self)) -> Result<()> {
        let _lock = crate::store::Store::new(path).lock()?;
        let mut settings = Self::load(path)?;
        change(&mut settings);
        settings.save(path)
    }

    // 下面几个开关没有设置过时都开着，默认值只写在这里。

    pub fn notify_needs_you(&self) -> bool {
        self.notify_needs_you.unwrap_or(true)
    }

    pub fn notify_done(&self) -> bool {
        self.notify_done.unwrap_or(true)
    }

    pub fn voice_enabled(&self) -> bool {
        self.voice_enabled.unwrap_or(true)
    }

    pub fn dispatch_enabled(&self) -> bool {
        self.dispatch_enabled.unwrap_or(true)
    }

    pub fn bot_autonomy(&self) -> Autonomy {
        self.bot_autonomy.unwrap_or_default()
    }

    /// Whether the bot needs your approval for this level. Read-only never does.
    pub fn needs_approval(&self, risk: Risk) -> bool {
        risk != Risk::Read && self.bot_approval.get(&risk).copied().unwrap_or(self.bot_autonomy().asks(risk))
    }

    pub fn patrol_enabled(&self, id: &str) -> bool {
        self.patrols.get(id).copied().unwrap_or(true)
    }

    pub fn build_dirs(&self) -> Vec<String> {
        self.build_dirs.clone().unwrap_or_else(|| DEFAULT_BUILD_DIRS.map(String::from).to_vec())
    }

    pub fn plugin_catalogs(&self) -> Vec<String> {
        self.plugin_catalogs.clone().unwrap_or_else(|| vec![DEFAULT_PLUGIN_CATALOG.into()])
    }

    /// The dispatch bot used to be a plugin (`duolo.dispatch`): whoever turned it off on the plugins page gets
    /// the setting off. The plugin's entry then leaves `plugins.json`, so this happens once and a later choice
    /// in settings stays.
    pub fn migrate_dispatch_switch(paths: &crate::Paths) -> Result<()> {
        Self::migrate_plugin_switch(paths, "duolo.dispatch", |s| s.dispatch_enabled = Some(false))
    }

    /// Moves the off switch of a plugin that became part of Duolo into the settings, once.
    fn migrate_plugin_switch(paths: &crate::Paths, old: &str, off: impl FnOnce(&mut Self)) -> Result<()> {
        let file = paths.plugin_state_file();
        let _lock = crate::store::Store::new(&file).lock()?;
        let mut plugins: serde_json::Value = match load_json(&file) {
            Ok(value) => value,
            Err(_) => return Ok(()),
        };
        let Some(entries) = plugins.get_mut("plugins").and_then(serde_json::Value::as_object_mut) else {
            return Ok(());
        };
        let Some(entry) = entries.remove(old) else { return Ok(()) };
        if entry["enabled"] == serde_json::Value::Bool(false) {
            Self::update(&paths.settings_file(), off)?;
        }
        save_json(&file, &plugins)
    }

    /// The review, changes and terminal panels used to be plugins (`duolo.review`, `duolo.changes`,
    /// `duolo.terminal`). They are Duolo's own now and always there, so their entries just leave `plugins.json`.
    pub fn forget_panel_plugins(paths: &crate::Paths) -> Result<()> {
        for old in ["duolo.review", "duolo.changes", "duolo.terminal"] {
            Self::migrate_plugin_switch(paths, old, |_| {})?;
        }
        Ok(())
    }

    /// Switching accounts when one runs out used to be a plugin (`duolo.account-switch`), and turning it off on
    /// the plugins page turned switching off. Now it is only this setting: whoever turned the plugin off gets the
    /// setting off. The plugin's entry is then removed from `plugins.json`, so this happens once and a later
    /// choice in settings stays.
    pub fn migrate_account_switch(paths: &crate::Paths) -> Result<()> {
        Self::migrate_plugin_switch(paths, "duolo.account-switch", |s| s.auto_switch_account = Some(false))
    }

    /// Voice input used to be a plugin, turned off on the plugins page (`plugins.json`). Someone who did that
    /// keeps it off: the first time this version runs, that choice becomes the setting. Nothing changes when
    /// the setting is already there.
    pub fn migrate_voice_switch(paths: &crate::Paths) -> Result<()> {
        let file = paths.settings_file();
        if Self::load(&file).is_ok_and(|s| s.voice_enabled.is_some()) {
            return Ok(());
        }
        let plugins: serde_json::Value = load_json(&paths.plugin_state_file()).unwrap_or_default();
        if plugins["plugins"]["duolo.voice"]["enabled"] == serde_json::Value::Bool(false) {
            Self::update(&file, |s| {
                s.voice_enabled.get_or_insert(false);
            })?;
        }
        Ok(())
    }

    pub const DEFAULT_SOUND_VOLUME: u8 = 60;

    /// Borders and secondary text as the theme paints them.
    pub const DEFAULT_APPEARANCE_CONTRAST: u8 = 100;
    pub const MIN_APPEARANCE_CONTRAST: u8 = 50;
    pub const MAX_APPEARANCE_CONTRAST: u8 = 200;
    /// Floating surfaces keep this much of their color; the rest shows what is behind them, blurred.
    pub const DEFAULT_GLASS_OPACITY: u8 = 80;
    pub const MIN_GLASS_OPACITY: u8 = 40;
    pub const MAX_GLASS_OPACITY: u8 = 100;

    /// The contrast slider's value, inside its range.
    pub fn appearance_contrast(&self) -> u8 {
        self.appearance_contrast
            .unwrap_or(Self::DEFAULT_APPEARANCE_CONTRAST)
            .clamp(Self::MIN_APPEARANCE_CONTRAST, Self::MAX_APPEARANCE_CONTRAST)
    }

    /// The glass slider's value, inside its range.
    pub fn glass_opacity(&self) -> u8 {
        self.glass_opacity
            .unwrap_or(Self::DEFAULT_GLASS_OPACITY)
            .clamp(Self::MIN_GLASS_OPACITY, Self::MAX_GLASS_OPACITY)
    }

    pub fn sound_volume(&self) -> u8 {
        self.sound_volume.unwrap_or(Self::DEFAULT_SOUND_VOLUME).min(100)
    }

    pub fn sound_muted(&self) -> bool {
        self.sound_muted.unwrap_or(false)
    }

    pub fn shares_usage(&self) -> bool {
        self.share_usage.unwrap_or(true)
    }

    /// What quitting does from now on; None: asks each time.
    pub fn on_quit(&self) -> Option<OnQuit> {
        self.quit_to_background.map(|background| match (background, self.quit_leaves_agents) {
            (true, _) => OnQuit::Background,
            (false, true) => OnQuit::Leave,
            (false, false) => OnQuit::Stop,
        })
    }

    pub fn set_on_quit(&mut self, choice: Option<OnQuit>) {
        self.quit_to_background = choice.map(|choice| choice == OnQuit::Background);
        self.quit_leaves_agents = choice == Some(OnQuit::Leave);
    }

    pub fn auto_check_updates(&self) -> bool {
        self.auto_check_updates.unwrap_or(true)
    }

    pub fn check_agent_updates(&self) -> bool {
        self.check_agent_updates.unwrap_or(true)
    }

    pub fn phone_localhost(&self) -> bool {
        self.phone_localhost.unwrap_or(true)
    }

    /// A paired phone can already have the agents run any command on this computer: its terminal adds no power,
    /// only a way to handle what chat can't (a dialog an extension draws, an agent without a chat mode).
    pub fn phone_terminal(&self) -> bool {
        self.phone_terminal.unwrap_or(true)
    }

    pub fn keep_awake(&self) -> bool {
        self.keep_awake.unwrap_or(true)
    }

    /// Whether a new task gets a git worktree and a branch of its own; on when unset.
    pub fn worktree_for_new_tasks(&self) -> bool {
        self.worktree_for_new_tasks.unwrap_or(true)
    }

    pub fn projects_by_recent(&self) -> bool {
        self.projects_by_recent.unwrap_or(false)
    }

    /// 所有 Agent 的权限，没有设置过时什么都不问。
    pub fn permission(&self) -> Permission {
        self.permission.unwrap_or(Permission::Full)
    }

    /// 这种 Agent 的权限：单独设了的，否则所有 Agent 的。
    pub fn permission_for(&self, agent: &str) -> Permission {
        self.agent_permissions.get(agent).copied().unwrap_or_else(|| self.permission())
    }

    /// 这种 Agent 多带的参数，按 shell 的写法拆开；写得不对（引号没配对）时不带。
    pub fn args_for(&self, agent: &str) -> Vec<String> {
        self.agent_args.get(agent).and_then(|text| split_args(text)).unwrap_or_default()
    }

    /// The variables the user gave this kind of agent.
    pub fn env_for(&self, agent: &str) -> UserEnv {
        UserEnv(self.agent_env.get(agent).into_iter().flatten().map(|(k, v)| (k.clone(), v.clone())).collect())
    }
}

/// The variables the user gave an agent in Settings. Whatever runs the agent as an account, or looks for that account's
/// data, asks for them: they may name another folder, signed in as somebody else. A type of its own, which only
/// [`Settings::env_for`] fills, so a caller without them doesn't compile rather than looking in the wrong place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserEnv(Vec<(String, String)>);

impl UserEnv {
    /// Only those whose name `keep` accepts.
    pub fn only(&self, keep: impl Fn(&str) -> bool) -> Self {
        Self(self.0.iter().filter(|(name, _)| keep(name)).cloned().collect())
    }
}

impl std::ops::Deref for UserEnv {
    type Target = [(String, String)];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// 按 shell 的写法拆开参数：空白分隔，单引号、双引号括起来的算一个。反斜杠转义只在 Windows 以外认，
/// Windows 的路径里是反斜杠。引号没配对时为 None。
pub fn split_args(text: &str) -> Option<Vec<String>> {
    let escapes = !cfg!(windows);
    let mut args = Vec::new();
    let mut current: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None | Some('"'), '\\') if escapes => current.get_or_insert_with(String::new).push(chars.next()?),
            (Some(_), c) => current.get_or_insert_with(String::new).push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                current.get_or_insert_with(String::new);
            }
            (None, c) if c.is_whitespace() => args.extend(current.take()),
            (None, c) => current.get_or_insert_with(String::new).push(c),
        }
    }
    if quote.is_some() {
        return None;
    }
    args.extend(current);
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_follows_the_autonomy_level_until_changed_per_risk() {
        let mut s = Settings::default();
        assert_eq!(s.bot_autonomy(), Autonomy::Auto);
        assert_eq!(Risk::ALL.map(|r| s.needs_approval(r)), [false, false, false, true]);
        s.bot_autonomy = Some(Autonomy::Ask);
        assert_eq!(Risk::ALL.map(|r| s.needs_approval(r)), [false, true, true, true]);
        s.bot_approval.insert(Risk::Reversible, false);
        s.bot_approval.insert(Risk::Read, true);
        assert_eq!(Risk::ALL.map(|r| s.needs_approval(r)), [false, false, true, true]);
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""bot_approval":{"read":true,"reversible":false}"#), "{json}");
        assert!(json.contains(r#""bot_autonomy":"ask""#), "{json}");
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
        assert!(Autonomy::Auto.asks_for_plan(true) && !Autonomy::Auto.asks_for_plan(false));
        assert!(Autonomy::Ask.asks_for_plan(false) && !Autonomy::Open.asks_for_plan(true));
    }

    #[test]
    fn defaults_to_auto_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(Settings::load(&path).unwrap().language, LANGUAGE_AUTO);
        Settings { language: "ja".into(), ..Settings::default() }.save(&path).unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert_eq!(loaded.language, "ja");
        assert_eq!(loaded.voice_organize, None);
    }

    #[test]
    fn a_new_task_gets_a_worktree_unless_the_switch_is_off() {
        // Never set, and files written before the switch existed: on.
        assert!(Settings::default().worktree_for_new_tasks());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"language": "en"}"#).unwrap();
        assert!(Settings::load(&path).unwrap().worktree_for_new_tasks());
        Settings::update(&path, |s| s.worktree_for_new_tasks = Some(false)).unwrap();
        assert!(!Settings::load(&path).unwrap().worktree_for_new_tasks());
    }

    #[test]
    fn task_toolbar_defaults_to_empty_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        // Files written before the field existed still load.
        std::fs::write(&path, r#"{"language": "en"}"#).unwrap();
        assert_eq!(Settings::load(&path).unwrap().task_toolbar, TaskToolbar::default());
        let toolbar = TaskToolbar { hidden: vec!["database".into()], order: vec!["changes".into(), "review".into()] };
        Settings::update(&path, |s| s.task_toolbar = toolbar.clone()).unwrap();
        assert_eq!(Settings::load(&path).unwrap().task_toolbar, toolbar);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"task_toolbar\""), "{text}");
    }

    #[test]
    fn task_toolbar_is_normalized() {
        let messy = TaskToolbar {
            hidden: vec!["a".into(), "".into(), "a".into(), " ".into()],
            order: (0..300).map(|i| format!("id{}", i % 280)).collect(),
        };
        let clean = messy.normalized();
        assert_eq!(clean.hidden, ["a"]);
        assert_eq!(clean.order.len(), TOOLBAR_MAX_IDS);
        assert_eq!(clean.order[0], "id0");
    }

    #[test]
    fn switches_default_to_on_and_update_keeps_other_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let settings = Settings::default();
        assert!(settings.notify_needs_you() && settings.notify_done());
        assert!(settings.auto_check_updates() && settings.check_agent_updates() && settings.phone_localhost());
        Settings { language: "ja".into(), ..Settings::default() }.save(&path).unwrap();
        Settings::update(&path, |s| s.phone_localhost = Some(false)).unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert!(!loaded.phone_localhost());
        assert_eq!(loaded.language, "ja");
    }

    #[test]
    fn concurrent_background_preferences_survive_the_first_pairing_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::thread::scope(|s| {
            s.spawn(|| Settings::update(&path, |settings| settings.login_asked = Some(true)).unwrap());
            s.spawn(|| Settings::update(&path, |settings| settings.keep_awake = Some(false)).unwrap());
            s.spawn(|| Settings::update(&path, |settings| settings.quit_to_background = Some(true)).unwrap());
        });
        let settings = Settings::load(&path).unwrap();
        assert_eq!(settings.login_asked, Some(true));
        assert!(!settings.keep_awake());
        assert_eq!(settings.quit_to_background, Some(true));
    }

    #[test]
    fn permission_defaults_to_full_and_agents_can_differ() {
        let mut settings = Settings::default();
        assert_eq!(settings.permission_for("claude"), Permission::Full);
        settings.permission = Some(Permission::Ask);
        settings.agent_permissions.insert("codex".into(), Permission::Auto);
        assert_eq!(settings.permission_for("claude"), Permission::Ask);
        assert_eq!(settings.permission_for("codex"), Permission::Auto);
    }

    #[test]
    fn args_are_split_like_a_shell() {
        let mut settings = Settings::default();
        settings.agent_args.insert("claude".into(), r#"--model opus --append-system-prompt "be brief""#.into());
        settings.agent_args.insert("codex".into(), r#"--model "unclosed"#.into());
        assert_eq!(settings.args_for("claude"), ["--model", "opus", "--append-system-prompt", "be brief"]);
        assert!(settings.args_for("codex").is_empty());
        assert!(settings.args_for("pi").is_empty());
        assert_eq!(split_args("a '' 'b c'd").unwrap(), ["a", "", "b cd"]);
        if !cfg!(windows) {
            assert_eq!(split_args(r#"a\ b "c\"d""#).unwrap(), ["a b", "c\"d"]);
        }
    }

    #[test]
    fn damaged_file_is_default_and_sends_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{\"language\":").unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert_eq!(Settings { error_reports: None, share_usage: None, ..loaded.clone() }, Settings::default());
        assert!(loaded.error_reports == Some(false) && !loaded.shares_usage());
        // The next change writes a good file: still off.
        Settings::update(&path, |s| s.language = "ja".into()).unwrap();
        assert!(!Settings::load(&path).unwrap().shares_usage());
    }

    #[test]
    fn voice_turned_off_as_a_plugin_stays_off() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::Paths::at(dir.path());
        Settings::migrate_voice_switch(&paths).unwrap();
        assert!(Settings::load(&paths.settings_file()).unwrap().voice_enabled(), "on by default");
        std::fs::write(paths.plugin_state_file(), r#"{"plugins": {"duolo.voice": {"enabled": false}}}"#).unwrap();
        Settings::migrate_voice_switch(&paths).unwrap();
        assert!(!Settings::load(&paths.settings_file()).unwrap().voice_enabled());
        // The user's own choice afterwards wins.
        Settings::update(&paths.settings_file(), |s| s.voice_enabled = Some(true)).unwrap();
        Settings::migrate_voice_switch(&paths).unwrap();
        assert!(Settings::load(&paths.settings_file()).unwrap().voice_enabled());
    }

    #[test]
    fn account_switching_turned_off_as_a_plugin_stays_off_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::Paths::at(dir.path());
        Settings::migrate_account_switch(&paths).unwrap();
        let other = r#"{"plugins": {"duolo.account-switch": {"enabled": false}, "acme.x": {"enabled": true}}}"#;
        std::fs::write(paths.plugin_state_file(), other).unwrap();
        Settings::migrate_account_switch(&paths).unwrap();
        assert_eq!(Settings::load(&paths.settings_file()).unwrap().auto_switch_account, Some(false));
        let left: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(paths.plugin_state_file()).unwrap()).unwrap();
        assert!(left["plugins"].get("duolo.account-switch").is_none());
        assert_eq!(left["plugins"]["acme.x"]["enabled"], true, "other plugins are kept");
        // The user turns it back on: the migration doesn't run again.
        Settings::update(&paths.settings_file(), |s| s.auto_switch_account = Some(true)).unwrap();
        Settings::migrate_account_switch(&paths).unwrap();
        assert_eq!(Settings::load(&paths.settings_file()).unwrap().auto_switch_account, Some(true));
    }

    #[test]
    fn the_dispatch_bot_turned_off_as_a_plugin_stays_off_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::Paths::at(dir.path());
        Settings::migrate_dispatch_switch(&paths).unwrap();
        assert!(Settings::load(&paths.settings_file()).unwrap().dispatch_enabled(), "on by default");
        std::fs::write(paths.plugin_state_file(), r#"{"plugins": {"duolo.dispatch": {"enabled": false}}}"#).unwrap();
        Settings::migrate_dispatch_switch(&paths).unwrap();
        assert!(!Settings::load(&paths.settings_file()).unwrap().dispatch_enabled());
        Settings::update(&paths.settings_file(), |s| s.dispatch_enabled = Some(true)).unwrap();
        Settings::migrate_dispatch_switch(&paths).unwrap();
        assert!(Settings::load(&paths.settings_file()).unwrap().dispatch_enabled(), "the user's choice stays");
    }

    #[test]
    fn panels_that_were_plugins_leave_the_plugin_list() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::Paths::at(dir.path());
        Settings::forget_panel_plugins(&paths).unwrap();
        let list = r#"{"plugins": {"duolo.review": {"enabled": false}, "duolo.terminal": {"enabled": true},
            "duolo.naming": {"enabled": false}}, "dev": []}"#;
        std::fs::write(paths.plugin_state_file(), list).unwrap();
        Settings::forget_panel_plugins(&paths).unwrap();
        let left: serde_json::Value = load_json(&paths.plugin_state_file()).unwrap();
        assert_eq!(left["plugins"], serde_json::json!({ "duolo.naming": { "enabled": false } }), "the others stay");
        assert_eq!(left["dev"], serde_json::json!([]));
    }
}
