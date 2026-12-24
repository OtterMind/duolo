//! Files shown in the side panel: what a file is (text, something to preview, or neither), and the
//! `duolo-preview://` protocol that serves an HTML page, an image and what they refer to.
//!
//! A page can come from an agent or a stranger's repository. The UI shows it in a sandboxed frame without scripts;
//! here only web file types inside the folder of a file the user opened are served, under a token nobody can guess.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use duolo_host::view::{DocumentText, DocumentView, Preview};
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
        let target = if !exact || path.starts_with('/') || Path::new(path).is_absolute() {
            document_path(path, base, distro)?
        } else if cfg!(windows) {
            document_path(&format!("./{path}"), worktree, distro)?
        } else {
            Path::new(worktree).join(path).canonicalize()?
        };
        let root = document_path(worktree, worktree, distro).ok();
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
