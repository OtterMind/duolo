//! Files that plugins ship (wallpapers, sounds, icons), served to the UI as `duolo-plugin://` URLs.
//!
//! Only files inside the folder of a plugin that is working and on. The path is checked twice: as written
//! (relative, no `..`), and again after resolving links, so a link inside the folder cannot point outside it.
//! Built-ins have no folder, so they have no files.

use std::path::{Component, Path, PathBuf};

use crate::registry::Registry;

/// The URI scheme. URLs are `duolo-plugin://localhost/<plugin id>/<path>` on macOS and Linux and
/// `http://duolo-plugin.localhost/<plugin id>/<path>` on Windows (how WebView2 serves custom schemes);
/// either way the request path is `/<plugin id>/<path>`.
pub const SCHEME: &str = "duolo-plugin";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileError {
    /// No working, enabled plugin with that id, or one without a folder (a built-in).
    UnknownPlugin,
    /// The path is empty, absolute, has `..`, or leaves the folder after resolving links.
    Outside,
    NotFound,
}

/// Splits a request path `/<plugin id>/<percent-encoded path>` into the id and the decoded file path.
pub fn split_request(path: &str) -> Option<(String, String)> {
    let (plugin, file) = path.trim_start_matches('/').split_once('/')?;
    let file = percent_decode(file)?;
    (!plugin.is_empty() && !file.is_empty()).then(|| (plugin.to_string(), file))
}

/// The file of an active plugin at `file` (relative to its folder).
pub fn plugin_file(registry: &Registry, plugin: &str, file: &str) -> Result<PathBuf, FileError> {
    let found = registry.active().find(|p| p.id() == plugin);
    let dir = found.and_then(|p| p.dir.clone()).ok_or(FileError::UnknownPlugin)?;
    inside(&dir, file)
}

/// `file` inside `dir`, or why not.
pub fn inside(dir: &Path, file: &str) -> Result<PathBuf, FileError> {
    let relative = Path::new(file);
    // Backslashes would be separators on Windows only; refuse them everywhere so a path means one thing.
    let plain = !file.contains('\\') && relative.components().all(|c| matches!(c, Component::Normal(_)));
    if file.is_empty() || !plain {
        return Err(FileError::Outside);
    }
    let full = dir.join(relative);
    let Ok(real) = full.canonicalize() else { return Err(FileError::NotFound) };
    let Ok(root) = dir.canonicalize() else { return Err(FileError::NotFound) };
    if !real.starts_with(&root) {
        return Err(FileError::Outside);
    }
    if !real.is_file() {
        return Err(FileError::NotFound);
    }
    Ok(real)
}

/// The `Content-Type` for a file, by extension.
pub fn content_type(path: &Path) -> &'static str {
    let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    match ext.as_str() {
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "webp" => "image/webp",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

/// A `Range: bytes=…` header for a file of `len` bytes: the first and last byte to send, both included.
/// `None` for anything unusable (multiple ranges, past the end); the caller then sends the whole file.
/// Video in WebKit needs ranges to play and seek.
pub fn byte_range(header: &str, len: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || len == 0 {
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    let (start, end) = match (start.trim(), end.trim()) {
        ("", "") => return None,
        // The last N bytes.
        ("", suffix) => {
            let n: u64 = suffix.parse().ok()?;
            (len.saturating_sub(n), len - 1)
        }
        (start, "") => (start.parse().ok()?, len - 1),
        (start, end) => (start.parse().ok()?, end.parse::<u64>().ok()?.min(len - 1)),
    };
    (start <= end && start < len).then_some((start, end))
}

/// Decodes `%xx` escapes; `None` when they are malformed or the result is not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{PluginState, StateEntry};

    const THEME: &str =
        "schema = 1\nid = \"acme.sakura\"\nname = \"Sakura\"\nversion = \"1.0.0\"\nexecution = \"data\"\n";

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins").join("acme.sakura");
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("duolo-plugin.toml"), THEME).unwrap();
        std::fs::write(dir.join("assets").join("sky blue.webp"), b"img").unwrap();
        std::fs::write(root.path().join("secret.txt"), b"x").unwrap();
        (root, dir)
    }

    #[test]
    fn serves_files_inside_an_active_plugin() {
        let (root, dir) = setup();
        let registry = Registry::load_from(
            &root.path().join("plugins"),
            PluginState::default(),
            &crate::registry::test_builtins(),
        );
        let found = plugin_file(&registry, "acme.sakura", "assets/sky blue.webp").unwrap();
        assert_eq!(found, dir.join("assets/sky blue.webp").canonicalize().unwrap());
        assert_eq!(plugin_file(&registry, "acme.sakura", "assets/none.webp"), Err(FileError::NotFound));
        assert_eq!(plugin_file(&registry, "acme.sakura", "assets"), Err(FileError::NotFound), "folders are not files");
    }

    #[test]
    fn refuses_paths_that_leave_the_folder() {
        let (root, dir) = setup();
        let outside = root.path().join("secret.txt");
        assert_eq!(inside(&dir, outside.to_str().unwrap()), Err(FileError::Outside));
        for bad in
            ["", "../secret.txt", "assets/../../secret.txt", "/etc/passwd", "./duolo-plugin.toml", "assets\\x.webp"]
        {
            assert_eq!(inside(&dir, bad), Err(FileError::Outside), "{bad:?}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside, dir.join("assets/link.txt")).unwrap();
            assert_eq!(inside(&dir, "assets/link.txt"), Err(FileError::Outside), "a link pointing outside");
        }
    }

    #[test]
    fn unknown_disabled_and_built_in_plugins_have_no_files() {
        let (root, _) = setup();
        let plugins = root.path().join("plugins");
        let registry = Registry::load_from(&plugins, PluginState::default(), &crate::registry::test_builtins());
        assert_eq!(plugin_file(&registry, "acme.other", "a.webp"), Err(FileError::UnknownPlugin));
        assert_eq!(plugin_file(&registry, "duolo.theme-dark", "duolo-plugin.toml"), Err(FileError::UnknownPlugin));
        let mut state = PluginState::default();
        state.plugins.insert("acme.sakura".into(), StateEntry { enabled: Some(false), ..Default::default() });
        let registry = Registry::load_from(&plugins, state, &crate::registry::test_builtins());
        assert_eq!(plugin_file(&registry, "acme.sakura", "assets/sky blue.webp"), Err(FileError::UnknownPlugin));
    }

    #[test]
    fn splits_request_paths() {
        assert_eq!(
            split_request("/acme.sakura/assets/sky%20blue.webp"),
            Some(("acme.sakura".into(), "assets/sky blue.webp".into()))
        );
        assert_eq!(split_request("/acme.sakura/%E6%A8%B1.webp").unwrap().1, "樱.webp");
        for bad in ["/acme.sakura", "/acme.sakura/", "//x.webp", "/a.b/%zz", "/a.b/%e6"] {
            assert_eq!(split_request(bad), None, "{bad}");
        }
    }

    #[test]
    fn byte_ranges() {
        assert_eq!(byte_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(byte_range("bytes=900-", 1000), Some((900, 999)));
        assert_eq!(byte_range("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(byte_range("bytes=0-5000", 1000), Some((0, 999)), "the end is clamped");
        for bad in ["bytes=1000-", "bytes=5-1", "bytes=0-1,5-9", "items=0-1", "bytes=-", "bytes=a-b"] {
            assert_eq!(byte_range(bad, 1000), None, "{bad}");
        }
        assert_eq!(byte_range("bytes=0-", 0), None);
    }

    #[test]
    fn content_types() {
        assert_eq!(content_type(Path::new("a/B.WEBP")), "image/webp");
        assert_eq!(content_type(Path::new("x.mp4")), "video/mp4");
        assert_eq!(content_type(Path::new("ding.ogg")), "audio/ogg");
        assert_eq!(content_type(Path::new("noext")), "application/octet-stream");
    }
}
