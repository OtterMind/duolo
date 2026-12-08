//! The `duolo-image://` protocol: images sent with messages (`attachments/`, see docs/design/attachments.md),
//! shown in the chat. Only `<id>.<ext>` names of the kind Duolo saves: nothing else in the data folder.

use duolo_core::{Image, Paths};
use tauri::http::{header, Request, Response, StatusCode};

/// URLs are `duolo-image://localhost/<id>.<ext>` on macOS and Linux and `http://duolo-image.localhost/<id>.<ext>`
/// on Windows.
pub const SCHEME: &str = "duolo-image";

pub fn respond(paths: &Paths, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let name = request.uri().path().trim_start_matches('/');
    let mime = name.rsplit_once('.').and_then(|(id, ext)| {
        let mime = Image::TYPES.iter().find(|(_, e)| *e == ext)?.0;
        Image::valid_id(id).then_some(mime)
    });
    let Some(mime) = mime else { return status(StatusCode::NOT_FOUND) };
    let Ok(body) = std::fs::read(paths.attachments().join(name)) else { return status(StatusCode::NOT_FOUND) };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        // An image never changes: its id is new for each.
        .header(header::CACHE_CONTROL, "max-age=31536000, immutable")
        .body(body)
        .unwrap_or_else(|_| status(StatusCode::INTERNAL_SERVER_ERROR))
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = code;
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(paths: &Paths, path: &str) -> Response<Vec<u8>> {
        respond(paths, &Request::builder().uri(format!("duolo-image://localhost{path}")).body(Vec::new()).unwrap())
    }

    #[test]
    fn serves_only_saved_images() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::at(root.path());
        std::fs::create_dir_all(paths.attachments()).unwrap();
        std::fs::write(paths.attachments().join("0123456789abcdef.png"), b"png").unwrap();
        std::fs::write(root.path().join("config.toml"), b"secret").unwrap();
        let image = get(&paths, "/0123456789abcdef.png");
        assert_eq!((image.status(), image.body().as_slice()), (StatusCode::OK, &b"png"[..]));
        assert_eq!(image.headers()[header::CONTENT_TYPE], "image/png");
        for path in ["/../config.toml", "/%2E%2E/config.toml", "/config.toml", "/short.png", "/0123456789abcdef.svg"] {
            assert_eq!(get(&paths, path).status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
}
