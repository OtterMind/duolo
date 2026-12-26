//! The user's `~/.ssh/config`: what it says for a host, and the names in it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crate::Target;

/// What `ssh` would use for a host.
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    /// `ssh -G`'s lines: a keyword in lower case and its value. Empty without an `ssh` program.
    options: Vec<(String, String)>,
    pub user: String,
    pub host: String,
    pub port: u16,
}

/// The user's `ssh`: on Windows its own one first, as a PATH there may hold Git's, which knows neither the Windows
/// agent nor the user's config folder.
pub fn ssh_program() -> Option<PathBuf> {
    if cfg!(windows) {
        let own =
            std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32").join("OpenSSH").join("ssh.exe"));
        if let Some(own) = own.filter(|p| p.is_file()) {
            return Some(own);
        }
    }
    which::which("ssh").ok()
}

/// The arguments naming the host. After `--`: a name is never an option.
pub(crate) fn host_args(target: &Target, config: Option<&Path>) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(config) = config {
        args.extend(["-F".to_string(), config.display().to_string()]);
    }
    if let Some(port) = target.port {
        args.extend(["-p".to_string(), port.to_string()]);
    }
    args.extend(["--".to_string(), target.destination()]);
    args
}

/// Asks `ssh` itself (`ssh -G`), which knows every way a config can say something. Without one, what was typed.
pub fn resolve(target: &Target, config: Option<&Path>) -> Resolved {
    let printed = ssh_program().and_then(|ssh| {
        let mut cmd = duolo_core::process::command(ssh);
        cmd.arg("-G").args(host_args(target, config)).stdin(Stdio::null());
        // A `Match exec` runs a program of the user's.
        let output = duolo_core::process::output_tree_within(&mut cmd, Duration::from_secs(15)).ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    });
    Resolved::read(target, printed.as_deref().unwrap_or(""))
}

impl Resolved {
    pub(crate) fn read(target: &Target, printed: &str) -> Self {
        let options: Vec<(String, String)> = printed
            .lines()
            .filter_map(|line| line.trim().split_once(' '))
            .map(|(key, value)| (key.to_ascii_lowercase(), value.trim().to_string()))
            .collect();
        let mut resolved = Self { options, ..Self::default() };
        let own = || std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default();
        let said = |key: &str| resolved.get(key).map(String::from);
        let user = said("user").or_else(|| target.user.clone()).unwrap_or_else(own);
        let host = said("hostname").unwrap_or_else(|| target.host.clone());
        let port = said("port").and_then(|p| p.parse().ok()).or(target.port).unwrap_or(22);
        (resolved.user, resolved.host, resolved.port) = (user, host, port);
        resolved
    }

    /// The option's value, unless it is unset (`none`).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.options.iter().find(|(k, v)| k == key && is_set(v)).map(|(_, v)| v.as_str())
    }

    fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.options.iter().filter(move |(k, v)| k == key && is_set(v)).map(|(_, v)| v.as_str())
    }

    /// The option is turned off by name, where leaving it out would mean a default.
    pub fn is_none(&self, key: &str) -> bool {
        self.options.iter().any(|(k, v)| k == key && v.eq_ignore_ascii_case("none"))
    }

    /// Whether the option is on; `ssh -G` says it as `yes` or `true`.
    pub fn on(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| matches!(v, "yes" | "true"))
    }

    pub fn off(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| matches!(v, "no" | "false"))
    }

    /// The key files to sign in with, in order: those configured, or the usual names. `Err` names one with a token
    /// only `ssh` fills in.
    pub fn identities(&self) -> Result<Vec<PathBuf>, String> {
        let set: Vec<&str> = self.all("identityfile").collect();
        if set.is_empty() {
            let usual = ["id_ed25519", "id_ecdsa", "id_rsa"];
            return Ok(ssh_dir().map(|dir| usual.map(|name| dir.join(name)).to_vec()).unwrap_or_default());
        }
        set.into_iter().map(|path| self.expand(path).ok_or_else(|| path.to_string())).collect()
    }

    /// The files known hosts are in: the user's, then the system's.
    pub fn known_hosts(&self) -> Vec<PathBuf> {
        let listed = |key: &str| -> Vec<PathBuf> {
            self.get(key).map(split_paths).unwrap_or_default().iter().filter_map(|p| self.expand(p)).collect()
        };
        let mut files = listed("userknownhostsfile");
        if files.is_empty() && self.options.is_empty() {
            files.extend(ssh_dir().map(|dir| dir.join("known_hosts")));
        }
        files.extend(listed("globalknownhostsfile"));
        files
    }

    /// `~` and the tokens that stand for what is known here.
    pub(crate) fn expand(&self, path: &str) -> Option<PathBuf> {
        let home = dirs::home_dir()?;
        let mut text = String::new();
        let mut chars = path.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                text.push(c);
                continue;
            }
            match chars.next()? {
                '%' => text.push('%'),
                'd' => text.push_str(&home.to_string_lossy()),
                'h' => text.push_str(&self.host),
                'p' => text.push_str(&self.port.to_string()),
                'r' => text.push_str(&self.user),
                _ => return None,
            }
        }
        let below = |start: &str| text.strip_prefix(start)?.strip_prefix(['/', '\\']);
        if let (Some(rest), Some(data)) = (below(PROGRAM_DATA), std::env::var_os("ProgramData")) {
            return Some(PathBuf::from(data).join(rest));
        }
        match below("~") {
            Some(rest) => Some(home.join(rest)),
            None => Some(PathBuf::from(text)),
        }
    }
}

fn is_set(value: &str) -> bool {
    !value.is_empty() && !value.eq_ignore_ascii_case("none")
}

fn ssh_dir() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join(".ssh"))
}

/// What Windows' `ssh -G` prints for `%ProgramData%`.
const PROGRAM_DATA: &str = "__PROGRAMDATA__";

/// The paths on one line of `ssh -G`, which puts no quotes around those with a space. One that exists ends where it
/// does; the others where the next one starts, or a new `known_hosts` would be made at half a path.
fn split_paths(text: &str) -> Vec<String> {
    if text.contains('"') {
        return split_quoted(text);
    }
    let starts = |word: &str| {
        let drive = word.as_bytes().get(1) == Some(&b':') && word.as_bytes()[0].is_ascii_alphabetic();
        drive || word.starts_with(['/', '\\', '~', '%']) || word.starts_with(PROGRAM_DATA)
    };
    let words: Vec<&str> = text.split(' ').collect();
    let mut paths = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let there = (at + 1..=words.len()).rev().find(|&end| Path::new(&words[at..end].join(" ")).is_file());
        let next = || (at + 1..words.len()).find(|&i| starts(words[i])).unwrap_or(words.len());
        let end = there.unwrap_or_else(next);
        paths.push(words[at..end].join(" "));
        at = end;
    }
    paths.retain(|path| !path.trim().is_empty());
    paths
}

/// Words separated by spaces, some in double quotes.
fn split_quoted(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let (mut word, mut quoted, mut any) = (String::new(), false, false);
    for c in text.chars() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if any {
                    words.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => {
                word.push(c);
                any = true;
            }
        }
    }
    if any {
        words.push(word);
    }
    words
}

/// The hosts named in the user's config, to choose from: names without wildcards, in the order written, with what
/// `Include` adds.
pub fn names() -> Vec<String> {
    let Some(dir) = ssh_dir() else { return Vec::new() };
    let mut found = Vec::new();
    names_in(&dir.join("config"), &dir, 0, &mut found);
    found
}

/// As deep as OpenSSH follows an `Include` in an included file.
const INCLUDE_DEPTH: usize = 16;

fn names_in(file: &Path, dir: &Path, depth: usize, found: &mut Vec<String>) {
    if depth > INCLUDE_DEPTH {
        return;
    }
    let Ok(text) = std::fs::read(file) else { return };
    for line in String::from_utf8_lossy(&text).lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else { continue };
        let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        if key.eq_ignore_ascii_case("host") {
            for name in split_quoted(value) {
                let plain = !name.contains(['*', '?', '!']) && Target::parse(&name).is_ok();
                if plain && !found.contains(&name) {
                    found.push(name);
                }
            }
        } else if key.eq_ignore_ascii_case("include") {
            for pattern in split_quoted(value) {
                let path = match pattern.strip_prefix("~/") {
                    Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
                    None => dir.join(&pattern),
                };
                for file in matching(&path) {
                    names_in(&file, dir, depth + 1, found);
                }
            }
        }
    }
}

/// The files a path with `*` and `?` in it names, sorted.
fn matching(pattern: &Path) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::new()];
    for part in pattern.components() {
        let name = part.as_os_str().to_string_lossy();
        if !name.contains(['*', '?']) {
            paths.iter_mut().for_each(|p| p.push(part));
            continue;
        }
        let mut next = Vec::new();
        for dir in &paths {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let file = entry.file_name();
                let file = file.to_string_lossy();
                if (!file.starts_with('.') || name.starts_with('.')) && crate::known_hosts::wildcard(&name, &file) {
                    next.push(entry.path());
                }
            }
        }
        next.sort();
        paths = next;
    }
    paths.retain(|p| p.is_file());
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(text: &str) -> Target {
        Target::parse(text).unwrap()
    }

    #[test]
    fn takes_what_ssh_says_over_what_was_typed() {
        let printed = "user deploy\nhostname 10.0.0.5\nport 2200\nidentityfile ~/.ssh/%h key\nidentityfile /k/%%x\n\
                       proxycommand none\ngssapiauthentication yes\nuserknownhostsfile /a/k1 \"/b c/k2\"\n";
        let resolved = Resolved::read(&target("devbox"), printed);
        assert_eq!((resolved.user.as_str(), resolved.host.as_str(), resolved.port), ("deploy", "10.0.0.5", 2200));
        assert_eq!(resolved.get("proxycommand"), None);
        assert!(resolved.on("gssapiauthentication"));
        let home = dirs::home_dir().unwrap();
        assert_eq!(resolved.identities().unwrap(), [home.join(".ssh/10.0.0.5 key"), PathBuf::from("/k/%x")]);
        assert_eq!(resolved.known_hosts(), [PathBuf::from("/a/k1"), PathBuf::from("/b c/k2")]);
        assert_eq!(Resolved::read(&target("x"), "identityfile ~/%C\n").identities(), Err("~/%C".into()));
    }

    /// `ssh -G` puts no quotes around a path with a space, such as those in `C:\\Users\\First Last`.
    #[test]
    fn known_hosts_paths_may_have_spaces() {
        let listed = |user: &str, global: &str| {
            let printed = format!("userknownhostsfile {user}\nglobalknownhostsfile {global}\n");
            Resolved::read(&target("x"), &printed).known_hosts()
        };
        let paths = |all: &[&str]| all.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(listed("/a b/k /c", "none"), paths(&["/a b/k", "/c"]));
        assert_eq!(
            listed(r"C:\Users\First Last/.ssh/known_hosts C:\Users\First Last/.ssh/known_hosts2", "/etc/k1 /etc/k2"),
            paths(&[
                r"C:\Users\First Last/.ssh/known_hosts",
                r"C:\Users\First Last/.ssh/known_hosts2",
                "/etc/k1",
                "/etc/k2"
            ])
        );
        // One that is there says itself where it ends.
        let dir = tempfile::tempdir().unwrap();
        let odd = dir.path().join("my /keys");
        std::fs::create_dir_all(odd.parent().unwrap()).unwrap();
        std::fs::write(&odd, "").unwrap();
        assert_eq!(listed(&format!("{} /c", odd.display()), "none"), [odd, PathBuf::from("/c")]);
    }

    /// What `ssh -G` prints on Windows for the system's files.
    #[cfg(windows)]
    #[test]
    fn finds_the_systems_known_hosts_on_windows() {
        let printed =
            "globalknownhostsfile __PROGRAMDATA__\\ssh/ssh_known_hosts __PROGRAMDATA__\\ssh/ssh_known_hosts2\n";
        let data = PathBuf::from(std::env::var_os("ProgramData").unwrap());
        let files = Resolved::read(&target("x"), printed).known_hosts();
        assert_eq!(files, [data.join("ssh/ssh_known_hosts"), data.join("ssh/ssh_known_hosts2")]);
    }

    #[test]
    fn works_without_an_ssh_program() {
        let resolved = Resolved::read(&target("me@host:2222"), "");
        assert_eq!((resolved.user.as_str(), resolved.host.as_str(), resolved.port), ("me", "host", 2222));
        assert_eq!(resolved.identities().unwrap().len(), 3);
        assert_eq!(resolved.known_hosts().len(), 1);
    }

    #[test]
    fn lists_names_with_what_is_included() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir(at("conf.d")).unwrap();
        std::fs::write(at("conf.d/b"), "Host included-b\n").unwrap();
        std::fs::write(at("conf.d/a"), "host = included-a\nInclude config\n").unwrap();
        let config =
            "Host dev staging *.corp !bad\n  HostName x\nInclude conf.d/*\n# Host commented\nHost \"dev\" last\n";
        std::fs::write(at("config"), config).unwrap();
        let mut found = Vec::new();
        names_in(&at("config"), dir.path(), 0, &mut found);
        assert_eq!(found, ["dev", "staging", "included-a", "last", "included-b"]);
    }
}
