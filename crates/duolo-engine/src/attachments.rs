//! Images sent with messages: one file each under `attachments/`, named by the image's id (see
//! docs/design/attachments.md). Images from a phone are put there by `duolo-link`; this saves the ones picked,
//! pasted or dropped on this computer.

use anyhow::{Context, Result};
use duolo_core::{Image, Paths, UserError};
use sha2::{Digest, Sha256};

/// The largest image taken from this computer. The desktop scales big screenshots down before saving.
pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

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
    std::fs::rename(&partial, &path)?;
    Ok(image)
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
}
