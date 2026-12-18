//! End-to-end encryption between the computer and phones, the same on all three (samples in
//! mobile/contract/crypto.json):
//!
//! - Each device has an X25519 key pair; its public key is registered with the server.
//! - Pairing gives the phone a random pairing secret (`secret`) in the QR code, which the server never sees, so the
//!   public keys alone don't give the keys.
//! - One key each way: HKDF-SHA256 with the pairing secret as salt, the X25519 shared secret as input, and
//!   `duolo/v1 desktop->phone` or `duolo/v1 phone->desktop` followed by the computer's and the phone's public keys as
//!   info.
//! - Each message is ChaCha20-Poly1305 with a random 12-byte nonce and `duolo/v1\n<message id>\n<from>\n<to>` as
//!   additional data, so a server that changed who sent it, who gets it or its id can't have it opened. The body is
//!   `1 | nonce | sealed | tag`, in base64.
//! - A phone that reads it so gets large messages deflated first (raw DEFLATE, RFC 1951): `2 | nonce | sealed | tag`.
//! - An image sent with a command is sealed the same way with a random key of its own, which goes inside the
//!   command; the additional data is `duolo/blob/v1\n<image id>` and the bytes stay raw (see `blob_header`).

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use rand_core::{OsRng, RngCore};
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

/// 密文的格式版本（第一个字节）。
const FORMAT: u8 = 1;
/// A body whose plaintext was deflated before it was sealed.
const FORMAT_DEFLATED: u8 = 2;
/// The most a deflated body may open to: a message is far smaller, so past it the body is not one of ours.
const MAX_INFLATED: u64 = 64 * 1024 * 1024;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;

/// 这台电脑的密钥对。
#[derive(Clone)]
pub struct KeyPair {
    secret: StaticSecret,
    public: PublicKey,
}

impl std::fmt::Debug for KeyPair {
    // 不打印私钥。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyPair").field("public", &self.public_base64()).finish_non_exhaustive()
    }
}

impl KeyPair {
    pub fn generate() -> Self {
        Self::from_secret(StaticSecret::random_from_rng(OsRng))
    }

    /// 从保存的私钥（base64）恢复。
    pub fn from_base64(secret: &str) -> Result<Self> {
        Ok(Self::from_secret(StaticSecret::from(key32(secret)?)))
    }

    fn from_secret(secret: StaticSecret) -> Self {
        let public = PublicKey::from(&secret);
        Self { secret, public }
    }

    pub fn secret_base64(&self) -> String {
        STANDARD.encode(self.secret.to_bytes())
    }

    pub fn public_bytes(&self) -> [u8; 32] {
        self.public.to_bytes()
    }

    /// 登记在服务器上的公钥（标准 base64）。
    pub fn public_base64(&self) -> String {
        STANDARD.encode(self.public.to_bytes())
    }

    /// 和一台手机之间的两把密钥。`phone_key` 是手机的公钥，`secret` 是配对时二维码里的密码。
    pub fn channel(&self, phone_key: &[u8; 32], secret: &[u8]) -> Option<Channel> {
        let shared = self.secret.diffie_hellman(&PublicKey::from(*phone_key));
        if secret.len() != 32 || !shared.was_contributory() {
            return None;
        }
        let derive = |direction: &str| {
            let mut info = format!("duolo/v1 {direction}").into_bytes();
            info.extend_from_slice(&self.public.to_bytes());
            info.extend_from_slice(phone_key);
            let mut key = [0u8; 32];
            Hkdf::<Sha256>::new(Some(secret), shared.as_bytes())
                .expand(&info, &mut key)
                .expect("32 bytes is a valid HKDF-SHA256 length");
            key
        };
        Some(Channel {
            to_phone: derive("desktop->phone"),
            from_phone: derive("phone->desktop"),
            push: derive("desktop->push"),
        })
    }

    /// Derives the same directional keys from the peer (client/phone) side against `desktop_key`, so
    /// `desktop.channel(&peer.public_bytes(), secret) == peer.channel_as_peer(&desktop.public_bytes(), secret)`.
    pub fn channel_as_peer(&self, desktop_key: &[u8; 32], secret: &[u8]) -> Option<Channel> {
        let shared = self.secret.diffie_hellman(&PublicKey::from(*desktop_key));
        if secret.len() != 32 || !shared.was_contributory() {
            return None;
        }
        let derive = |direction: &str| {
            let mut info = format!("duolo/v1 {direction}").into_bytes();
            info.extend_from_slice(desktop_key);
            info.extend_from_slice(&self.public.to_bytes());
            let mut key = [0u8; 32];
            Hkdf::<Sha256>::new(Some(secret), shared.as_bytes())
                .expand(&info, &mut key)
                .expect("32 bytes is a valid HKDF-SHA256 length");
            key
        };
        Some(Channel {
            to_phone: derive("desktop->phone"),
            from_phone: derive("phone->desktop"),
            push: derive("desktop->push"),
        })
    }
}

/// 和一台手机之间两个方向的密钥。
#[derive(Clone, PartialEq, Eq)]
pub struct Channel {
    pub to_phone: [u8; 32],
    pub from_phone: [u8; 32],
    pub push: [u8; 32],
}

impl std::fmt::Debug for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Channel { .. }")
    }
}

/// The push collapse id for a task (APNs keeps only the newest push with the same one): derived from the key to the
/// phone, so the server can't tell which task it is. 22 base64url characters.
pub fn collapse_id(to_phone: &[u8; 32], task: u64) -> String {
    let mut out = [0u8; 16];
    let info = format!("duolo/v1 collapse {task}");
    Hkdf::<Sha256>::new(None, to_phone).expand(info.as_bytes(), &mut out).expect("16 bytes fit");
    URL_SAFE_NO_PAD.encode(out)
}

/// 一条消息的附加数据：绑定编号、发送方和接收方。
pub fn header(id: &str, from: &str, to: &str) -> Vec<u8> {
    format!("duolo/v1\n{id}\n{from}\n{to}").into_bytes()
}

/// The additional data of a sealed image: binds it to its id, so the server can't swap two.
pub fn blob_header(id: &str) -> Vec<u8> {
    format!("duolo/blob/v1\n{id}").into_bytes()
}

/// Seals an image, as raw bytes.
pub fn seal_bytes(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    seal_raw(key, &nonce, plaintext, aad)
}

/// 加密，返回 base64。
pub fn seal(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> String {
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    seal_with(key, &nonce, plaintext, aad)
}

fn seal_with(key: &[u8; 32], nonce: &[u8; NONCE_LEN], plaintext: &[u8], aad: &[u8]) -> String {
    STANDARD.encode(seal_raw(key, nonce, plaintext, aad))
}

/// Like [`seal`], with the plaintext deflated first: for phones that read [`FORMAT_DEFLATED`].
pub fn seal_deflated(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> String {
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    seal_deflated_with(key, &nonce, plaintext, aad)
}

fn seal_deflated_with(key: &[u8; 32], nonce: &[u8; NONCE_LEN], plaintext: &[u8], aad: &[u8]) -> String {
    use std::io::Write as _;
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(plaintext).expect("deflating in memory does not fail");
    let deflated = encoder.finish().expect("deflating in memory does not fail");
    let mut sealed = seal_raw(key, nonce, &deflated, aad);
    sealed[0] = FORMAT_DEFLATED;
    STANDARD.encode(sealed)
}

fn seal_raw(key: &[u8; 32], nonce: &[u8; NONCE_LEN], plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let sealed = cipher
        .encrypt(Nonce::from_slice(nonce), Payload { msg: plaintext, aad })
        .expect("encrypting in memory does not fail");
    let mut out = Vec::with_capacity(1 + NONCE_LEN + sealed.len());
    out.push(FORMAT);
    out.extend_from_slice(nonce);
    out.extend_from_slice(&sealed);
    out
}

/// Decrypts a base64 ciphertext body. Fails if the key is wrong, the payload or AAD was tampered with, or the format is
/// unknown.
pub fn open(key: &[u8; 32], body: &str, aad: &[u8]) -> Result<Vec<u8>> {
    open_limited(key, body, aad, MAX_INFLATED)
}

/// Like [`open`], but caps deflated plaintext output at `max_inflated` bytes so small frame channels cannot be forced
/// to allocate multi-megabyte buffers per frame.
pub fn open_limited(key: &[u8; 32], body: &str, aad: &[u8], max_inflated: u64) -> Result<Vec<u8>> {
    open_bytes_limited(key, &STANDARD.decode(body.trim()).context("not base64")?, aad, max_inflated)
}

/// Opens raw sealed bytes (an image).
pub fn open_bytes(key: &[u8; 32], data: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    open_bytes_limited(key, data, aad, MAX_INFLATED)
}

/// Like [`open_bytes`], with a caller-specified maximum inflated size for [`FORMAT_DEFLATED`] payloads.
pub fn open_bytes_limited(key: &[u8; 32], data: &[u8], aad: &[u8], max_inflated: u64) -> Result<Vec<u8>> {
    if data.len() < 1 + NONCE_LEN + TAG_LEN {
        bail!("message too short");
    }
    if data[0] != FORMAT && data[0] != FORMAT_DEFLATED {
        bail!("unknown message format {}", data[0]);
    }
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let opened = cipher
        .decrypt(Nonce::from_slice(&data[1..=NONCE_LEN]), Payload { msg: &data[1 + NONCE_LEN..], aad })
        .map_err(|_| anyhow::anyhow!("cannot decrypt the message"))?;
    if data[0] == FORMAT {
        if opened.len() as u64 > max_inflated {
            bail!("message too large");
        }
        return Ok(opened);
    }
    use std::io::Read as _;
    let mut inflated = Vec::new();
    flate2::read::DeflateDecoder::new(opened.as_slice())
        .take(max_inflated.saturating_add(1))
        .read_to_end(&mut inflated)
        .context("cannot inflate the message")?;
    if inflated.len() as u64 > max_inflated {
        bail!("message too large once inflated");
    }
    Ok(inflated)
}

/// 随机的配对密码（32 字节）。
pub fn random_secret() -> [u8; 32] {
    let mut secret = [0u8; 32];
    OsRng.fill_bytes(&mut secret);
    secret
}

/// 二维码里用的 base64url（不带填充）。
pub fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn base64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub fn from_base64(text: &str) -> Result<Vec<u8>> {
    STANDARD.decode(text.trim()).context("not base64")
}

/// 32 字节的密钥（标准 base64）。
pub fn key32(text: &str) -> Result<[u8; 32]> {
    from_base64(text)?.try_into().map_err(|_| anyhow::anyhow!("a key must be 32 bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 三端共用的样例。
    fn contract() -> serde_json::Value {
        let text = include_str!("../../../mobile/contract/crypto.json");
        serde_json::from_str(text).unwrap()
    }

    fn s(v: &serde_json::Value) -> &str {
        v.as_str().unwrap()
    }

    #[test]
    fn rejects_invalid_pairing_material() {
        let desktop = KeyPair::generate();
        assert!(desktop.channel(&[0; 32], &[1; 32]).is_none());
        assert!(desktop.channel(&KeyPair::generate().public_bytes(), &[1; 8]).is_none());
    }

    #[test]
    fn derives_the_same_keys_as_the_phones() {
        let c = contract();
        let desktop = KeyPair::from_base64(s(&c["desktop"]["privateKey"])).unwrap();
        assert_eq!(desktop.public_base64(), s(&c["desktop"]["publicKey"]));
        let phone = key32(s(&c["phone"]["publicKey"])).unwrap();
        let channel = desktop.channel(&phone, &from_base64(s(&c["secret"])).unwrap()).unwrap();
        assert_eq!(base64(&channel.to_phone), s(&c["keys"]["desktopToPhone"]));
        assert_eq!(base64(&channel.from_phone), s(&c["keys"]["phoneToDesktop"]));
        assert_eq!(base64(&channel.push), s(&c["keys"]["push"]));
        let aad = header("p-1", "desktop-1", "phone-1");
        let body = s(&c["push"]["body"]);
        assert!(open(&channel.to_phone, body, &aad).is_err());
        assert_eq!(open(&channel.push, body, &aad).unwrap(), s(&c["push"]["plaintext"]).as_bytes());
    }

    #[test]
    fn seals_and_opens_the_contract_images() {
        let c = contract();
        for b in c["blobs"].as_array().unwrap() {
            let key = key32(s(&b["key"])).unwrap();
            let aad = blob_header(s(&b["id"]));
            let body = from_base64(s(&b["body"])).unwrap();
            let plaintext = from_base64(s(&b["plaintext"])).unwrap();
            assert_eq!(open_bytes(&key, &body, &aad).unwrap(), plaintext);
            let nonce: [u8; NONCE_LEN] = from_base64(s(&b["nonce"])).unwrap().try_into().unwrap();
            assert_eq!(seal_raw(&key, &nonce, &plaintext, &aad), body);
            assert!(open_bytes(&key, &body, &blob_header("another-image-id")).is_err(), "bound to its id");
        }
    }

    #[test]
    fn seals_and_opens_the_contract_messages() {
        let c = contract();
        for m in c["messages"].as_array().unwrap() {
            let key = key32(s(&c["keys"][s(&m["direction"])])).unwrap();
            let aad = header(s(&m["id"]), s(&m["from"]), s(&m["to"]));
            let opened = open(&key, s(&m["body"]), &aad).unwrap();
            assert_eq!(String::from_utf8(opened).unwrap(), s(&m["plaintext"]));
            let nonce: [u8; NONCE_LEN] = from_base64(s(&m["nonce"])).unwrap().try_into().unwrap();
            assert_eq!(seal_with(&key, &nonce, s(&m["plaintext"]).as_bytes(), &aad), s(&m["body"]));
        }
    }

    /// Deflated by another encoder (node's), so only opened; and one of ours opens to what was sealed.
    #[test]
    fn opens_deflated_messages() {
        let c = contract();
        for m in c["deflated"].as_array().unwrap() {
            let key = key32(s(&c["keys"][s(&m["direction"])])).unwrap();
            let aad = header(s(&m["id"]), s(&m["from"]), s(&m["to"]));
            assert_eq!(String::from_utf8(open(&key, s(&m["body"]), &aad).unwrap()).unwrap(), s(&m["plaintext"]));
        }
        let key = [7u8; 32];
        let aad = header("1", "a", "b");
        let plaintext = "任务 ".repeat(5_000);
        let body = seal_deflated(&key, plaintext.as_bytes(), &aad);
        assert!(body.len() < plaintext.len() / 10, "{} bytes", body.len());
        assert_eq!(open(&key, &body, &aad).unwrap(), plaintext.as_bytes());
        assert!(open(&key, &body, &header("2", "a", "b")).is_err());
    }

    #[test]
    fn rejects_tampered_messages() {
        let key = [7u8; 32];
        let body = seal(&key, b"hello", &header("1", "a", "b"));
        assert!(open(&key, &body, &header("1", "a", "b")).is_ok());
        // 服务器改了接收方、编号，或者用了别的密钥：解不开。
        assert!(open(&key, &body, &header("1", "a", "c")).is_err());
        assert!(open(&key, &body, &header("2", "a", "b")).is_err());
        assert!(open(&[8u8; 32], &body, &header("1", "a", "b")).is_err());
    }

    #[test]
    fn peer_channel_matches_desktop_channel() {
        let host = KeyPair::generate();
        let client = KeyPair::generate();
        let secret = random_secret();
        assert_eq!(
            host.channel(&client.public_bytes(), &secret),
            client.channel_as_peer(&host.public_bytes(), &secret)
        );
    }

    #[test]
    fn open_limited_rejects_deflated_payloads_above_limit() {
        let key = [9u8; 32];
        let aad = header("frame-1", "client-a", "host-1");
        let plain = vec![b'A'; 16 * 1024];
        let body = seal_deflated(&key, &plain, &aad);
        assert!(open_limited(&key, &body, &aad, 4096).is_err());
        assert_eq!(open_limited(&key, &body, &aad, 16 * 1024).unwrap(), plain);
    }
}
