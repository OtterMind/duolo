//! Toolbar buttons and "More" menu items of the active plugins (docs/plugin-p0.md, "Task toolbar"), in the
//! shape the desktop app draws them. The manifest check has already validated icons, groups, `when`
//! expressions and that every action names one of the plugin's commands; this only resolves texts and icons.

use duolo_plugin_api::manifest::ActionSpec;
use serde::Serialize;

use crate::registry::{Plugin, Registry};

/// What toolbar ids of plugin entries start with: `plugin:<plugin id>:<action id>`. Settings keep these ids, so
/// the format never changes.
pub const ID_PREFIX: &str = "plugin:";

/// The largest SVG icon sent to the UI; `check` already limits icon files, this only guards against a file that
/// changed after the check.
const MAX_SVG: u64 = 64 * 1024;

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
    /// Tooltip of the button, text of the menu item; in the current language.
    pub title: String,
    /// A name from `duolo_plugin_api::manifest::ICONS`.
    pub icon: Option<String>,
    /// The content of a monochrome SVG icon from the plugin folder, used as a mask.
    pub icon_svg: Option<String>,
    pub when: Option<String>,
    /// `agent`, `git` or `view`.
    pub group: String,
    pub order: i32,
    /// An item of the "More" menu (`task_menu`) rather than a toolbar button (`task_actions`).
    pub menu: bool,
}

/// Buttons and menu items of the active plugins, by plugin id, each plugin's in manifest order.
pub fn task_actions(registry: &Registry) -> Vec<TaskActionInfo> {
    let mut plugins: Vec<&Plugin> = registry.active().collect();
    plugins.sort_by_key(|p| p.id());
    let mut out = Vec::new();
    for plugin in plugins {
        let Some(manifest) = &plugin.manifest else { continue };
        let c = &manifest.contributes;
        let specs = c.task_actions.iter().map(|a| (a, false)).chain(c.task_menu.iter().map(|a| (a, true)));
        out.extend(specs.filter_map(|(spec, menu)| entry(plugin, &manifest.name, spec, menu)));
    }
    out
}

fn entry(plugin: &Plugin, name: &str, spec: &ActionSpec, menu: bool) -> Option<TaskActionInfo> {
    let command = spec.action.strip_prefix("command:")?.to_string();
    let id = plugin.id();
    let (icon, icon_svg) = match &spec.icon {
        Some(file) if file.ends_with(".svg") => (None, plugin.dir.as_deref().and_then(|dir| read_svg(&dir.join(file)))),
        other => (other.clone(), None),
    };
    Some(TaskActionInfo {
        id: format!("{ID_PREFIX}{id}:{}", spec.id),
        plugin_name: plugin.text(name),
        plugin: id,
        action: spec.id.clone(),
        command,
        title: plugin.text(&spec.title),
        icon,
        icon_svg,
        when: spec.when.clone().filter(|w| !w.trim().is_empty()),
        group: spec.group.clone(),
        order: spec.order,
        menu,
    })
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
        let registry = Registry::load_from(&root.path().join("none"), dev(&dir));
        let actions = task_actions(&registry);
        let ids: Vec<(&str, bool)> = actions.iter().map(|a| (a.id.as_str(), a.menu)).collect();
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
    fn plugins_that_are_off_or_broken_have_no_buttons() {
        let root = tempfile::tempdir().unwrap();
        let dir = install(root.path(), "editor-src", EDITOR);
        let mut state = dev(&dir);
        state.plugins.insert("acme.editor".into(), StateEntry { enabled: Some(false), ..Default::default() });
        assert!(task_actions(&Registry::load_from(&root.path().join("none"), state)).is_empty());

        // A broken `when` makes the whole plugin invalid, so none of its buttons show.
        let broken = install(root.path(), "broken-src", &EDITOR.replace("!task.inPlace", "task.inPlace &&"));
        assert!(task_actions(&Registry::load_from(&root.path().join("none"), dev(&broken))).is_empty());

        // Installed but never agreed to: off.
        let installed = root.path().join("installed");
        install(&installed, "acme.editor", EDITOR);
        assert!(task_actions(&Registry::load_from(&installed, PluginState::default())).is_empty());
    }

    #[test]
    fn the_ui_gets_camel_case_fields() {
        let root = tempfile::tempdir().unwrap();
        let dir = install(root.path(), "editor-src", EDITOR);
        let actions = task_actions(&Registry::load_from(&root.path().join("none"), dev(&dir)));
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
                "title",
                "when"
            ]
        );
    }

    #[test]
    fn built_in_plugins_have_no_buttons_yet() {
        let root = tempfile::tempdir().unwrap();
        assert!(task_actions(&Registry::load_from(root.path(), PluginState::default())).is_empty());
    }
}
