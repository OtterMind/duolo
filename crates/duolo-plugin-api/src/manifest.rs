//! The manifest `duolo-plugin.toml` and the checks behind `duolo plugin check`.
//!
//! The format is strict on purpose: unknown fields are errors, so a typo is caught instead of silently
//! ignored. Contribution points that exist in the design but not in this version (`notifiers`, …)
//! are reserved: they may appear but must be empty, so adding them later is not a format change.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::capability::Capability;
use crate::problem::{Code, Problem};
use crate::protocol::hook;
use crate::theme::{self, Base};
use crate::when::When;

pub const MANIFEST_FILE: &str = "duolo-plugin.toml";
/// The manifest format this version reads.
pub const SCHEMA: u32 = 1;
/// Ids starting with this belong to plugins that ship with Duolo.
pub const RESERVED_PREFIX: &str = "duolo.";

/// How much a plugin runs, from least to most. A manifest says which one it is, and contributions that
/// need more are refused, so the user knows what they install from this one word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Execution {
    /// Only data: themes, sounds. Runs no code.
    Data,
    /// Web pages in a sandboxed frame (widgets and panels, from P1 on).
    Web,
    /// A program on the user's computer.
    Program,
}

impl Execution {
    pub fn name(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Web => "web",
            Self::Program => "program",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    /// `publisher.name`, e.g. `acme.feishu`. Kept in the user's settings, so it never changes.
    pub id: String,
    /// Display name. Bundled plugins may use a key from the application catalog.
    pub name: String,
    /// `%key%` takes the text from the plugin's `locales/*.json`.
    #[serde(default)]
    pub description: Option<String>,
    pub version: String,
    #[serde(default)]
    pub engines: Engines,
    pub execution: Execution,
    /// Initial enablement when the user has never chosen a state. Consent still applies to programs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_enabled: Option<bool>,
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    /// When to start the program: `event:<type>`, `command:<id>`, `schedule:<id>`, `hook:<name>`.
    /// Derived from the contributions when empty.
    #[serde(default)]
    pub activation: Vec<String>,
    #[serde(default)]
    pub main: Option<Main>,
    #[serde(default)]
    pub contributes: Contributes,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Engines {
    /// The oldest Duolo the plugin works with, written `>=0.2.0`.
    #[serde(default)]
    pub duolo: Option<String>,
}

/// The program of a `program` plugin, with optional replacements per system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Main {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub windows: Option<MainCommand>,
    #[serde(default)]
    pub macos: Option<MainCommand>,
    #[serde(default)]
    pub linux: Option<MainCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MainCommand {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

macro_rules! contributes {
    (
        supported { $($field:ident: $ty:ty => $exec:ident),* $(,)? }
        reserved { $($reserved:ident),* $(,)? }
    ) => {
        /// What the plugin adds to Duolo.
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct Contributes {
            $(#[serde(default, skip_serializing_if = "Vec::is_empty")] pub $field: Vec<$ty>,)*
            $(#[serde(default, skip_serializing_if = "Vec::is_empty")] pub $reserved: Vec<toml::Value>,)*
        }

        impl Contributes {
            /// The non-empty contribution points this version supports, with the execution each needs.
            pub fn used(&self) -> Vec<(&'static str, Execution)> {
                let mut used = Vec::new();
                $(if !self.$field.is_empty() { used.push((stringify!($field), Execution::$exec)); })*
                used
            }

            /// Reserved points that are not empty.
            pub fn reserved_used(&self) -> Vec<&'static str> {
                let mut used = Vec::new();
                $(if !self.$reserved.is_empty() { used.push(stringify!($reserved)); })*
                used
            }
        }
    };
}

contributes! {
    supported {
        usage_sources: UsageSourceSpec => Data,
        account_policies: NativeSpec => Data,
        sidebar_items: NativeSpec => Data,
        task_sources: NativeSpec => Data,
        naming_providers: NativeSpec => Data,
        agents: NativeSpec => Data,
        themes: ThemeSpec => Data,
        terminal_themes: TerminalThemeSpec => Data,
        sounds: SoundSpec => Data,
        commands: CommandSpec => Program,
        hooks: HookSpec => Program,
        schedules: ScheduleSpec => Program,
        panels: PanelSpec => Data,
        widgets: WidgetSpec => Data,
        fonts: FontSpec => Data,
        icon_themes: IconThemeSpec => Data,
        styles: StyleSpec => Data,
        task_actions: ActionSpec => Data,
        task_menu: ActionSpec => Data,
        agent_tools: AgentToolSpec => Program,
        bot_tools: BotToolSpec => Program,
        grants: GrantSpec => Program,
        project_menu: ProjectMenuSpec => Data,
        entries: EntrySpec => Data,
    }
    reserved {
        wallpapers, notifiers, mcp_servers, skills,
        prompts, reviewers, keybindings, settings, connections,
        mobile_cards, task_badges,
    }
}

/// A font assigned to the interface or monospace text, including terminals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FontSpec {
    pub target: FontTarget,
    pub file: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontTarget {
    Interface,
    Monospace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IconThemeSpec {
    /// Names from the public icon set mapped to SVG masks in the plugin directory.
    pub icons: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleSpec {
    pub part: String,
    #[serde(default)]
    pub radius: Option<u8>,
    #[serde(default)]
    pub font_size: Option<u8>,
}

/// A widget the host draws from declarative blocks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetSpec {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub placement: WidgetPlacement,
    #[serde(default)]
    pub blocks: Vec<PanelBlock>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WidgetPlacement {
    #[default]
    #[serde(rename = "float")]
    Float,
    #[serde(rename = "dock:sidebar")]
    Sidebar,
    #[serde(rename = "dock:statusbar")]
    StatusBar,
}

/// A task panel. External panels use host-rendered text blocks. Native views are bundled only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelSpec {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub native: Option<String>,
    #[serde(default)]
    pub blocks: Vec<PanelBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "text", rename_all = "lowercase", deny_unknown_fields)]
pub enum PanelBlock {
    Heading(String),
    Text(String),
    Code(String),
}

impl PanelBlock {
    pub fn text(&self) -> &str {
        match self {
            Self::Heading(s) | Self::Text(s) | Self::Code(s) => s,
        }
    }

    pub fn localized(&self, text: String) -> Self {
        match self {
            Self::Heading(_) => Self::Heading(text),
            Self::Text(_) => Self::Text(text),
            Self::Code(_) => Self::Code(text),
        }
    }
}

/// A contribution implemented by a compiled plugin in the host process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSpec {
    pub native: String,
}

/// A tool for the agents Duolo starts, answered by the plugin's `tool/call`. Duolo hands the plugin's tools to
/// the agents that write code (as an MCP server, or `duolo tool` on the command line).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentToolSpec {
    /// Letters, digits, `_` and `-`, as MCP wants them: `db_query`.
    pub name: String,
    /// For the agent's model, in English: what the tool does and when to use it.
    pub description: String,
    /// JSON Schema of the arguments, an object.
    pub input_schema: toml::Value,
}

/// Something Duolo Bot can do with the plugin (docs/dispatch-bot.md, "bot_tools"). It becomes an action of kind
/// `<plugin id>.<name>`: the bot runs it directly or puts it in a plan, as its risk and the user's settings say,
/// and the plugin's program answers `botTool/run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotToolSpec {
    /// Lowercase letters, digits and `-`: `post-standup`.
    pub name: String,
    /// What a plan card says, e.g. `%tool.post%`.
    pub title: String,
    /// For the bot, in English: what it does, when to use it, and its params (a JSON object).
    pub guide: String,
    /// `read`, `reversible`, `hard` or `external`. Raised to what the plugin's capabilities allow
    /// ([`BotToolSpec::risk_with`]).
    pub risk: duolo_core::Risk,
    /// A card on the bot's home: one line on what it does (`%key%` allowed). No card when absent.
    #[serde(default)]
    pub description: Option<String>,
    /// A name from [`ICONS`], for the home card.
    #[serde(default)]
    pub icon: Option<String>,
}

impl BotToolSpec {
    /// The risk the bot's approval settings use: the declared one, but never lower than what the plugin may do
    /// (a plugin that can reach the network or send to agents may act outside this computer).
    pub fn risk_with(&self, capabilities: &[Capability]) -> duolo_core::Risk {
        let floor = capabilities.iter().map(Capability::least_risk).max().unwrap_or(duolo_core::Risk::Read);
        self.risk.max(floor)
    }
}

/// An item in a project's menu in the sidebar (and a task's, for that task) that opens one of the plugin's
/// panels: `action = "panel:<id>"`, a window the app draws (a built-in plugin's native panel). The same as an
/// [`EntrySpec`] in [`slot::PROJECT_MENU`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectMenuSpec {
    pub id: String,
    pub title: String,
    pub action: String,
}

/// Where in Duolo's interface an [`EntrySpec`] goes. Each is drawn by Duolo the same way for every plugin; a
/// new feature picks one of these, and only a new place needs a change in Duolo. Additive-only.
pub mod slot {
    /// A button on a task's toolbar (also `task_actions`).
    pub const TASK_TOOLBAR: &str = "task.toolbar";
    /// An item in a task's "More" menu (also `task_menu`).
    pub const TASK_MORE: &str = "task.more";
    /// An item in a project's menu in the sidebar, and its tasks' (also `project_menu`). Its window gets the
    /// project, and the task when opened from one.
    pub const PROJECT_MENU: &str = "project.menu";
    /// A button at the bottom of the sidebar. Its window is for the whole app.
    pub const SIDEBAR_FOOTER: &str = "sidebar.footer";
    /// A button in the row at the top of the sidebar, by Automations. Its window is for the whole app.
    pub const SIDEBAR_TOP: &str = "sidebar.top";
    /// A button in the row at the top of the sidebar that shows its window docked at the right of the main window,
    /// beside the tasks, and hides it again. Its window is for the whole app.
    pub const APP_DOCK: &str = "app.dock";
    /// Every slot. A new one also needs its check in the manifest validator; a test goes through these.
    pub const ALL: &[&str] = &[TASK_TOOLBAR, TASK_MORE, PROJECT_MENU, SIDEBAR_FOOTER, SIDEBAR_TOP, APP_DOCK];
}

/// One thing a plugin puts in Duolo's interface: where ([`slot`]), with what icon and title, and what a click
/// does (`panel:<id>`, `command:<id>`, `widget:<id>`). `when`, `group`, `order` and `shortcut` are for the task
/// slots, as in [`ActionSpec`]. [`Contributes::all_entries`] adds the older points, each a fixed slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntrySpec {
    pub id: String,
    pub slot: String,
    /// A name from [`ICONS`], or a monochrome `.svg` in the plugin folder. Menu items may leave it out.
    #[serde(default)]
    pub icon: Option<String>,
    /// The tooltip or menu text; `%key%` to translate.
    pub title: String,
    #[serde(default)]
    pub when: Option<String>,
    #[serde(default = "default_group")]
    pub group: String,
    #[serde(default = "default_order")]
    pub order: i32,
    pub action: String,
    #[serde(default)]
    pub shortcut: Option<String>,
}

impl EntrySpec {
    fn from_action(spec: &ActionSpec, slot: &'static str) -> Self {
        Self {
            id: spec.id.clone(),
            slot: slot.into(),
            icon: spec.icon.clone(),
            title: spec.title.clone(),
            when: spec.when.clone(),
            group: spec.group.clone(),
            order: spec.order,
            action: spec.action.clone(),
            shortcut: spec.shortcut.clone(),
        }
    }

    fn opening(id: &str, slot: &'static str, title: &str, action: &str) -> Self {
        Self {
            id: id.into(),
            slot: slot.into(),
            icon: None,
            title: title.into(),
            when: None,
            group: default_group(),
            order: default_order(),
            action: action.into(),
            shortcut: None,
        }
    }

    /// As a task toolbar button or "More" item.
    pub fn action_spec(&self) -> ActionSpec {
        ActionSpec {
            id: self.id.clone(),
            icon: self.icon.clone(),
            title: self.title.clone(),
            when: self.when.clone(),
            group: self.group.clone(),
            order: self.order,
            action: self.action.clone(),
            shortcut: self.shortcut.clone(),
        }
    }

    /// The task slots share ids (the toolbar's settings keep them); the others each have their own.
    fn id_space(&self) -> &str {
        if self.on_task() {
            "task"
        } else {
            &self.slot
        }
    }

    /// Fields that only mean something on a task slot, when set.
    fn task_only_fields(&self) -> impl Iterator<Item = &'static str> + '_ {
        [("entries.when", self.when.is_some()), ("entries.shortcut", self.shortcut.is_some())]
            .into_iter()
            .filter_map(|(field, set)| set.then_some(field))
    }
}

/// The points an id space's entries may come from, as duplicate ids are reported: an author who wrote
/// `task_actions` finds the clash under that name.
fn id_space_points(space: &str) -> &'static str {
    match space {
        "task" => "task_actions, task_menu and entries",
        slot::PROJECT_MENU => "project_menu and entries",
        _ => "entries",
    }
}

impl EntrySpec {
    /// On a task: its toolbar or its "More" menu.
    pub fn on_task(&self) -> bool {
        [slot::TASK_TOOLBAR, slot::TASK_MORE].contains(&self.slot.as_str())
    }
}

impl Contributes {
    /// Every entry, the older points as the slots they stand for first, in manifest order.
    pub fn all_entries(&self) -> Vec<EntrySpec> {
        let toolbar = self.task_actions.iter().map(|a| EntrySpec::from_action(a, slot::TASK_TOOLBAR));
        let more = self.task_menu.iter().map(|a| EntrySpec::from_action(a, slot::TASK_MORE));
        let project =
            self.project_menu.iter().map(|m| EntrySpec::opening(&m.id, slot::PROJECT_MENU, &m.title, &m.action));
        toolbar.chain(more).chain(project).chain(self.entries.iter().cloned()).collect()
    }
}

/// Resources of the plugin that the user lets tasks use, one level at a time (`read`, then `write`): set per
/// project and per task with `grants/*`, handed to `tool/call`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantSpec {
    /// What a resource is, e.g. `connection`.
    pub kind: String,
    /// The levels, lowest first.
    pub levels: Vec<String>,
}

/// A tool name an agent can be given: letters, digits, `_` and `-`, at most 64.
pub fn valid_tool_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A native source is reserved to the bundled host. Program sources report their own numeric windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UsageSourceSpec {
    Native(NativeSpec),
    Reported(ReportedSource),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedSource {
    pub id: String,
    pub title: String,
    pub command: String,
}

/// Existing account manifests use the same native identifier format.
pub type NativeAccountSpec = NativeSpec;

/// A theme: the color table plus, optionally, terminal colors and a wallpaper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSpec {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub base: Base,
    /// Groups the light and the dark variant of one look into a single card in Settings → Appearance
    /// (for example `lilac`). Themes without one are grouped by their plugin.
    #[serde(default)]
    pub family: Option<String>,
    pub colors: BTreeMap<String, String>,
    /// Keys are the names after `term-` (`foreground`, `bright-red`, …).
    #[serde(default)]
    pub terminal: BTreeMap<String, String>,
    #[serde(default)]
    pub wallpaper: Option<Wallpaper>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wallpaper {
    #[serde(default)]
    pub image: Option<String>,
    /// A short, muted, looping video instead of an image.
    #[serde(default)]
    pub video: Option<String>,
    /// Blur in pixels, 0–64.
    #[serde(default)]
    pub blur: Option<u32>,
    /// 0–1.
    #[serde(default)]
    pub opacity: Option<f64>,
    /// Where it shows through: `sidebar`, `terminal`.
    #[serde(default)]
    pub behind: Vec<String>,
}

/// Terminal colors on their own, to pick separately from the theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalThemeSpec {
    pub id: String,
    pub label: String,
    pub colors: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundEvent {
    NeedsYou,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundSpec {
    pub event: SoundEvent,
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookSpec {
    pub hook: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleSpec {
    pub id: String,
    /// Five fields, in the computer's time zone, like automations.
    pub cron: String,
}

/// A button on a task's toolbar (`task_actions`) or an item in its "More" menu (`task_menu`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionSpec {
    pub id: String,
    /// A name from [`ICONS`], or a monochrome `.svg` in the plugin folder. Menu items may leave it out.
    #[serde(default)]
    pub icon: Option<String>,
    /// The tooltip or menu text; `%key%` to translate.
    pub title: String,
    /// When to show it (see `crate::when`); always when empty.
    #[serde(default)]
    pub when: Option<String>,
    /// `agent`, `git` or `view`. The `layout` group belongs to Duolo.
    #[serde(default = "default_group")]
    pub group: String,
    #[serde(default = "default_order")]
    pub order: i32,
    /// A local command or panel, prefixed with `command:` or `panel:`.
    pub action: String,
    #[serde(default)]
    pub shortcut: Option<String>,
}

/// The longest text of one panel or widget block; longer ones are refused. Blocks are for short notes.
pub const MAX_BLOCK_CHARS: usize = 4096;

/// Shortcuts Duolo itself uses (`MENU_SHORTCUTS` and `EXTRA_SHORTCUTS` in app/src/App.tsx) and the editing
/// ones every app uses. Written the macOS way, modifiers in the order ⌘⌥⇧.
pub const RESERVED_SHORTCUTS: &[&str] = &[
    "⌘⇧R",
    "⌘⌥↑",
    "⌘⌥↓",
    "⌘⇧F",
    "⌘⇧W",
    "⌘⇧↵",
    "⌘⌥←",
    "⌘⌥→",
    "⌘⇧Z",
    "⌘⇧N",
    "⌘⇧T",
    "⌘⌥I",
    "⌘⌥J",
    "⌘⇧Y",
    "⌘⇧U",
    "⌘⌥N",
    "⌘⌥B",
    "⌘⇧E",
    "⌘⇧M",
];

/// A shortcut a plugin's button or menu item may claim: ⌘ with ⌥ and/or ⇧, then one letter, digit, arrow or
/// ↵, and not one in [`RESERVED_SHORTCUTS`]. Plain ⌘ plus a key is for Duolo and the system (copy, paste,
/// close), and ⌃ is never used: it is the terminal's Ctrl (⌃C interrupts the agent). On Windows and Linux ⌘
/// becomes Ctrl. `app/src/lib/shortcuts.ts` follows the same rule.
pub fn valid_shortcut(shortcut: &str) -> bool {
    let key: String = shortcut.chars().filter(|c| !"⌘⌥⇧⌃".contains(*c)).collect();
    let mods: String = shortcut.chars().filter(|c| "⌘⌥⇧⌃".contains(*c)).collect();
    let key_ok = matches!(key.chars().count(), 1)
        && key.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || "↵↑↓←→".contains(c));
    let normal: String = ["⌘", "⌥", "⇧"].iter().filter(|m| mods.contains(**m)).copied().collect::<String>() + &key;
    key_ok
        && shortcut.ends_with(key.as_str())
        && mods.contains('⌘')
        && !mods.contains('⌃')
        && (mods.contains('⌥') || mods.contains('⇧'))
        && mods.chars().count() == normal.chars().count() - 1
        && !RESERVED_SHORTCUTS.contains(&normal.as_str())
}

fn default_group() -> String {
    "view".into()
}

fn default_order() -> i32 {
    100
}

/// Groups plugins may put buttons in.
pub const GROUPS: &[&str] = &["agent", "git", "view"];

/// Icons plugins may name, from the Lucide set the app bundles. Additive-only.
pub const ICONS: &[&str] = &[
    "activity",
    "bell",
    "book-open",
    "bug",
    "check",
    "clock",
    "cloud",
    "code",
    "coffee",
    "copy",
    "database",
    "download",
    "external-link",
    "eye",
    "file-diff",
    "flask-conical",
    "folder",
    "gamepad-2",
    "git-branch",
    "git-pull-request",
    "globe",
    "heart",
    "lightbulb",
    "link",
    "list-checks",
    "message-square",
    "message-square-plus",
    "music",
    "play",
    "refresh-cw",
    "rocket",
    "search",
    "send",
    "server",
    "settings",
    "sparkles",
    "star",
    "terminal",
    "upload",
    "users",
    "wrench",
    "x",
    "zap",
];

/// Event types for task history and live account quota observations.
pub const EVENTS: &[&str] = &[
    "task_created",
    "task_renamed",
    "task_closed",
    "message",
    "tool",
    "status",
    "prompt",
    "approval",
    "writer_changed",
    "fresh_session",
    "reviewer_changed",
    "review_started",
    "review_finished",
    "diff",
    "conversation_started",
    "quota_changed",
    "quota_warning",
    "quota_limit",
    "quota_reset",
    "task_states",
];

/// Kinds of files a plugin may ship, by extension, and how large each may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asset {
    Image,
    Video,
    Sound,
    Font,
    Icon,
}

impl Asset {
    fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Image => &["webp", "png", "jpg", "jpeg", "gif", "avif"],
            Self::Video => &["mp4", "webm"],
            Self::Sound => &["ogg", "mp3", "wav", "m4a"],
            Self::Font => &["woff2", "woff"],
            Self::Icon => &["svg"],
        }
    }

    fn limit(self) -> u64 {
        match self {
            Self::Image => 10 << 20,
            Self::Video => 30 << 20,
            Self::Sound => 2 << 20,
            Self::Font => 4 << 20,
            Self::Icon => 64 << 10,
        }
    }
}

/// A plugin folder after checking: the manifest when it could be read, and everything wrong with it.
#[derive(Debug, Clone, Default)]
pub struct Checked {
    pub manifest: Option<Manifest>,
    pub problems: Vec<Problem>,
}

impl Checked {
    /// Loadable: read, and no errors (warnings are fine).
    pub fn ok(&self) -> bool {
        self.manifest.is_some() && !self.problems.iter().any(Problem::is_error)
    }
}

/// Checks a plugin folder. `installed` adds the rules for `~/.duolo/plugins/<id>/` (the folder is named
/// after the id); a folder being developed can be called anything.
pub fn check(dir: &Path, installed: bool) -> Checked {
    let path = dir.join(MANIFEST_FILE);
    let text = match read_small(&path) {
        Ok(text) => text,
        Err(err) => {
            let problem = Problem::error(Code::Unreadable, &[("path", &path.display()), ("detail", &err)]);
            return Checked { manifest: None, problems: vec![problem] };
        }
    };
    check_text(&text, Some(dir), installed)
}

/// Checks a plugin that ships inside Duolo: only its manifest text, no folder. It may use the `duolo.` prefix,
/// may not reference files, and takes `%key%` texts from Duolo's own `locales/` (checked by `pnpm build`).
pub fn check_builtin(text: &str) -> Checked {
    check_text(text, None, false)
}

/// Manifests and translation files are small; a bound keeps a bad plugin from making every listing slow.
pub const MAX_TEXT_FILE_BYTES: u64 = 256 * 1024;

/// Reads a text file of a plugin, refusing one over [`MAX_TEXT_FILE_BYTES`].
fn read_small(path: &Path) -> std::io::Result<String> {
    let size = std::fs::metadata(path)?.len();
    if size > MAX_TEXT_FILE_BYTES {
        return Err(std::io::Error::other(format!("larger than {} KB", MAX_TEXT_FILE_BYTES >> 10)));
    }
    std::fs::read_to_string(path)
}

fn check_text(text: &str, dir: Option<&Path>, installed: bool) -> Checked {
    let manifest = match toml::from_str::<Manifest>(text) {
        Ok(manifest) => manifest,
        Err(err) => {
            // A plugin for a newer Duolo may use fields and capabilities this one doesn't know. Tell the user
            // what it needs rather than showing the syntax error those cause.
            let problem = newer_than_this(text).unwrap_or_else(|| {
                let detail = err.to_string().trim().to_string();
                Problem::error(Code::Syntax, &[("detail", &detail)])
            });
            return Checked { manifest: None, problems: vec![problem] };
        }
    };
    let mut problems = Vec::new();
    Validator { dir, manifest: &manifest, problems: &mut problems }.run(installed);
    Checked { manifest: Some(manifest), problems }
}

/// When a manifest does not parse, whether it is written for a newer Duolo: a newer `schema`, or an
/// `engines.duolo` this version doesn't meet.
fn newer_than_this(text: &str) -> Option<Problem> {
    let value: toml::Value = toml::from_str(text).ok()?;
    if let Some(schema) = value.get("schema").and_then(toml::Value::as_integer).filter(|s| *s != i64::from(SCHEMA)) {
        return Some(Problem::error(Code::Schema, &[("found", &schema), ("supported", &SCHEMA)]));
    }
    let range = value.get("engines")?.get("duolo")?.as_str()?;
    let minimum = range.trim().strip_prefix(">=").map(str::trim)?;
    duolo_core::text::parse_version(minimum)?;
    duolo_core::text::is_older(duolo_core::build(), minimum)
        .then(|| Problem::error(Code::EnginesNewer, &[("range", &range), ("current", &duolo_core::build())]))
}

struct Validator<'a> {
    /// `None` for a built-in plugin.
    dir: Option<&'a Path>,
    manifest: &'a Manifest,
    problems: &'a mut Vec<Problem>,
}

impl Validator<'_> {
    fn error(&mut self, code: Code, params: &[(&'static str, &dyn ToString)]) {
        self.problems.push(Problem::error(code, params));
    }

    fn run(&mut self, installed: bool) {
        let m = self.manifest;
        if m.schema != SCHEMA {
            self.error(Code::Schema, &[("found", &m.schema), ("supported", &SCHEMA)]);
            return;
        }
        if !valid_plugin_id(&m.id) {
            self.error(Code::IdFormat, &[("id", &m.id)]);
        } else if m.id.starts_with(RESERVED_PREFIX) && self.dir.is_some() {
            // Installed or in development: only plugins compiled into Duolo use the prefix, and a folder that
            // took a built-in's id would quietly replace it.
            self.error(Code::IdReserved, &[("id", &m.id)]);
        }
        if let Some(dir) = self.dir.filter(|_| installed) {
            let folder = dir.file_name().unwrap_or_default().to_string_lossy().to_string();
            if folder != m.id {
                self.error(Code::IdFolder, &[("id", &m.id), ("folder", &folder)]);
            }
        }
        if duolo_core::text::parse_version(&m.version).is_none_or(|v| v.len() != 3) {
            self.error(Code::Version, &[("version", &m.version)]);
        }
        self.engines();
        self.execution();
        self.contributions();
        self.texts();
    }

    fn engines(&mut self) {
        let Some(range) = &self.manifest.engines.duolo else { return };
        let minimum = range.trim().strip_prefix(">=").map(str::trim);
        match minimum.filter(|v| duolo_core::text::parse_version(v).is_some()) {
            None => self.error(Code::Engines, &[("range", range)]),
            Some(v) if duolo_core::text::is_older(duolo_core::build(), v) => {
                self.error(Code::EnginesNewer, &[("range", range), ("current", &duolo_core::build())])
            }
            Some(_) => {}
        }
    }

    fn execution(&mut self) {
        let m = self.manifest;
        for point in m.contributes.reserved_used() {
            self.error(Code::Reserved, &[("point", &point)]);
        }
        for (point, needed) in m.contributes.used() {
            let native = match point {
                "usage_sources" => m.contributes.usage_sources.iter().any(|s| matches!(s, UsageSourceSpec::Native(_))),
                "account_policies" | "sidebar_items" | "task_sources" | "naming_providers" | "agents" => true,
                _ => false,
            };
            if self.dir.is_some() && native {
                self.error(Code::Reserved, &[("point", &point)]);
            }
            let runs_commands = match point {
                "task_actions" => m.contributes.task_actions.iter().any(|a| a.action.starts_with("command:")),
                "task_menu" => m.contributes.task_menu.iter().any(|a| a.action.starts_with("command:")),
                "entries" => m.contributes.entries.iter().any(|e| e.action.starts_with("command:")),
                _ => false,
            };
            let needed = if runs_commands { Execution::Program } else { needed };
            if needed > m.execution {
                self.error(
                    Code::Execution,
                    &[("point", &point), ("needed", &needed.name()), ("declared", &m.execution.name())],
                );
            }
        }
        match (m.execution, &m.main) {
            // A built-in program is compiled into Duolo (`native::NativePlugin`): it has no program to start.
            (Execution::Program, None) if self.dir.is_some() => self.error(Code::MainMissing, &[]),
            (Execution::Data | Execution::Web, Some(_)) => {
                self.error(Code::MainUnused, &[("execution", &m.execution.name())])
            }
            _ => {}
        }
        if m.execution == Execution::Data && !m.capabilities.is_empty() {
            self.error(Code::CapabilityData, &[]);
        }
        let c = &m.contributes;
        let hooks_need =
            |capability: Capability| c.hooks.iter().any(|h| crate::protocol::hook::capability(&h.hook) == capability);
        let needs: [(bool, &str, Capability); 4] = [
            (
                c.usage_sources.iter().any(|s| matches!(s, UsageSourceSpec::Reported(_))),
                "usage_sources",
                Capability::UsageProvide,
            ),
            (hooks_need(Capability::HooksTransform), "hooks", Capability::HooksTransform),
            (hooks_need(Capability::HooksPrompt), "hooks", Capability::HooksPrompt),
            (!c.schedules.is_empty(), "schedules", Capability::Schedule),
        ];
        for (used, what, capability) in needs {
            if used && !m.capabilities.contains(&capability) {
                self.error(Code::CapabilityMissing, &[("what", &what), ("capability", &capability)]);
            }
        }
    }

    fn contributions(&mut self) {
        let m = self.manifest;
        let c = &m.contributes;
        let sources: Vec<_> = c
            .usage_sources
            .iter()
            .filter_map(|spec| match spec {
                UsageSourceSpec::Reported(source) => Some(source),
                _ => None,
            })
            .collect();
        self.unique("usage_sources", sources.iter().map(|source| &source.id));
        for source in sources {
            if !c.commands.iter().any(|cmd| cmd.id == source.command) {
                self.error(Code::Value, &[("field", &"usage_sources.command"), ("value", &source.command)]);
            }
        }
        for font in &c.fonts {
            self.asset(&font.file, Asset::Font);
        }
        for theme in &c.icon_themes {
            for (name, file) in &theme.icons {
                if !ICONS.contains(&name.as_str()) {
                    self.error(Code::Value, &[("field", &"icon_themes.icons"), ("value", name)]);
                }
                self.asset(file, Asset::Icon);
            }
        }
        for style in &c.styles {
            if !["sidebar", "task-row", "toolbar", "composer", "terminal"].contains(&style.part.as_str())
                || style.radius.is_some_and(|r| r > 24)
                || style.font_size.is_some_and(|n| !(10..=24).contains(&n))
                || (style.radius.is_none() && style.font_size.is_none())
            {
                self.error(Code::Value, &[("field", &"styles"), ("value", &style.part)]);
            }
        }
        self.unique("widgets", c.widgets.iter().map(|widget| &widget.id));
        for widget in &c.widgets {
            if widget.blocks.is_empty()
                || widget.blocks.len() > 128
                || widget.blocks.iter().any(|b| b.text().chars().count() > MAX_BLOCK_CHARS)
            {
                self.error(Code::Value, &[("field", &"widgets.blocks"), ("value", &widget.id)]);
            }
        }
        for (point, specs, known) in [
            ("task_sources", &c.task_sources, "github_issues"),
            ("naming_providers", &c.naming_providers, "branch_names"),
        ] {
            for spec in specs {
                if spec.native != known {
                    self.error(Code::Value, &[("field", &point), ("value", &spec.native)]);
                }
            }
        }
        self.unique("panels", c.panels.iter().map(|p| &p.id));
        for panel in &c.panels {
            // The window of that name comes with the plugin's UI (`app/src/plugins/<folder>/index.tsx`).
            if let Some(native) = panel.native.as_ref().filter(|n| !valid_id(n)) {
                self.error(Code::Value, &[("field", &"panels.native"), ("value", native)]);
            }
            if panel.native.is_some() && self.dir.is_some() {
                self.error(Code::Reserved, &[("point", &"panels.native")]);
            }
            if panel.native.is_some() != panel.blocks.is_empty()
                || panel.blocks.len() > 128
                || panel.blocks.iter().any(|b| b.text().chars().count() > MAX_BLOCK_CHARS)
            {
                self.error(Code::Value, &[("field", &"panels.blocks"), ("value", &panel.id)]);
            }
        }
        let mut tools = BTreeSet::new();
        for tool in &c.agent_tools {
            if !valid_tool_name(&tool.name) || !tools.insert(&tool.name) {
                self.error(Code::Value, &[("field", &"agent_tools.name"), ("value", &tool.name)]);
            }
            if tool.description.trim().is_empty() || tool.description.chars().count() > 1024 {
                self.error(Code::Value, &[("field", &"agent_tools.description"), ("value", &tool.name)]);
            }
            let object = tool.input_schema.get("type").and_then(toml::Value::as_str) == Some("object");
            if !object {
                self.error(Code::Value, &[("field", &"agent_tools.input_schema"), ("value", &tool.name)]);
            }
        }
        let mut bot_tools = BTreeSet::new();
        for tool in &c.bot_tools {
            if !valid_id(&tool.name) || !bot_tools.insert(&tool.name) {
                self.error(Code::Value, &[("field", &"bot_tools.name"), ("value", &tool.name)]);
            }
            if tool.title.trim().is_empty() {
                self.error(Code::Value, &[("field", &"bot_tools.title"), ("value", &tool.name)]);
            }
            if tool.guide.trim().is_empty() || tool.guide.chars().count() > 2048 {
                self.error(Code::Value, &[("field", &"bot_tools.guide"), ("value", &tool.name)]);
            }
            if let Some(icon) = tool.icon.as_ref().filter(|i| !ICONS.contains(&i.as_str())) {
                self.error(Code::Icon, &[("id", &tool.name), ("icon", icon)]);
            }
        }
        self.unique("grants", c.grants.iter().map(|g| &g.kind));
        for grant in &c.grants {
            if grant.levels.is_empty() {
                self.error(Code::Value, &[("field", &"grants.levels"), ("value", &grant.kind)]);
            }
            self.unique("grants.levels", grant.levels.iter());
        }
        self.unique("themes", c.themes.iter().map(|t| &t.id));
        self.unique("terminal_themes", c.terminal_themes.iter().map(|t| &t.id));
        self.unique("commands", c.commands.iter().map(|t| &t.id));
        self.unique("schedules", c.schedules.iter().map(|t| &t.id));

        for spec in &c.themes {
            self.problems.extend(theme::check_colors(&spec.id, &spec.colors, &spec.terminal));
            if let Some(w) = &spec.wallpaper {
                self.wallpaper(w);
            }
        }
        for spec in &c.terminal_themes {
            let none = BTreeMap::new();
            // A terminal theme has no surface colors, so only the terminal checks apply.
            let problems = theme::check_colors(&spec.id, &none, &spec.colors);
            self.problems.extend(problems.into_iter().filter(|p| p.code != Code::ColorRequired));
        }
        for sound in &c.sounds {
            self.asset(&sound.file, Asset::Sound);
        }
        for spec in &c.hooks {
            if !hook::ALL.contains(&spec.hook.as_str()) {
                self.error(Code::Hook, &[("hook", &spec.hook)]);
            }
        }
        for spec in &c.schedules {
            if !valid_cron(&spec.cron) {
                self.error(Code::Cron, &[("id", &spec.id), ("cron", &spec.cron)]);
            }
        }
        let commands: BTreeSet<&str> = c.commands.iter().map(|c| c.id.as_str()).collect();
        self.entries(&commands);
        let schedules: BTreeSet<&str> = c.schedules.iter().map(|s| s.id.as_str()).collect();
        for entry in &m.activation {
            let known = match entry.split_once(':') {
                Some(("event", e)) => EVENTS.contains(&e),
                Some(("command", id)) => commands.contains(id),
                Some(("schedule", id)) => schedules.contains(id),
                Some(("hook", name)) => hook::ALL.contains(&name),
                _ => false,
            };
            let event = entry.strip_prefix("event:").filter(|name| EVENTS.contains(name));
            let quota = event.is_some_and(|name| crate::protocol::QuotaKind::ALL.iter().any(|k| k.name() == name));
            if quota && !m.capabilities.contains(&Capability::UsageRead) {
                self.error(Code::CapabilityMissing, &[("what", entry), ("capability", &"usage:read")]);
            } else if event.is_some() && !quota && !m.capabilities.contains(&Capability::TaskRead) {
                // Task events are only delivered with `task:read`: without it the plugin would never wake up.
                self.error(Code::CapabilityMissing, &[("what", entry), ("capability", &"task:read")]);
            }
            if !known {
                self.error(Code::Activation, &[("value", entry)]);
            }
        }
    }

    fn entries(&mut self, commands: &BTreeSet<&str>) {
        let entries = self.manifest.contributes.all_entries();
        let spaces: BTreeSet<&str> = entries.iter().map(EntrySpec::id_space).collect();
        for space in spaces {
            self.unique(id_space_points(space), entries.iter().filter(|e| e.id_space() == space).map(|e| &e.id));
        }
        for entry in &entries {
            match entry.slot.as_str() {
                slot::TASK_TOOLBAR | slot::TASK_MORE => {
                    self.action(&entry.action_spec(), entry.slot == slot::TASK_MORE, commands)
                }
                // Windows the app draws: a built-in plugin's native panels.
                slot::PROJECT_MENU | slot::SIDEBAR_FOOTER | slot::SIDEBAR_TOP | slot::APP_DOCK => {
                    if !self.native_panel(entry.action.strip_prefix("panel:")) {
                        self.error(Code::Action, &[("id", &entry.id), ("action", &entry.action)]);
                    }
                    // A sidebar button needs its icon; a menu item may name one, which must exist.
                    if entry.slot != slot::PROJECT_MENU || entry.icon.is_some() {
                        self.icon(&entry.id, entry.icon.as_deref());
                    }
                    for field in entry.task_only_fields() {
                        self.error(Code::Value, &[("field", &field), ("value", &entry.id)]);
                    }
                }
                other => self.error(Code::Value, &[("field", &"entries.slot"), ("value", &other)]),
            }
        }
    }

    /// A button's icon: a name from [`ICONS`], or a `.svg` in the plugin folder.
    fn icon(&mut self, id: &str, icon: Option<&str>) {
        match icon {
            Some(file) if file.ends_with(".svg") => self.asset(file, Asset::Icon),
            Some(name) if ICONS.contains(&name) => {}
            other => self.error(Code::Icon, &[("id", &id), ("icon", &other.unwrap_or_default())]),
        }
    }

    /// `panel` names one of the plugin's native panels.
    fn native_panel(&self, panel: Option<&str>) -> bool {
        let c = &self.manifest.contributes;
        panel.is_some_and(|id| c.panels.iter().any(|p| p.id == id && p.native.is_some()))
    }

    fn unique<'s>(&mut self, kind: &'static str, ids: impl Iterator<Item = &'s String>) {
        let mut seen = BTreeSet::new();
        for id in ids {
            if !valid_id(id) {
                self.error(Code::IdFormat, &[("id", id)]);
            } else if !seen.insert(id) {
                self.error(Code::Duplicate, &[("kind", &kind), ("id", id)]);
            }
        }
    }

    fn wallpaper(&mut self, w: &Wallpaper) {
        match (&w.image, &w.video) {
            (Some(image), None) => self.asset(image, Asset::Image),
            (None, Some(video)) => self.asset(video, Asset::Video),
            _ => self.error(Code::Value, &[("field", &"wallpaper"), ("value", &"image / video")]),
        }
        if w.blur.is_some_and(|b| b > 64) {
            self.error(Code::Value, &[("field", &"wallpaper.blur"), ("value", &w.blur.unwrap_or_default())]);
        }
        if w.opacity.is_some_and(|o| !(0.0..=1.0).contains(&o)) {
            self.error(Code::Value, &[("field", &"wallpaper.opacity"), ("value", &w.opacity.unwrap_or_default())]);
        }
        for place in &w.behind {
            if !matches!(place.as_str(), "sidebar" | "terminal") {
                self.error(Code::Value, &[("field", &"wallpaper.behind"), ("value", place)]);
            }
        }
    }

    fn action(&mut self, spec: &ActionSpec, menu: bool, commands: &BTreeSet<&str>) {
        // A button needs its icon; a menu item may name one, which must exist.
        if !menu || spec.icon.is_some() {
            self.icon(&spec.id, spec.icon.as_deref());
        }
        if let Some(when) = &spec.when {
            if let Err(err) = When::parse(when) {
                self.error(Code::When, &[("id", &spec.id), ("detail", &err)]);
            }
        }
        if !GROUPS.contains(&spec.group.as_str()) {
            self.error(Code::Group, &[("id", &spec.id), ("group", &spec.group)]);
        }
        if let Some(shortcut) = spec.shortcut.as_deref().filter(|s| !valid_shortcut(s)) {
            self.error(Code::Shortcut, &[("id", &spec.id), ("shortcut", &shortcut)]);
        }
        let valid = match spec.action.split_once(':') {
            Some(("command", id)) => commands.contains(id),
            Some(("widget", id)) => self.manifest.contributes.widgets.iter().any(|w| w.id == id),
            Some(("panel", id)) => self.manifest.contributes.panels.iter().any(|p| p.id == id),
            _ => false,
        };
        if !valid {
            self.error(Code::Action, &[("id", &spec.id), ("action", &spec.action)]);
        }
    }

    /// A file the plugin ships: a relative path inside the folder, of the right type and size.
    fn asset(&mut self, file: &str, kind: Asset) {
        let Some(dir) = self.dir else {
            self.error(Code::Asset, &[("path", &file)]);
            return;
        };
        let relative = Path::new(file);
        // The same rule as serving the file (plugin-host `files::inside`): no backslashes, which are separators
        // on Windows only, so a path that passes here also loads everywhere.
        let inside = !file.is_empty()
            && !file.contains('\\')
            && relative.components().all(|c| matches!(c, Component::Normal(_)));
        let full = dir.join(relative);
        // Resolve links too: a link inside the folder must not point outside it.
        let resolved = full.canonicalize().ok().zip(dir.canonicalize().ok());
        if !inside || !resolved.as_ref().is_some_and(|(f, d)| f.starts_with(d) && f.is_file()) {
            self.error(Code::Asset, &[("path", &file)]);
            return;
        }
        let ext = relative.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        if !kind.extensions().contains(&ext.as_str()) {
            self.error(Code::AssetType, &[("path", &file), ("expected", &kind.extensions().join(", "))]);
            return;
        }
        let size = std::fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
        if size > kind.limit() {
            self.error(Code::AssetSize, &[("path", &file), ("limit", &format!("{} KB", kind.limit() >> 10))]);
        }
    }

    /// `%key%` texts must exist in the plugin's `locales/en.json`; other languages are nice to have.
    fn texts(&mut self) {
        let m = self.manifest;
        let c = &m.contributes;
        let entries = c.all_entries();
        let texts = std::iter::once(&m.name)
            .chain(m.description.iter())
            .chain(c.themes.iter().map(|t| &t.label))
            .chain(c.terminal_themes.iter().map(|t| &t.label))
            .chain(c.panels.iter().map(|p| &p.title))
            .chain(c.widgets.iter().map(|w| &w.label))
            .chain(c.commands.iter().map(|t| &t.title))
            .chain(entries.iter().map(|e| &e.title));
        let keys: BTreeSet<&str> = texts
            .map(String::as_str)
            .chain(c.widgets.iter().flat_map(|w| w.blocks.iter().map(PanelBlock::text)))
            .chain(c.panels.iter().flat_map(|p| p.blocks.iter().map(PanelBlock::text)))
            .filter_map(text_key)
            .collect();
        let Some(dir) = self.dir.filter(|_| !keys.is_empty()) else { return };
        let read = |locale: &str| -> Option<Result<BTreeMap<String, serde_json::Value>, String>> {
            let path = dir.join("locales").join(format!("{locale}.json"));
            let text = match read_small(&path) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
                Err(err) => return Some(Err(format!("{}: {err}", path.display()))),
            };
            Some(serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())))
        };
        let english = match read("en") {
            Some(Ok(map)) => map,
            Some(Err(detail)) => {
                return self.error(Code::Unreadable, &[("path", &"locales/en.json"), ("detail", &detail)])
            }
            None => BTreeMap::new(),
        };
        for key in &keys {
            if !english.contains_key(*key) {
                self.error(Code::Text, &[("key", key)]);
            }
        }
        let mut absent = Vec::new();
        for locale in duolo_core::i18n::locales().filter(|l| *l != "en") {
            match read(locale) {
                None => absent.push(locale),
                Some(Err(detail)) => {
                    self.error(Code::Unreadable, &[("path", &format!("locales/{locale}.json")), ("detail", &detail)])
                }
                Some(Ok(map)) => {
                    let missing = keys.iter().filter(|k| !map.contains_key(**k)).count();
                    if missing > 0 {
                        self.problems
                            .push(Problem::warning(Code::LocaleKeys, &[("locale", &locale), ("count", &missing)]));
                    }
                }
            }
        }
        if !absent.is_empty() {
            self.problems.push(Problem::warning(Code::LocaleMissing, &[("locales", &absent.join(", "))]));
        }
    }
}

/// The key of a `%key%` text, or `None` for plain text.
pub fn text_key(text: &str) -> Option<&str> {
    let key = text.strip_prefix('%')?.strip_suffix('%')?;
    (!key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))).then_some(key)
}

/// `publisher.name`: two parts of lowercase letters, digits and `-`, 64 characters at most.
pub fn valid_plugin_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    id.len() <= 64 && parts.len() == 2 && parts.iter().all(|p| valid_id(p))
}

/// An id inside a plugin (a theme, a command): lowercase letters, digits and `-`, starting with a letter or digit.
pub fn valid_id(id: &str) -> bool {
    id.len() <= 64
        && id.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The same rule as automations: five fields (or `@daily` and friends).
fn valid_cron(expr: &str) -> bool {
    let expr = expr.trim();
    (expr.starts_with('@') || expr.split_whitespace().count() == 5) && croner::Cron::from_str(expr).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &str = r##"
schema = 1
id = "acme.sakura"
name = "Sakura"
version = "1.0.0"
engines = { duolo = ">=0.1.0" }
execution = "data"

[[contributes.themes]]
id = "sakura"
label = "%themes.sakura%"
base = "light"
colors = { bg = "#fff5f7", text = "#3b2a2f", accent = "#e45c8a" }
terminal = { foreground = "#3b2a2f" }
wallpaper = { image = "assets/sakura.webp", blur = 12, opacity = 0.35, behind = ["sidebar", "terminal"] }

[[contributes.sounds]]
event = "done"
file = "assets/ding.ogg"
"##;

    const PROGRAM: &str = r##"
schema = 1
id = "acme.feishu"
name = "Feishu"
version = "0.1.0"
execution = "program"
capabilities = ["task:read", "notify", "hooks:transform", "schedule", "net:open.feishu.cn"]
activation = ["event:status", "command:send-test", "schedule:daily"]

[main]
command = "node"
args = ["dist/main.js"]
windows = { command = "node.exe", args = ["dist/main.js"] }

[[contributes.commands]]
id = "send-test"
title = "Send a test message"

[[contributes.hooks]]
hook = "task.create.before"

[[contributes.schedules]]
id = "daily"
cron = "0 18 * * 1-5"

[[contributes.task_actions]]
id = "open-in-editor"
icon = "code"
title = "Open in editor"
when = "!task.inPlace"
group = "view"
order = 50
action = "command:send-test"

[[contributes.task_menu]]
id = "send-test-menu"
title = "Send a test message"
action = "command:send-test"
"##;

    fn plugin(folder: &str, manifest: &str, files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        for (path, data) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
        root
    }

    fn codes(checked: &Checked) -> Vec<Code> {
        checked.problems.iter().map(|p| p.code).collect()
    }

    fn all_locales(key: &str) -> Vec<(String, Vec<u8>)> {
        duolo_core::i18n::locales()
            .map(|l| (format!("locales/{l}.json"), format!(r#"{{"{key}": "x"}}"#).into_bytes()))
            .collect()
    }

    #[test]
    fn a_good_theme_plugin() {
        let locales = all_locales("themes.sakura");
        let mut files: Vec<(&str, &[u8])> = vec![("assets/sakura.webp", b"img"), ("assets/ding.ogg", b"snd")];
        files.extend(locales.iter().map(|(p, d)| (p.as_str(), d.as_slice())));
        let root = plugin("acme.sakura", THEME, &files);
        let checked = check(&root.path().join("acme.sakura"), true);
        assert_eq!(checked.problems, [], "{:?}", checked.problems);
        assert!(checked.ok());
        let manifest = checked.manifest.unwrap();
        assert_eq!(manifest.contributes.used(), [("themes", Execution::Data), ("sounds", Execution::Data)]);
    }

    #[test]
    fn a_good_program_plugin() {
        let root = plugin("dev-folder", PROGRAM, &[]);
        let checked = check(&root.path().join("dev-folder"), false);
        assert_eq!(checked.problems, []);
    }

    #[test]
    fn missing_files_and_translations() {
        let root = plugin("acme.sakura", THEME, &[("locales/en.json", b"{}"), ("assets/ding.ogg", &[0; 3 << 20])]);
        let checked = check(&root.path().join("acme.sakura"), true);
        let errors: Vec<Code> = checked.problems.iter().filter(|p| p.is_error()).map(|p| p.code).collect();
        assert_eq!(errors, [Code::Asset, Code::AssetSize, Code::Text]);
        let warnings: Vec<&Problem> = checked.problems.iter().filter(|p| !p.is_error()).collect();
        assert_eq!(warnings.len(), 1, "one warning lists every missing language");
        assert_eq!(warnings[0].param("locales").unwrap().split(", ").count(), duolo_core::i18n::locales().count() - 1);
    }

    #[test]
    fn unknown_fields_and_bad_syntax() {
        let root = plugin("x", &THEME.replace("version", "versoin"), &[]);
        let checked = check(&root.path().join("x"), false);
        assert_eq!(codes(&checked), [Code::Syntax]);
        assert!(checked.problems[0].param("detail").unwrap().contains("versoin"));
        assert!(checked.manifest.is_none());
        let root = tempfile::tempdir().unwrap();
        assert_eq!(codes(&check(root.path(), false)), [Code::Unreadable]);
    }

    #[test]
    fn ids_and_folders() {
        let root = plugin("other", &PROGRAM.replace("acme.feishu", "duolo.feishu"), &[]);
        let checked = check(&root.path().join("other"), true);
        assert_eq!(codes(&checked), [Code::IdReserved, Code::IdFolder]);
        for bad in ["feishu", "Acme.feishu", "a.b.c", "acme._x", "-a.b", ""] {
            assert!(!valid_plugin_id(bad), "{bad}");
        }
        assert!(valid_plugin_id("acme-co.feishu-2"));
    }

    #[test]
    fn execution_must_cover_contributions() {
        let manifest = PROGRAM.replace("execution = \"program\"", "execution = \"data\"");
        let root = plugin("x", &manifest, &[]);
        let checked = check(&root.path().join("x"), false);
        assert_eq!(
            codes(&checked),
            [
                Code::Execution,
                Code::Execution,
                Code::Execution,
                Code::Execution,
                Code::Execution,
                Code::MainUnused,
                Code::CapabilityData
            ]
        );
        let root = plugin("x", &THEME.replace("execution = \"data\"", "execution = \"program\""), &[]);
        assert!(codes(&check(&root.path().join("x"), false)).contains(&Code::MainMissing));
    }

    #[test]
    fn validates_local_visual_assets_and_the_widget_target() {
        let manifest = r#"schema = 1
id = "acme.look"
name = "Look"
version = "1.0.0"
execution = "data"
[[contributes.fonts]]
target = "interface"
file = "face.woff2"
[[contributes.icon_themes]]
icons = { settings = "gear.svg" }
[[contributes.styles]]
part = "sidebar"
radius = 4
[[contributes.widgets]]
id = "clock"
label = "Clock"
blocks = [{type = "heading", text = "Time"}]
[[contributes.task_menu]]
id = "show"
title = "Show clock"
action = "widget:clock"
"#;
        let validate = |text: &str| {
            let dir = plugin("acme.look", text, &[("face.woff2", b"font"), ("gear.svg", b"<svg/>")]);
            codes(&check(&dir.path().join("acme.look"), true))
        };
        assert!(validate(manifest).is_empty());
        assert!(validate(&manifest.replace("radius = 4", "radius = 200")).contains(&Code::Value));
        let long = format!("text = \"{}\"", "x".repeat(MAX_BLOCK_CHARS + 1));
        assert!(validate(&manifest.replace("text = \"Time\"", &long)).contains(&Code::Value));
        assert!(validate(&manifest.replace("widget:clock", "widget:unknown")).contains(&Code::Action));
        assert!(validate(&manifest.replace("face.woff2", "../face.woff2")).contains(&Code::Asset));
        assert!(
            validate(&manifest.replace("blocks = [{type = \"heading\", text = \"Time\"}]", "")).contains(&Code::Value)
        );
    }

    #[test]
    fn reserved_points_must_stay_empty() {
        let manifest = format!("{PROGRAM}\n[[contributes.task_badges]]\nid = \"player\"\n");
        let root = plugin("x", &manifest, &[]);
        let checked = check(&root.path().join("x"), false);
        assert_eq!(codes(&checked), [Code::Reserved]);
        assert_eq!(checked.problems[0].param("point"), Some("task_badges"));
    }

    #[test]
    fn panels_reject_native_views_and_unknown_targets_in_external_manifests() {
        let panel = r#"
[[contributes.panels]]
id = "stats"
title = "Stats"
blocks = [{ type = "text", text = "Ready" }]
[[contributes.task_menu]]
id = "open"
title = "Open"
action = "panel:stats"
"#;
        let data = r#"schema = 1
id = "acme.stats"
name = "Stats"
version = "1.0.0"
execution = "data"
"#;
        let manifest = format!("{data}{panel}");
        for (text, expected) in [
            (manifest.clone(), None),
            (manifest.replace("panel:stats", "panel:missing"), Some(Code::Action)),
            (
                manifest.replace("blocks = [{ type = \"text\", text = \"Ready\" }]", "native = \"database\""),
                Some(Code::Reserved),
            ),
            (
                manifest.replace("blocks = [{ type = \"text\", text = \"Ready\" }]", "native = \"terminal\""),
                Some(Code::Reserved),
            ),
        ] {
            let root = plugin("acme.stats", &text, &[]);
            let checked = check(&root.path().join("acme.stats"), false);
            assert_eq!(checked.problems.iter().find(|p| p.is_error()).map(|p| p.code), expected);
        }
    }

    /// Entries go to a known slot; the sidebar and project menu ones open a window the app draws, sidebar buttons
    /// have an icon; ids are unique within the task slots and within each other slot.
    #[test]
    fn entries_go_to_known_slots() {
        let manifest = r#"schema = 1
id = "acme.feedback"
name = "Feedback"
version = "1.0.0"
execution = "data"
[[contributes.panels]]
id = "feedback"
title = "Feedback"
native = "feedback"
[[contributes.panels]]
id = "notes"
title = "Notes"
blocks = [{ type = "text", text = "Ready" }]
[[contributes.entries]]
id = "send"
slot = "sidebar.footer"
icon = "lightbulb"
title = "Feedback"
action = "panel:feedback"
[[contributes.entries]]
id = "send"
slot = "project.menu"
title = "Feedback about this project"
action = "panel:feedback"
"#;
        for (text, expected) in [
            (manifest.to_string(), None),
            (manifest.replacen("panel:feedback", "panel:notes", 1), Some(Code::Action)),
            (manifest.replacen("panel:feedback", "panel:missing", 1), Some(Code::Action)),
            (manifest.replacen("icon = \"lightbulb\"", "icon = \"unicorn\"", 1), Some(Code::Icon)),
            (manifest.replacen("icon = \"lightbulb\"\n", "", 1), Some(Code::Icon)),
            (manifest.replacen("sidebar.footer", "chat.header", 1), Some(Code::Value)),
            (manifest.replacen("sidebar.footer", "sidebar.top", 1), None),
            (
                manifest.replacen("sidebar.footer", "sidebar.top", 1).replacen("icon = \"lightbulb\"\n", "", 1),
                Some(Code::Icon),
            ),
            (manifest.replacen("project.menu", "sidebar.footer", 1), Some(Code::Duplicate)),
            // On a menu item: an icon must exist; `when` and `shortcut` are for task buttons only.
            (
                manifest.replacen("slot = \"project.menu\"", "slot = \"project.menu\"\nicon = \"databse\"", 1),
                Some(Code::Icon),
            ),
            (
                manifest.replacen("slot = \"project.menu\"", "slot = \"project.menu\"\nwhen = \"task.inPlace\"", 1),
                Some(Code::Value),
            ),
        ] {
            let checked = check_builtin(&text);
            assert_eq!(checked.problems.iter().find(|p| p.is_error()).map(|p| p.code), expected, "{text}");
        }
    }

    /// Every slot there is can be used: one added to `slot::ALL` without its check fails here.
    #[test]
    fn every_slot_is_checked() {
        for name in slot::ALL {
            let manifest = format!(
                "schema = 1\nid = \"acme.slots\"\nname = \"Slots\"\nversion = \"1.0.0\"\nexecution = \"data\"\n\
                 [[contributes.panels]]\nid = \"main\"\ntitle = \"Main\"\nnative = \"main\"\n\
                 [[contributes.entries]]\nid = \"open\"\nslot = \"{name}\"\nicon = \"code\"\ntitle = \"Open\"\n\
                 action = \"panel:main\"\n"
            );
            let checked = check_builtin(&manifest);
            assert!(checked.ok(), "{name}: {:?}", checked.problems);
        }
    }

    /// The older points are entries with a fixed slot: checked the same, and listed before the new ones.
    #[test]
    fn older_points_are_entries() {
        let manifest = r#"schema = 1
id = "acme.feedback"
name = "Feedback"
version = "1.0.0"
execution = "data"
[[contributes.panels]]
id = "feedback"
title = "Feedback"
native = "feedback"
[[contributes.project_menu]]
id = "send"
title = "Feedback"
action = "panel:feedback"
[[contributes.task_menu]]
id = "open"
title = "Feedback"
action = "panel:feedback"
[[contributes.entries]]
id = "open"
slot = "task.toolbar"
icon = "lightbulb"
title = "Feedback"
action = "panel:feedback"
"#;
        let checked = check_builtin(manifest);
        // `open` is in both task slots, which share ids; the error names the points it may come from.
        let duplicate = checked.problems.iter().find(|p| p.is_error()).unwrap();
        assert_eq!(duplicate.code, Code::Duplicate);
        assert!(format!("{duplicate:?}").contains("task_actions, task_menu and entries"), "{duplicate:?}");
        let entries = checked.manifest.unwrap().contributes.all_entries();
        let slots: Vec<(&str, &str)> = entries.iter().map(|e| (e.slot.as_str(), e.id.as_str())).collect();
        assert_eq!(slots, [("task.more", "open"), ("project.menu", "send"), ("task.toolbar", "open")]);
    }

    #[test]
    fn native_extensions_cannot_be_installed_or_loaded_for_development() {
        for point in ["usage_sources", "account_policies", "sidebar_items", "task_sources", "naming_providers"] {
            let manifest = format!("{THEME}\n[[contributes.{point}]]\nnative = \"sample\"\n");
            let root = plugin("acme.sakura", &manifest, &[]);
            for installed in [false, true] {
                let result = check(&root.path().join("acme.sakura"), installed);
                assert!(codes(&result).contains(&Code::Reserved));
            }
        }
    }

    #[test]
    fn plugin_shortcuts_leave_the_terminal_and_duolo_alone() {
        for good in ["⌘⇧G", "⌘⌥1", "⇧⌘G", "⌘⌥⇧↵"] {
            assert!(valid_shortcut(good), "{good}");
        }
        // Editing and terminal keys, Duolo's own, and things that aren't shortcuts.
        for bad in ["⌘C", "⌘V", "⌃C", "⌘⌃C", "⌘⇧R", "⌘⌥↓", "⌥↓", "⇧G", "⌘⇧", "⌘⇧GG", "⌘⇧g", "⌘⇧⇧G", "G⌘⇧", ""]
        {
            assert!(!valid_shortcut(bad), "{bad}");
        }
        let manifest = PROGRAM.replace("[[contributes.task_menu]]", "shortcut = \"⌃C\"\n\n[[contributes.task_menu]]");
        assert!(manifest.contains("⌃C"));
        let root = plugin("acme.feishu", &manifest, &[]);
        assert_eq!(codes(&check(&root.path().join("acme.feishu"), true)), [Code::Shortcut]);
    }

    #[test]
    fn plugins_for_a_newer_duolo_say_so() {
        let newer = PROGRAM.replace("schema = 1", "schema = 1\nfuture = true\n[engines]\nduolo = \">=99.0.0\"");
        let root = plugin("acme.feishu", &newer, &[]);
        assert_eq!(codes(&check(&root.path().join("acme.feishu"), true)), [Code::EnginesNewer]);
        let unknown = PROGRAM.replace("\"schedule\"", "\"clipboard:write\"").replace("schema = 1", "schema = 2");
        let root = plugin("acme.feishu", &unknown, &[]);
        assert_eq!(codes(&check(&root.path().join("acme.feishu"), true)), [Code::Schema]);
        let broken = PROGRAM.replace("schema = 1", "schema = 1\nfuture = true");
        let root = plugin("acme.feishu", &broken, &[]);
        assert_eq!(codes(&check(&root.path().join("acme.feishu"), true)), [Code::Syntax], "not newer, just wrong");
    }

    #[test]
    fn development_folders_cannot_take_a_built_in_id() {
        let manifest = THEME.replace("acme.sakura", "duolo.theme-dark");
        let root = plugin("anything", &manifest, &[]);
        assert!(codes(&check(&root.path().join("anything"), false)).contains(&Code::IdReserved));
        assert!(!codes(&check_builtin(&manifest)).contains(&Code::IdReserved));
    }

    #[test]
    fn task_events_need_task_read() {
        let without = PROGRAM.replace("\"task:read\", ", "");
        assert!(without.contains("event:") && !without.contains("task:read"), "{without}");
        let root = plugin("acme.feishu", &without, &[]);
        let checked = check(&root.path().join("acme.feishu"), true);
        assert!(codes(&checked).contains(&Code::CapabilityMissing), "{:?}", checked.problems);
    }

    #[test]
    fn oversized_and_backslashed_files_are_refused() {
        let root = plugin("acme.sakura", THEME, &[]);
        let dir = root.path().join("acme.sakura");
        let text = std::fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), format!("{text}\n# {}\n", "x".repeat(300 * 1024))).unwrap();
        assert_eq!(codes(&check(&dir, true)), [Code::Unreadable]);
    }

    #[test]
    fn rewriting_messages_needs_its_own_capability() {
        assert!(PROGRAM.contains("task.create.before") && PROGRAM.contains("hooks:transform"));
        let prompt = PROGRAM.replace("task.create.before", "agent.prompt.before");
        let root = plugin("acme.feishu", &prompt, &[]);
        let checked = check(&root.path().join("acme.feishu"), true);
        assert_eq!(codes(&checked), [Code::CapabilityMissing]);
        assert!(checked.problems[0].message().contains("hooks:prompt"));
        let granted = prompt.replace("\"hooks:transform\"", "\"hooks:prompt\"");
        let root = plugin("acme.feishu", &granted, &[]);
        assert!(codes(&check(&root.path().join("acme.feishu"), true)).is_empty());
    }

    #[test]
    fn contribution_details() {
        let manifest = PROGRAM
            .replace("\"hooks:transform\", \"schedule\", ", "")
            .replace("task.create.before", "agent.tool.before")
            .replace("0 18 * * 1-5", "every day")
            .replace("icon = \"code\"", "icon = \"rocket-launch\"")
            .replace("!task.inPlace", "task.nope")
            .replace("group = \"view\"", "group = \"layout\"")
            .replace(
                "action = \"command:send-test\"\n\n[[contributes.task_menu]]",
                "action = \"panel:x\"\n\n[[contributes.task_menu]]",
            )
            .replace("\"schedule:daily\"", "\"schedule:weekly\"");
        let root = plugin("x", &manifest, &[]);
        let checked = check(&root.path().join("x"), false);
        assert_eq!(
            codes(&checked),
            [
                Code::CapabilityMissing,
                Code::CapabilityMissing,
                Code::Hook,
                Code::Cron,
                Code::Icon,
                Code::When,
                Code::Group,
                Code::Action,
                Code::Activation
            ]
        );
    }

    #[test]
    fn agent_tools_and_grants() {
        let tools = r#"
[[contributes.agent_tools]]
name = "db_query"
description = "Run one read-only SQL statement."
input_schema = { type = "object", properties = { sql = { type = "string" } }, required = ["sql"] }

[[contributes.grants]]
kind = "connection"
levels = ["read", "write"]
"#;
        let root = plugin("x", &format!("{PROGRAM}{tools}"), &[]);
        assert_eq!(codes(&check(&root.path().join("x"), false)), []);
        let bad = tools
            .replace("db_query", "db query")
            .replace("type = \"object\", properties", "type = \"array\", properties")
            .replace("[\"read\", \"write\"]", "[\"read\", \"read\"]");
        let root = plugin("x", &format!("{PROGRAM}{bad}"), &[]);
        assert_eq!(codes(&check(&root.path().join("x"), false)), [Code::Value, Code::Value, Code::Duplicate]);
        // Tools are answered by a program.
        let root = plugin("x", &format!("{THEME}{tools}"), &[]);
        assert!(codes(&check(&root.path().join("x"), false)).contains(&Code::Execution));
    }

    #[test]
    fn bot_tools_are_checked_and_their_risk_follows_the_capabilities() {
        let tools = r#"
[[contributes.bot_tools]]
name = "post-standup"
title = "Post the standup"
guide = "Posts yesterday's summary to the team channel. Params: {}"
risk = "reversible"
icon = "message-square"
"#;
        let root = plugin("x", &format!("{PROGRAM}{tools}"), &[]);
        let checked = check(&root.path().join("x"), false);
        assert_eq!(codes(&checked), []);
        let tool = &checked.manifest.unwrap().contributes.bot_tools[0];
        assert_eq!(tool.risk_with(&[]), duolo_core::Risk::Reversible);
        assert_eq!(tool.risk_with(&[Capability::TaskCreate]), duolo_core::Risk::Hard);
        assert_eq!(tool.risk_with(&[Capability::Net("slack.com".into())]), duolo_core::Risk::External);
        let bad = tools.replace("post-standup", "Post Standup").replace("message-square", "nope");
        let root = plugin("x", &format!("{PROGRAM}{bad}"), &[]);
        assert_eq!(codes(&check(&root.path().join("x"), false)), [Code::Value, Code::Icon]);
        let root = plugin("x", &format!("{PROGRAM}{}", tools.replace("reversible", "risky")), &[]);
        assert!(check(&root.path().join("x"), false).manifest.is_none());
        let root = plugin("x", &format!("{THEME}{tools}"), &[]);
        assert!(codes(&check(&root.path().join("x"), false)).contains(&Code::Execution));
    }

    #[test]
    fn engines_and_versions() {
        let manifest = PROGRAM.replace("version = \"0.1.0\"", "version = \"1\"\nengines = { duolo = \">=99.0.0\" }");
        let root = plugin("x", &manifest, &[]);
        assert_eq!(codes(&check(&root.path().join("x"), false)), [Code::Version, Code::EnginesNewer]);
        let manifest = PROGRAM.replace("version = \"0.1.0\"", "version = \"0.1.0\"\nengines = { duolo = \"^1.0\" }");
        let root = plugin("x", &manifest, &[]);
        assert_eq!(codes(&check(&root.path().join("x"), false)), [Code::Engines]);
    }

    #[test]
    fn assets_stay_inside_the_folder() {
        let manifest =
            THEME.replace("assets/ding.ogg", "../ding.ogg").replace("assets/sakura.webp", "assets/sakura.txt");
        let root = plugin("x", &manifest, &[("assets/sakura.txt", b"x"), ("../ding.ogg", b"x")]);
        let checked = check(&root.path().join("x"), false);
        let assets: Vec<Code> =
            checked.problems.iter().map(|p| p.code).filter(|c| matches!(c, Code::Asset | Code::AssetType)).collect();
        assert_eq!(assets, [Code::AssetType, Code::Asset]);
        // A backslash is a separator on Windows only: the host refuses to serve it, so the check refuses it too.
        let manifest = THEME.replace("assets/ding.ogg", "assets\\\\ding.ogg");
        // On unix that is a file name like any other, so the file exists and only the rule can refuse it.
        let files: &[(&str, &[u8])] = &[("assets/sakura.webp", b"x"), ("assets\\ding.ogg", b"x")];
        let root = plugin("y", &manifest, files);
        let assets = |checked: Checked| checked.problems.iter().filter(|p| p.code == Code::Asset).count();
        assert_eq!(assets(check(&root.path().join("y"), false)), 1);
        let root = plugin("y", THEME, &[("assets/sakura.webp", b"x"), ("assets/ding.ogg", b"x")]);
        assert_eq!(assets(check(&root.path().join("y"), false)), 0);
    }

    #[test]
    fn built_in_plugins_are_checked_without_a_folder() {
        let wallpaper = THEME.lines().find(|l| l.starts_with("wallpaper")).unwrap();
        let manifest = THEME.replace("acme.sakura", "duolo.sakura").replace(wallpaper, "");
        let checked = check_builtin(&manifest);
        // The reserved prefix is fine and %key% texts are not looked up, but a built-in cannot ship files.
        assert_eq!(codes(&checked), [Code::Asset]);
        assert_eq!(checked.problems[0].param("path"), Some("assets/ding.ogg"));
    }

    #[test]
    fn manifests_round_trip() {
        let manifest: Manifest = toml::from_str(PROGRAM).unwrap();
        let again: Manifest = toml::from_str(&toml::to_string(&manifest).unwrap()).unwrap();
        assert_eq!(manifest, again);
        assert_eq!(text_key("%a.b%"), Some("a.b"));
        assert_eq!(text_key("50%"), None);
    }
}
