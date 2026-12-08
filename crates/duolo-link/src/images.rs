//! Images a phone sent with a command (docs/design/attachments.md): sealed on the server, opened with the key in the
//! command, checked and kept under `attachments/` before the command runs. The command then names them by id only.

use anyhow::{bail, Context, Result};
use duolo_core::{Command, Image, Paths, UserError};
use sha2::{Digest, Sha256};

use crate::crypto;

/// Where sealed images come from: the server (`Api`), or a fake in tests.
pub(crate) trait Blobs {
    fn fetch(&self, id: &str) -> Result<Vec<u8>>;
    fn delete(&self, id: &str);
}

/// Receives the images of `command` that are still sealed on the server and drops their keys. `log` hears about each.
/// An image that can't be received refuses the command: what the user sent was more than its words.
pub(crate) fn receive(
    paths: &Paths,
    blobs: &dyn Blobs,
    mut command: Command,
    log: &dyn Fn(&str),
) -> Result<Command, UserError> {
    let images = match &mut command {
        Command::SendMessage { images, .. } | Command::CreateTask { images, .. } => images,
        _ => return Ok(command),
    };
    if images.len() > Image::MAX {
        return Err(UserError::TooManyImages);
    }
    for image in images.iter_mut() {
        let Some(key) = image.key.take() else { continue };
        let started = std::time::Instant::now();
        match keep(paths, blobs, image, &key) {
            Ok(()) => log(&format!(
                "image {} {} bytes in {}ms",
                crate::log::short(&image.id),
                image.bytes,
                started.elapsed().as_millis()
            )),
            Err(err) => {
                log(&format!("image {} not received: {err:#}", crate::log::short(&image.id)));
                return Err(UserError::ImageUnavailable);
            }
        }
    }
    Ok(command)
}

/// Fetches, opens, checks and keeps one image; one kept by an earlier try of the same command is not fetched again.
fn keep(paths: &Paths, blobs: &dyn Blobs, image: &Image, key: &str) -> Result<()> {
    let path = paths.image(image).context("not an image id or type Duolo takes")?;
    if path.is_file() {
        blobs.delete(&image.id);
        return Ok(());
    }
    let key: [u8; 32] = crypto::from_base64(key)?.try_into().map_err(|_| anyhow::anyhow!("bad key"))?;
    let sealed = blobs.fetch(&image.id)?;
    let data = crypto::open_bytes(&key, &sealed, &crypto::blob_header(&image.id))?;
    if !image.sha256.is_empty() && hex(&Sha256::digest(&data)) != image.sha256.to_ascii_lowercase() {
        bail!("not the image the phone sent");
    }
    if Image::sniff(&data) != Some(image.mime.as_str()) {
        bail!("not a {}", image.mime);
    }
    std::fs::create_dir_all(paths.attachments())?;
    let partial = path.with_extension("partial");
    std::fs::write(&partial, &data)?;
    std::fs::rename(&partial, &path)?;
    blobs.delete(&image.id);
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use duolo_core::TaskId;

    use super::*;

    #[derive(Default)]
    struct Fake(Mutex<HashMap<String, Vec<u8>>>, Mutex<u32>);

    impl Blobs for Fake {
        fn fetch(&self, id: &str) -> Result<Vec<u8>> {
            *self.1.lock().unwrap() += 1;
            self.0.lock().unwrap().get(id).cloned().context("gone")
        }
        fn delete(&self, id: &str) {
            self.0.lock().unwrap().remove(id);
        }
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn sealed(blobs: &Fake, id: &str, data: &[u8]) -> Image {
        let key = crypto::random_secret();
        blobs.0.lock().unwrap().insert(id.into(), crypto::seal_bytes(&key, data, &crypto::blob_header(id)));
        Image {
            id: id.into(),
            mime: "image/png".into(),
            width: 1,
            height: 1,
            bytes: data.len() as u64,
            sha256: hex(&Sha256::digest(data)),
            key: Some(crypto::base64(&key)),
        }
    }

    fn send(images: Vec<Image>) -> Command {
        Command::SendMessage { task: TaskId(1), text: "look".into(), images }
    }

    #[test]
    fn keeps_sealed_images_and_drops_their_keys() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let blobs = Fake::default();
        let image = sealed(&blobs, "0123456789abcdef", PNG);
        let received = receive(&paths, &blobs, send(vec![image.clone()]), &|_| {}).unwrap();
        let Command::SendMessage { images, .. } = &received else { panic!() };
        assert_eq!(images[0].key, None, "the key isn't kept");
        assert_eq!(std::fs::read(paths.image(&image).unwrap()).unwrap(), PNG);
        assert!(blobs.0.lock().unwrap().is_empty(), "deleted from the server");

        // The same command again (its answer was lost): kept already, not fetched.
        receive(&paths, &blobs, send(vec![image]), &|_| {}).unwrap();
        assert_eq!(*blobs.1.lock().unwrap(), 1);
    }

    #[test]
    fn refuses_images_that_are_not_what_was_sent() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let blobs = Fake::default();
        let mut wrong_hash = sealed(&blobs, "aaaaaaaaaaaaaaaa", PNG);
        wrong_hash.sha256 = "00".repeat(32);
        let not_png = sealed(&blobs, "bbbbbbbbbbbbbbbb", b"#!/bin/sh\nrm -rf /");
        let mut swapped = sealed(&blobs, "cccccccccccccccc", PNG);
        swapped.id = "dddddddddddddddd".into();
        // The server hands over another image's sealed bytes under this id.
        let other = blobs.0.lock().unwrap()["cccccccccccccccc"].clone();
        blobs.0.lock().unwrap().insert(swapped.id.clone(), other);
        let mut outside = sealed(&blobs, "eeeeeeeeeeeeeeee", PNG);
        outside.id = "../../config".into();
        for image in [wrong_hash, not_png, swapped, outside] {
            let id = image.id.clone();
            assert_eq!(
                receive(&paths, &blobs, send(vec![image]), &|_| {}).unwrap_err(),
                UserError::ImageUnavailable,
                "{id}"
            );
        }
        assert!(
            !paths.attachments().exists()
                || std::fs::read_dir(paths.attachments())
                    .unwrap()
                    .all(|e| { e.unwrap().path().extension().is_some_and(|x| x == "partial") })
        );
    }
}
