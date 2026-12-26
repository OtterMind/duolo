//! `known_hosts`, read as OpenSSH reads it (sshd(8), "SSH_KNOWN_HOSTS FILE FORMAT"): plain, hashed and wildcard
//! names, and keys marked as revoked or as an authority's.

use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use russh::keys::ssh_key::{Algorithm, PublicKey};
use sha1::Sha1;

/// What the files say of a host's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Known,
    Unknown,
    /// The host has another key there.
    Changed {
        file: PathBuf,
        line: usize,
    },
    Revoked {
        file: PathBuf,
        line: usize,
    },
}

/// One line that concerns a host.
struct Entry {
    file: PathBuf,
    line: usize,
    marker: Option<String>,
    key: Option<PublicKey>,
}

/// The name a host is listed under: with its port when that isn't 22.
pub fn listed_as(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

fn entries(files: &[PathBuf], name: &str) -> Vec<Entry> {
    let mut found = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read(file) else { continue };
        for (at, line) in String::from_utf8_lossy(&text).lines().enumerate() {
            let mut words = line.split_whitespace().peekable();
            let marker = words.next_if(|w| w.starts_with('@')).map(String::from);
            let Some(names) = words.next().filter(|w| !w.starts_with('#')) else { continue };
            if !names_host(names, name) {
                continue;
            }
            let key = words.next().zip(words.next()).and_then(|(kind, key)| format!("{kind} {key}").parse().ok());
            found.push(Entry { file: file.clone(), line: at + 1, marker, key });
        }
    }
    found
}

/// Whether a line's names (separated by commas; one with `!` takes the host out) include `host`.
fn names_host(names: &str, host: &str) -> bool {
    let mut matched = false;
    for name in names.split(',') {
        if let Some(name) = name.strip_prefix('!') {
            if wildcard(&name.to_ascii_lowercase(), host) {
                return false;
            }
        } else if let Some(hashed) = name.strip_prefix("|1|") {
            matched |= hashed_is(hashed, host);
        } else {
            matched |= wildcard(&name.to_ascii_lowercase(), host);
        }
    }
    matched
}

fn hashed_is(hashed: &str, host: &str) -> bool {
    let decode = |text: &str| base64::engine::general_purpose::STANDARD.decode(text).ok();
    let Some((salt, hash)) = hashed.split_once('|').and_then(|(s, h)| Some((decode(s)?, decode(h)?))) else {
        return false;
    };
    Hmac::<Sha1>::new_from_slice(&salt).is_ok_and(|mac| mac.chain_update(host).verify_slice(&hash).is_ok())
}

/// `*` stands for any characters and `?` for one.
pub(crate) fn wildcard(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    // Where to go back to: the last `*`, and how much it took.
    let (mut p, mut t, mut star) = (0, 0, None);
    while t < text.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(c) if *c == '?' || *c == text[t] => (p, t) = (p + 1, t + 1),
            _ => match star {
                Some((at, taken)) => {
                    star = Some((at, taken + 1));
                    (p, t) = (at + 1, taken + 1);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// Whether an authority vouches for the host's keys: certificates are the system's `ssh`'s to check.
pub fn has_authority(files: &[PathBuf], name: &str) -> bool {
    entries(files, name).iter().any(|e| e.marker.as_deref() == Some("@cert-authority"))
}

/// The kinds of keys known for the host, to ask the server for one of those.
pub fn known_algorithms(files: &[PathBuf], name: &str) -> Vec<Algorithm> {
    let known = entries(files, name).into_iter().filter(|e| e.marker.is_none());
    known.filter_map(|e| e.key).map(|key| key.algorithm()).collect()
}

/// What the files say of `key` for the host listed as `name`.
pub fn check(files: &[PathBuf], name: &str, key: &PublicKey) -> Verdict {
    let entries = entries(files, name);
    let same = |e: &Entry| e.key.as_ref().is_some_and(|k| k.key_data() == key.key_data());
    let place = |e: &Entry| (e.file.clone(), e.line);
    if let Some((file, line)) = entries.iter().find(|e| e.marker.as_deref() == Some("@revoked") && same(e)).map(place) {
        return Verdict::Revoked { file, line };
    }
    let mut plain = entries.iter().filter(|e| e.marker.is_none() && e.key.is_some()).peekable();
    let first = plain.peek().map(|e| place(e));
    match first {
        None => Verdict::Unknown,
        Some(_) if plain.any(same) => Verdict::Known,
        // A key of another kind counts too: the server was asked for the known ones.
        Some((file, line)) => Verdict::Changed { file, line },
    }
}

/// Adds the host's key to the user's file; `hashed` hides its name there, as `HashKnownHosts` asks.
pub fn add(file: &Path, name: &str, key: &PublicKey, hashed: bool) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        if !dir.exists() {
            std::fs::create_dir_all(dir)?;
            #[cfg(unix)]
            std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        }
    }
    let name = if hashed { hash_name(name) } else { name.to_string() };
    let key = PublicKey::new(key.key_data().clone(), "").to_openssh().map_err(std::io::Error::other)?;
    let ends_a_line = std::fs::read(file).map_or(true, |text| text.is_empty() || text.ends_with(b"\n"));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let line = format!("{}{name} {}\n", if ends_a_line { "" } else { "\n" }, key.trim());
    options.open(file)?.write_all(line.as_bytes())
}

fn hash_name(name: &str) -> String {
    let mut salt = [0; 20];
    OsRng.fill_bytes(&mut salt);
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    match Hmac::<Sha1>::new_from_slice(&salt) {
        Ok(mac) => format!("|1|{}|{}", encode(&salt), encode(&mac.chain_update(name).finalize().into_bytes())),
        Err(_) => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const TWO: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF";

    fn key(text: &str) -> PublicKey {
        text.parse().unwrap()
    }

    fn file(text: &str) -> (tempfile::TempDir, Vec<PathBuf>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("known_hosts");
        std::fs::write(&path, text).unwrap();
        (dir, vec![path])
    }

    #[test]
    fn tells_known_new_and_changed_keys() {
        let (_dir, files) = file(&format!("# a comment\nother {TWO}\nbox,10.0.0.5 {ONE}\n[box]:2222 {TWO}\n"));
        assert_eq!(check(&files, "box", &key(ONE)), Verdict::Known);
        assert_eq!(check(&files, "10.0.0.5", &key(ONE)), Verdict::Known);
        assert_eq!(check(&files, "box", &key(TWO)), Verdict::Changed { file: files[0].clone(), line: 3 });
        assert_eq!(check(&files, &listed_as("Box", 2222), &key(TWO)), Verdict::Known);
        assert_eq!(check(&files, "new", &key(ONE)), Verdict::Unknown);
        assert_eq!(check(&[PathBuf::from("/no/such/file")], "box", &key(ONE)), Verdict::Unknown);
    }

    /// A revoked key is refused also where another line knows it, and an authority's key is no host's own.
    #[test]
    fn honors_the_markers() {
        let text = format!("box {ONE}\n@revoked * {ONE}\n@cert-authority *.corp {TWO}\n");
        let (_dir, files) = file(&text);
        assert_eq!(check(&files, "box", &key(ONE)), Verdict::Revoked { file: files[0].clone(), line: 2 });
        assert!(has_authority(&files, "a.corp") && !has_authority(&files, "box"));
        assert_eq!(check(&files, "a.corp", &key(TWO)), Verdict::Unknown);
    }

    #[test]
    fn matches_wildcards_and_exceptions() {
        assert!(wildcard("*.example.com", "a.b.example.com") && wildcard("10.0.?.*", "10.0.3.44") && wildcard("*", ""));
        assert!(!wildcard("*.example.com", "example.com") && !wildcard("a?", "a"));
        assert!(names_host("*.corp,!bad.corp", "good.corp") && !names_host("*.corp,!bad.corp", "bad.corp"));
    }

    /// Both ways of writing a name are found again, after a last line without its end too.
    #[test]
    fn adds_what_it_finds_again() {
        for hashed in [false, true] {
            let (_dir, files) = file(&format!("other {TWO}"));
            add(&files[0], "[box]:2222", &key(ONE), hashed).unwrap();
            assert_eq!(check(&files, "[box]:2222", &key(ONE)), Verdict::Known);
            assert_eq!(check(&files, "other", &key(TWO)), Verdict::Known);
            let text = std::fs::read_to_string(&files[0]).unwrap();
            assert_eq!(text.contains("[box]"), !hashed, "{text}");
        }
    }

    /// A line `ssh-keygen -H` wrote.
    #[test]
    fn reads_names_hashed_by_openssh() {
        let line = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak=";
        assert!(names_host(line, "example.com") && !names_host(line, "example.org"));
    }
}
