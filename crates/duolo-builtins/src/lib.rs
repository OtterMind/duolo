//! Duolo's built-in plugins in one place (docs/builtin-plugins.md): their manifests and their code. The desktop
//! app and the command line hand these to the plugin host and nothing else in Duolo refers to a built-in plugin:
//! this is the only crate that may depend on the crates in, or read files from, `plugins/` (checked by
//! `duolo-plugin-host/tests/boundary.rs`). A new folder in `plugins/` is listed by itself; one with code also needs
//! its line in this crate's `Cargo.toml`, which the build asks for.

use duolo_plugin_api::NativeEntry;

// `manifests()` and `natives()`, from the folders in `plugins/` (build.rs).
include!(concat!(env!("OUT_DIR"), "/builtins.rs"));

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

    /// Every plugin with code has its manifest listed.
    #[test]
    fn every_native_has_a_manifest() {
        let listed: Vec<String> = super::manifests()
            .into_iter()
            .map(|text| toml::from_str::<toml::Value>(text).unwrap()["id"].as_str().unwrap().to_string())
            .collect();
        assert!(listed.len() >= super::natives().len());
        for native in super::natives() {
            assert!(listed.contains(&native.id), "{} has code but no manifest", native.id);
        }
    }
}
