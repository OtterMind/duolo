//! What the active plugins put in Duolo's interface (`entries`, docs/builtin-plugins.md), in the shape the desktop
//! app draws it: task toolbar buttons and "More" menu items (docs/plugin-p0.md, "Task toolbar"), and the entries
//! of every other slot. The manifest check has already validated slots, icons, groups, `when` expressions and
//! local targets. This resolves localized titles, icons and panel content.

use duolo_plugin_api::manifest::{slot, ActionSpec, EntrySpec, PanelBlock};
use serde::Serialize;

use crate::registry::{Origin, Plugin, Registry};

/// What toolbar ids of plugin entries start with: `plugin:<plugin id>:<action id>`. Settings keep these ids, so
/// the format never changes.
pub const ID_PREFIX: &str = "plugin:";

/// The largest SVG icon sent to the UI; `check` already limits icon files, this only guards against a file that
/// changed after the check.
const MAX_SVG: u64 = 64 * 1024;

/// React renders these localized blocks as text in the task panel slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PanelInfo {
    pub id: String,
    pub title: String,
    pub blocks: Vec<PanelBlock>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native: Option<String>,
}

/// One plugin button or menu item. Mirrors `TaskAction` in `app/src/lib/api.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskActionInfo {
    /// `plugin:<plugin id>:<action id>`: the toolbar entry id, kept in `Settings.task_toolbar`.
    pub id: String,
    pub plugin: String,
    /// The plugin's name, for the customize menu.
    pub plugin_name: String,
    /// The action id inside the plugin, as `taskActions/setState` names it.
    pub action: String,
    /// The plugin command a click runs.
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panel: Option<PanelInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub widget: Option<String>,
    /// Tooltip of the button, text of the menu item; in the current language.
    pub title: String,
    /// A name from `duolo_plugin_api::manifest::ICONS`.
    pub icon: Option<String>,
    /// The content of a monochrome SVG icon from the plugin folder, used as a mask.
    pub icon_svg: Option<String>,
    pub when: Option<String>,
    pub shortcut: Option<String>,
    /// `agent`, `git` or `view`.
    pub group: String,
    pub order: i32,
    /// An item of the "More" menu (`task_menu`) rather than a toolbar button (`task_actions`).
    pub menu: bool,
}

fn panel_info(plugin: &Plugin, id: &str) -> Option<PanelInfo> {
    let p = plugin.manifest.as_ref()?.contributes.panels.iter().find(|p| p.id == id)?;
    Some(PanelInfo {
        id: p.id.clone(),
        title: plugin.text(&p.title),
        native: p.native.clone(),
        blocks: p.blocks.iter().map(|b| b.localized(plugin.text(b.text()))).collect(),
    })
}

/// Which plugin draws one of the views compiled into the desktop app (`terminal`, `changes`, `review`,
/// `database`): the app shows a view only while a plugin offering it is on, and calls it as that plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ViewInfo {
    pub view: String,
    pub plugin: String,
}

/// The native views of the active built-in plugins (only built-in plugins may have them).
pub fn views(registry: &Registry) -> Vec<ViewInfo> {
    let builtin = registry.active().filter(|p| p.origin == Origin::Builtin);
    builtin
        .flat_map(|p| {
            let panels = p.manifest.as_ref().map(|m| m.contributes.panels.clone()).unwrap_or_default();
            panels.into_iter().filter_map(move |panel| Some(ViewInfo { view: panel.native?, plugin: p.id() }))
        })
        .collect()
}

/// A contribution implemented by code compiled into Duolo (`native = "…"` in a manifest's `task_sources` or
/// `naming_providers`), and the built-in plugin offering it now: the app offers the feature only while it is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NativeInfo {
    pub point: String,
    pub native: String,
    pub plugin: String,
}

/// The native contributions of the active built-in plugins.
pub fn natives(registry: &Registry) -> Vec<NativeInfo> {
    let builtin = registry.active().filter(|p| p.origin == Origin::Builtin);
    builtin
        .flat_map(|p| {
            let c = p.manifest.as_ref().map(|m| m.contributes.clone()).unwrap_or_default();
            let points = [("task_sources", c.task_sources), ("naming_providers", c.naming_providers)];
            let plugin = p.id();
            points.into_iter().flat_map(move |(point, specs)| {
                let plugin = plugin.clone();
                specs.into_iter().map(move |spec| NativeInfo {
                    point: point.into(),
                    native: spec.native,
                    plugin: plugin.clone(),
                })
            })
        })
        .collect()
}

/// An entry outside the task toolbar and its "More" menu: a project menu item, a sidebar button, and those of
/// slots added later. Mirrors `PluginEntry` in `app/src/lib/api.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryInfo {
    /// `<plugin id>:<slot>:<entry id>`: an entry id is unique within its slot only.
    pub id: String,
    pub plugin: String,
    /// One of `duolo_plugin_api::manifest::slot`.
    pub slot: String,
    /// The tooltip or menu text, in the current language.
    pub title: String,
    /// A name from `duolo_plugin_api::manifest::ICONS`.
    pub icon: Option<String>,
    /// The content of a monochrome SVG icon from the plugin folder, used as a mask.
    pub icon_svg: Option<String>,
    /// The window it opens.
    pub panel: PanelInfo,
}

/// The entries of the active plugins outside the task slots, by `order`; those alike by plugin id, each plugin's in
/// manifest order.
pub fn entries(registry: &Registry) -> Vec<EntryInfo> {
    let mut plugins: Vec<&Plugin> = registry.active().collect();
    plugins.sort_by_key(|p| p.id());
    let mut out = Vec::new();
    for plugin in plugins {
        let Some(manifest) = &plugin.manifest else { continue };
        for spec in manifest.contributes.all_entries() {
            if spec.on_task() {
                continue;
            }
            let Some(panel) = spec.action.strip_prefix("panel:").and_then(|id| panel_info(plugin, id)) else {
                continue;
            };
            let (icon, icon_svg) = icon(plugin, &spec.icon);
            let info = EntryInfo {
                id: format!("{}:{}:{}", plugin.id(), spec.slot, spec.id),
                plugin: plugin.id(),
                slot: spec.slot,
                title: plugin.text(&spec.title),
                icon,
                icon_svg,
                panel,
            };
            out.push((spec.order, info));
        }
    }
    // A stable sort: ties keep the order above.
    out.sort_by_key(|(order, _)| *order);
    out.into_iter().map(|(_, info)| info).collect()
}

/// Buttons and menu items of the active plugins, by plugin id, each plugin's in manifest order.
pub fn task_actions(registry: &Registry) -> Vec<TaskActionInfo> {
    let mut plugins: Vec<&Plugin> = registry.active().collect();
    plugins.sort_by_key(|p| p.id());
    let mut out = Vec::new();
    for plugin in plugins {
        let Some(manifest) = &plugin.manifest else { continue };
        let specs = manifest.contributes.all_entries().into_iter().filter(EntrySpec::on_task);
        out.extend(specs.filter_map(|e| entry(plugin, &manifest.name, &e.action_spec(), e.slot == slot::TASK_MORE)));
    }
    out
}

fn entry(plugin: &Plugin, name: &str, spec: &ActionSpec, menu: bool) -> Option<TaskActionInfo> {
    let (command, panel) = match spec.action.split_once(':')? {
        ("command", command) => (command.to_owned(), None),
        ("widget", _) => (String::new(), None),
        ("panel", id) => (String::new(), Some(panel_info(plugin, id)?)),
        _ => return None,
    };
    let id = plugin.id();
    let (icon, icon_svg) = icon(plugin, &spec.icon);
    // The database button predates plugins. Its existing preference key stays valid.
    let legacy = plugin.origin == Origin::Builtin
        && !menu
        && spec.id == "database"
        && panel.as_ref().and_then(|p| p.native.as_deref()) == Some("database");
    Some(TaskActionInfo {
        id: if legacy { spec.id.clone() } else { format!("{ID_PREFIX}{id}:{}", spec.id) },
        plugin_name: plugin.text(name),
        widget: spec.action.strip_prefix("widget:").map(|w| format!("{id}:{w}")),
        plugin: id,
        action: spec.id.clone(),
        command,
        panel,
        title: plugin.text(&spec.title),
        icon,
        icon_svg,
        shortcut: spec.shortcut.clone(),
        when: spec.when.clone().filter(|w| !w.trim().is_empty()),
        group: spec.group.clone(),
        order: spec.order,
        menu,
    })
}

/// An icon's name, or the content of the plugin's `.svg` it names.
fn icon(plugin: &Plugin, icon: &Option<String>) -> (Option<String>, Option<String>) {
    match icon {
        Some(file) if file.ends_with(".svg") => (None, plugin.dir.as_deref().and_then(|dir| read_svg(&dir.join(file)))),
        other => (other.clone(), None),
    }
}

fn read_svg(path: &std::path::Path) -> Option<String> {
    let size = std::fs::metadata(path).ok()?.len();
    if size > MAX_SVG {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use duolo_plugin_api::MANIFEST_FILE;

    use super::*;
    use crate::state::{PluginState, StateEntry};

    const EDITOR: &str = r##"
schema = 1
id = "acme.editor"
name = "Editor"
version = "0.1.0"
execution = "program"

[main]
command = "node"

[[contributes.commands]]
id = "open"
title = "Open"

[[contributes.task_actions]]
id = "open-in-editor"
icon = "code"
title = "%open%"
when = "!task.inPlace"
group = "git"
order = 5
action = "command:open"

[[contributes.task_actions]]
id = "custom"
icon = "assets/icon.svg"
title = "Custom"
action = "command:open"

[[contributes.task_menu]]
id = "open-menu"
title = "Open from the menu"
action = "command:open"
"##;

    fn install(dir: &Path, folder: &str, manifest: &str) -> PathBuf {
        let path = dir.join(folder);
        std::fs::create_dir_all(path.join("assets")).unwrap();
        std::fs::create_dir_all(path.join("locales")).unwrap();
        std::fs::write(path.join(MANIFEST_FILE), manifest).unwrap();
        std::fs::write(path.join("assets/icon.svg"), "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        std::fs::write(path.join("locales/en.json"), r#"{"open": "Open in editor"}"#).unwrap();
        path
    }

    fn dev(dir: &Path) -> PluginState {
        PluginState { dev: vec![dir.to_path_buf()], ..Default::default() }
    }

    #[test]
    fn buttons_and_menu_items_of_active_plugins() {
        let root = tempfile::tempdir().unwrap();
        let dir = install(root.path(), "editor-src", EDITOR);
        let registry = Registry::load_from(&root.path().join("none"), dev(&dir), &crate::registry::test_builtins());
        let actions = task_actions(&registry);
        let ids: Vec<(&str, bool)> =
            actions.iter().filter(|a| a.plugin == "acme.editor").map(|a| (a.id.as_str(), a.menu)).collect();
        assert_eq!(
            ids,
            [
                ("plugin:acme.editor:open-in-editor", false),
                ("plugin:acme.editor:custom", false),
                ("plugin:acme.editor:open-menu", true)
            ]
        );
        let open = &actions[0];
        // Whatever the current language is, the plugin only has English texts.
        assert_eq!((open.title.as_str(), open.plugin_name.as_str()), ("Open in editor", "Editor"));
        assert_eq!(
            (open.plugin.as_str(), open.action.as_str(), open.command.as_str()),
            ("acme.editor", "open-in-editor", "open")
        );
        assert_eq!((open.icon.as_deref(), open.icon_svg.as_deref()), (Some("code"), None));
        assert_eq!((open.when.as_deref(), open.group.as_str(), open.order), (Some("!task.inPlace"), "git", 5));
        let custom = &actions[1];
        assert_eq!(custom.icon, None);
        assert!(custom.icon_svg.as_deref().is_some_and(|svg| svg.starts_with("<svg")));
        assert_eq!((custom.when.as_deref(), custom.group.as_str(), custom.order), (None, "view", 100));
    }

    #[test]
    fn a_data_plugin_can_open_its_own_localized_panel() {
        let root = tempfile::tempdir().unwrap();
        let manifest = r#"
schema = 1
id = "acme.panel"
name = "Status"
version = "1.0.0"
execution = "data"
[[contributes.panels]]
id = "status"
title = "%open%"
blocks = [{ type = "text", text = "%open%" }, { type = "code", text = "<b>literal</b>" }]
[[contributes.task_actions]]
id = "show"
title = "Status"
icon = "activity"
action = "panel:status"
"#;
        let dir = install(root.path(), "panel", manifest);
        let registry = Registry::load_from(&root.path().join("none"), dev(&dir), &crate::registry::test_builtins());
        let actions = task_actions(&registry);
        let action = actions.iter().find(|a| a.plugin == "acme.panel").unwrap();
        assert!(action.command.is_empty());
        let panel = action.panel.as_ref().unwrap();
        assert_eq!(panel.id, "status");
        assert_eq!(panel.title, "Open in editor");
        assert_eq!(
            panel.blocks,
            [PanelBlock::Text("Open in editor".into()), PanelBlock::Code("<b>literal</b>".into())]
        );
    }

    #[test]
    fn plugins_that_are_off_or_broken_have_no_buttons() {
        let contains_editor = |registry: Registry| task_actions(&registry).iter().any(|a| a.plugin == "acme.editor");
        let root = tempfile::tempdir().unwrap();
        let dir = install(root.path(), "editor-src", EDITOR);
        let mut state = dev(&dir);
        state.plugins.insert("acme.editor".into(), StateEntry { enabled: Some(false), ..Default::default() });
        assert!(!contains_editor(Registry::load_from(
            &root.path().join("none"),
            state,
            &crate::registry::test_builtins()
        )));

        // A broken `when` makes the whole plugin invalid, so none of its buttons show.
        let broken = install(root.path(), "broken-src", &EDITOR.replace("!task.inPlace", "task.inPlace &&"));
        assert!(!contains_editor(Registry::load_from(
            &root.path().join("none"),
            dev(&broken),
            &crate::registry::test_builtins()
        )));

        // Installed but never agreed to: off.
        let installed = root.path().join("installed");
        install(&installed, "acme.editor", EDITOR);
        assert!(!contains_editor(Registry::load_from(
            &installed,
            PluginState::default(),
            &crate::registry::test_builtins()
        )));
    }

    #[test]
    fn native_contributions_follow_their_plugins() {
        let none = tempfile::tempdir().unwrap();
        let has = |registry: &Registry, native: &str| natives(registry).iter().any(|n| n.native == native);
        let registry = Registry::load_from(none.path(), PluginState::default(), &crate::registry::test_builtins());
        assert!(has(&registry, "github_issues") && has(&registry, "branch_names"));
        let mut off = PluginState::default();
        off.plugins.insert("duolo.naming".into(), StateEntry { enabled: Some(false), ..Default::default() });
        let registry = Registry::load_from(none.path(), off, &crate::registry::test_builtins());
        assert!(has(&registry, "github_issues") && !has(&registry, "branch_names"));
    }

    /// The app draws a view only while the built-in plugin offering it is on, and opens windows from the
    /// entries in the sidebar: the database's in the project menu, feedback's at the bottom.
    #[test]
    fn views_and_entries_follow_their_plugins() {
        let none = tempfile::tempdir().unwrap();
        let registry = Registry::load_from(none.path(), PluginState::default(), &crate::registry::test_builtins());
        let drawn: Vec<(String, String)> = views(&registry).into_iter().map(|v| (v.view, v.plugin)).collect();
        assert!(drawn.contains(&("database".to_string(), "duolo.database".to_string())));
        assert!(drawn.contains(&("feedback".to_string(), "duolo.feedback".to_string())));
        let items = entries(&registry);
        let database = items.iter().find(|e| e.id == "duolo.database:project.menu:database").unwrap();
        assert_eq!((database.slot.as_str(), database.panel.native.as_deref()), ("project.menu", Some("database")));
        let feedback = items.iter().find(|e| e.id == "duolo.feedback:sidebar.footer:feedback").unwrap();
        assert_eq!(
            (feedback.slot.as_str(), feedback.icon.as_deref(), feedback.panel.native.as_deref()),
            ("sidebar.footer", Some("lightbulb"), Some("feedback"))
        );
        assert!(task_actions(&registry).iter().all(|a| a.plugin != "duolo.feedback"));

        let mut off = PluginState::default();
        for id in ["duolo.database", "duolo.feedback"] {
            off.plugins.insert(id.into(), StateEntry { enabled: Some(false), ..Default::default() });
        }
        let registry = Registry::load_from(none.path(), off, &crate::registry::test_builtins());
        assert!(!views(&registry).iter().any(|v| v.view == "database" || v.view == "feedback"));
        assert!(entries(&registry).is_empty());
    }

    #[test]
    fn entries_go_by_their_order() {
        // Project menu items open a built-in plugin's native panel.
        const ZZ: &str = r##"
schema = 1
id = "duolo.zz"
name = "Last by id"
version = "1.0.0"
execution = "data"
[[contributes.panels]]
id = "zz"
title = "Zz"
native = "zz"
[[contributes.entries]]
id = "late"
slot = "project.menu"
title = "Late"
order = 200
action = "panel:zz"
[[contributes.entries]]
id = "early"
slot = "project.menu"
title = "Early"
order = 10
action = "panel:zz"
"##;
        let none = tempfile::tempdir().unwrap();
        let builtins = crate::registry::Builtins::new(duolo_builtins::manifests().into_iter().chain([ZZ]));
        let registry = Registry::load_from(none.path(), PluginState::default(), &builtins);
        let ids: Vec<String> =
            entries(&registry).into_iter().filter(|e| e.slot == "project.menu").map(|e| e.id).collect();
        assert_eq!(
            ids,
            ["duolo.zz:project.menu:early", "duolo.database:project.menu:database", "duolo.zz:project.menu:late"]
        );
    }

    #[test]
    fn the_ui_gets_camel_case_fields() {
        let root = tempfile::tempdir().unwrap();
        let dir = install(root.path(), "editor-src", EDITOR);
        let actions =
            task_actions(&Registry::load_from(&root.path().join("none"), dev(&dir), &crate::registry::test_builtins()));
        let json = serde_json::to_value(&actions[0]).unwrap();
        let mut keys: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "action",
                "command",
                "group",
                "icon",
                "iconSvg",
                "id",
                "menu",
                "order",
                "plugin",
                "pluginName",
                "shortcut",
                "title",
                "when"
            ]
        );
    }

    #[test]
    fn bundled_panels_preserve_toolbar_preferences_and_hide_when_disabled() {
        let root = tempfile::tempdir().unwrap();
        let actions =
            task_actions(&Registry::load_from(root.path(), PluginState::default(), &crate::registry::test_builtins()));
        assert_eq!(actions.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["database"]);
        assert!(actions.iter().all(|a| a.panel.as_ref().is_some_and(|p| p.native.is_some())));
        let mut state = PluginState::default();
        state.plugins.insert("duolo.database".into(), StateEntry { enabled: Some(false), ..Default::default() });
        assert!(task_actions(&Registry::load_from(root.path(), state, &crate::registry::test_builtins())).is_empty());
    }
}
