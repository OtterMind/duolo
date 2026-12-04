//! Localized widgets exposed by active plugins.

use duolo_plugin_api::manifest::{PanelBlock, WidgetPlacement};
use serde::Serialize;

use crate::Registry;

#[derive(Debug, Clone, Serialize)]
pub struct WidgetInfo {
    pub id: String,
    pub label: String,
    pub placement: WidgetPlacement,
    pub blocks: Vec<PanelBlock>,
}

pub fn widgets(registry: &Registry) -> Vec<WidgetInfo> {
    registry
        .active()
        .flat_map(|plugin| {
            plugin.manifest.iter().flat_map(move |m| {
                m.contributes.widgets.iter().map(move |w| WidgetInfo {
                    id: format!("{}:{}", m.id, w.id),
                    label: plugin.text(&w.label),
                    placement: w.placement,
                    blocks: w.blocks.iter().map(|b| b.localized(plugin.text(b.text()))).collect(),
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PluginState, StateEntry};

    #[test]
    fn widgets_of_enabled_plugins_only() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("acme.clock");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(duolo_plugin_api::MANIFEST_FILE),
            "schema = 1\nid = \"acme.clock\"\nname = \"Clock\"\nversion = \"1.0.0\"\nexecution = \"data\"\n\
             [[contributes.widgets]]\nid = \"clock\"\nlabel = \"Clock\"\nblocks = [{type = \"heading\", text = \"Time\"}]\n",
        )
        .unwrap();
        let mut state = PluginState::default();
        let items = widgets(&Registry::load_from(dir.path(), state.clone(), &crate::registry::test_builtins()));
        assert_eq!(items.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["acme.clock:clock"]);
        state.plugins.insert("acme.clock".into(), StateEntry { enabled: Some(false), ..Default::default() });
        assert!(widgets(&Registry::load_from(dir.path(), state, &crate::registry::test_builtins())).is_empty());
    }
}
