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
    fn grant(&self, file: &Path, dir: &Path) -> Result<()>;
    /// Removes the record for `dir`, whatever it says, once the folder is gone (its task was closed): nothing is
    /// left to trust or distrust there, so whose record it was does not matter.
    fn forget(&self, file: &Path, dir: &Path) -> Result<()>;
}

/// 按名字找写法。`json-list` is the common one (a JSON array of folders under `key`) and needs `key`.
pub(crate) fn store(name: &str, key: Option<&str>) -> Option<Box<dyn Store>> {
    match (name, key) {
        ("claude", _) => Some(Box::new(ClaudeJson)),
        ("codex", _) => Some(Box::new(CodexToml)),
        ("grok", _) => Some(Box::new(GrokFolders)),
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
    match duolo_core::paths::plain_windows_path(&real.display().to_string()) {
        Some(plain) => PathBuf::from(plain),
        None => real,
    }
}

/// Claude Code：JSON 文件里 `projects."<路径>".hasTrustDialogAccepted`。
#[derive(Debug)]
struct ClaudeJson;

impl Store for ClaudeJson {
    fn grant(&self, file: &Path, dir: &Path) -> Result<()> {
        let Some((text, mut config)) = read_json(file)? else { return Ok(()) };
        let key = claude_key(dir);
        let Some(projects) =
            config.as_object_mut().map(|c| c.entry("projects").or_insert_with(|| Value::Object(Default::default())))
        else {
            return Ok(());
        };
        let Some(projects) = projects.as_object_mut() else { return Ok(()) };
        let entry = projects.entry(key).or_insert_with(|| Value::Object(Default::default()));
        let Some(entry) = entry.as_object_mut() else { return Ok(()) };
        // Claude Code files a folder under `false` itself when it first starts there, before anyone answers (and
        // answering no only quits), so `false` is no decision of the user's: kept as it is, a race with another
        // Claude rewriting the file would leave the question asked at every start.
        if entry.get("hasTrustDialogAccepted") == Some(&Value::Bool(true)) {
            return Ok(());
        }
        entry.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
        replace(file, &text, &serde_json::to_string_pretty(&config)?)
    }

    /// The whole project entry: what Claude Code kept in it was about the folder that is gone. Also the entry an
    /// older Duolo filed under the backslash form on Windows.
    fn forget(&self, file: &Path, dir: &Path) -> Result<()> {
        let Some((text, mut config)) = read_json(file)? else { return Ok(()) };
        let Some(projects) = config.get_mut("projects").and_then(Value::as_object_mut) else { return Ok(()) };
        let mut removed = false;
        for key in [claude_key(dir), dir.display().to_string()] {
            removed |= projects.shift_remove(&key).is_some();
        }
        if removed {
            replace(file, &text, &serde_json::to_string_pretty(&config)?)?;
        }
        Ok(())
    }
}

/// The key Claude Code files a folder under: on Windows it writes the path with forward slashes (`C:/Users/…`),
/// and a backslash key is never matched, so the trust question would still be asked.
fn claude_key(dir: &Path) -> String {
    forward_slashes(&dir.display().to_string(), cfg!(windows))
}

fn forward_slashes(path: &str, windows: bool) -> String {
    if windows {
        path.replace('\\', "/")
    } else {
        path.to_string()
    }
}

/// `json-list`: a JSON array of trusted folders under `key`, by exact path (a parent folder does not count, as in
/// Orca). Comment lines at the top (Copilot marks its config.json as managed that way) are kept as they are.
#[derive(Debug)]
struct TrustedList {
    key: String,
}

impl Store for TrustedList {
    fn grant(&self, file: &Path, dir: &Path) -> Result<()> {
        let Some((text, mut config)) = read_json(file)? else { return Ok(()) };
        let key = dir.display().to_string();
        let Some(list) = config
            .as_object_mut()
            .map(|c| c.entry(self.key.as_str()).or_insert_with(|| Value::Array(Vec::new())))
            .and_then(Value::as_array_mut)
        else {
            return Ok(());
        };
        if list.iter().any(|e| e.as_str() == Some(key.as_str())) {
            return Ok(());
        }
        list.push(Value::String(key));
        replace(file, &text, &with_header(&text, &config)?)
    }

    fn forget(&self, file: &Path, dir: &Path) -> Result<()> {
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
    fn grant(&self, file: &Path, dir: &Path) -> Result<()> {
        let (text, mut config) = match read_json(file)? {
            Some(found) => found,
            None if file.exists() => return Ok(()),
            None if file.parent().is_some_and(Path::is_dir) => (String::new(), Value::Object(Default::default())),
            None => return Ok(()),
        };
        let Some(rules) = config.as_object_mut() else { return Ok(()) };
        if Self::covered(rules, dir) {
            return Ok(());
        }
        rules.insert(dir.display().to_string(), Value::String("TRUST_FOLDER".into()));
        replace(file, &text, &serde_json::to_string_pretty(&config)?)
    }

    /// A `TRUST_FOLDER` rule for exactly that folder. Others stay: `TRUST_PARENT` keyed by the folder covers its
    /// parent (and other tasks there), `DO_NOT_TRUST` is the user's say, and rules above it cover other folders.
    fn forget(&self, file: &Path, dir: &Path) -> Result<()> {
        let Some((text, mut config)) = read_json(file)? else { return Ok(()) };
        let key = dir.display().to_string();
        let Some(rules) = config.as_object_mut() else { return Ok(()) };
        if rules.get(&key).and_then(Value::as_str) != Some("TRUST_FOLDER") {
            return Ok(());
        }
        if rules.shift_remove(&key).is_some() {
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
    fn grant(&self, file: &Path, dir: &Path) -> Result<()> {
        if !file.parent().is_some_and(Path::is_dir) {
            return Ok(());
        }
        let (record, root) = Self::record(file, dir);
        if record.exists() {
            return Ok(());
        }
        fs::create_dir_all(file)?;
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let content = serde_json::json!({ "root": root, "trustedAt": at.as_millis() as u64 }).to_string();
        let mut temp = tempfile::NamedTempFile::new_in(file)?;
        temp.write_all(content.as_bytes())?;
        temp.persist_noclobber(&record).map_err(|err| err.error)?;
        Ok(())
    }

    /// Only a record for exactly this folder is removed.
    fn forget(&self, file: &Path, dir: &Path) -> Result<()> {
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
    fn grant(&self, file: &Path, dir: &Path) -> Result<()> {
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err).with_context(|| format!("cannot read {}", file.display())),
        };
        let Ok(config) = text.parse::<toml::Table>() else { return Ok(()) };
        let key = dir.display().to_string();
        let known = config.get("projects").and_then(toml::Value::as_table).is_some_and(|p| p.contains_key(&key));
        if known {
            return Ok(());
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
        replace(file, &text, &updated)
    }

    /// 信任的是主仓库（用户的项目），不删。
    fn forget(&self, _file: &Path, _dir: &Path) -> Result<()> {
        Ok(())
    }
}

/// Grok: `[folders."<path>"] trusted = true` with `decided_at` (Unix seconds) in a TOML file of its own. A record
/// is appended at the end and later removed as written; nothing else in the file changes, and a folder the user
/// already decided on (trusted or not) is left as it is.
#[derive(Debug)]
struct GrokFolders;

impl GrokFolders {
    fn header(dir: &Path) -> String {
        format!("[folders.{}] # duolo-task", toml::Value::String(dir.display().to_string()))
    }

    fn read(file: &Path) -> Result<String> {
        match fs::read_to_string(file) {
            Ok(text) => Ok(text),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(err) => Err(err).with_context(|| format!("cannot read {}", file.display())),
        }
    }
}

impl Store for GrokFolders {
    fn grant(&self, file: &Path, dir: &Path) -> Result<()> {
        let text = Self::read(file)?;
        let Ok(config) = text.parse::<toml::Table>() else { return Ok(()) };
        let key = dir.display().to_string();
        if config.get("folders").and_then(toml::Value::as_table).is_some_and(|f| f.contains_key(&key)) {
            return Ok(());
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut updated = text.trim_end_matches('\n').to_string();
        if !updated.is_empty() {
            updated.push_str("\n\n");
        }
        updated.push_str(&format!("{}\ntrusted = true\ndecided_at = {now}\n", Self::header(dir)));
        // Inline tables cannot be extended by adding a section.
        if updated.parse::<toml::Table>().is_err() {
            return Ok(());
        }
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        replace(file, &text, &updated)
    }

    /// Only remove an unchanged trust entry with Duolo's marker. Keep adjacent comments and user entries.
    fn forget(&self, file: &Path, dir: &Path) -> Result<()> {
        let text = Self::read(file)?;
        let header = Self::header(dir);
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let Some(start) = lines.iter().position(|l| l.trim() == header) else { return Ok(()) };
        let Some([trusted, decided]) = lines.get(start + 1..start + 3) else { return Ok(()) };
        if trusted.trim() != "trusted = true"
            || decided.trim().strip_prefix("decided_at = ").and_then(|v| v.parse::<u64>().ok()).is_none()
        {
            return Ok(());
        }
        let mut kept = lines[..start].to_vec();
        if kept.last() == Some(&"\n") {
            kept.pop();
        }
        kept.extend_from_slice(&lines[start + 3..]);
        let updated = kept.concat();
        if updated.parse::<toml::Table>().is_err() {
            return Ok(());
        }
        replace(file, &text, &updated)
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
pub(crate) fn replace(file: &Path, before: &str, content: &str) -> Result<()> {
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
        // A folder Claude Code filed under `false` before anyone answered is trusted too; what else it keeps stays.
        assert_eq!(config["projects"]["/a"]["hasTrustDialogAccepted"], false, "another folder is left alone");
        ClaudeJson.grant(&file, Path::new("/a")).unwrap();
        let config: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(config["projects"]["/a"]["hasTrustDialogAccepted"], true);
        let text = fs::read_to_string(&file).unwrap();
        ClaudeJson.grant(&file, Path::new("/a")).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), text, "already trusted: the file is not written again");

        ClaudeJson.forget(&file, wt).unwrap();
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
        list("trustedWorkspaces").forget(&file, wt).unwrap();
        let config: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(config["trustedWorkspaces"], serde_json::json!(["/home/me/app"]), "用户自己的留着");
        // 没装过、文件不在：什么也不做。
        list("trustedWorkspaces").grant(&dir.path().join("none.json"), wt).unwrap();
        assert!(!dir.path().join("none.json").exists());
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
        list("trustedFolders").forget(&file, wt).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with(header));
        assert_eq!(
            serde_json::from_str::<Value>(split_header(&text).1).unwrap()["trustedFolders"],
            serde_json::json!([])
        );
    }

    #[test]
    fn claude_keys_use_forward_slashes_on_windows() {
        assert_eq!(forward_slashes(r"D:\DuoloQA\wt\shop\1-x", true), "D:/DuoloQA/wt/shop/1-x");
        assert_eq!(forward_slashes(r"\\nas\work\shop", true), "//nas/work/shop");
        assert_eq!(forward_slashes(r"/w/odd\name", false), r"/w/odd\name");
    }

    #[test]
    fn verbatim_windows_paths_name_kimi_records_plainly() {
        // Kimi's record name for the folder then matches the one it makes for `C:\…`.
        let folder = Path::new("/k");
        let plain = duolo_core::paths::plain_windows_path(r"\\?\C:\Users\Me\Shop").unwrap();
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
        let read = || serde_json::from_str::<Value>(&fs::read_to_string(&file).unwrap()).unwrap();
        // Not set up yet (no .gemini folder): nothing written.
        TrustLevels.grant(&file, wt).unwrap();
        assert!(!file.exists());
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        // Set up, no file yet: created with the task's folder.
        TrustLevels.grant(&file, wt).unwrap();
        assert_eq!(read()["/w/shop/1-x"], "TRUST_FOLDER");
        TrustLevels.forget(&file, wt).unwrap();
        assert_eq!(read(), serde_json::json!({}));
        // The user distrusts the folder the tasks live in: it stays that way, nothing is added, and forgetting
        // the task's folder leaves that rule.
        let distrusted = serde_json::json!({"/w/shop": "DO_NOT_TRUST", "/home/me/app": "TRUST_FOLDER"});
        fs::write(&file, distrusted.to_string()).unwrap();
        TrustLevels.grant(&file, wt).unwrap();
        TrustLevels.forget(&file, wt).unwrap();
        assert_eq!(read(), distrusted);
        // A parent trusted through TRUST_PARENT already covers it.
        fs::write(&file, r#"{"/w/shop/1-x/sub": "TRUST_PARENT"}"#).unwrap();
        TrustLevels.grant(&file, wt).unwrap();
        assert!(read().get("/w/shop/1-x").is_none());
        // TRUST_PARENT keyed by the task's folder trusts the folder above, for other tasks too: forgetting the
        // task's folder leaves it, and an explicit distrust of the folder as well.
        for rules in [r#"{"/w/shop/1-x": "TRUST_PARENT"}"#, r#"{"/w/shop/1-x": "DO_NOT_TRUST"}"#] {
            fs::write(&file, rules).unwrap();
            TrustLevels.forget(&file, wt).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), rules);
        }
        // A sibling with a longer name is not a parent.
        fs::write(&file, r#"{"/w/shop/1": "DO_NOT_TRUST"}"#).unwrap();
        TrustLevels.grant(&file, wt).unwrap();
        assert_eq!(read()["/w/shop/1-x"], "TRUST_FOLDER");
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
        KimiRecords.forget(&folder, wt).unwrap();
        assert_eq!(fs::read_to_string(&record).unwrap(), r#"{"root":"/elsewhere","trustedAt":1}"#);
        fs::remove_file(&record).unwrap();
        KimiRecords.grant(&folder, wt).unwrap();
        KimiRecords.forget(&folder, wt).unwrap();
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
    fn grok_trust_is_added_once_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("trusted_folders.toml");
        let before = "# mine\n[folders.\"/a\"]\ntrusted = false\ndecided_at = 1\n";
        fs::write(&file, before).unwrap();
        let task = Path::new("/w/shop \"q\"");
        GrokFolders.grant(&file, task).unwrap();
        GrokFolders.grant(&file, task).unwrap();
        GrokFolders.grant(&file, Path::new("/a")).unwrap();
        let after = fs::read_to_string(&file).unwrap();
        assert!(after.starts_with(before.trim_end()), "the user's lines stay: {after}");
        let config: toml::Table = after.parse().unwrap();
        assert_eq!(config["folders"]["/w/shop \"q\""]["trusted"].as_bool(), Some(true));
        assert!(config["folders"]["/w/shop \"q\""]["decided_at"].as_integer().is_some_and(|t| t > 1));
        assert_eq!(config["folders"]["/a"]["trusted"].as_bool(), Some(false), "the user's decision stays");
        assert_eq!(after.matches("[folders.").count(), 2, "added once");
        GrokFolders.forget(&file, task).unwrap();
        GrokFolders.forget(&file, Path::new("/a")).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), before, "only Duolo's record goes");
        let existing = before.replace("false", "true");
        fs::write(&file, &existing).unwrap();
        GrokFolders.grant(&file, Path::new("/a")).unwrap();
        GrokFolders.forget(&file, Path::new("/a")).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), existing);
        let fresh = dir.path().join("sub/trusted_folders.toml");
        GrokFolders.grant(&fresh, task).unwrap();
        GrokFolders.forget(&fresh, task).unwrap();
        assert_eq!(fs::read_to_string(&fresh).unwrap(), "");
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
