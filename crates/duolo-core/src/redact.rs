//! Takes private things out of log text. [`secrets`] runs on every line as it is logged; [`private`] also takes out
//! paths, addresses and names, for logs a user sends (docs/error-reporting.md). Patterns can't find everything, so the
//! user sees the text before it is sent; what is sent by itself never relies on this (`crate::errors`).

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static SECRETS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    vec![
        (regex(r"-----BEGIN [A-Z ]*PRIVATE KEY[\s\S]*?(?:-----END [A-Z ]*-----|\z)"), "[secret]"),
        (
            regex(concat!(
                r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_\w{20,}|glpat-[\w-]{20,}|sk-[\w-]{20,}|npm_[A-Za-z0-9]{30,}",
                r"|xox[a-z]-[\w-]{10,}|AKIA[0-9A-Z]{16}|AIza[\w-]{35}|eyJ[\w-]{10,}\.[\w-]{10,}\.[\w-]*)"
            )),
            "[secret]",
        ),
        (regex(r"(?i)\b(bearer|basic)\s+[\w.~+/=-]{12,}"), "$1 [secret]"),
        (regex(r"://[^/\s@]+@"), "://[secret]@"),
        (
            regex(concat!(
                r#"(?i)\b([\w-]*(?:token|secret|password|passwd|api[_-]?key|access[_-]?key|private[_-]?key|authorization|cookie))"#,
                r#"(\\?["']?\s*[:=]\s*)(\\?"[^"\n]*"?|'[^'\n]*'?|[^\s"',;&}]+)"#
            )),
            "$1$2[secret]",
        ),
    ]
});

/// `text` without keys, tokens and passwords.
pub fn secrets(text: &str) -> Cow<'_, str> {
    let mut text = Cow::Borrowed(text);
    for (pattern, with) in SECRETS.iter() {
        if let Cow::Owned(changed) = pattern.replace_all(&text, *with) {
            text = Cow::Owned(changed);
        }
    }
    text
}

static URL: LazyLock<Regex> = LazyLock::new(|| regex(r#"\b[a-z][a-z0-9+.-]*://[^\s"'`<>)]+"#));
static EMAIL: LazyLock<Regex> = LazyLock::new(|| regex(r"\b[\w.+-]+@[\w-]+(?:\.[\w-]+)+\b"));
/// `git@host:owner/repo`.
static SSH_REMOTE: LazyLock<Regex> = LazyLock::new(|| regex(r#"\b[\w.-]+@[\w.-]+:[^/\s"'`][^\s"'`]*"#));
static IP: LazyLock<Regex> = LazyLock::new(|| regex(r"\b\d{1,3}(?:\.\d{1,3}){3}\b"));
/// The client as MySQL names it, by whatever its address resolves to: `'app'@'janes-mac.example.com'`,
/// `Host 'janes-mac' is not allowed to connect`. Not one already taken out.
static CLIENT: LazyLock<Regex> = LazyLock::new(|| regex(r"(@|\b[Hh]ost )'[^'\[\n]+'"));
const PATH_START: &str = r"(?:/|~[/\\]|[A-Za-z]:[/\\]|\\\\)";
static QUOTED_PATH: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r#""{PATH_START}[^"\n]+"|'{PATH_START}[^'\n]+'|`{PATH_START}[^`\n]+`"#)));
/// Up to a space, and past it while what follows still has a separator (`/Users/Jane Doe/app`).
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    let part = r#"[^\s"'`<>|)\],;]"#;
    regex(&format!(r#"(^|[\s(\[=:,<>|"'`]){PATH_START}{part}+(?: {part}*[/\\]{part}*)*"#))
});

/// `text` without secrets, paths, addresses and `names` (projects, branches, the user: what this computer knows, with
/// what to put in their place).
pub fn private(text: &str, names: &[(String, &str)]) -> String {
    let text = secrets(text);
    let mut names: Vec<_> = names.iter().filter(|(name, _)| name.chars().count() >= MIN_NAME).collect();
    // A name inside a longer one goes with it.
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    names.dedup();
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    // Around Duolo's own addresses, which stay.
    for url in URL.find_iter(&text) {
        if let Some(own) = own_url(url.as_str()) {
            out.push_str(&without(&text[done..url.start()], &names));
            out.push_str(own);
            done = url.end();
        }
    }
    out.push_str(&without(&text[done..], &names));
    out
}

fn without(text: &str, names: &[&(String, &str)]) -> String {
    let mut text = Cow::Borrowed(text);
    for (pattern, with) in [
        (&*URL, "[url]"),
        (&*SSH_REMOTE, "[url]"),
        (&*EMAIL, "[email]"),
        (&*QUOTED_PATH, "[path]"),
        (&*PATH, "$1[path]"),
        (&*IP, "[ip]"),
        (&*CLIENT, "$1'[host]'"),
    ] {
        if let Cow::Owned(changed) = pattern.replace_all(&text, with) {
            text = Cow::Owned(changed);
        }
    }
    let mut text = text.into_owned();
    for (name, with) in names {
        text = replace_word(&text, name, with);
    }
    text
}

/// A shorter name ("app", "web") is a word logs use for other things.
const MIN_NAME: usize = 4;

/// Addresses that say nothing about the user, without what follows the host unless it is one of Duolo's own scripts.
fn own_url(url: &str) -> Option<&str> {
    if ["tauri://localhost/", "http://tauri.localhost/", "https://tauri.localhost/"]
        .iter()
        .any(|ui| url.starts_with(ui))
    {
        return Some(url);
    }
    let host = url.match_indices('/').nth(2).map_or(url, |(end, _)| &url[..end]);
    crate::reports::is_official(host).then_some(host)
}

/// `text` with `with` in place of `word`, where it isn't part of a longer one.
pub fn replace_word(text: &str, word: &str, with: &str) -> String {
    let inside = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(word) {
        let (before, after) = (&rest[..at], &rest[at + word.len()..]);
        out.push_str(before);
        let part = before.chars().next_back().is_some_and(inside) || after.chars().next().is_some_and(inside);
        out.push_str(if part { word } else { with });
        rest = after;
    }
    out.push_str(rest);
    out
}

static HOME_PATH: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"(?i)(?:/Users/[^\s"'`<>|)\],;]+|/home/[^\s"'`<>|)\],;]+|[A-Za-z]:[/\\]Users[/\\][^\s"'`<>|)\],;]+)"#)
});
static SENSITIVE_DOTDIR: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?i)(?:~[/\\]|[/\\]|^|\s)\.(?:ssh|duolo)(?:[/\\]|$|\b)"#));
static DOTENV_REF: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?i)(?:^|[\s"'`/\\])\.env(?:\.[\w-]+)?\b"#));
static DOTENV_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(?m)^[ \t]*(?:export[ \t]+)?[A-Z][A-Z0-9_]{2,}(?:KEY|TOKEN|SECRET|PASSWORD|PASSWD|AUTH|CREDENTIAL|DSN|URI)[A-Z0-9_]*=[^\s#]+"#,
    )
});

/// Structured localization keys emitted by [`lan_warnings`].
pub const LAN_WARNING_PRIVATE_KEY: &str = "lan.redaction.privateKey";
pub const LAN_WARNING_SECRET: &str = "lan.redaction.secret";
pub const LAN_WARNING_SENSITIVE_DIR: &str = "lan.redaction.sensitiveDir";
pub const LAN_WARNING_DOTENV: &str = "lan.redaction.dotenv";
pub const LAN_WARNING_HOME_PATH: &str = "lan.redaction.homePath";

/// Scans a draft LAN reply for potential secret or local path leaks before a human sends it,
/// returning structured localization keys (`lan.redaction.*`).
pub fn lan_warnings(text: &str, home_dir: Option<&std::path::Path>) -> Vec<String> {
    let mut warnings = Vec::new();
    if text.contains("PRIVATE KEY-----") {
        warnings.push(LAN_WARNING_PRIVATE_KEY.into());
    }
    if secrets(text) != text {
        warnings.push(LAN_WARNING_SECRET.into());
    }
    if SENSITIVE_DOTDIR.is_match(text) {
        warnings.push(LAN_WARNING_SENSITIVE_DIR.into());
    }
    if DOTENV_REF.is_match(text) || DOTENV_ASSIGN.is_match(text) {
        warnings.push(LAN_WARNING_DOTENV.into());
    }
    let home_hit = home_dir.and_then(|h| h.to_str()).filter(|h| h.len() > 1).is_some_and(|h| text.contains(h));
    if home_hit || HOME_PATH.is_match(text) {
        warnings.push(LAN_WARNING_HOME_PATH.into());
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_out_secrets_and_leaves_the_rest() {
        for (text, want) in [
            ("clone https://me:pw@host/x failed", "clone https://[secret]@host/x failed"),
            ("GITHUB_TOKEN=abc123 set", "GITHUB_TOKEN=[secret] set"),
            (r#"{"apiKey":"abc def","n":1}"#, r#"{"apiKey":[secret],"n":1}"#),
            ("Authorization: Bearer abcdefghijklmnop", "Authorization: [secret] [secret]"),
            ("using ghp_0123456789abcdefghijABCDEFGHIJ012345 now", "using [secret] now"),
            ("-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY----- after", "[secret] after"),
            ("used 1200 tokens: fine", "used 1200 tokens: fine"),
            ("task 12 agent 3: input box not ready", "task 12 agent 3: input box not ready"),
        ] {
            assert_eq!(secrets(text), want, "{text}");
        }
    }

    #[test]
    fn takes_out_paths_and_addresses() {
        for (text, want) in [
            ("cannot open /Users/jane/work/app.rs: denied", "cannot open [path] denied"),
            ("in /Users/Jane Doe/work now", "in [path] now"),
            (r"at C:\Users\jane\x.txt", "at [path]"),
            (r#"cwd="/home/jane/my app" ok"#, "cwd=[path] ok"),
            ("push to git@github.com:acme/secret.git failed", "push to [url] failed"),
            ("GET https://github.com/acme/secret/pull/3 404", "GET [url] 404"),
            ("denied for 'app'@'janes-mac.example.com' (using", "denied for 'app'@'[host]' (using"),
            ("denied for 'app'@'10.1.2.3'", "denied for 'app'@'[ip]'"),
            ("Host 'janes-mac' is blocked", "Host '[host]' is blocked"),
            ("mail jane@example.com from 192.168.1.20", "mail [email] from [ip]"),
            ("save@tauri://localhost/assets/index-a1.js:1:20", "save@tauri://localhost/assets/index-a1.js:1:20"),
            ("connecting https://duolo.io/v1/connect?token=x", "connecting https://duolo.io"),
            ("panicked at crates/duolo-core/src/log.rs:3:4", "panicked at crates/duolo-core/src/log.rs:3:4"),
        ] {
            assert_eq!(private(text, &[]), want, "{text}");
        }
    }

    #[test]
    fn takes_out_the_names_it_is_given() {
        let names = [("acme-shop".into(), "[project]"), ("acme".into(), "[user]"), ("app".into(), "[project]")];
        assert_eq!(
            private("acme opened acme-shop, not acmeology; the app is fine", &names),
            "[user] opened [project], not acmeology; the app is fine"
        );
    }

    #[test]
    fn lan_warnings_detect_secrets_dotdirs_dotenv_and_home_paths() {
        let home = std::path::Path::new("/Users/alice");
        assert!(lan_warnings("Everything looks clean in src/main.rs", Some(home)).is_empty());

        let priv_key =
            lan_warnings("-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----", Some(home));
        assert!(priv_key.iter().any(|w| w == LAN_WARNING_PRIVATE_KEY));

        let token = lan_warnings("Use ghp_0123456789abcdefghijABCDEFGHIJ012345 to auth", Some(home));
        assert!(token.iter().any(|w| w == LAN_WARNING_SECRET));

        let ssh = lan_warnings("Check ~/.ssh/id_ed25519 or ~/.duolo/lan/identity.json", Some(home));
        assert!(ssh.iter().any(|w| w == LAN_WARNING_SENSITIVE_DIR));

        let env = lan_warnings("From .env.local:\nOPENAI_API_KEY=sk_test_1234567890", Some(home));
        assert!(env.iter().any(|w| w == LAN_WARNING_DOTENV));

        let abs = lan_warnings("File is at /Users/alice/work/repo/main.rs", Some(home));
        assert!(abs.iter().any(|w| w == LAN_WARNING_HOME_PATH));
    }
}
