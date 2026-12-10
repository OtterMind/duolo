//! Duolo's built-in plugins in one place (docs/builtin-plugins.md): their manifests and their code. The desktop
//! app and the command line hand these to the plugin host and nothing else in Duolo refers to a built-in plugin:
//! this is the only crate that may depend on the crates in, or read files from, `plugins/` (checked by
//! `duolo-plugin-host/tests/boundary.rs`).

use duolo_plugin_api::NativeEntry;

macro_rules! manifests {
    ($($id:literal),* $(,)?) => {
        /// The manifest of every built-in plugin, with code or without (the themes, the usage meter).
        pub fn manifests() -> Vec<&'static str> {
            vec![$(include_str!(concat!("../../../plugins/", $id, "/duolo-plugin.toml"))),*]
        }
    };
}

manifests!(
    "duolo.theme-dark",
    "duolo.theme-light",
    "duolo.usage-meter",
    "duolo.notifications",
    "duolo.database",
    "duolo.naming",
    "duolo.github-issues",
    "duolo.feedback",
);

/// Every built-in plugin with code.
pub fn natives() -> Vec<NativeEntry> {
    vec![
        duolo_db::entry(),
        duolo_feedback::entry(),
        duolo_github_issues::entry(),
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

    /// Every folder in `plugins/` is listed, and every plugin with code has its manifest listed.
    #[test]
    fn every_built_in_plugin_is_listed() {
        let listed: Vec<String> = super::manifests()
            .into_iter()
            .map(|text| toml::from_str::<toml::Value>(text).unwrap()["id"].as_str().unwrap().to_string())
            .collect();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let mut folders: Vec<String> = std::fs::read_dir(root)
            .unwrap()
            .flatten()
            .filter(|e| e.path().join("duolo-plugin.toml").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        folders.sort();
        let mut sorted = listed.clone();
        sorted.sort();
        assert_eq!(sorted, folders);
        for native in super::natives() {
            assert!(listed.contains(&native.id), "{} has code but no manifest", native.id);
        }
    }
}
