//! Where agents' commands are found, beyond the PATH Duolo started with (docs/design/agent-auto-setup.md).
//!
//! - macOS and Linux read the login shell (`shell_env`).
//! - Windows reads the PATH from the registry: a program installed while Duolo runs (it stays in the tray with its
//!   window closed) changes it there, and Duolo's own PATH never sees it. Also the usual install places (npm, Scoop,
//!   Volta…), as `shell_env` has its own.

/// At start, before anything looks for an agent.
pub fn start() {
    #[cfg(windows)]
    windows::refresh(false);
}

/// Looks for what was installed since: the login shell again on macOS and Linux (a few seconds), the registry on
/// Windows. Whether it was read. Never while holding the engine's lock.
pub fn refresh_path() -> bool {
    #[cfg(unix)]
    return crate::shell_env::refresh_path();
    #[cfg(windows)]
    {
        windows::refresh(true);
        true
    }
}

/// Only what is quick (the registry and npm's settings on Windows, the usual install places elsewhere): before every
/// environment check.
pub fn refresh_quick() {
    #[cfg(unix)]
    crate::shell_env::refresh_dirs();
    #[cfg(windows)]
    windows::refresh(true);
}

#[cfg(windows)]
mod windows {
    use std::path::PathBuf;

    use duolo_core::win_registry::{environment as registry_vars, Key, MACHINE_ENVIRONMENT, USER_ENVIRONMENT};
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    /// The machine's and the user's `Path` as programs started now get it, and the usual install places.
    /// `beside_node`: also reads the npm settings beside the user's Node, which is looked for through the PATH (100 ms
    /// and more on some computers): not on the main thread at start.
    pub(super) fn refresh(beside_node: bool) {
        let listed =
            [(HKEY_LOCAL_MACHINE, MACHINE_ENVIRONMENT), (HKEY_CURRENT_USER, USER_ENVIRONMENT)].map(|(root, key)| {
                let path = Key::open(root, key).and_then(|k| k.string("Path")).unwrap_or_default();
                // What Duolo's own environment had was filled in on reading; a variable set since is still a name.
                super::expand_percent(&path, |name| registry_vars(name).into_iter().next())
            });
        let dirs = listed.iter().flat_map(|l| l.split(';')).map(|d| d.trim().trim_matches('"'));
        let dirs: Vec<PathBuf> = dirs.filter(|d| !d.is_empty()).map(PathBuf::from).collect();
        duolo_core::process::add_search_dirs(dirs.into_iter().chain(install_dirs(beside_node)));
    }

    /// Where npm, pnpm, Yarn, Scoop, Volta, fnm, mise, Bun, uv, nvm-windows, winget and the agents' own installers put
    /// commands, including where the user moved them to (`npm config set prefix D:\npm`, `PNPM_HOME`…): their
    /// installers don't always add that folder to the PATH. fnm and mise are set up in the user's PowerShell profile,
    /// which Duolo doesn't run: their default Node (and what npm installed with it) is found here.
    fn install_dirs(beside_node: bool) -> Vec<PathBuf> {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        // Every value a variable has: Duolo's own may be older than the registry's.
        let vars = |name: &str| var(name).into_iter().chain(registry_vars(name).into_iter().map(PathBuf::from));
        let home = duolo_core::process::home_dir();
        let mut dirs =
            vec![home.join(".local").join("bin"), home.join("scoop").join("shims"), home.join(".bun").join("bin")];
        let fnm = vars("FNM_DIR").chain(var("APPDATA").map(|a| a.join("fnm"))).chain([home.join(".fnm")]);
        dirs.extend(fnm.map(|d| d.join("aliases").join("default")));
        if let Some(roaming) = var("APPDATA") {
            dirs.push(roaming.join("npm"));
        }
        if let Some(local) = var("LOCALAPPDATA") {
            dirs.extend([
                local.join("pnpm"),
                local.join("pnpm").join("bin"),
                local.join("Yarn").join("bin"),
                local.join("Volta").join("bin"),
                local.join("mise").join("shims"),
                local.join("Microsoft").join("WinGet").join("Links"),
            ]);
        }
        dirs.extend(vars("PNPM_HOME").flat_map(|d| [d.join("bin"), d]));
        dirs.extend(vars("VOLTA_HOME").map(|d| d.join("bin")));
        dirs.extend(vars("BUN_INSTALL").map(|d| d.join("bin")));
        dirs.extend(vars("BUN_INSTALL_BIN"));
        dirs.extend(vars("SCOOP").chain(vars("SCOOP_GLOBAL")).map(|d| d.join("shims")));
        dirs.extend(var("ProgramData").map(|p| p.join("scoop").join("shims")));
        // Where uv puts the tools it installs (Aider, Mistral Vibe).
        dirs.extend(vars("UV_TOOL_BIN_DIR").chain(vars("XDG_BIN_HOME")));
        dirs.extend(vars("NVM_SYMLINK"));
        dirs.extend(var("ProgramFiles").into_iter().flat_map(|p| [p.join("nodejs"), p.join("WinGet").join("Links")]));
        // npm's global folder holds the commands themselves on Windows.
        dirs.extend(vars("NPM_CONFIG_PREFIX"));
        let expand = |name: &str| {
            std::env::var(name).ok().or_else(|| registry_vars(name).into_iter().next()).filter(|v| !v.is_empty())
        };
        // The user's settings, then those beside each Node found so far (`npm config set -g`).
        let mut files: Vec<PathBuf> = vars("NPM_CONFIG_USERCONFIG").chain([home.join(".npmrc")]).collect();
        files.extend(var("LOCALAPPDATA").map(|l| l.join("pnpm").join("config").join("rc")));
        let node = beside_node.then(|| duolo_core::process::find_known("node")).flatten();
        let node = node.and_then(|n| Some(n.parent()?.to_path_buf()));
        files.extend(node.into_iter().chain(dirs.clone()).map(|d| d.join("etc").join("npmrc")));
        for file in files {
            let Ok(text) = std::fs::read(&file) else { continue };
            dirs.extend(super::npmrc_dirs(&String::from_utf8_lossy(&text), &home, "", expand));
        }
        dirs.into_iter().filter(|d| d.is_absolute() && d.is_dir()).collect()
    }
}

/// `%NAME%` replaced by what `var` gives; left as it is for one it doesn't know.
#[cfg(any(windows, test))]
fn expand_percent(text: &str, var: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest[1..].find('%') else { break };
        match var(&rest[1..=end]).filter(|_| end > 0) {
            Some(value) => {
                out.push_str(&value);
                rest = &rest[end + 2..];
            }
            // The second `%` may open the next name.
            None => {
                out.push_str(&rest[..=end]);
                rest = &rest[end + 1..];
            }
        }
    }
    out + rest
}

/// The folders an npm settings file (`.npmrc`, pnpm's `rc`) puts global commands in: `prefix` (npm) and
/// `global-bin-dir` (pnpm). Values as npm reads them: quoted ones are JSON, `\\` is one backslash, `;` and `#` start a
/// comment, `${NAME}` is a variable, `~/` the home folder. `bin`: the folder of `prefix` they are in, none on Windows.
pub(crate) fn npmrc_dirs(
    text: &str,
    home: &std::path::Path,
    bin: &str,
    var: impl Fn(&str) -> Option<String>,
) -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        if !matches!(key.trim(), "prefix" | "global-bin-dir") {
            continue;
        }
        let mut value = npmrc_value(value.trim());
        while let Some(start) = value.find("${") {
            let Some(len) = value[start..].find('}') else { break };
            let Some(found) = var(&value[start + 2..start + len]) else { break };
            // A value naming variables itself is not looked into again: no endless loop.
            if found.contains("${") {
                break;
            }
            value.replace_range(start..=start + len, &found);
        }
        if value.is_empty() || value.contains("${") {
            continue;
        }
        let dir = match value.strip_prefix("~/").or_else(|| value.strip_prefix("~\\")) {
            Some(rest) => home.join(rest),
            None => std::path::PathBuf::from(value),
        };
        dirs.push(if key.trim() == "prefix" && !bin.is_empty() { dir.join(bin) } else { dir });
    }
    dirs
}

fn npmrc_value(value: &str) -> String {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        // Written by hand with single backslashes (`"D:\npm"`) it is no JSON, or one with a line break for `\n`: as it is.
        let parsed = serde_json::from_str::<String>(value).ok().filter(|v| !v.contains(char::is_control));
        return parsed.unwrap_or_else(|| value.trim_matches('"').to_string());
    }
    if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
        return value.trim_matches('\'').to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ';' | '#' => break,
            '\\' => out.push(chars.next_if(|next| matches!(next, '\\' | ';' | '#')).unwrap_or('\\')),
            c => out.push(c),
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{expand_percent, npmrc_dirs};

    fn var(name: &str) -> Option<String> {
        match name {
            "APPDATA" => Some(r"C:\Users\me\AppData\Roaming".into()),
            "NODE_DIR" => Some(r"D:\node".into()),
            "LOOP" => Some("${LOOP}".into()),
            _ => None,
        }
    }

    #[test]
    fn global_folders_are_read_from_npm_settings() {
        let read = |text: &str| npmrc_dirs(text, Path::new("home"), "", var);
        let is = |text: &str, dir: &str| assert_eq!(read(text), [PathBuf::from(dir)], "{text}");
        is("registry=https://registry.npmmirror.com\r\nprefix=D:\\nodejs\\node_global\r\n", r"D:\nodejs\node_global");
        is(r"prefix = D:\\nodejs\\node_global", r"D:\nodejs\node_global");
        is("\u{feff}prefix=D:\\Program Files\\npm ; moved off C:", r"D:\Program Files\npm");
        is(r#"prefix="D:\\npm global""#, r"D:\npm global");
        is(r#"prefix="D:\npm global""#, r"D:\npm global");
        is("prefix=${APPDATA}\\npm", r"C:\Users\me\AppData\Roaming\npm");
        is("global-bin-dir=E:\\pnpm", r"E:\pnpm");
        assert_eq!(read("prefix=~/npm"), [Path::new("home").join("npm")]);
        for nothing in [
            "; prefix=D:\\npm",
            "#prefix=D:\\npm",
            "prefix=",
            "prefix",
            "save-prefix=^",
            "prefix=${NOPE}\\x",
            "prefix=${LOOP}",
        ] {
            assert!(read(nothing).is_empty(), "{nothing}");
        }
    }

    #[test]
    fn variables_set_since_duolo_started_are_filled_in() {
        assert_eq!(expand_percent(r"C:\a;%NODE_DIR%;%NODE_DIR%\bin", var), r"C:\a;D:\node;D:\node\bin");
        assert_eq!(expand_percent(r"%NOPE%;%NODE_DIR%;100%", var), r"%NOPE%;D:\node;100%");
        assert_eq!(expand_percent("%%", var), "%%");
    }
}
