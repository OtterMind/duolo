//! The boundary between Duolo's kernel and its built-in plugins (docs/builtin-plugins.md, "Rules"):
//!
//! 1. kernel crates don't depend on plugin crates, and don't compile or read files from `plugins/` (`#[path]`,
//!    `include_str!`): `duolo-builtins` lists the built-in plugins;
//! 2. kernel code doesn't name built-in plugins (`"duolo.<id>"`) or ask whether one is on;
//! 3. plugin crates depend only on `duolo-plugin-api` and `duolo-core` of Duolo's crates, and not on what goes
//!    around the host ([`HOST_ONLY`]: passwords go through `secrets/*`);
//! 4. the UI of built-in plugins (`app/src/plugins/`) imports only the public UI modules ([`PUBLIC_UI`]) and a few
//!    packages ([`UI_PACKAGES`]): what it does goes through the context Duolo hands it, never `lib/api`, the
//!    app's components, or another plugin's context. Type-only imports are fine, and so are tests
//!    (`*.test.*`, `*.spec.*`), which don't ship with the plugin.
//!
//! What breaks these rules today is listed in `boundary-allowlist.txt`. The list may only shrink: a new
//! violation fails, and so does a fixed one that is still listed (remove its line). To see the current list,
//! run with `DUOLO_BOUNDARY_WRITE=1`, which rewrites the file; only commit that when it lost lines.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn files(dir: &Path, ext: &[&str], out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !matches!(name.as_str(), "target" | "node_modules" | "tests" | "fixtures" | "dist") {
                files(&path, ext, out);
            }
        } else if ext.iter().any(|e| name.ends_with(e)) {
            out.push(path);
        }
    }
}

fn relative(path: &Path) -> String {
    path.strip_prefix(repo()).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// The code of a Rust file without its test module (tests may name anything): everything before a
/// `#[cfg(test)]` that opens a module with a body. A `#[cfg(test)] mod conformance;` line doesn't end the code.
fn without_tests(text: &str) -> &str {
    let mut from = 0;
    while let Some(i) = text[from..].find("#[cfg(test)]").map(|i| i + from) {
        let next = text[i..].lines().nth(1).unwrap_or_default().trim();
        if next.starts_with("mod ") && next.ends_with('{') {
            return &text[..i];
        }
        from = i + 1;
    }
    text
}

/// `name = "…"` of each plugin crate.
fn plugin_crates(root: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(root.join("plugins")).into_iter().flatten().flatten() {
        let toml = read(&entry.path().join("Cargo.toml"));
        if let Some(name) = toml.lines().find_map(|l| l.strip_prefix("name = \"")?.strip_suffix('"')) {
            names.push(name.to_string());
        }
    }
    names
}

/// `duolo-*` dependencies of a Cargo.toml.
fn duolo_dependencies(toml: &str) -> Vec<String> {
    toml.lines()
        .filter_map(|l| {
            let name = l.split(['.', ' ', '=']).next()?.trim();
            name.starts_with("duolo-").then(|| name.to_string())
        })
        .collect()
}

/// Crates only the host uses: a plugin crate that depended on one would go around it.
const HOST_ONLY: &[&str] = &["keyring"];

/// The dependencies of a Cargo.toml that only the host may use.
fn host_only_dependencies(toml: &str) -> Vec<String> {
    toml.lines()
        .filter_map(|l| {
            let l = l.trim().trim_start_matches("[dependencies.").trim_start_matches("[target.");
            let name = l.split(['.', ' ', '=', ']']).next()?.trim();
            HOST_ONLY.contains(&name).then(|| name.to_string())
        })
        .collect()
}

/// Plugin ids written in kernel code are data only for these: the default themes.
const DATA_IDS: &[&str] = &["duolo.theme-dark", "duolo.theme-light"];

/// What one line of kernel code does that it must not: `(rule, detail)` for each.
fn kernel_line(line: &str, ids: &[String]) -> Vec<(&'static str, String)> {
    let mut found = Vec::new();
    if let Some(target) = line.trim().strip_prefix("#[path = \"").and_then(|t| t.split("plugins/").nth(1)) {
        found.push(("path-into-plugins", target.trim_end_matches("\"]").to_string()));
    }
    if let Some(target) = line.split_once("include_str!(").and_then(|(_, t)| t.split("plugins/").nth(1)) {
        found.push(("path-into-plugins", target.split('"').next().unwrap_or_default().to_string()));
    }
    for (i, _) in line.match_indices("\"duolo.") {
        let id: String =
            line[i + 1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-').collect();
        if ids.contains(&id) {
            found.push(("names-plugin", id));
        }
    }
    for gate in ["bundled_enabled(", "require_bundled_plugin("] {
        if line.contains(gate) && !line.trim_start().starts_with("pub fn") && !line.trim_start().starts_with("fn ") {
            found.push(("asks-if-plugin-on", gate.trim_end_matches('(').to_string()));
        }
    }
    found
}

/// What the UI of built-in plugins may import from the app (paths under `app/src`, without extension): modules
/// that show things and call nothing in the backend on a plugin's behalf. Adding one is a review point.
const PUBLIC_UI: &[&str] = &["ui", "i18n", "lib/format", "lib/platform", "lib/modal", "lib/shellPanel"];

/// The packages it may import.
const UI_PACKAGES: &[&str] = &["react", "react-dom", "lucide-react", "@tauri-apps/plugin-dialog"];

/// What a value import (`from`) in `file` (a path under `app/src/plugins`, like `plugins/x/Panel.tsx`) reaches
/// that the UI of built-in plugins may not; `None` when it is allowed.
fn plugin_ui_import(file: &str, from: &str) -> Option<String> {
    if !from.starts_with('.') {
        return (!UI_PACKAGES.contains(&from)).then(|| from.to_string());
    }
    let mut parts: Vec<&str> = file.split('/').collect();
    parts.pop();
    for part in from.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let target = parts.join("/");
    (!target.starts_with("plugins/") && !PUBLIC_UI.contains(&target.as_str())).then_some(target)
}

/// A test of UI code (`x.test.tsx`, `x.browser.test.tsx`, `x.spec.ts`): it runs in the test runner only.
fn is_test(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    name.contains(".test.") || name.contains(".spec.")
}

/// The plugin UI a line of Duolo's own UI imports, other than through `plugins/views`.
fn app_imports_plugin_ui(line: &str) -> Option<&str> {
    let from = line.rsplit("from ").next().filter(|_| line.contains(" from \""))?;
    let from = from.trim().trim_end_matches(';').trim_matches('"');
    (from.contains("plugins/") && !from.ends_with("plugins/views")).then_some(from)
}

/// The plugin a line of Duolo's own UI asks about by id (`useBundledPlugin("duolo.x")`).
fn app_asks_if_plugin_on(line: &str) -> Option<&str> {
    ["useBundledPlugin(\"", "bundledPluginEnabled(\""].iter().find_map(|call| {
        let rest = &line[line.find(call)? + call.len()..];
        rest.split('"').next()
    })
}

/// Every violation, as `rule  file  detail` → how many times.
fn violations() -> BTreeMap<String, usize> {
    let root = repo();
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    let mut add =
        |rule: &str, file: &str, detail: &str| *found.entry(format!("{rule}  {file}  {detail}")).or_default() += 1;
    let plugins = plugin_crates(&root);
    let ids: Vec<String> = std::fs::read_dir(root.join("plugins"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("duolo.") && !DATA_IDS.contains(&name.as_str()))
        .collect();

    // 1 and 2: the kernel crates.
    for entry in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
        let krate = entry.path();
        // The one crate that lists the built-in plugins' code for the desktop app.
        if krate.ends_with("duolo-builtins") {
            continue;
        }
        let toml_path = krate.join("Cargo.toml");
        for dep in duolo_dependencies(&read(&toml_path)) {
            if plugins.contains(&dep) {
                add("depends-on-plugin", &relative(&toml_path), &dep);
            }
        }
        let mut sources = Vec::new();
        files(&krate.join("src"), &[".rs"], &mut sources);
        for file in sources {
            let rel = relative(&file);
            let text = read(&file);
            let code = without_tests(&text);
            for line in code.lines() {
                for (rule, detail) in kernel_line(line, &ids) {
                    add(rule, &rel, &detail);
                }
            }
        }
    }

    // 3: the plugin crates.
    for entry in std::fs::read_dir(root.join("plugins")).unwrap().flatten() {
        let toml_path = entry.path().join("Cargo.toml");
        let toml = read(&toml_path);
        for dep in duolo_dependencies(&toml) {
            if dep != "duolo-plugin-api" && dep != "duolo-core" && !plugins.contains(&dep) {
                add("plugin-depends-on-kernel", &relative(&toml_path), &dep);
            }
        }
        for dep in host_only_dependencies(&toml) {
            add("plugin-goes-around-host", &relative(&toml_path), &dep);
        }
    }

    // 4: the UI of built-in plugins.
    let mut ui = Vec::new();
    files(&root.join("app/src/plugins"), &[".ts", ".tsx"], &mut ui);
    for file in ui.into_iter().filter(|f| !is_test(f)) {
        let rel = relative(&file);
        // `from "…"` ends every import, also one spread over several lines. Type-only imports (`import type`)
        // call nothing at run time, so they are fine: data types are part of what plugins and Duolo share.
        let mut type_only = false;
        for line in read(&file).lines() {
            let line = line.trim_start();
            if line.starts_with("import") {
                type_only = line.starts_with("import type");
            }
            if !(line.contains(" from \"") || line.starts_with("} from \"")) {
                continue;
            }
            let Some(from) = line.rsplit("from ").next().map(|f| f.trim().trim_end_matches(';').trim_matches('"'))
            else {
                continue;
            };
            let under_src = rel.strip_prefix("app/src/").unwrap_or(&rel);
            if let Some(target) = plugin_ui_import(under_src, from).filter(|_| !type_only) {
                add("plugin-ui-imports-app", &rel, &target);
            }
        }
    }

    // 5: Duolo's own UI reaches the built-in plugins' UI through `app/src/plugins/views.tsx` only.
    let mut app = Vec::new();
    files(&root.join("app/src"), &[".ts", ".tsx"], &mut app);
    for file in app.into_iter().filter(|f| !f.starts_with(root.join("app/src/plugins"))) {
        let rel = relative(&file);
        for line in read(&file).lines() {
            if let Some(from) = app_imports_plugin_ui(line) {
                add("app-imports-plugin-ui", &rel, from);
            }
            // 6: nor does it ask whether one named plugin is on; it asks for a view or a contribution.
            if let Some(id) = app_asks_if_plugin_on(line) {
                add("app-asks-if-plugin-on", &rel, id);
            }
        }
    }
    found
}

fn allowlist_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/boundary-allowlist.txt")
}

fn format(found: &BTreeMap<String, usize>) -> String {
    let mut out = String::from(
        "# Boundary violations between Duolo's kernel and its built-in plugins that still exist\n\
         # (docs/builtin-plugins.md). This list may only shrink; see tests/boundary.rs.\n",
    );
    for (line, n) in found {
        out.push_str(&format!("{line}  x{n}\n"));
    }
    out
}

fn parse(text: &str) -> BTreeMap<String, usize> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| {
            let (line, n) = l.rsplit_once("  x")?;
            Some((line.to_string(), n.trim().parse().ok()?))
        })
        .collect()
}

#[test]
fn the_kernel_and_built_in_plugins_keep_to_their_boundary() {
    let found = violations();
    if std::env::var_os("DUOLO_BOUNDARY_WRITE").is_some() {
        std::fs::write(allowlist_path(), format(&found)).unwrap();
        return;
    }
    let allowed = parse(&read(&allowlist_path()));
    let mut problems = Vec::new();
    for (line, n) in &found {
        match allowed.get(line) {
            None => problems.push(format!("new: {line} (x{n})")),
            Some(max) if n > max => problems.push(format!("more than allowed ({n} > {max}): {line}")),
            Some(_) => {}
        }
    }
    for (line, max) in &allowed {
        match found.get(line) {
            None => problems.push(format!("fixed, remove it from the allowlist: {line}")),
            Some(n) if n < max => problems.push(format!("fewer now ({n} < {max}), lower it in the allowlist: {line}")),
            Some(_) => {}
        }
    }
    assert!(problems.is_empty(), "boundary between the kernel and built-in plugins:\n{}", problems.join("\n"));
}

/// The checks themselves must find what they look for.
#[test]
fn the_checks_see_violations() {
    assert_eq!(
        duolo_dependencies(
            "[dependencies]\nduolo-core.workspace = true\nserde = \"1\"\nduolo-naming = { path = \"x\" }\n"
        ),
        ["duolo-core", "duolo-naming"]
    );
    assert_eq!(without_tests("fn a() {}\n#[cfg(test)]\nmod tests {\n\"duolo.x\" }"), "fn a() {}\n");
    assert_eq!(host_only_dependencies("keyring = \"3\"\nserde = \"1\""), ["keyring"]);
    assert_eq!(host_only_dependencies("[dependencies.keyring]\nversion = \"3\""), ["keyring"]);
    assert_eq!(host_only_dependencies("keyring.workspace = true"), ["keyring"]);
    assert!(host_only_dependencies("keyrings-extra = \"1\"").is_empty());
    assert_eq!(
        without_tests("#[cfg(test)]\nmod conformance;\nfn b() {}\n"),
        "#[cfg(test)]\nmod conformance;\nfn b() {}\n"
    );
    let list = format(&BTreeMap::from([("names-plugin  a.rs  duolo.x".to_string(), 2)]));
    assert_eq!(parse(&list).get("names-plugin  a.rs  duolo.x"), Some(&2));
    // Today's code has none left, so the rules are tried on lines that break them.
    let ids = vec!["duolo.review".to_string()];
    let rules = |line: &str| kernel_line(line, &ids).into_iter().map(|(rule, _)| rule).collect::<Vec<_>>();
    assert_eq!(rules("#[path = \"../../../plugins/duolo.x/x.rs\"]"), ["path-into-plugins"]);
    assert_eq!(rules("    include_str!(\"../../../plugins/duolo.x/duolo-plugin.toml\"),"), ["path-into-plugins"]);
    assert_eq!(rules("    self.require_bundled_plugin(\"duolo.review\")?;"), ["names-plugin", "asks-if-plugin-on"]);
    assert_eq!(rules("    if engine.bundled_enabled(id) {"), ["asks-if-plugin-on"]);
    assert!(rules("    pub fn bundled_enabled(&self, id: &str) -> bool {").is_empty(), "defining it is fine");
    assert!(rules("    let theme = \"duolo.theme-dark\";").is_empty(), "not a plugin with code");
    assert_eq!(
        app_imports_plugin_ui("import { X } from \"../plugins/changes/ChangesPanel\";"),
        Some("../plugins/changes/ChangesPanel")
    );
    assert_eq!(app_imports_plugin_ui("import { X } from \"../plugins/views\";"), None);
    assert_eq!(app_asks_if_plugin_on("  const on = useBundledPlugin(\"duolo.naming\");"), Some("duolo.naming"));
    assert_eq!(app_asks_if_plugin_on("  const on = useNative(\"naming_providers\", \"branch_names\");"), None);
    let ui = |from: &str| plugin_ui_import("plugins/database/DatabaseDialog.tsx", from);
    assert_eq!(ui("../../lib/api"), Some("lib/api".into()));
    assert_eq!(ui("../../lib/pluginContext"), Some("lib/pluginContext".into()), "another plugin's context");
    assert_eq!(ui("../../components/AgentTerminal"), Some("components/AgentTerminal".into()));
    assert_eq!(ui("@tauri-apps/api/core"), Some("@tauri-apps/api/core".into()));
    assert_eq!(ui("./api"), None, "its own files");
    assert_eq!(ui("../../ui"), None);
    assert_eq!(ui("../../i18n"), None);
    assert_eq!(ui("react"), None);
}
