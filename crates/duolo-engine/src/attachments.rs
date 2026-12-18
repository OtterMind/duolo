//! Images sent with messages: one file each under `attachments/`, named by the image's id (see
//! docs/design/attachments.md). Images from a phone are put there by `duolo-link`; this saves the ones picked,
//! pasted or dropped on this computer.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use duolo_core::{Image, Paths, UserError};
use sha2::{Digest, Sha256};

/// The largest image taken from this computer. The desktop scales big screenshots down before saving.
pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// An image no task has is kept this long before [`sweep`] deletes it: it may be in a draft not sent yet, or
/// received for a command another process is about to run.
pub const UNUSED_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// Reads an image file picked on this computer, at most [`MAX_IMAGE_BYTES`] of it: a bigger one is refused
/// without reading it all.
pub fn read_image_file(path: &Path) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path).map_err(|_| UserError::ImageUnavailable)?;
    let mut data = Vec::new();
    file.take(MAX_IMAGE_BYTES as u64 + 1).read_to_end(&mut data).map_err(|_| UserError::ImageUnavailable)?;
    if data.len() > MAX_IMAGE_BYTES {
        return Err(UserError::ImageUnavailable.into());
    }
    Ok(data)
}

/// Keeps `data` as a new image and returns it; refused when it's not a JPEG, PNG, WebP or GIF, or too big.
pub fn save_image(paths: &Paths, data: &[u8]) -> Result<Image> {
    let mime = Image::sniff(data).ok_or(UserError::ImageUnavailable)?;
    if data.len() > MAX_IMAGE_BYTES {
        return Err(UserError::ImageUnavailable.into());
    }
    let (width, height) = image_size(data).unwrap_or_default();
    let image = Image {
        id: uuid::Uuid::new_v4().simple().to_string(),
        mime: mime.to_string(),
        width,
        height,
        bytes: data.len() as u64,
        sha256: hex(&Sha256::digest(data)),
        key: None,
    };
    let path = paths.image(&image).context("image id")?;
    std::fs::create_dir_all(paths.attachments())?;
    // Written aside first: a half-written file never looks like the image.
    let partial = path.with_extension("partial");
    std::fs::write(&partial, data)?;
    duolo_core::store::replace_file(&partial, &path)?;
    Ok(image)
}

/// Keeps an image sent from another computer (a remote host's desktop) under its own id, once it is checked to be
/// what `image` says. One already kept is fine.
pub fn keep_image(paths: &Paths, image: &Image, data: &[u8]) -> Result<()> {
    let path = paths.image(image).ok_or(UserError::ImageUnavailable)?;
    if path.is_file() {
        return Ok(());
    }
    let same = data.len() <= MAX_IMAGE_BYTES
        && Image::sniff(data) == Some(image.mime.as_str())
        && (image.sha256.is_empty() || hex(&Sha256::digest(data)) == image.sha256.to_ascii_lowercase());
    if !same {
        return Err(UserError::ImageUnavailable.into());
    }
    std::fs::create_dir_all(paths.attachments())?;
    let partial = path.with_extension("partial");
    std::fs::write(&partial, data)?;
    duolo_core::store::replace_file(&partial, &path)?;
    Ok(())
}

/// How long the copy here of an image sent to a remote host is kept (see [`mark_remote`]): this computer can't see
/// when that host's tasks no longer have it, so after this its thumbnail may go.
pub const REMOTE_KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Marks an image as sent to a remote host: its copy here shows it in that host's tasks, which [`sweep`] can't see.
/// Kept for [`REMOTE_KEPT`] from the last time it was sent.
pub fn mark_remote(paths: &Paths, image: &Image) {
    let _ = std::fs::write(paths.attachments().join(format!("{}.remote", image.id)), b"");
}

/// Deletes the file of an image taken out of a message before it was sent, unless a task has it.
pub fn discard(paths: &Paths, id: &str, in_use: &HashSet<String>) {
    if !Image::valid_id(id) || in_use.contains(id) {
        return;
    }
    for (_, ext) in Image::TYPES {
        let _ = std::fs::remove_file(paths.attachments().join(format!("{id}.{ext}")));
    }
}

/// Deletes images no task has any more (a draft never sent, a task closed with its history) that have not been
/// touched for `unused_for`: those in `in_use` (tasks' requests, messages waiting to go), those named in an event
/// log and those sent to a remote host less than [`REMOTE_KEPT`] ago are kept. Returns how many were deleted.
pub fn sweep(paths: &Paths, in_use: &HashSet<String>, unused_for: Duration) -> usize {
    sweep_with(paths, in_use, unused_for, REMOTE_KEPT)
}

fn sweep_with(paths: &Paths, in_use: &HashSet<String>, unused_for: Duration, remote_kept: Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(paths.attachments()) else { return 0 };
    let older = |path: &Path, than: Duration| {
        std::fs::metadata(path).ok().and_then(|m| m.modified().ok()?.elapsed().ok()).is_some_and(|age| age >= than)
    };
    let mut unused: Vec<(String, std::path::PathBuf)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext != "remote") && older(path, unused_for))
        .filter_map(|path| {
            let id = path.file_stem()?.to_str()?.to_string();
            let marker = path.with_file_name(format!("{id}.remote"));
            let remote = marker.exists() && !older(&marker, remote_kept);
            (Image::valid_id(&id) && !in_use.contains(&id) && !remote).then_some((id, path))
        })
        .collect();
    if unused.is_empty() {
        return 0;
    }
    // Messages sent with images: their ids are in the events of the tasks still there.
    for entry in std::fs::read_dir(paths.events()).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Ok(log) = std::fs::read_to_string(path) else {
            // Not knowing what it has, nothing is deleted.
            return 0;
        };
        unused.retain(|(id, _)| !log.contains(id.as_str()));
    }
    let deleted = unused.iter().filter(|(_, path)| std::fs::remove_file(path).is_ok()).count();
    for (id, _) in &unused {
        let _ = std::fs::remove_file(paths.attachments().join(format!("{id}.remote")));
    }
    deleted
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Width and height from the image's header, without decoding it.
pub fn image_size(data: &[u8]) -> Option<(u32, u32)> {
    let be16 = |at: usize| Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?) as u32);
    let le16 = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?) as u32);
    let be32 = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let le24 = |at: usize| Some(u32::from_le_bytes([*data.get(at)?, *data.get(at + 1)?, *data.get(at + 2)?, 0]));
    match Image::sniff(data)? {
        "image/png" => Some((be32(16)?, be32(20)?)),
        "image/gif" => Some((le16(6)?, le16(8)?)),
        "image/webp" => match data.get(12..16)? {
            b"VP8 " => Some((le16(26)? & 0x3FFF, le16(28)? & 0x3FFF)),
            b"VP8L" => {
                let bits = u32::from_le_bytes(data.get(21..25)?.try_into().ok()?);
                Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
            }
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            _ => None,
        },
        "image/jpeg" => {
            // Walk the segments to the frame header (SOF0–SOF15, but not DHT, JPG or DAC).
            let mut at = 2;
            loop {
                if *data.get(at)? != 0xFF {
                    return None;
                }
                let marker = *data.get(at + 1)?;
                if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
                    return Some((be16(at + 7)?, be16(at + 5)?));
                }
                at += 2 + be16(at + 2)? as usize;
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        data.extend(width.to_be_bytes());
        data.extend(height.to_be_bytes());
        data.extend([8, 6, 0, 0, 0]);
        data
    }

    #[test]
    fn reads_sizes_from_headers() {
        assert_eq!(image_size(&png(1536, 2048)), Some((1536, 2048)));
        assert_eq!(image_size(b"GIF89a\x10\x00\x20\x00"), Some((16, 32)));
        // A JPEG with an APP0 segment before the frame header.
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        jpeg.extend([0xFF, 0xC0, 0x00, 0x11, 0x08, 0x02, 0x00, 0x03, 0x00]);
        assert_eq!(image_size(&jpeg), Some((768, 512)));
        assert_eq!(image_size(b"not an image"), None);
    }

    #[test]
    fn saves_images_and_refuses_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let image = save_image(&paths, &png(4, 3)).unwrap();
        assert_eq!((image.mime.as_str(), image.width, image.height), ("image/png", 4, 3));
        assert!(Image::valid_id(&image.id));
        assert_eq!(std::fs::read(paths.image(&image).unwrap()).unwrap(), png(4, 3));
        let refused = save_image(&paths, b"#!/bin/sh").unwrap_err();
        assert_eq!(refused.downcast_ref::<UserError>(), Some(&UserError::ImageUnavailable));
    }

    #[test]
    fn reads_picked_files_only_up_to_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("a.png");
        std::fs::write(&small, png(1, 1)).unwrap();
        assert_eq!(read_image_file(&small).unwrap(), png(1, 1));
        let big = dir.path().join("b.png");
        std::fs::File::create(&big).unwrap().set_len(MAX_IMAGE_BYTES as u64 + 1).unwrap();
        assert!(read_image_file(&big).is_err());
        assert!(read_image_file(&dir.path().join("none.png")).is_err());
    }

    #[test]
    fn keeps_images_from_another_computer_only_as_sent() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let mut image = save_image(&Paths::at(dir.path().join("desktop")), &png(2, 2)).unwrap();
        assert!(keep_image(&paths, &image, &png(3, 3)).is_err(), "another image");
        keep_image(&paths, &image, &png(2, 2)).unwrap();
        assert_eq!(std::fs::read(paths.image(&image).unwrap()).unwrap(), png(2, 2));
        image.id = "../../escape".into();
        assert!(keep_image(&paths, &image, &png(2, 2)).is_err());
    }

    #[test]
    fn sweeps_images_nothing_has() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let [request, sent, draft, other] = std::array::from_fn(|_| save_image(&paths, &png(1, 1)).unwrap());
        std::fs::create_dir_all(paths.events()).unwrap();
        std::fs::write(paths.events().join("1.jsonl"), format!("{{\"images\":[{{\"id\":\"{}\"}}]}}\n", sent.id))
            .unwrap();
        // Lock files (and other non-.jsonl files) in events/ must not block sweeping.
        std::fs::write(paths.events().join("1.jsonl.lock"), [0xff]).unwrap();
        let in_use: HashSet<String> = [request.id.clone()].into();
        // Recent ones stay: a draft being written.
        assert_eq!(sweep(&paths, &in_use, UNUSED_FOR), 0);
        // One sent to a remote host stays: its tasks are there.
        mark_remote(&paths, &other);
        assert_eq!(sweep(&paths, &in_use, Duration::ZERO), 1);
        let there = |image: &Image| paths.image(image).unwrap().is_file();
        assert!(there(&request) && there(&sent) && !there(&draft) && there(&other));
        // Not for ever: the remote host's tasks may be gone.
        assert_eq!(sweep_with(&paths, &in_use, Duration::ZERO, Duration::ZERO), 1);
        assert!(!there(&other) && !paths.attachments().join(format!("{}.remote", other.id)).exists());

        let in_use: HashSet<String> = [sent.id.clone()].into();
        discard(&paths, &sent.id, &in_use);
        discard(&paths, &request.id, &in_use);
        assert!(there(&sent) && !there(&request));
    }
}
