//! Lists the built-in plugins from `plugins/` (docs/builtin-plugins.md): every folder with a `duolo-plugin.toml`
//! is one, and one with a `Cargo.toml` has code, whose crate must be a dependency of this crate. Writes
//! `manifests()` and `natives()` to `$OUT_DIR/builtins.rs`, so adding a plugin needs no change here.

use std::path::{Path, PathBuf};

fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let plugins = here.join("../../plugins").canonicalize().unwrap();
    // The whole folder: Cargo can't watch just its list, and a new plugin without code changes nothing else. Its
    // manifests are in it; editing a plugin's code reruns this too, which takes no time.
    println!("cargo:rerun-if-changed={}", plugins.display());
    println!("cargo:rerun-if-changed=Cargo.toml");
    let ours = std::fs::read_to_string(here.join("Cargo.toml")).unwrap();

    let mut folders: Vec<PathBuf> = std::fs::read_dir(&plugins)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("duolo-plugin.toml").is_file())
        .collect();
    folders.sort();

    let mut manifests = Vec::new();
    let mut natives = Vec::new();
    for folder in &folders {
        let manifest = folder.join("duolo-plugin.toml");
        manifests.push(format!("include_str!({:?})", manifest.display().to_string()));
        if let Some(name) = crate_name(&folder.join("Cargo.toml")) {
            let path = format!("../../plugins/{}", folder.file_name().unwrap().to_string_lossy());
            assert!(
                ours.lines().any(|l| l.starts_with(&format!("{name} = "))),
                "{} has code: add `{name} = {{ path = \"{path}\" }}` to crates/duolo-builtins/Cargo.toml",
                folder.display()
            );
            natives.push(format!("{}::entry()", name.replace('-', "_")));
        }
    }

    let code = format!(
        "/// The manifest of every built-in plugin, with code or without (the themes, the usage meter).\n\
         pub fn manifests() -> Vec<&'static str> {{\n    vec![{}]\n}}\n\n\
         /// Every built-in plugin with code.\n\
         pub fn natives() -> Vec<NativeEntry> {{\n    vec![{}]\n}}\n",
        manifests.join(", "),
        natives.join(", ")
    );
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("builtins.rs");
    std::fs::write(out, code).unwrap();
}

/// The package name in a plugin's `Cargo.toml`; None without one.
fn crate_name(toml: &Path) -> Option<String> {
    let text = std::fs::read_to_string(toml).ok()?;
    text.lines().find_map(|l| Some(l.strip_prefix("name = \"")?.strip_suffix('"')?.to_string()))
}
