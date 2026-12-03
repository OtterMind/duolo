//! Localized widgets exposed by active plugins.

use duolo_plugin_api::manifest::{PanelBlock, WidgetNative, WidgetPlacement};
use serde::Serialize;

use crate::Registry;

#[derive(Debug, Clone, Serialize)]
pub struct WidgetInfo {
    pub id: String,
    pub label: String,
    pub placement: WidgetPlacement,
    pub native: Option<WidgetNative>,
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
                    native: w.native,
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
    fn bundled_widgets_appear_only_after_the_user_enables_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = PluginState::default();
        assert!(widgets(&Registry::load_from(dir.path(), state.clone())).is_empty());
        state.plugins.insert("duolo.monitor".into(), StateEntry { enabled: Some(true), ..Default::default() });
        state.plugins.insert("duolo.music".into(), StateEntry { enabled: Some(false), ..Default::default() });
        let items = widgets(&Registry::load_from(dir.path(), state));
        assert!(items.iter().any(|w| w.id == "duolo.monitor:monitor"));
        assert!(!items.iter().any(|w| w.id == "duolo.music:music"));
    }
}
