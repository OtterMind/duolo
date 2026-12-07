//! 提前信任任务的目录：Agent 第一次在一个文件夹里启动时会先问"信任这个文件夹吗"，
//! 用户添加项目就是信任它，所以 Duolo 在启动前替用户记下，Agent 就不会停在这个对话框上。
//!
//! 只改 Agent 自己配置文件里的这一项，别的内容原样保留；文件不在、读不懂时什么也不做（到时候照样会问）。
//! 每种 Agent 的写法实现 [`Store`]，插件的声明按名字引用。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

/// 一种记录信任的写法。`dir` 是解析过链接的真实路径。
pub(crate) trait Store: std::fmt::Debug + Send + Sync {
    /// 记下信任 `dir`。已经有关于它的记录（信任或不信任）时不改：那是用户自己的决定。
    /// Says what Duolo added (only that is taken away again).
    fn grant(&self, file: &Path, dir: &Path) -> Result<Granted>;
    /// 删掉 Duolo 为 `dir` 记下的信任（任务关掉以后）。`created`: Duolo made the whole record for `dir` (see
    /// [`Granted::Created`]), so it all goes; otherwise only what Duolo wrote into an existing one.
    fn revoke(&self, file: &Path, dir: &Path, created: bool) -> Result<()>;
}

/// What [`Store::grant`] added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Granted {
    Nothing,
    /// The trust, into a record the folder already had (Claude Code's project entry with other settings).
    Added,
    /// A record of its own for the folder.
    Created,
}

/// 按名字找写法。`json-list` is the common one (a JSON array of folders under `key`) and needs `key`.
pub(crate) fn store(name: &str, key: Option<&str>) -> Option<Box<dyn Store>> {
    match (name, key) {
        ("claude", _) => Some(Box::new(ClaudeJson)),
        ("codex", _) => Some(Box::new(CodexToml)),
        ("json-list", Some(key)) if !key.is_empty() => Some(Box::new(TrustedList { key: key.to_string() })),
        // The name Antigravity's declaration used before `json-list` existed.
        ("antigravity", None) => Some(Box::new(TrustedList { key: "trustedWorkspaces".into() })),
        ("kimi", _) => Some(Box::new(KimiRecords)),
        ("trust-levels", _) => Some(Box::new(TrustLevels)),
        _ => None,
    }
}

/// 解析过链接的真实路径；目录已经删了时，用它上一级的真实路径拼上名字。Agent 记的是真实路径。
/// On Windows `canonicalize` gives a verbatim path (`\\?\C:\…`, `\\?\UNC\server\share\…`); agents write the
/// plain form (`C:\…`, `\\server\share\…`), so that is the one recorded.
pub(crate) fn real_path(dir: &Path) -> PathBuf {
    let real = match dir.canonicalize() {
        Ok(real) => real,
        Err(_) => match (dir.parent().and_then(|p| p.canonicalize().ok()), dir.file_name()) {
            (Some(parent), Some(name)) => parent.join(name),
            _ => dir.to_path_buf(),
        },
    };
    match plain_windows_path(&real.display().to_string()) {
        Some(plain) => PathBuf::from(plain),
        None => real,
    }
}

/// A verbatim Windows path written the plain way; None when it is not one.
fn plain_windows_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    match rest.strip_prefix(r"UNC\") {
        Some(share) => Some(format!(r"\\{share}")),
        None => rest.get(1..2).is_some_and(|c| c == ":").then(|| rest.to_string()),
    }
}

/// Claude Code：JSON 文件里 `projects."<路径>".hasTrustDialogAccepted`。
#[derive(Debug)]
struct ClaudeJson;

impl Store for ClaudeJson {
    fn grant(&self, file: &Path, dir: &Path) -> Result<Granted> {
        let Some((text, mut config)) = read_json(file)? else { return Ok(Granted::Nothing) };
        let key = dir.display().to_string();
        let Some(projects) =
            config.as_object_mut().map(|c| c.entry("projects").or_insert_with(|| Value::Object(Default::default())))
        else {
            return Ok(Granted::Nothing);
        };
        let Some(projects) = projects.as_object_mut() else { return Ok(Granted::Nothing) };
        let existed = projects.contains_key(&key);
        let entry = projects.entry(key).or_insert_with(|| Value::Object(Default::default()));
        let Some(entry) = entry.as_object_mut() else { return Ok(Granted::Nothing) };
        if entry.contains_key("hasTrustDialogAccepted") {
            return Ok(Granted::Nothing);
        }
        entry.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
        replace(file, &text, &serde_json::to_string_pretty(&config)?)?;
        Ok(if existed { Granted::Added } else { Granted::Created })
    }

    /// A project entry Duolo created goes with what Claude Code kept in it for the (now gone) folder; in an
    /// entry the user already had, only the trust Duolo added. Nothing changes when the trust is no longer what
    /// Duolo wrote (the user turned it off meanwhile): that is their decision now.
    fn revoke(&self, file: &Path, dir: &Path, created: bool) -> Result<()> {
        let Some((text, mut config)) = read_json(file)? else { return Ok(()) };
        let key = dir.display().to_string();
        let Some(projects) = config.get_mut("projects").and_then(Value::as_object_mut) else { return Ok(()) };
        if projects.get(&key).and_then(|e| e.get("hasTrustDialogAccepted")) != Some(&Value::Bool(true)) {
            return Ok(());
        }
        let removed = if created {
            projects.shift_remove(&key).is_some()
        } else {
            let entry = projects.get_mut(&key).and_then(Value::as_object_mut);
            entry.and_then(|e| e.shift_remove("hasTrustDialogAccepted")).is_some()
        };
        if removed {
            replace(file, &text, &serde_json::to_string_pretty(&config)?)?;
        }
        Ok(())
    }
}

/// `json-list`: a JSON array of trusted folders under `key`, by exact path (a parent folder does not count, as in
/// Orca). Comment lines at the top (Copilot marks its config.json as managed that way) are kept as they are.
#[derive(Debug)]
struct TrustedList {
    key: String,
}

impl Store for TrustedList {
    fn grant(&self, file: &Path, dir: &Path) -> Result<Granted> {
        let Some((text, mut config)) = read_json(file)? else { return Ok(Granted::Nothing) };
        let key = dir.display().to_string();
        let Some(list) = config
            .as_object_mut()
            .map(|c| c.entry(self.key.as_str()).or_insert_with(|| Value::Array(Vec::new())))
            .and_then(Value::as_array_mut)
        else {
            return Ok(Granted::Nothing);
        };
        if list.iter().any(|e| e.as_str() == Some(key.as_str())) {
            return Ok(Granted::Nothing);
        }
        list.push(Value::String(key));
        replace(file, &text, &with_header(&text, &config)?)?;
        Ok(Granted::Created)
    }

    fn revoke(&self, file: &Path, dir: &Path, _created: bool) -> Result<()> {
        let Some((text, mut config)) = read_json(file)? else { return Ok(()) };
        let key = dir.display().to_string();
        let Some(list) = config.get_mut(&self.key).and_then(Value::as_array_mut) else { return Ok(()) };
        let before = list.len();
        list.retain(|e| e.as_str() != Some(key.as_str()));
        if list.len() != before {
            replace(file, &text, &with_header(&text, &config)?)?;
        }
        Ok(())
    }
}

/// The `//` comment lines at the top of a JSON file, and the JSON after them.
fn split_header(text: &str) -> (&str, &str) {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if !trimmed.starts_with("//") && !trimmed.is_empty() {
            break;
        }
        at += line.len();
    }
    text.split_at(at)
}

/// `config` written back under the comment lines `text` started with.
fn with_header(text: &str, config: &Value) -> Result<String> {
    Ok(format!("{}{}", split_header(text).0, serde_json::to_string_pretty(config)?))
}

/// 文件不在时为 None；读不懂时也是 None（不动用户的文件）。连同读到的原文一起返回，写回前用来核对。
fn read_json(file: &Path) -> Result<Option<(String, Value)>> {
    match fs::read_to_string(file) {
        Ok(text) => {
            let json = serde_json::from_str::<Value>(split_header(&text).1).ok().filter(Value::is_object);
            Ok(json.map(|v| (text, v)))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// `trust-levels` (Gemini CLI, Qwen Code): a JSON object of folder → `TRUST_FOLDER` / `TRUST_PARENT` (its parent
/// folder) / `DO_NOT_TRUST`; the longest rule that covers a folder decides, and subfolders follow it. A record is
/// added only when no rule covers the task's folder, so a folder the user distrusts (or one inside it) stays
/// distrusted. The file is created when missing, as long as the agent's folder exists (it has been set up).
#[derive(Debug)]
struct TrustLevels;

impl TrustLevels {
    fn covered(config: &serde_json::Map<String, Value>, dir: &Path) -> bool {
        config.iter().any(|(rule, level)| {
            let rule = Path::new(rule);
            let effective = match level.as_str() {
                Some("TRUST_PARENT") => rule.parent().unwrap_or(rule),
                _ => rule,
            };
            within(dir, effective)
        })
    }
}

/// `dir` is `root` or inside it, compared by path components; without case where the file system ignores it.
fn within(dir: &Path, root: &Path) -> bool {
    let fold = |p: &Path| {
        let text = p.display().to_string();
        if cfg!(any(target_os = "macos", windows)) {
            text.to_lowercase()
        } else {
            text
        }
    };
    let (dir, root) = (fold(dir), fold(root));
    Path::new(&dir).starts_with(Path::new(&root))
}

impl Store for TrustLevels {
    fn grant(&self, file: &Path, dir: &Path) -> Result<Granted> {
        let (text, mut config) = match read_json(file)? {
            Some(found) => found,
            None if file.exists() => return Ok(Granted::Nothing),
            None if file.parent().is_some_and(Path::is_dir) => (String::new(), Value::Object(Default::default())),
            None => return Ok(Granted::Nothing),
        };
        let Some(rules) = config.as_object_mut() else { return Ok(Granted::Nothing) };
        if Self::covered(rules, dir) {
            return Ok(Granted::Nothing);
        }
        rules.insert(dir.display().to_string(), Value::String("TRUST_FOLDER".into()));
        replace(file, &text, &serde_json::to_string_pretty(&config)?)?;
        Ok(Granted::Created)
    }

    fn revoke(&self, file: &Path, dir: &Path, _created: bool) -> Result<()> {
        let Some((text, mut config)) = read_json(file)? else { return Ok(()) };
        let key = dir.display().to_string();
        let Some(rules) = config.as_object_mut() else { return Ok(()) };
        if rules.get(&key).and_then(Value::as_str) == Some("TRUST_FOLDER") {
            rules.remove(&key);
            replace(file, &text, &serde_json::to_string_pretty(&config)?)?;
        }
        Ok(())
    }
}

/// Kimi Code: one small JSON file per trusted folder, `<file>/wd_<name>_<hash>`, where `file` is the
/// `workspace-trust` folder in its home. Nothing is written while that home does not exist (not set up yet).
#[derive(Debug)]
struct KimiRecords;

impl KimiRecords {
    /// Kimi's own key for a folder (2.9.0): the folder name made safe, then the start of the path's SHA-256.
    /// Paths on Windows are compared without case, as Kimi does.
    fn record(folder: &Path, dir: &Path) -> (PathBuf, String) {
        use sha2::{Digest, Sha256};
        let slashed = dir.display().to_string().replace('\\', "/");
        let trimmed = slashed.trim_end_matches('/');
        let windows = slashed.starts_with("//") || slashed.get(1..3) == Some(":/");
        let normalized = if windows { trimmed.to_lowercase() } else { trimmed.to_string() };
        let mut slug = String::new();
        for c in normalized.rsplit('/').next().unwrap_or_default().to_lowercase().chars() {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
                slug.push(c);
            } else if !slug.ends_with('-') {
                slug.push('-');
            }
        }
        let slug: String = slug.trim_matches('-').chars().take(40).collect();
        let slug = match slug.trim_matches('-') {
            "" | "." | ".." => "workspace",
            slug => slug,
        };
        let hash = format!("{:x}", Sha256::digest(normalized.as_bytes()));
        (folder.join(format!("wd_{slug}_{}", &hash[..12])), trimmed.to_string())
    }
}

impl Store for KimiRecords {
    fn grant(&self, file: &Path, dir: &Path) -> Result<Granted> {
        if !file.parent().is_some_and(Path::is_dir) {
            return Ok(Granted::Nothing);
        }
        let (record, root) = Self::record(file, dir);
        if record.exists() {
            return Ok(Granted::Nothing);
        }
        fs::create_dir_all(file)?;
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let content = serde_json::json!({ "root": root, "trustedAt": at.as_millis() as u64 }).to_string();
        let mut temp = tempfile::NamedTempFile::new_in(file)?;
        temp.write_all(content.as_bytes())?;
        temp.persist_noclobber(&record).map_err(|err| err.error)?;
        Ok(Granted::Created)
    }

    /// Only a record for exactly this folder is removed.
    fn revoke(&self, file: &Path, dir: &Path, _created: bool) -> Result<()> {
        let (record, root) = Self::record(file, dir);
        let Ok(text) = fs::read_to_string(&record) else { return Ok(()) };
        let ours = serde_json::from_str::<Value>(&text).is_ok_and(|v| v["root"].as_str() == Some(root.as_str()));
        if ours {
            fs::remove_file(&record).or_else(|err| match err.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(err),
            })?;
        }
        Ok(())
    }
}

/// Codex：TOML 文件里 `[projects."<路径>"] trust_level = "trusted"`。只在文件末尾追加，别的内容一个字不改。
#[derive(Debug)]
struct CodexToml;

impl Store for CodexToml {
    fn grant(&self, file: &Path, dir: &Path) -> Result<Granted> {
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err).with_context(|| format!("cannot read {}", file.display())),
        };
        let Ok(config) = text.parse::<toml::Table>() else { return Ok(Granted::Nothing) };
        let key = dir.display().to_string();
        let known = config.get("projects").and_then(toml::Value::as_table).is_some_and(|p| p.contains_key(&key));
        if known {
            return Ok(Granted::Nothing);
        }
        let quoted = toml::Value::String(key).to_string();
        let mut updated = text.trim_end_matches('\n').to_string();
        if !updated.is_empty() {
            updated.push_str("\n\n");
        }
        updated.push_str(&format!("[projects.{quoted}]\ntrust_level = \"trusted\"\n"));
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        replace(file, &text, &updated)?;
        Ok(Granted::Created)
    }

    /// 信任的是主仓库（用户的项目），不删。
    fn revoke(&self, _file: &Path, _dir: &Path, _created: bool) -> Result<()> {
        Ok(())
    }
}

/// 读了以后、写回之前，文件被别人改了（Agent 自己也常写这个文件）。重新读一遍再改，不盖掉别人刚写的。
#[derive(Debug)]
pub(crate) struct Changed;

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the config file changed while it was being updated")
    }
}

impl std::error::Error for Changed {}

/// 做一次改动，碰上 [`Changed`] 时重来几次。
pub(crate) fn retrying<T>(change: impl Fn() -> Result<T>) -> Result<T> {
    for _ in 0..5 {
        match change() {
            Err(err) if err.is::<Changed>() => continue,
            result => return result,
        }
    }
    change()
}

/// 先写到旁边的临时文件再换过去，写到一半出错也不会留下半个文件；保留原来的权限（里面可能有登录信息）。
/// `before` 是读到的原文：换过去之前再读一遍，变了就报 [`Changed`]。
/// 文件是软链接时（dotfiles 管理的配置）改它指向的文件，不把链接换成普通文件。
fn replace(file: &Path, before: &str, content: &str) -> Result<()> {
    let file = &fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let dir = file.parent().context("config file has no parent")?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(content.as_bytes())?;
    if let Ok(meta) = fs::metadata(file) {
        fs::set_permissions(temp.path(), meta.permissions())?;
    }
    let now = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", file.display())),
    };
    if now != before {
        return Err(Changed.into());
    }
    temp.persist(file).map_err(|err| err.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(key: &str) -> TrustedList {
        TrustedList { key: key.into() }
    }

    /// 读了以后 Agent 又写了这个文件：不盖掉它写的，重读再改。
    #[test]
    fn does_not_overwrite_a_concurrent_change() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        fs::write(&file, r#"{"a": 1}"#).unwrap();
        let err = replace(&file, r#"{"a": 0}"#, "{}").unwrap_err();
        assert!(err.is::<Changed>());
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"a": 1}"#, "没动");
        let tries = std::cell::Cell::new(0);
        retrying(|| {
            tries.set(tries.get() + 1);
            if tries.get() < 3 {
                return Err(Changed.into());
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(tries.get(), 3);
    }

    /// 配置文件是软链接：改链接指向的文件，链接还在。
    #[cfg(unix)]
    #[test]
    fn keeps_a_symlinked_config() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles.json");
        fs::write(&real, "{}").unwrap();
        let link = dir.path().join(".claude.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        ClaudeJson.grant(&link, Path::new("/w/shop/1-x")).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        let config: Value = serde_json::from_str(&fs::read_to_string(&real).unwrap()).unwrap();
        assert_eq!(config["projects"]["/w/shop/1-x"]["hasTrustDialogAccepted"], true);
    }

    #[test]
    fn claude_trust_is_added_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        let before = r#"{"numStartups": 3, "projects": {"/a": {"hasTrustDialogAccepted": false}}, "z": 1}"#;
        fs::write(&file, before).unwrap();
        let wt = Path::new("/w/shop/1-x");
        ClaudeJson.grant(&file, wt).unwrap();
        let config: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(config["projects"]["/w/shop/1-x"]["hasTrustDialogAccepted"], true);
        assert_eq!((config["numStartups"].as_u64(), config["z"].as_u64()), (Some(3), Some(1)), "别的不动");
        let keys: Vec<&String> = config.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["numStartups", "projects", "z"], "顺序也不变");
        // 用户说过不信任的，不替他改。
        ClaudeJson.grant(&file, Path::new("/a")).unwrap();
        let config: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(config["projects"]["/a"]["hasTrustDialogAccepted"], false);

        ClaudeJson.revoke(&file, wt, true).unwrap();
        let config: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert!(config["projects"].get("/w/shop/1-x").is_none());
        // 没装过、文件不在：什么也不做。
        ClaudeJson.grant(&dir.path().join("none.json"), wt).unwrap();
        assert!(!dir.path().join("none.json").exists());
    }

    #[test]
    fn antigravity_trust_is_added_once_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, r#"{"trustedWorkspaces": ["/home/me/app"], "theme": "dark"}"#).unwrap();
        let wt = Path::new("/w/shop/1-x");
        list("trustedWorkspaces").grant(&file, wt).unwrap();
        list("trustedWorkspaces").grant(&file, wt).unwrap();
        let config: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(config["trustedWorkspaces"], serde_json::json!(["/home/me/app", "/w/shop/1-x"]));
        assert_eq!(config["theme"], "dark", "别的不动");
        list("trustedWorkspaces").revoke(&file, wt, true).unwrap();
        let config: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(config["trustedWorkspaces"], serde_json::json!(["/home/me/app"]), "用户自己的留着");
        // 没装过、文件不在：什么也不做。
        list("trustedWorkspaces").grant(&dir.path().join("none.json"), wt).unwrap();
        assert!(!dir.path().join("none.json").exists());
    }

    /// The user turned the trust off while the task ran: closing it keeps their decision, whether Duolo had made
    /// the project entry or only added the trust to it.
    #[test]
    fn claude_trust_turned_off_by_the_user_stays() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        let wt = Path::new("/w/shop/1-x");
        for created in [true, false] {
            let off = serde_json::json!({"projects": {"/w/shop/1-x": {"hasTrustDialogAccepted": false, "x": 1}}});
            fs::write(&file, off.to_string()).unwrap();
            ClaudeJson.revoke(&file, wt, created).unwrap();
            let after: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
            assert_eq!(after, off, "created: {created}");
        }
    }

    /// Copilot's config.json starts with comment lines saying it is managed; they stay where they are.
    #[test]
    fn copilot_trust_keeps_the_comment_header() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        let header = "// User settings belong in settings.json.\n// This file is managed automatically.\n";
        fs::write(&file, format!("{header}{{\n  \"firstLaunchAt\": \"2026-08-17T02:46:42.962Z\"\n}}\n")).unwrap();
        let wt = Path::new("/w/shop/1-x");
        list("trustedFolders").grant(&file, wt).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with(header), "{text}");
        let config: Value = serde_json::from_str(split_header(&text).1).unwrap();
        assert_eq!(config["trustedFolders"], serde_json::json!(["/w/shop/1-x"]));
        assert_eq!(config["firstLaunchAt"], "2026-08-17T02:46:42.962Z");
        list("trustedFolders").revoke(&file, wt, true).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with(header));
        assert_eq!(
            serde_json::from_str::<Value>(split_header(&text).1).unwrap()["trustedFolders"],
            serde_json::json!([])
        );
    }

    #[test]
    fn verbatim_windows_paths_are_written_plainly() {
        assert_eq!(plain_windows_path(r"\\?\C:\Users\Me\shop").as_deref(), Some(r"C:\Users\Me\shop"));
        assert_eq!(plain_windows_path(r"\\?\UNC\nas\work\shop").as_deref(), Some(r"\\nas\work\shop"));
        assert_eq!(plain_windows_path(r"C:\Users\Me"), None);
        assert_eq!(plain_windows_path("/w/shop"), None);
        // Kimi's record name for the folder then matches the one it makes for `C:\…`.
        let folder = Path::new("/k");
        let plain = plain_windows_path(r"\\?\C:\Users\Me\Shop").unwrap();
        assert_eq!(
            KimiRecords::record(folder, Path::new(&plain)).0,
            KimiRecords::record(folder, Path::new(r"C:\Users\Me\Shop")).0
        );
    }

    #[test]
    fn trust_levels_respect_a_distrusted_folder() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".gemini/trustedFolders.json");
        let wt = Path::new("/w/shop/1-x");
        // Not set up yet (no .gemini folder): nothing written.
        assert_eq!(TrustLevels.grant(&file, wt).unwrap(), Granted::Nothing);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        // Set up, no file yet: created with the task's folder.
        assert_eq!(TrustLevels.grant(&file, wt).unwrap(), Granted::Created);
        let read = || serde_json::from_str::<Value>(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(read()["/w/shop/1-x"], "TRUST_FOLDER");
        TrustLevels.revoke(&file, wt, true).unwrap();
        assert_eq!(read(), serde_json::json!({}));
        // The user distrusts the folder the tasks live in: it stays that way, nothing is added.
        fs::write(&file, r#"{"/w/shop": "DO_NOT_TRUST", "/home/me/app": "TRUST_FOLDER"}"#).unwrap();
        assert_eq!(TrustLevels.grant(&file, wt).unwrap(), Granted::Nothing);
        assert!(read().get("/w/shop/1-x").is_none());
        // A parent trusted through TRUST_PARENT already covers it.
        fs::write(&file, r#"{"/w/shop/1-x/sub": "TRUST_PARENT"}"#).unwrap();
        assert_eq!(TrustLevels.grant(&file, wt).unwrap(), Granted::Nothing);
        // A sibling with a longer name is not a parent.
        fs::write(&file, r#"{"/w/shop/1": "DO_NOT_TRUST"}"#).unwrap();
        assert_eq!(TrustLevels.grant(&file, wt).unwrap(), Granted::Created);
        // The user's own TRUST_FOLDER record for the folder is not taken away by revoke when not added by us
        // (the engine only revokes what grant reported adding).
    }

    /// The naming was checked against the record Kimi Code 2.9.0 wrote itself after "Trust and continue".
    #[test]
    fn kimi_trust_is_one_record_per_folder() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join(".kimi-code/workspace-trust");
        let name = |dir: &str| KimiRecords::record(&folder, Path::new(dir)).0.file_name().unwrap().to_owned();
        assert_eq!(name("/w/shop/1-fix-login"), "wd_1-fix-login_619bcd5f389d");
        assert_eq!(name("/"), "wd_workspace_e3b0c44298fc");
        assert_eq!(name("C:\\Users\\Me\\Shop\\"), "wd_shop_bbd08466341f", "no case on Windows");
        assert!(name("/w/My  Shop!").to_str().unwrap().starts_with("wd_my-shop_"));
        let wt = Path::new("/w/shop/1-fix-login");
        // Not set up yet: nothing is written.
        KimiRecords.grant(&folder, wt).unwrap();
        assert!(!folder.exists());

        fs::create_dir_all(home.path().join(".kimi-code")).unwrap();
        KimiRecords.grant(&folder, wt).unwrap();
        let record = folder.join("wd_1-fix-login_619bcd5f389d");
        let written: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
        assert_eq!(written["root"], wt.display().to_string());
        assert!(written["trustedAt"].as_u64().unwrap() > 0);
        // A record already there (Kimi's own, or the user's) is left alone.
        fs::write(&record, r#"{"root":"/elsewhere","trustedAt":1}"#).unwrap();
        KimiRecords.grant(&folder, wt).unwrap();
        KimiRecords.revoke(&folder, wt, true).unwrap();
        assert_eq!(fs::read_to_string(&record).unwrap(), r#"{"root":"/elsewhere","trustedAt":1}"#);
        fs::remove_file(&record).unwrap();
        KimiRecords.grant(&folder, wt).unwrap();
        KimiRecords.revoke(&folder, wt, true).unwrap();
        assert!(!record.exists());
    }

    #[cfg(unix)]
    #[test]
    fn keeps_the_file_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        fs::write(&file, "{}").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        ClaudeJson.grant(&file, Path::new("/w")).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn codex_trust_is_appended_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        let before = "model = \"x\" # mine\n\n[projects.\"/a\"]\ntrust_level = \"untrusted\"\n";
        fs::write(&file, before).unwrap();
        let repo = Path::new("/w/shop \"q\"");
        CodexToml.grant(&file, repo).unwrap();
        CodexToml.grant(&file, repo).unwrap();
        CodexToml.grant(&file, Path::new("/a")).unwrap();
        let after = fs::read_to_string(&file).unwrap();
        assert!(after.starts_with(before.trim_end()), "原来的内容一字不改：{after}");
        let config: toml::Table = after.parse().unwrap();
        assert_eq!(config["projects"]["/w/shop \"q\""]["trust_level"].as_str(), Some("trusted"));
        assert_eq!(config["projects"]["/a"]["trust_level"].as_str(), Some("untrusted"), "用户的决定不改");
        assert_eq!(after.matches("[projects.").count(), 2, "只加一次");
        // 还没有配置文件：建一个。
        let fresh = dir.path().join("sub/config.toml");
        CodexToml.grant(&fresh, repo).unwrap();
        assert!(fs::read_to_string(&fresh).unwrap().contains("trust_level = \"trusted\""));
    }
}
