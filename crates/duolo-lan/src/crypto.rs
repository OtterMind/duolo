//! Identity keys, Ed25519 signing, X25519+HKDF+ChaCha20-Poly1305 E2E encryption, SAS, and
//! Track B key-bound invite challenge-response cryptography.

use std::path::Path;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use rand_core::{OsRng, RngCore};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair as _, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::{EphemeralSecret, PublicKey, StaticSecret};

use crate::error::LanError;
use crate::protocol::{EncryptedEnvelope, PlainPayload, WIRE_VERSION};

/// Persisted private identity record stored in `<data_dir>/lan/identity.json` (mode `0600`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IdentityFile {
    pub peer_id: String,
    pub ed25519_pkcs8: String,
    pub ed25519_pk: String,
    pub x25519_sk: String,
    pub x25519_pk: String,
}

pub struct LanIdentity {
    pub peer_id: String,
    ed25519: Ed25519KeyPair,
    ed25519_pk: [u8; 32],
    x25519_sk: StaticSecret,
    x25519_pk: [u8; 32],
    raw: IdentityFile,
}

impl std::fmt::Debug for LanIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanIdentity").field("peer_id", &self.peer_id).finish_non_exhaustive()
    }
}

impl LanIdentity {
    pub fn generate() -> Result<Self, LanError> {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| LanError::CryptoFailed("failed to generate Ed25519 keypair".into()))?;
        let ed25519 = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| LanError::CryptoFailed("failed to parse generated Ed25519 keypair".into()))?;
        let ed25519_pk: [u8; 32] = ed25519
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| LanError::CryptoFailed("invalid Ed25519 public key length".into()))?;

        let x25519_sk = StaticSecret::random_from_rng(OsRng);
        let x25519_pk = PublicKey::from(&x25519_sk).to_bytes();
        let peer_id = derive_peer_id(&ed25519_pk, &x25519_pk);

        let raw = IdentityFile {
            peer_id: peer_id.clone(),
            ed25519_pkcs8: STANDARD.encode(pkcs8.as_ref()),
            ed25519_pk: STANDARD.encode(ed25519_pk),
            x25519_sk: STANDARD.encode(x25519_sk.to_bytes()),
            x25519_pk: STANDARD.encode(x25519_pk),
        };
        Ok(Self { peer_id, ed25519, ed25519_pk, x25519_sk, x25519_pk, raw })
    }

    pub fn from_file(raw: IdentityFile) -> Result<Self, LanError> {
        let pkcs8_bytes = STANDARD
            .decode(raw.ed25519_pkcs8.trim())
            .map_err(|e| LanError::CryptoFailed(format!("invalid ed25519_pkcs8 base64: {e}")))?;
        let ed25519 = Ed25519KeyPair::from_pkcs8(&pkcs8_bytes)
            .map_err(|_| LanError::CryptoFailed("invalid Ed25519 PKCS8 key".into()))?;
        let ed25519_pk: [u8; 32] = ed25519
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| LanError::CryptoFailed("invalid Ed25519 public key length".into()))?;
        let x25519_sk_bytes = decode_key32(&raw.x25519_sk)?;
        let x25519_sk = StaticSecret::from(x25519_sk_bytes);
        let x25519_pk = PublicKey::from(&x25519_sk).to_bytes();
        let peer_id = derive_peer_id(&ed25519_pk, &x25519_pk);
        if !raw.peer_id.is_empty() && raw.peer_id != peer_id {
            return Err(LanError::CryptoFailed("identity peer_id mismatch".into()));
        }
        let normalized = IdentityFile {
            peer_id: peer_id.clone(),
            ed25519_pkcs8: raw.ed25519_pkcs8,
            ed25519_pk: STANDARD.encode(ed25519_pk),
            x25519_sk: raw.x25519_sk,
            x25519_pk: STANDARD.encode(x25519_pk),
        };
        Ok(Self { peer_id, ed25519, ed25519_pk, x25519_sk, x25519_pk, raw: normalized })
    }

    pub fn to_file(&self) -> &IdentityFile {
        &self.raw
    }

    pub fn ed25519_pk_bytes(&self) -> [u8; 32] {
        self.ed25519_pk
    }

    pub fn ed25519_pk_b64(&self) -> &str {
        &self.raw.ed25519_pk
    }

    pub fn x25519_pk_bytes(&self) -> [u8; 32] {
        self.x25519_pk
    }

    pub fn x25519_pk_b64(&self) -> &str {
        &self.raw.x25519_pk
    }

    pub fn sign(&self, domain: &str, payload: &[u8]) -> String {
        let msg = domain_msg(domain, payload);
        STANDARD.encode(self.ed25519.sign(&msg).as_ref())
    }

    /// Seals and signs an [`EncryptedEnvelope`] for a paired peer.
    ///
    /// Uses a fresh ephemeral X25519 keypair combined with static X25519 DH in HKDF-SHA256
    /// so every envelope uses unique derived keys and authenticates both parties.
    pub fn seal_envelope(
        &self,
        message_id: &str,
        to_peer_id: &str,
        peer_x25519_pk_b64: &str,
        counter: u64,
        ts_ms: u64,
        payload: &PlainPayload,
    ) -> Result<EncryptedEnvelope, LanError> {
        let peer_x_bytes = decode_key32(peer_x25519_pk_b64)?;
        let peer_x_pk = PublicKey::from(peer_x_bytes);

        let eph_sk = EphemeralSecret::random_from_rng(OsRng);
        let eph_pk = PublicKey::from(&eph_sk).to_bytes();

        let shared_eph = eph_sk.diffie_hellman(&peer_x_pk);
        let shared_static = self.x25519_sk.diffie_hellman(&peer_x_pk);
        if !shared_eph.was_contributory() || !shared_static.was_contributory() {
            return Err(LanError::CryptoFailed("non-contributory X25519 key".into()));
        }

        let key = derive_envelope_key(&EnvelopeKeyInputs {
            shared_eph: shared_eph.as_bytes(),
            shared_static: shared_static.as_bytes(),
            message_id,
            from_peer_id: &self.peer_id,
            to_peer_id,
            eph_pk: &eph_pk,
            sender_x_pk: &self.x25519_pk,
            receiver_x_pk: &peer_x_bytes,
        });

        let plaintext = serde_json::to_vec(payload)
            .map_err(|e| LanError::CryptoFailed(format!("failed to serialize payload: {e}")))?;
        let aad = envelope_aad(WIRE_VERSION, message_id, &self.peer_id, to_peer_id, counter, ts_ms);
        let (nonce, ciphertext) = seal_aead(&key, &plaintext, &aad)?;

        let eph_pk_b64 = STANDARD.encode(eph_pk);
        let nonce_b64 = STANDARD.encode(nonce);
        let ciphertext_b64 = STANDARD.encode(ciphertext);
        let sig_input = envelope_sig_bytes(&EnvelopeSigInputs {
            v: WIRE_VERSION,
            message_id,
            from: &self.peer_id,
            to: to_peer_id,
            eph_pk: &eph_pk_b64,
            counter,
            ts_ms,
            nonce: &nonce_b64,
            ciphertext: &ciphertext_b64,
        });
        let sig = self.sign("duolo-lan/envelope/v1", &sig_input);

        Ok(EncryptedEnvelope {
            v: WIRE_VERSION,
            message_id: message_id.to_string(),
            from_peer_id: self.peer_id.clone(),
            to_peer_id: to_peer_id.to_string(),
            eph_pk: eph_pk_b64,
            counter,
            ts_ms,
            nonce: nonce_b64,
            ciphertext: ciphertext_b64,
            sig,
        })
    }

    pub fn open_envelope(
        &self,
        envelope: &EncryptedEnvelope,
        sender_ed25519_pk_b64: &str,
        sender_x25519_pk_b64: &str,
    ) -> Result<PlainPayload, LanError> {
        if envelope.v != WIRE_VERSION {
            return Err(LanError::CryptoFailed(format!("unsupported envelope version {}", envelope.v)));
        }
        if envelope.to_peer_id != self.peer_id {
            return Err(LanError::CryptoFailed("envelope recipient mismatch".into()));
        }
        let sig_input = envelope_sig_bytes(&EnvelopeSigInputs {
            v: envelope.v,
            message_id: &envelope.message_id,
            from: &envelope.from_peer_id,
            to: &envelope.to_peer_id,
            eph_pk: &envelope.eph_pk,
            counter: envelope.counter,
            ts_ms: envelope.ts_ms,
            nonce: &envelope.nonce,
            ciphertext: &envelope.ciphertext,
        });
        verify_b64(sender_ed25519_pk_b64, "duolo-lan/envelope/v1", &sig_input, &envelope.sig)?;

        let eph_pk_bytes = decode_key32(&envelope.eph_pk)?;
        let sender_x_bytes = decode_key32(sender_x25519_pk_b64)?;
        let shared_eph = self.x25519_sk.diffie_hellman(&PublicKey::from(eph_pk_bytes));
        let shared_static = self.x25519_sk.diffie_hellman(&PublicKey::from(sender_x_bytes));
        if !shared_eph.was_contributory() || !shared_static.was_contributory() {
            return Err(LanError::CryptoFailed("non-contributory X25519 key".into()));
        }

        let key = derive_envelope_key(&EnvelopeKeyInputs {
            shared_eph: shared_eph.as_bytes(),
            shared_static: shared_static.as_bytes(),
            message_id: &envelope.message_id,
            from_peer_id: &envelope.from_peer_id,
            to_peer_id: &envelope.to_peer_id,
            eph_pk: &eph_pk_bytes,
            sender_x_pk: &sender_x_bytes,
            receiver_x_pk: &self.x25519_pk,
        });
        let nonce = decode_nonce12(&envelope.nonce)?;
        let ciphertext = STANDARD
            .decode(envelope.ciphertext.trim())
            .map_err(|e| LanError::CryptoFailed(format!("invalid ciphertext base64: {e}")))?;
        let aad = envelope_aad(
            envelope.v,
            &envelope.message_id,
            &envelope.from_peer_id,
            &envelope.to_peer_id,
            envelope.counter,
            envelope.ts_ms,
        );
        let plaintext = open_aead(&key, &nonce, &ciphertext, &aad)?;
        serde_json::from_slice(&plaintext)
            .map_err(|e| LanError::CryptoFailed(format!("invalid decrypted payload JSON: {e}")))
    }
}

/// Deterministically derives `peer_id` from a node's Ed25519 and X25519 public keys.
pub fn derive_peer_id(ed25519_pk: &[u8; 32], x25519_pk: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"duolo-lan/peer-id/v1");
    hasher.update(ed25519_pk);
    hasher.update(x25519_pk);
    let digest = hasher.finalize();
    hex_encode(&digest[..16])
}

/// Verifies that base64-encoded `(ed25519_pk, x25519_pk)` match the claimed `peer_id`.
pub fn verify_peer_id(peer_id: &str, ed25519_pk_b64: &str, x25519_pk_b64: &str) -> Result<(), LanError> {
    let ed = decode_key32(ed25519_pk_b64)?;
    let x = decode_key32(x25519_pk_b64)?;
    if derive_peer_id(&ed, &x) != peer_id {
        return Err(LanError::SignatureInvalid);
    }
    Ok(())
}

/// Verifies an Ed25519 signature over `domain || \n || payload`.
pub fn verify_b64(ed25519_pk_b64: &str, domain: &str, payload: &[u8], sig_b64: &str) -> Result<(), LanError> {
    let pk = decode_key32(ed25519_pk_b64)?;
    let sig = STANDARD.decode(sig_b64.trim()).map_err(|_| LanError::SignatureInvalid)?;
    let msg = domain_msg(domain, payload);
    UnparsedPublicKey::new(&ED25519, &pk).verify(&msg, &sig).map_err(|_| LanError::SignatureInvalid)
}

#[derive(Debug, Clone, Copy)]
pub struct SasPeer<'a> {
    pub peer_id: &'a str,
    pub ed25519_pk_b64: &'a str,
    pub x25519_pk_b64: &'a str,
    pub nonce_b64: &'a str,
}

/// Computes a deterministic 6-digit SAS code bound to both peers' public keys and nonces.
pub fn derive_sas_code(peer_a: SasPeer<'_>, peer_b: SasPeer<'_>) -> Result<String, LanError> {
    let a = (
        peer_a.peer_id,
        decode_key32(peer_a.ed25519_pk_b64)?,
        decode_key32(peer_a.x25519_pk_b64)?,
        decode_b64(peer_a.nonce_b64)?,
    );
    let b = (
        peer_b.peer_id,
        decode_key32(peer_b.ed25519_pk_b64)?,
        decode_key32(peer_b.x25519_pk_b64)?,
        decode_b64(peer_b.nonce_b64)?,
    );
    let (first, second) = if a.0 <= b.0 { (a, b) } else { (b, a) };

    let mut ikm = Vec::new();
    ikm.extend_from_slice(first.0.as_bytes());
    ikm.extend_from_slice(&first.1);
    ikm.extend_from_slice(&first.2);
    ikm.extend_from_slice(&first.3);
    ikm.extend_from_slice(second.0.as_bytes());
    ikm.extend_from_slice(&second.1);
    ikm.extend_from_slice(&second.2);
    ikm.extend_from_slice(&second.3);

    let mut okm = [0u8; 4];
    Hkdf::<Sha256>::new(Some(b"duolo-lan/sas-salt/v1"), &ikm)
        .expand(b"duolo-lan/sas/v1", &mut okm)
        .map_err(|_| LanError::CryptoFailed("HKDF SAS failure".into()))?;
    let code = u32::from_be_bytes(okm) % 1_000_000;
    Ok(format!("{code:06}"))
}

/// Derives the symmetric AEAD key for Track B invite challenge-response.
pub fn derive_invite_key(
    shared_secret: &[u8; 32],
    invite_code: &str,
    challenge_id: &str,
    client_nonce: &str,
    server_nonce: &str,
) -> Result<[u8; 32], LanError> {
    let mut info = Vec::new();
    info.extend_from_slice(b"duolo-lan/invite-redeem/v1\n");
    info.extend_from_slice(challenge_id.as_bytes());
    info.push(b'\n');
    info.extend_from_slice(client_nonce.as_bytes());
    info.push(b'\n');
    info.extend_from_slice(server_nonce.as_bytes());

    let mut key = [0u8; 32];
    Hkdf::<Sha256>::new(Some(invite_code.as_bytes()), shared_secret)
        .expand(&info, &mut key)
        .map_err(|_| LanError::CryptoFailed("HKDF invite key failure".into()))?;
    Ok(key)
}

pub fn random_nonce_b64() -> String {
    let mut bytes = [0u8; 24];
    OsRng.fill_bytes(&mut bytes);
    STANDARD.encode(bytes)
}

pub fn random_6digit_code() -> String {
    let mut bytes = [0u8; 4];
    OsRng.fill_bytes(&mut bytes);
    let val = u32::from_be_bytes(bytes) % 1_000_000;
    format!("{val:06}")
}

pub fn random_file_cipher() -> ([u8; 32], [u8; 4]) {
    let mut key = [0u8; 32];
    let mut prefix = [0u8; 4];
    OsRng.fill_bytes(&mut key);
    OsRng.fill_bytes(&mut prefix);
    (key, prefix)
}

pub fn seal_aead(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Result<([u8; 12], Vec<u8>), LanError> {
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let sealed = cipher
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plaintext, aad })
        .map_err(|_| LanError::CryptoFailed("AEAD encryption failed".into()))?;
    Ok((nonce, sealed))
}

pub fn open_aead(key: &[u8; 32], nonce: &[u8; 12], ciphertext: &[u8], aad: &[u8]) -> Result<Vec<u8>, LanError> {
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    cipher
        .decrypt(Nonce::from_slice(nonce), Payload { msg: ciphertext, aad })
        .map_err(|_| LanError::CryptoFailed("AEAD decryption failed".into()))
}

/// Seals `plaintext` and returns `base64(nonce_12 || ciphertext)`.
pub fn seal_aead_packed(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Result<String, LanError> {
    let (nonce, sealed) = seal_aead(key, plaintext, aad)?;
    let mut out = Vec::with_capacity(12 + sealed.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(STANDARD.encode(out))
}

/// Unpacks `base64(nonce_12 || ciphertext)` and decrypts with ChaCha20-Poly1305.
pub fn open_aead_packed(key: &[u8; 32], packed_b64: &str, aad: &[u8]) -> Result<Vec<u8>, LanError> {
    let raw = decode_b64(packed_b64)?;
    if raw.len() < 12 + 16 {
        return Err(LanError::CryptoFailed("packed ciphertext too short".into()));
    }
    let nonce: [u8; 12] = raw[..12].try_into().map_err(|_| LanError::CryptoFailed("bad nonce".into()))?;
    open_aead(key, &nonce, &raw[12..], aad)
}

/// Encrypts a file stream chunk with deterministic nonce `prefix_4 || chunk_index_be_8`.
pub fn seal_file_chunk(
    key: &[u8; 32],
    prefix: &[u8; 4],
    transfer_id: &str,
    chunk_index: u64,
    is_final: bool,
    plaintext: &[u8],
) -> Result<Vec<u8>, LanError> {
    let nonce = chunk_nonce(prefix, chunk_index);
    let aad = chunk_aad(transfer_id, chunk_index, is_final);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    cipher
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plaintext, aad: &aad })
        .map_err(|_| LanError::CryptoFailed("file chunk encryption failed".into()))
}

/// Decrypts a file stream chunk and authenticates `transfer_id`, `chunk_index`, and `is_final`.
pub fn open_file_chunk(
    key: &[u8; 32],
    prefix: &[u8; 4],
    transfer_id: &str,
    chunk_index: u64,
    is_final: bool,
    ciphertext: &[u8],
) -> Result<Vec<u8>, LanError> {
    let nonce = chunk_nonce(prefix, chunk_index);
    let aad = chunk_aad(transfer_id, chunk_index, is_final);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    cipher
        .decrypt(Nonce::from_slice(&nonce), Payload { msg: ciphertext, aad: &aad })
        .map_err(|_| LanError::CryptoFailed("file chunk authentication failed".into()))
}

fn chunk_nonce(prefix: &[u8; 4], chunk_index: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[..4].copy_from_slice(prefix);
    nonce[4..].copy_from_slice(&chunk_index.to_be_bytes());
    nonce
}

fn chunk_aad(transfer_id: &str, chunk_index: u64, is_final: bool) -> Vec<u8> {
    format!("duolo-lan/file-chunk/v1\n{transfer_id}\n{chunk_index}\n{}", u8::from(is_final)).into_bytes()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Sanitizes an untrusted peer-supplied file name to prevent path traversal or hidden system names.
pub fn sanitize_file_name(raw: &str) -> Result<String, LanError> {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let cleaned: String =
        leaf.chars()
            .map(|c| {
                if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
    let trimmed = cleaned.trim_matches('.').trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(LanError::InvalidFileName(raw.to_string()));
    }
    if trimmed.len() > 180 {
        Ok(trimmed.chars().take(180).collect())
    } else {
        Ok(trimmed.to_string())
    }
}

/// Chooses a non-colliding file path inside `dir` for a sanitized `file_name`.
pub fn unique_download_path(dir: &Path, sanitized_name: &str) -> std::path::PathBuf {
    let candidate = dir.join(sanitized_name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(sanitized_name);
    let stem = path.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("file");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    for idx in 1..=10_000 {
        let name = if ext.is_empty() { format!("{stem} ({idx})") } else { format!("{stem} ({idx}).{ext}") };
        let next = dir.join(name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{stem}-{}", uuid::Uuid::new_v4()))
}

pub fn decode_key32(b64: &str) -> Result<[u8; 32], LanError> {
    let bytes = decode_b64(b64)?;
    bytes.try_into().map_err(|_| LanError::CryptoFailed("expected 32-byte key".into()))
}

pub fn encode_key32_url(bytes: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_key32_url_or_hex(raw: &str) -> Result<[u8; 32], LanError> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut out = [0u8; 32];
        for (i, chunk) in trimmed.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let s = std::str::from_utf8(chunk).map_err(|_| LanError::CryptoFailed("invalid hex key".into()))?;
            out[i] = u8::from_str_radix(s, 16).map_err(|_| LanError::CryptoFailed("invalid hex key".into()))?;
        }
        return Ok(out);
    }
    if let Ok(bytes) = URL_SAFE_NO_PAD.decode(trimmed) {
        if let Ok(arr) = <[u8; 32]>::try_from(bytes) {
            return Ok(arr);
        }
    }
    decode_key32(trimmed)
}

pub fn decode_nonce4(b64: &str) -> Result<[u8; 4], LanError> {
    let bytes = decode_b64(b64)?;
    bytes.try_into().map_err(|_| LanError::CryptoFailed("expected 4-byte nonce prefix".into()))
}

fn decode_nonce12(b64: &str) -> Result<[u8; 12], LanError> {
    let bytes = decode_b64(b64)?;
    bytes.try_into().map_err(|_| LanError::CryptoFailed("expected 12-byte nonce".into()))
}

pub fn decode_b64(b64: &str) -> Result<Vec<u8>, LanError> {
    STANDARD.decode(b64.trim()).map_err(|e| LanError::CryptoFailed(format!("invalid base64: {e}")))
}

fn domain_msg(domain: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(domain.len() + 1 + payload.len());
    out.extend_from_slice(domain.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(payload);
    out
}

struct EnvelopeKeyInputs<'a> {
    shared_eph: &'a [u8; 32],
    shared_static: &'a [u8; 32],
    message_id: &'a str,
    from_peer_id: &'a str,
    to_peer_id: &'a str,
    eph_pk: &'a [u8; 32],
    sender_x_pk: &'a [u8; 32],
    receiver_x_pk: &'a [u8; 32],
}

fn derive_envelope_key(input: &EnvelopeKeyInputs<'_>) -> [u8; 32] {
    let mut ikm = [0u8; 64];
    ikm[..32].copy_from_slice(input.shared_eph);
    ikm[32..].copy_from_slice(input.shared_static);

    let salt = format!("{}\n{}\n{}", input.message_id, input.from_peer_id, input.to_peer_id);
    let mut info = b"duolo-lan/msg-key/v1\n".to_vec();
    info.extend_from_slice(input.eph_pk);
    info.extend_from_slice(input.sender_x_pk);
    info.extend_from_slice(input.receiver_x_pk);

    let mut key = [0u8; 32];
    Hkdf::<Sha256>::new(Some(salt.as_bytes()), &ikm)
        .expand(&info, &mut key)
        .expect("32 bytes is a valid HKDF-SHA256 output");
    key
}

fn envelope_aad(v: u32, message_id: &str, from: &str, to: &str, counter: u64, ts_ms: u64) -> Vec<u8> {
    format!("duolo-lan/envelope-aad/v{v}\n{message_id}\n{from}\n{to}\n{counter}\n{ts_ms}").into_bytes()
}

struct EnvelopeSigInputs<'a> {
    v: u32,
    message_id: &'a str,
    from: &'a str,
    to: &'a str,
    eph_pk: &'a str,
    counter: u64,
    ts_ms: u64,
    nonce: &'a str,
    ciphertext: &'a str,
}

fn envelope_sig_bytes(input: &EnvelopeSigInputs<'_>) -> Vec<u8> {
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        input.v,
        input.message_id,
        input.from,
        input.to,
        input.eph_pk,
        input.counter,
        input.ts_ms,
        input.nonce,
        input.ciphertext
    )
    .into_bytes()
}
