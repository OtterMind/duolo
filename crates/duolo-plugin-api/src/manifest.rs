//! The manifest `duolo-plugin.toml` and the checks behind `duolo plugin check`.
//!
//! The format is strict on purpose: unknown fields are errors, so a typo is caught instead of silently
//! ignored. Contribution points that exist in the design but not in this version (`widgets`, `panels`, …)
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
        usage_sources: NativeAccountSpec => Data,
        account_policies: NativeAccountSpec => Data,
        sidebar_items: NativeAccountSpec => Data,
        themes: ThemeSpec => Data,
        terminal_themes: TerminalThemeSpec => Data,
        sounds: SoundSpec => Data,
        commands: CommandSpec => Program,
        hooks: HookSpec => Program,
        schedules: ScheduleSpec => Program,
        task_actions: ActionSpec => Program,
        task_menu: ActionSpec => Program,
    }
    reserved {
        widgets, panels, wallpapers, task_sources, notifiers, mcp_servers, skills, agents,
        prompts, reviewers, bot_tools, keybindings, icon_themes, fonts, styles, settings, connections,
        mobile_cards, task_badges,
    }
}

/// A compiled account extension. The native implementation stays inside the host process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeAccountSpec {
    pub native: String,
}

/// A theme: the color table plus, optionally, terminal colors and a wallpaper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSpec {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub base: Base,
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
    /// `command:<id>` in this version; `panel:<id>` and `widget:<id>` come with panels and widgets.
    pub action: String,
    #[serde(default)]
    pub shortcut: Option<String>,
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
    "link",
    "list-checks",
    "message-square",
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
    "wrench",
    "x",
    "zap",
];

/// Event types a plugin can subscribe to: the `type` of [`crate::EventKind`].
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
    "reviewer_changed",
    "review_started",
    "review_finished",
    "diff",
];

/// Kinds of files a plugin may ship, by extension, and how large each may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asset {
    Image,
    Video,
    Sound,
    Icon,
}

impl Asset {
    fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Image => &["webp", "png", "jpg", "jpeg", "gif", "avif"],
            Self::Video => &["mp4", "webm"],
            Self::Sound => &["ogg", "mp3", "wav", "m4a"],
            Self::Icon => &["svg"],
        }
    }

    fn limit(self) -> u64 {
        match self {
            Self::Image => 10 << 20,
            Self::Video => 30 << 20,
            Self::Sound => 2 << 20,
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
    let text = match std::fs::read_to_string(&path) {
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

fn check_text(text: &str, dir: Option<&Path>, installed: bool) -> Checked {
    let manifest = match toml::from_str::<Manifest>(text) {
        Ok(manifest) => manifest,
        Err(err) => {
            let detail = err.to_string().trim().to_string();
            return Checked { manifest: None, problems: vec![Problem::error(Code::Syntax, &[("detail", &detail)])] };
        }
    };
    let mut problems = Vec::new();
    Validator { dir, manifest: &manifest, problems: &mut problems }.run(installed);
    Checked { manifest: Some(manifest), problems }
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
        } else if m.id.starts_with(RESERVED_PREFIX) && installed {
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
            Some(v) if duolo_core::text::is_older(crate::DUOLO_VERSION, v) => {
                self.error(Code::EnginesNewer, &[("range", range), ("current", &crate::DUOLO_VERSION)])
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
            if self.dir.is_some() && matches!(point, "usage_sources" | "account_policies" | "sidebar_items") {
                self.error(Code::Reserved, &[("point", &point)]);
            }
            if needed > m.execution {
                self.error(
                    Code::Execution,
                    &[("point", &point), ("needed", &needed.name()), ("declared", &m.execution.name())],
                );
            }
        }
        match (m.execution, &m.main) {
            (Execution::Program, None) => self.error(Code::MainMissing, &[]),
            (Execution::Data | Execution::Web, Some(_)) => {
                self.error(Code::MainUnused, &[("execution", &m.execution.name())])
            }
            _ => {}
        }
        if m.execution == Execution::Data && !m.capabilities.is_empty() {
            self.error(Code::CapabilityData, &[]);
        }
        let c = &m.contributes;
        let needs: [(bool, &str, Capability); 2] = [
            (!c.hooks.is_empty(), "hooks", Capability::HooksTransform),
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
        self.unique("themes", c.themes.iter().map(|t| &t.id));
        self.unique("terminal_themes", c.terminal_themes.iter().map(|t| &t.id));
        self.unique("commands", c.commands.iter().map(|t| &t.id));
        self.unique("schedules", c.schedules.iter().map(|t| &t.id));
        self.unique("task_actions", c.task_actions.iter().chain(&c.task_menu).map(|t| &t.id));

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
        for (spec, menu) in c.task_actions.iter().map(|a| (a, false)).chain(c.task_menu.iter().map(|a| (a, true))) {
            self.action(spec, menu, &commands);
        }
        let schedules: BTreeSet<&str> = c.schedules.iter().map(|s| s.id.as_str()).collect();
        for entry in &m.activation {
            let known = match entry.split_once(':') {
                Some(("event", e)) => EVENTS.contains(&e),
                Some(("command", id)) => commands.contains(id),
                Some(("schedule", id)) => schedules.contains(id),
                Some(("hook", name)) => hook::ALL.contains(&name),
                _ => false,
            };
            if !known {
                self.error(Code::Activation, &[("value", entry)]);
            }
        }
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
        match &spec.icon {
            Some(icon) if icon.ends_with(".svg") => self.asset(icon, Asset::Icon),
            Some(icon) if !ICONS.contains(&icon.as_str()) => {
                self.error(Code::Icon, &[("id", &spec.id), ("icon", icon)])
            }
            None if !menu => self.error(Code::Icon, &[("id", &spec.id), ("icon", &"")]),
            _ => {}
        }
        if let Some(when) = &spec.when {
            if let Err(err) = When::parse(when) {
                self.error(Code::When, &[("id", &spec.id), ("detail", &err)]);
            }
        }
        if !GROUPS.contains(&spec.group.as_str()) {
            self.error(Code::Group, &[("id", &spec.id), ("group", &spec.group)]);
        }
        let target = spec.action.strip_prefix("command:");
        if !target.is_some_and(|id| commands.contains(id)) {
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
        let inside = !file.is_empty() && relative.components().all(|c| matches!(c, Component::Normal(_)));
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
        let texts = m
            .description
            .iter()
            .chain(c.themes.iter().map(|t| &t.label))
            .chain(c.terminal_themes.iter().map(|t| &t.label))
            .chain(c.commands.iter().map(|t| &t.title))
            .chain(c.task_actions.iter().chain(&c.task_menu).map(|t| &t.title));
        let keys: BTreeSet<&str> = texts.filter_map(|t| text_key(t)).collect();
        let Some(dir) = self.dir.filter(|_| !keys.is_empty()) else { return };
        let read = |locale: &str| -> Option<Result<BTreeMap<String, serde_json::Value>, String>> {
            let path = dir.join("locales").join(format!("{locale}.json"));
            let text = std::fs::read_to_string(&path).ok()?;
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
    fn reserved_points_must_stay_empty() {
        let manifest = format!("{PROGRAM}\n[[contributes.widgets]]\nid = \"player\"\n");
        let root = plugin("x", &manifest, &[]);
        let checked = check(&root.path().join("x"), false);
        assert_eq!(codes(&checked), [Code::Reserved]);
        assert_eq!(checked.problems[0].param("point"), Some("widgets"));
    }

    #[test]
    fn native_account_extensions_cannot_be_installed_or_loaded_for_development() {
        for point in ["usage_sources", "account_policies", "sidebar_items"] {
            let manifest = format!("{THEME}\n[[contributes.{point}]]\nnative = \"sample\"\n");
            let root = plugin("acme.sakura", &manifest, &[]);
            for installed in [false, true] {
                let result = check(&root.path().join("acme.sakura"), installed);
                assert!(codes(&result).contains(&Code::Reserved));
            }
        }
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
