//! The code of Duolo's built-in plugins, in one place (docs/builtin-plugins.md). The desktop app hands this
//! list to the plugin host and nothing else in Duolo refers to a built-in plugin: this is the only crate that
//! may depend on the crates in `plugins/` (checked by `duolo-plugin-host/tests/boundary.rs`).

use duolo_plugin_api::NativeEntry;

/// Every built-in plugin with code.
pub fn natives() -> Vec<NativeEntry> {
    vec![
        duolo_db::entry(),
        duolo_github_issues::entry(),
        duolo_monitor::entry(),
        duolo_naming::entry(),
        duolo_notifications::entry(),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<String> = super::natives().into_iter().map(|n| n.id).collect();
        let count = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count);
    }
}
