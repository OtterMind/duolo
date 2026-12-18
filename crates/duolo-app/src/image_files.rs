//! The `duolo-image://` protocol: images sent with messages (`attachments/`, see docs/design/attachments.md),
//! shown in the chat. Only `<id>.<ext>` names of the kind Duolo saves: nothing else in the data folder.

use std::time::Duration;

use base64::Engine as _;
use duolo_core::{Image, Paths};
use duolo_host::hosts::Hosts;
use serde_json::json;
use tauri::http::{header, Request, Response, StatusCode};

/// URLs are `duolo-image://localhost/<id>.<ext>` on macOS and Linux and `http://duolo-image.localhost/<id>.<ext>`
/// on Windows.
pub const SCHEME: &str = "duolo-image";

pub fn respond(paths: &Paths, hosts: Option<&Hosts>, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let name = request.uri().path().trim_start_matches('/');
    let parsed = name.rsplit_once('.').and_then(|(id, ext)| {
        let mime = Image::TYPES.iter().find(|(_, e)| *e == ext)?.0;
        Image::valid_id(id).then_some((id, ext, mime))
    });
    let Some((id, ext, mime)) = parsed else { return status(StatusCode::NOT_FOUND) };
    let local_path = paths.attachments().join(name);
    let body = match std::fs::read(&local_path) {
        Ok(bytes) => bytes,
        Err(_) => match fetch_remote_image(paths, hosts, request.uri().query(), id, ext, mime) {
            Some(bytes) => bytes,
            None => return status(StatusCode::NOT_FOUND),
        },
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        // An image never changes: its id is new for each.
        .header(header::CACHE_CONTROL, "max-age=31536000, immutable")
        .body(body)
        .unwrap_or_else(|_| status(StatusCode::INTERNAL_SERVER_ERROR))
}

fn fetch_remote_image(
    paths: &Paths,
    hosts: Option<&Hosts>,
    query: Option<&str>,
    id: &str,
    ext: &str,
    mime: &str,
) -> Option<Vec<u8>> {
    let hosts = hosts?;
    let host = query_param(query?, "host").filter(|h| !h.is_empty())?;
    let encoded =
        hosts.call_within(&host, "get_image", json!({ "id": id, "ext": ext }), Duration::from_secs(15)).ok()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded.as_str()?.trim()).ok()?;
    if bytes.len() > duolo_engine::attachments::MAX_IMAGE_BYTES || Image::sniff(&bytes) != Some(mime) {
        return None;
    }
    if std::fs::create_dir_all(paths.attachments()).is_ok() {
        let target = paths.attachments().join(format!("{id}.{ext}"));
        let partial = target.with_extension(format!("{ext}.partial.{}", std::process::id()));
        if std::fs::write(&partial, &bytes).is_ok() {
            let _ = duolo_core::store::replace_file(&partial, &target);
            let _ = std::fs::remove_file(&partial);
            let _ = std::fs::write(paths.attachments().join(format!("{id}.remote")), b"");
        }
    }
    Some(bytes)
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == key {
            return percent_decode(v);
        }
    }
    None
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let pair = [*bytes.get(i + 1)?, *bytes.get(i + 2)?];
            let hex = std::str::from_utf8(&pair).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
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
        respond(
            paths,
            None,
            &Request::builder().uri(format!("duolo-image://localhost{path}")).body(Vec::new()).unwrap(),
        )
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
