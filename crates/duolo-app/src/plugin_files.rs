//! The `duolo-plugin://` protocol: files from plugin folders (wallpapers, sounds), served to the UI.
//! Which files may be served is decided by `duolo_plugin_host::files`; this only answers requests.

use std::io::{Read, Seek, SeekFrom};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use duolo_core::Paths;
use duolo_plugin_host::files::{byte_range, content_type, plugin_file, split_request, FileError};
use duolo_plugin_host::Registry;
use tauri::http::{header, Request, Response, StatusCode};

/// How long a read of the plugin folders is reused. A video asks for many ranges in a row; a plugin turned
/// off or removed stops being served within this time.
const REUSE: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub struct PluginFiles {
    paths: Paths,
    safe: bool,
    cache: Mutex<Option<(Instant, Registry)>>,
}

impl PluginFiles {
    pub fn new(paths: Paths, safe: bool) -> Self {
        Self { paths, safe, cache: Mutex::new(None) }
    }

    fn registry(&self) -> Registry {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        match cache.as_ref() {
            Some((at, registry)) if at.elapsed() < REUSE => registry.clone(),
            _ => {
                let registry = Registry::for_mode(&self.paths, self.safe, crate::plugins::builtins());
                *cache = Some((Instant::now(), registry.clone()));
                registry
            }
        }
    }

    pub fn respond(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let Some((plugin, file)) = split_request(request.uri().path()) else { return status(StatusCode::NOT_FOUND) };
        let registry = self.registry();
        let path = match plugin_file(&registry, &plugin, &file) {
            Ok(path) => path,
            Err(FileError::Outside) => return status(StatusCode::FORBIDDEN),
            Err(FileError::UnknownPlugin | FileError::NotFound) => return status(StatusCode::NOT_FOUND),
        };
        // Browsers require CORS for font faces and cross-origin image masks. Only published
        // appearance assets are public; other files keep the usual same-origin policy.
        let public_visual = registry.get(&plugin).and_then(|p| p.manifest.as_ref()).is_some_and(|m| {
            let c = &m.contributes;
            c.fonts.iter().any(|f| f.file == file) || c.icon_themes.iter().any(|t| t.icons.values().any(|f| f == &file))
        });
        let Ok(mut file) = std::fs::File::open(&path) else { return status(StatusCode::NOT_FOUND) };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let range = request.headers().get(header::RANGE).and_then(|h| h.to_str().ok()).and_then(|h| byte_range(h, len));
        let (start, end) = range.unwrap_or((0, len.saturating_sub(1)));
        let mut body = vec![0; if len == 0 { 0 } else { (end - start + 1) as usize }];
        if file.seek(SeekFrom::Start(start)).and_then(|_| file.read_exact(&mut body)).is_err() {
            return status(StatusCode::INTERNAL_SERVER_ERROR);
        }
        let builder = Response::builder()
            .header(header::CONTENT_TYPE, content_type(&path))
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CACHE_CONTROL, "no-cache");
        let builder = if public_visual { builder.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*") } else { builder };
        let builder = match range {
            Some(_) => builder
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}")),
            None => builder.status(StatusCode::OK),
        };
        builder.body(body).unwrap_or_else(|_| status(StatusCode::INTERNAL_SERVER_ERROR))
    }
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = code;
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> (tempfile::TempDir, PluginFiles) {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::at(root.path());
        let dir = paths.plugins().join("acme.sakura");
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = "schema = 1\nid = \"acme.sakura\"\nname = \"S\"\nversion = \"1.0.0\"\nexecution = \"data\"\n";
        std::fs::write(dir.join("duolo-plugin.toml"), manifest).unwrap();
        std::fs::write(dir.join("clip.mp4"), b"0123456789").unwrap();
        (root, PluginFiles::new(paths, false))
    }

    fn get(files: &PluginFiles, path: &str, range: Option<&str>) -> Response<Vec<u8>> {
        let mut request = Request::builder().uri(format!("duolo-plugin://localhost{path}"));
        if let Some(range) = range {
            request = request.header(header::RANGE, range);
        }
        files.respond(&request.body(Vec::new()).unwrap())
    }

    #[test]
    fn serves_whole_files_and_ranges() {
        let (_root, files) = files();
        let whole = get(&files, "/acme.sakura/clip.mp4", None);
        assert_eq!((whole.status(), whole.body().as_slice()), (StatusCode::OK, b"0123456789".as_slice()));
        assert_eq!(whole.headers()[header::CONTENT_TYPE], "video/mp4");
        let part = get(&files, "/acme.sakura/clip.mp4", Some("bytes=2-4"));
        assert_eq!((part.status(), part.body().as_slice()), (StatusCode::PARTIAL_CONTENT, b"234".as_slice()));
        assert_eq!(part.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
    }

    #[test]
    fn refuses_everything_else() {
        let (_root, files) = files();
        assert_eq!(get(&files, "/acme.sakura/../secret", None).status(), StatusCode::FORBIDDEN);
        assert_eq!(get(&files, "/acme.sakura/none.mp4", None).status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&files, "/acme.other/clip.mp4", None).status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&files, "/", None).status(), StatusCode::NOT_FOUND);
    }
}
