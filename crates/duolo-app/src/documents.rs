//! Files shown and edited in the side panel and on the notes page: what a file is (text, something to preview, or
//! neither), reading it whole and saving it, making, renaming and removing files, and the `duolo-preview://` protocol
//! that serves an HTML page, an image and what they refer to.
//!
//! A page can come from an agent or a stranger's repository. The UI shows it in a sandboxed frame without scripts;
//! here only web file types inside the folder of a file the user opened are served, under a token nobody can guess.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use duolo_core::UserError;
use duolo_engine::ops::Saved;
use duolo_host::view::{DocumentText, DocumentView, EditView, Preview};
use duolo_plugin_host::files::{byte_range, content_type, inside, split_request, FileError};
use tauri::http::{header, Request, Response, StatusCode};

use crate::platform::document_path;

pub const SCHEME: &str = "duolo-preview";

const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// How many folders stay served: more than anyone has open, so an old preview only needs opening again.
const MAX_FOLDERS: usize = 64;

/// The scheme as it is written on each system (see `pluginFileUrl` in app/src/lib/platform.ts). No scripts, frames
/// or forms, whatever the frame's sandbox says; styles, images and fonts also from the web, as reports often do.
const PAGE_POLICY: &str = "default-src 'none'; \
    img-src duolo-preview: http://duolo-preview.localhost https: http: data: blob:; \
    media-src duolo-preview: http://duolo-preview.localhost https: http: data: blob:; \
    font-src duolo-preview: http://duolo-preview.localhost https: http: data:; \
    style-src duolo-preview: http://duolo-preview.localhost https: http: data: 'unsafe-inline'; \
    form-action 'none'";

/// The folders served, each under its token.
#[derive(Debug, Clone, Default)]
pub struct Previews(Arc<Mutex<Vec<(String, PathBuf)>>>);

impl Previews {
    fn token(&self, folder: &Path) -> String {
        let mut folders = self.0.lock().unwrap_or_else(|p| p.into_inner());
        // The latest one last.
        let entry = match folders.iter().position(|(_, f)| f == folder) {
            Some(at) => folders.remove(at),
            None => (uuid::Uuid::new_v4().simple().to_string(), folder.to_path_buf()),
        };
        let token = entry.0.clone();
        folders.push(entry);
        if folders.len() > MAX_FOLDERS {
            folders.remove(0);
        }
        token
    }

    fn folder(&self, token: &str) -> Option<PathBuf> {
        let folders = self.0.lock().unwrap_or_else(|p| p.into_inner());
        folders.iter().find(|(t, _)| t == token).map(|(_, f)| f.clone())
    }

    /// `path` (relative to `base`, the folder it was printed in) for the task working in `worktree`; `line` is in the
    /// part of a long file returned. `exact`: a relative path is a file's own in the task's folder, not one an agent
    /// wrote, so names like `10:00.txt` and `~` are taken as they are.
    pub fn view(
        &self,
        path: &str,
        base: &str,
        worktree: &str,
        distro: Option<&str>,
        line: Option<usize>,
        exact: bool,
    ) -> io::Result<DocumentView> {
        let target = if exact { own_file(path, worktree, distro)? } else { document_path(path, base, distro)? };
        let root = own_folder(worktree, distro).ok();
        let relative = root.as_deref().and_then(|root| slashed(target.strip_prefix(root).ok()?));
        let shown = relative.clone().unwrap_or_else(|| {
            let full = target.to_string_lossy().into_owned();
            // A distro's file goes by its Linux path, as the agent wrote it.
            distro.and_then(|_| duolo_host::wsl::from_unc(&full)).map_or(full, |(_, path)| path)
        });
        let mut view =
            DocumentView { path: shown, text: None, preview: None, token: None, file: None, version: String::new() };
        let meta = target.metadata()?;
        if !meta.is_file() {
            return Ok(view);
        }
        let modified =
            meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
        view.version = format!("{modified:x}-{:x}", meta.len());
        let extension = extension(&target);
        let preview = match extension.as_str() {
            "md" | "markdown" | "mdx" => Some(Preview::Markdown),
            "html" | "htm" | "xhtml" => Some(Preview::Html),
            // What every webview shows; HEIC and TIFF only open in Safari's.
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico" | "svg" => Some(Preview::Image),
            _ => None,
        };
        let picture = preview == Some(Preview::Image);
        if !picture || extension == "svg" {
            // Rich text is text only to a program.
            let text = if extension == "rtf" { None } else { duolo_engine::ops::read_text(&target, line)? };
            view.text = text.map(|t| DocumentText {
                content: t.content,
                first_line: t.first_line,
                shown_lines: t.shown_lines,
                total_lines: t.total_lines,
                truncated: t.truncated,
            });
        }
        if if picture { meta.len() <= MAX_IMAGE_BYTES } else { view.text.is_some() } {
            view.preview = preview;
        }
        if view.preview.is_some() {
            // A page in the task can use the task's files; any other only those next to it.
            let served = match (root, relative) {
                (Some(root), Some(file)) => Some((root, file)),
                _ => target
                    .parent()
                    .zip(target.file_name())
                    .map(|(dir, name)| (dir.to_path_buf(), name.to_string_lossy().into_owned())),
            };
            if let Some((folder, file)) = served {
                view.token = Some(self.token(&folder));
                view.file = Some(file);
            }
        }
        Ok(view)
    }

    pub fn respond(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let Some((token, file)) = split_request(request.uri().path()) else { return status(StatusCode::NOT_FOUND) };
        let Some(folder) = self.folder(&token) else { return status(StatusCode::NOT_FOUND) };
        let Some(mime) = web_type(Path::new(&file)) else { return status(StatusCode::FORBIDDEN) };
        let path = match inside(&folder, &file) {
            // Again on the file itself: a link `logo.png` can point at anything.
            Ok(path) if web_type(&path).is_some() => path,
            Ok(_) | Err(FileError::Outside) => return status(StatusCode::FORBIDDEN),
            Err(_) => return status(StatusCode::NOT_FOUND),
        };
        let range = request.headers().get(header::RANGE).and_then(|h| h.to_str().ok());
        serve(&path, mime, range).unwrap_or_else(|_| status(StatusCode::NOT_FOUND))
    }
}

/// The file `path` names when it comes from the file tree or a `DocumentView`: links are followed.
fn own_file(path: &str, worktree: &str, distro: Option<&str>) -> io::Result<PathBuf> {
    if !cfg!(windows) {
        // Not a path printed somewhere, which `document_path` is for: any name is one, also with a `:`.
        Path::new(worktree).join(path).canonicalize()
    } else if is_absolute(path) {
        document_path(path, worktree, distro)
    } else {
        document_path(&format!("./{path}"), worktree, distro)
    }
}

fn own_folder(folder: &str, distro: Option<&str>) -> io::Result<PathBuf> {
    if cfg!(windows) {
        document_path(folder, folder, distro)
    } else {
        Path::new(folder).canonicalize()
    }
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || Path::new(path).is_absolute()
}

/// Where a file is or is going to be, whether or not there is one. A relative `path` can't leave `worktree`; a link
/// is the link itself.
fn place(path: &str, worktree: &str, distro: Option<&str>) -> Result<PathBuf> {
    let invalid = || UserError::InvalidFileName { name: path.to_string() };
    if is_absolute(path) {
        let (folder, name) = path.trim_end_matches(SEPARATORS).rsplit_once(SEPARATORS).ok_or_else(invalid)?;
        // The top folder: `/`, `C:\`.
        let folder = if folder.is_empty() || folder.ends_with(':') { &path[..=folder.len()] } else { folder };
        return Ok(own_folder(folder, distro).map_err(|err| failed(err, path))?.join(name));
    }
    let mut target = own_folder(worktree, distro).map_err(|err| failed(err, path))?;
    for name in path.split(SEPARATORS) {
        if !usable_name(name) {
            return Err(invalid().into());
        }
        target.push(name);
    }
    Ok(target)
}

const SEPARATORS: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };

fn usable_name(name: &str) -> bool {
    if name.trim().is_empty() || name == "." || name == ".." || name.chars().any(char::is_control) {
        return false;
    }
    // Windows would take these for devices or streams, or quietly drop the end.
    let device = || {
        let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        let numbered =
            |prefix| stem.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
        matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
    };
    !cfg!(windows) || !(name.contains(['<', '>', ':', '"', '|', '?', '*']) || name.ends_with(['.', ' ']) || device())
}

fn failed(err: io::Error, path: &str) -> UserError {
    match err.kind() {
        io::ErrorKind::AlreadyExists => UserError::FileExists { path: path.into() },
        io::ErrorKind::PermissionDenied => UserError::ProjectAccessDenied { path: path.into() },
        io::ErrorKind::NotFound => UserError::CannotOpenFile { path: path.into() },
        _ => UserError::CannotSaveFile { path: path.into(), detail: err.to_string() },
    }
}

/// The whole file for the editor, `None` when it can only be shown (see `duolo_engine::ops::read_edit`).
pub fn read(path: &str, worktree: &str, distro: Option<&str>) -> Result<Option<EditView>> {
    // Rich text is text only to a program.
    if extension(Path::new(path)) == "rtf" {
        return Ok(None);
    }
    let text = own_file(path, worktree, distro).and_then(|file| duolo_engine::ops::read_edit(&file));
    let text = text.map_err(|err| failed(err, path))?;
    Ok(text.map(|t| EditView { content: t.content, version: t.version }))
}

/// Saves what the user edited; the file's version now. `known` is the version they edited: a file that is another one
/// by now is left as it is (`FileChanged`). Empty, there was none, and it is made; `None` writes anyway.
pub fn save(path: &str, worktree: &str, distro: Option<&str>, content: &str, known: Option<&str>) -> Result<String> {
    let file = match own_file(path, worktree, distro) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound && known.is_some_and(|v| !v.is_empty()) => {
            return Err(UserError::FileChanged { path: path.into() }.into());
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => place(path, worktree, distro)?,
        Err(err) => return Err(failed(err, path).into()),
    };
    match duolo_engine::ops::save_edit(&file, content, known) {
        Ok(Saved::Done(version)) => Ok(version),
        Ok(Saved::Changed) => Err(UserError::FileChanged { path: path.into() }.into()),
        Err(err) => Err(UserError::CannotSaveFile { path: path.into(), detail: format!("{err:#}") }.into()),
    }
}

/// Makes an empty file or a folder, with the folders it is in. Never touches one that is there.
pub fn create(path: &str, worktree: &str, distro: Option<&str>, folder: bool) -> Result<()> {
    let target = place(path, worktree, distro)?;
    let made = target.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
        if folder {
            std::fs::create_dir(&target)
        } else {
            std::fs::File::create_new(&target).map(drop)
        }
    });
    Ok(made.map_err(|err| failed(err, path))?)
}

/// Whether both are one name on the disk: `readme.md` and `README.md` where case doesn't count. A link and the file it
/// leads to are two.
fn same_entry(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    let same_file = {
        use std::os::unix::fs::MetadataExt;
        let id = |path: &Path| path.symlink_metadata().map(|meta| (meta.dev(), meta.ino())).ok();
        id(a).is_some() && id(a) == id(b)
    };
    // No file ids to compare there without opening both: the names decide.
    #[cfg(not(unix))]
    let same_file = true;
    same_file && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Renames or moves a file or folder; never over another one.
pub fn rename(path: &str, to: &str, worktree: &str, distro: Option<&str>) -> Result<()> {
    let from = place(path, worktree, distro)?;
    let target = place(to, worktree, distro)?;
    if target.symlink_metadata().is_ok() && (from == target || !same_entry(&from, &target)) {
        return Err(UserError::FileExists { path: to.into() }.into());
    }
    let moved = target.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(&from, &target));
    Ok(moved.map_err(|err| failed(err, path))?)
}

/// Moves a file or folder to the system's trash, where the user can get it back. A distro's files have none.
pub fn trash(path: &str, worktree: &str, distro: Option<&str>) -> Result<()> {
    let target = place(path, worktree, distro)?;
    target.symlink_metadata().map_err(|err| failed(err, path))?;
    if distro.is_some() || crate::platform::trash(&target).is_err() {
        return Err(UserError::CannotTrashFile { path: path.into() }.into());
    }
    Ok(())
}

fn serve(path: &Path, mime: &str, range: Option<&str>) -> io::Result<Response<Vec<u8>>> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let range = range.and_then(|h| byte_range(h, len));
    let mut body = Vec::new();
    if let Some((start, end)) = range {
        file.seek(SeekFrom::Start(start))?;
        file.take(end - start + 1).read_to_end(&mut body)?;
    } else {
        file.read_to_end(&mut body)?;
    }
    // Without a charset the page's own declaration counts, or else a legacy one: UTF-8 pages often declare none.
    let utf8 = mime.starts_with("text/") && range.is_none() && std::str::from_utf8(&body).is_ok();
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, if utf8 { format!("{mime}; charset=utf-8") } else { mime.to_string() })
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        // Fonts need CORS; a sandboxed frame's origin is "null".
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "null");
    if matches!(mime, "text/html" | "application/xhtml+xml" | "image/svg+xml") {
        builder = builder.header(header::CONTENT_SECURITY_POLICY, PAGE_POLICY);
    }
    if let Some((start, end)) = range {
        builder = builder
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    builder.body(body).map_err(io::Error::other)
}

/// The type of a file a page can use; `None` for all others (`.env`, keys, sources), which are not served.
fn web_type(path: &Path) -> Option<&'static str> {
    Some(match extension(path).as_str() {
        "html" | "htm" => "text/html",
        "xhtml" => "application/xhtml+xml",
        "css" => "text/css",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "json" => return None,
        _ => Some(content_type(path)).filter(|t| *t != "application/octet-stream")?,
    })
}

fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase()
}

/// A relative path with `/` on every system.
fn slashed(path: &Path) -> Option<String> {
    let parts: Option<Vec<_>> = path.components().map(|c| c.as_os_str().to_str()).collect();
    parts.map(|p| p.join("/")).filter(|p| !p.is_empty())
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = code;
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(work.join("docs/img")).unwrap();
        for (name, bytes) in [
            ("docs/page.html", &b"<h1>Hi</h1>"[..]),
            ("docs/style.css", b"h1{}"),
            ("docs/img/a b.png", b"\x89PNG\x00"),
            ("icon.svg", b"<svg/>"),
            ("README.md", b"# Hi"),
            ("Main.java", b"class Main {}"),
            ("Dockerfile", b"FROM scratch"),
            ("report.pdf", b"%PDF-1.7"),
            ("app.bin", b"\x00\x01"),
            (".env", b"SECRET=1"),
        ] {
            std::fs::write(work.join(name), bytes).unwrap();
        }
        std::fs::write(dir.path().join("report.html"), "<p>").unwrap();
        std::fs::write(dir.path().join("other.txt"), "x").unwrap();
        let work = work.to_str().unwrap().to_string();
        (dir, work)
    }

    fn get(previews: &Previews, token: &str, file: &str) -> Response<Vec<u8>> {
        let uri = format!("duolo-preview://localhost/{token}/{file}");
        previews.respond(&Request::builder().uri(uri).body(Vec::new()).unwrap())
    }

    #[test]
    fn tells_what_can_be_shown() {
        let (dir, work) = setup();
        let previews = Previews::default();
        for (file, text, preview) in [
            ("README.md", true, Some(Preview::Markdown)),
            ("docs/page.html", true, Some(Preview::Html)),
            ("docs/img/a b.png", false, Some(Preview::Image)),
            ("icon.svg", true, Some(Preview::Image)),
            ("Main.java", true, None),
            ("Dockerfile", true, None),
            ("report.pdf", false, None),
            ("app.bin", false, None),
        ] {
            let view = previews.view(file, &work, &work, None, None, false).unwrap();
            assert_eq!((view.path.as_str(), view.text.is_some(), view.preview), (file, text, preview));
            assert_eq!(view.token.is_some(), preview.is_some(), "{file}");
        }
        assert!(previews.view("docs", &work, &work, None, None, false).unwrap().text.is_none(), "a folder");
        assert!(previews.view("gone.md", &work, &work, None, None, false).is_err());
        #[cfg(unix)]
        for odd in ["10:00.txt", "~"] {
            std::fs::write(Path::new(&work).join(odd), "x").unwrap();
            assert_eq!(previews.view(odd, &work, &work, None, None, true).unwrap().path, odd);
        }
        // Printed in a subfolder, or outside the task: the path opens it again from the task's folder.
        let docs = format!("{work}/docs");
        assert_eq!(previews.view("../README.md", &docs, &work, None, None, false).unwrap().path, "README.md");
        let outside = previews.view("../other.txt", &work, &work, None, None, false).unwrap();
        assert_eq!(Path::new(&outside.path), duolo_core::paths::real(dir.path()).unwrap().join("other.txt"));
        assert!(previews.view(&outside.path, &work, &work, None, None, false).unwrap().text.is_some());
    }

    fn code<T: std::fmt::Debug>(result: Result<T>) -> &'static str {
        result.unwrap_err().downcast_ref::<UserError>().unwrap().code()
    }

    #[test]
    fn files_are_edited_made_and_renamed_inside_their_folder() {
        let (dir, work) = setup();
        let opened = read("docs/style.css", &work, None).unwrap().unwrap();
        assert_eq!(opened.content, "h1{}");
        assert!(read("app.bin", &work, None).unwrap().is_none());
        let version = save("docs/style.css", &work, None, "h2{}", Some(&opened.version)).unwrap();
        assert_ne!(version, opened.version);
        assert_eq!(code(save("docs/style.css", &work, None, "h3{}", Some(&opened.version))), "fileChanged");
        assert_eq!(std::fs::read(Path::new(&work).join("docs/style.css")).unwrap(), b"h2{}");

        create("new/deep/a.txt", &work, None, false).unwrap();
        create("new/empty", &work, None, true).unwrap();
        assert!(Path::new(&work).join("new/empty").is_dir());
        assert_eq!(code(create("README.md", &work, None, false)), "fileExists");
        for name in ["", " ", "../x.txt", "a/../../x.txt", "a//b", "./x", "new/"] {
            assert_eq!(code(create(name, &work, None, false)), "invalidFileName", "{name:?}");
        }
        assert_eq!(code(rename("README.md", "Main.java", &work, None)), "fileExists");
        assert_eq!(code(rename("README.md", "../README.md", &work, None)), "invalidFileName");
        rename("README.md", "readme.md", &work, None).unwrap();
        rename("readme.md", "notes/first.md", &work, None).unwrap();
        assert_eq!(std::fs::read(Path::new(&work).join("notes/first.md")).unwrap(), b"# Hi");

        // Gone since it was opened: only made again when the user says so. Also outside the task's folder.
        let outside = dir.path().join("other.txt");
        let name = outside.to_str().unwrap();
        let opened = read(name, &work, None).unwrap().unwrap();
        std::fs::remove_file(&outside).unwrap();
        assert_eq!(code(save(name, &work, None, "y", Some(&opened.version))), "fileChanged");
        save(name, &work, None, "y", Some("")).unwrap();
        assert_eq!(std::fs::read(&outside).unwrap(), b"y");
        // Said to be gone, but there is one again: not written over.
        assert_eq!(code(save(name, &work, None, "z", Some(""))), "fileChanged");
        assert_eq!(code(trash("gone.txt", &work, None)), "cannotOpenFile");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_never_replaces_its_file_and_names_can_have_colons() {
        let (_dir, work) = setup();
        let at = |name: &str| Path::new(&work).join(name);
        std::os::unix::fs::symlink("README.md", at("CLAUDE.md")).unwrap();
        std::os::unix::fs::symlink("README.md", at("Readme-link.md")).unwrap();
        assert_eq!(code(rename("CLAUDE.md", "README.md", &work, None)), "fileExists");
        assert_eq!(code(rename("README.md", "CLAUDE.md", &work, None)), "fileExists");
        assert_eq!(std::fs::read(at("README.md")).unwrap(), b"# Hi");
        assert!(at("CLAUDE.md").symlink_metadata().unwrap().is_symlink());

        std::fs::create_dir(at("a:b")).unwrap();
        let folder = at("a:b").to_str().unwrap().to_string();
        create("10:00.log", &folder, None, false).unwrap();
        let log = format!("{folder}/10:00.log");
        let opened = read(&log, &folder, None).unwrap().unwrap();
        save(&log, &folder, None, "x", Some(&opened.version)).unwrap();
        rename(&log, &format!("{folder}/11:00.log"), &folder, None).unwrap();
        assert_eq!(std::fs::read(at("a:b/11:00.log")).unwrap(), b"x");
    }

    #[test]
    fn serves_a_page_and_its_files_only() {
        let (dir, work) = setup();
        let previews = Previews::default();
        let page = previews.view("docs/page.html", &work, &work, None, None, false).unwrap();
        let token = page.token.unwrap();
        let html = get(&previews, &token, &page.file.unwrap());
        assert_eq!((html.status(), html.body().as_slice()), (StatusCode::OK, &b"<h1>Hi</h1>"[..]));
        assert_eq!(html.headers()[header::CONTENT_TYPE], "text/html; charset=utf-8");
        assert!(html.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().starts_with("default-src 'none'"));
        assert_eq!(get(&previews, &token, "docs/style.css").headers()[header::CONTENT_TYPE], "text/css; charset=utf-8");
        assert_eq!(get(&previews, &token, "docs/img/a%20b.png").status(), StatusCode::OK);
        for refused in [".env", "Main.java", "../report.html", "docs/%2E%2E/%2E%2E/report.html"] {
            assert_eq!(get(&previews, &token, refused).status(), StatusCode::FORBIDDEN, "{refused}");
        }
        assert_eq!(get(&previews, &token, "gone.css").status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&previews, "guess", "docs/page.html").status(), StatusCode::NOT_FOUND);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(format!("{work}/.env"), format!("{work}/fake.png")).unwrap();
            assert_eq!(get(&previews, &token, "fake.png").status(), StatusCode::FORBIDDEN);
        }
        let outside =
            previews.view(dir.path().join("report.html").to_str().unwrap(), &work, &work, None, None, false).unwrap();
        assert_eq!(outside.file.as_deref(), Some("report.html"));
        assert_ne!(outside.token.unwrap(), token);
        let again = previews.view("README.md", &work, &work, None, None, false).unwrap();
        assert_eq!(again.token.unwrap(), token, "a folder keeps its token");
    }
}
