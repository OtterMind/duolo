//! GitLab through the user's own `glab` command: finding it, running its REST calls (`glab api`), the hosts it is
//! signed in to, and telling which GitLab project a remote URL points to. Works the same for gitlab.com and for an
//! instance someone runs from the open-source edition: such an instance's name can be anything, so a host counts as
//! GitLab only when it is gitlab.com or `glab` is signed in to it. No git state is read here, so plugins can use it too.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::github::REPO_VARS;
use crate::UserError;

/// The host every `glab` knows without signing in.
pub const GITLAB_COM: &str = "gitlab.com";

/// A project on a GitLab instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitLabRepo {
    /// How `glab` knows the instance: the host, with the port when the web address has one (`git.corp:8443`).
    pub host: String,
    /// The project's full path: groups and the project (`group/sub/shop`).
    pub path: String,
}

/// A host `glab` is signed in to, as `glab auth status` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownHost {
    /// Lower case, with the port when it has one.
    pub host: String,
    /// The path the instance is served under (`gitlab` for `https://corp.example/gitlab/`), when it has one.
    pub subfolder: Option<String>,
}

impl GitLabRepo {
    /// The project a remote URL points to, when its host is gitlab.com or one of `known` (the hosts `glab` is
    /// signed in to). `https://host[:port][/sub]/group/project(.git)`, `git@host:group/project.git` and
    /// `ssh://git@host[:port]/group/project.git`. A web address's port names the instance (two on one machine are two
    /// instances); an ssh port is only how git reaches it. Ambiguous SSH endpoints are rejected.
    pub fn from_remote(url: &str, known: &[KnownHost]) -> Option<Self> {
        let candidate = Candidate::parse(url)?;
        let gitlab_com = KnownHost { host: GITLAB_COM.into(), subfolder: None };
        let mut matches = known.iter().filter(|k| candidate.is_on(k));
        let found = if candidate.is_on(&gitlab_com) {
            &gitlab_com
        } else {
            let first = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            first
        };
        let mut path = candidate.path.as_str();
        if let Some(sub) = found.subfolder.as_deref().filter(|_| candidate.web) {
            path = path.strip_prefix(sub)?.strip_prefix('/')?;
        }
        // A project lives in at least one group or user.
        let path = path.trim_matches('/');
        if !path.contains('/') || path.split('/').any(|s| matches!(s, "" | "." | "..")) {
            return None;
        }
        Some(Self { host: found.host.clone(), path: path.to_string() })
    }

    /// The project's path as one segment of an API endpoint: `projects/<id>/…`.
    pub fn id(&self) -> String {
        encode_segment(&self.path)
    }

    /// The project's page.
    pub fn web_url(&self, known: &[KnownHost]) -> String {
        let sub = known
            .iter()
            .find(|k| k.host == self.host)
            .and_then(|k| k.subfolder.as_deref())
            .map(|s| format!("/{s}"))
            .unwrap_or_default();
        format!("https://{}{sub}/{}", self.host, self.path)
    }
}

/// A remote's address taken apart, before knowing whether it is on GitLab.
struct Candidate {
    hostname: String,
    /// The port of a web address; an ssh port is not kept.
    port: Option<String>,
    path: String,
    /// An `http(s)://` address (its path may start with the instance's subfolder).
    web: bool,
}

impl Candidate {
    fn parse(url: &str) -> Option<Self> {
        let url = url.trim();
        let (authority, path, web) = match url.split_once("://") {
            Some((scheme, rest)) => {
                let scheme = scheme.to_ascii_lowercase();
                if !["http", "https", "ssh", "git", "git+ssh"].contains(&scheme.as_str()) {
                    return None;
                }
                let (authority, path) = rest.split_once('/')?;
                (authority, path, scheme.starts_with("http"))
            }
            // scp-like: `[user@]host:path`; a Windows drive (`C:\…`) or a local path is not one.
            None => {
                let (authority, path) = url.split_once(':')?;
                if authority.contains('/') || authority.contains('\\') || authority.len() < 2 {
                    return None;
                }
                (authority, path, false)
            }
        };
        let authority = authority.rsplit('@').next()?;
        let (hostname, port) = match authority.split_once(':') {
            Some((h, p)) => {
                let standard = if url.to_ascii_lowercase().starts_with("https://") { "443" } else { "80" };
                (h, (web && !p.is_empty() && p != standard).then(|| p.to_string()))
            }
            None => (authority, None),
        };
        let hostname = hostname.to_ascii_lowercase();
        if hostname.is_empty() {
            return None;
        }
        let path = path.trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path).to_string();
        Some(Self { hostname, port, path, web })
    }

    fn is_on(&self, known: &KnownHost) -> bool {
        let (name, port) = match known.host.split_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (known.host.as_str(), None),
        };
        let ours = match self.hostname.as_str() {
            "www.gitlab.com" | "altssh.gitlab.com" => GITLAB_COM,
            host => host,
        };
        // ssh to a GitLab often goes to the same name; a known host's own port has to match a web address's.
        name == ours && (!self.web || self.port.as_deref() == port)
    }
}

/// `group/sub/shop` → `group%2Fsub%2Fshop`: percent-encodes what isn't unreserved in a path segment.
pub fn encode_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// How long a `glab` command may take unless said otherwise.
pub const GLAB_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the hosts `glab` is signed in to are reused before asking again.
const KNOWN_HOSTS_TTL: Duration = Duration::from_secs(60);

/// GitLab's command line, as the user installed and signed in to it (Duolo keeps no token).
#[derive(Debug, Clone)]
pub struct Glab {
    program: PathBuf,
    timeout: Duration,
}

/// A failed REST call: the HTTP status `glab` reported, when it reported one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpStatus(pub u16);

impl std::fmt::Display for HttpStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {}", self.0)
    }
}

impl Glab {
    /// The installed `glab`; `glabMissing` when there is none.
    pub fn find() -> Result<Self> {
        let program = crate::process::find("glab").ok_or(UserError::GlabMissing)?;
        Ok(Self { program, timeout: GLAB_TIMEOUT })
    }

    /// A given program (a fake one in tests).
    pub fn at(program: &Path) -> Self {
        Self { program: program.to_path_buf(), timeout: GLAB_TIMEOUT }
    }

    /// Each command may take at most `timeout`; past it, `glab` and what it started are ended (`glabTimedOut`).
    pub fn within(self, timeout: Duration) -> Self {
        Self { timeout, ..self }
    }

    /// A REST call to `host`'s API (`glab api`): `endpoint` is relative to `/api/v4` (a query string included),
    /// `method` GET, POST, PUT or DELETE, `body` sent as JSON on standard input (so a long description fits on any
    /// system's command line and nested parameters keep their shape). Returns the response body. Fails with
    /// `glabSignedOut` on HTTP 401, otherwise `glabFailed` with the reason; the HTTP status, when there was one, is
    /// attached ([`http_status`]).
    pub fn api(&self, host: &str, method: &str, endpoint: &str, body: Option<&serde_json::Value>) -> Result<String> {
        let mut args = vec!["api", "--method", method, endpoint];
        let input = body.map(|b| b.to_string()).unwrap_or_default();
        if body.is_some() {
            args.extend(["--input", "-"]);
        }
        self.run_with_input(host, &args, input.as_bytes())
    }

    /// Runs `glab` for `host` (as `GITLAB_HOST`): no questions (there is no terminal to answer them, it would
    /// wait forever), no update check, no colour, no pager.
    pub fn run(&self, host: &str, args: &[&str]) -> Result<String> {
        self.run_with_input(host, args, &[])
    }

    fn run_with_input(&self, host: &str, args: &[&str], input: &[u8]) -> Result<String> {
        let mut cmd = crate::process::command(&self.program);
        cmd.args(args).current_dir(crate::process::home_dir());
        for var in REPO_VARS {
            cmd.env_remove(var);
        }
        if !host.is_empty() {
            cmd.env("GITLAB_HOST", host);
            // Environment tokens bypass the CLI's per-host keyring. Never forward one to another instance.
            if token_host().as_deref() != Some(host) {
                cmd.env_remove("GITLAB_TOKEN").env_remove("GLAB_TOKEN");
            }
        }
        cmd.env("GLAB_NO_PROMPT", "1")
            .env("GLAB_CHECK_UPDATE", "false")
            .env("GLAB_SEND_TELEMETRY", "false")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("NO_COLOR", "1")
            .env("PAGER", "")
            .env("GLAB_PAGER", "");
        let output =
            crate::process::output_tree_with_input(&mut cmd, input, self.timeout).map_err(|err| match err.kind() {
                std::io::ErrorKind::TimedOut => UserError::GlabTimedOut { seconds: self.timeout.as_secs() },
                _ => UserError::GlabMissing,
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let status = parse_http_status(&stderr);
            let err = anyhow::Error::from(classify(host, &stderr, status));
            return Err(match status {
                Some(code) => err.context(HttpStatus(code)),
                None => err,
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// The hosts `glab` is signed in to. The CLI can contact configured hosts to verify them. Cached for
    /// a minute (each recognition of a remote uses it). Empty when `glab` isn't installed or says nothing.
    pub fn known_hosts(&self) -> Vec<KnownHost> {
        static CACHE: Mutex<Option<(PathBuf, Instant, Vec<KnownHost>)>> = Mutex::new(None);
        let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((program, at, hosts)) = cache.as_ref() {
            if *program == self.program && at.elapsed() < KNOWN_HOSTS_TTL {
                return hosts.clone();
            }
        }
        let quick = Self { timeout: Duration::from_secs(10), ..self.clone() };
        // `auth status` fails when one of the hosts is signed out, but still lists the others.
        let mut cmd = crate::process::command(&quick.program);
        cmd.args(["auth", "status", "--all"])
            .current_dir(crate::process::home_dir())
            .env_remove("GITLAB_TOKEN")
            .env_remove("GLAB_TOKEN")
            .env("GLAB_NO_PROMPT", "1")
            .env("GLAB_CHECK_UPDATE", "false")
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null());
        let mut hosts = crate::process::output_tree_within(&mut cmd, quick.timeout)
            .and_then(|out| {
                if !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("unknown flag") {
                    let mut legacy = crate::process::command(&quick.program);
                    legacy
                        .args(["auth", "status"])
                        .env_remove("GITLAB_TOKEN")
                        .env_remove("GLAB_TOKEN")
                        .current_dir(crate::process::home_dir())
                        .env("GLAB_CHECK_UPDATE", "false")
                        .env("NO_COLOR", "1");
                    crate::process::output_tree_within(&mut legacy, quick.timeout)
                } else {
                    Ok(out)
                }
            })
            .map(|out| {
                let mut text = String::from_utf8_lossy(&out.stdout).to_string();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                parse_auth_status(&text)
            })
            .unwrap_or_default();
        if let Some(host) = token_host().filter(|name| !hosts.iter().any(|k| k.host == *name)) {
            hosts.push(KnownHost { host, subfolder: None });
        }
        *cache = Some((self.program.clone(), Instant::now(), hosts.clone()));
        hosts
    }
}

fn token_host() -> Option<String> {
    if !["GITLAB_TOKEN", "GLAB_TOKEN"].iter().any(|key| std::env::var_os(key).is_some_and(|s| !s.is_empty())) {
        return None;
    }
    let host = std::env::var("GITLAB_HOST").unwrap_or_else(|_| GITLAB_COM.to_string());
    let name = host.split_once("://").map_or(host.as_str(), |(_, s)| s).trim_end_matches('/');
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c)))
        .then(|| name.to_ascii_lowercase())
}

/// The hosts in `glab auth status`'s output that are signed in, with the subfolder each is served under. A host's
/// block starts with its name at the start of a line; its details are indented below it.
pub fn parse_auth_status(text: &str) -> Vec<KnownHost> {
    let mut hosts: Vec<(KnownHost, bool)> = Vec::new();
    let mut active = false;
    for line in text.lines() {
        let line = strip_ansi(line);
        let detail = line.trim();
        if detail.is_empty() {
            continue;
        }
        if !line.starts_with(char::is_whitespace) {
            let name = detail.trim_end_matches(':');
            let valid = name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
                && name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
            active = valid;
            if valid {
                hosts.push((KnownHost { host: name.to_ascii_lowercase(), subfolder: None }, false));
            }
            continue;
        }
        if !active {
            continue;
        }
        let Some((host, signed_in)) = hosts.last_mut() else { continue };
        let lower = detail.to_ascii_lowercase();
        if lower.contains("logged in to") && !lower.contains("not logged") {
            *signed_in = true;
        }
        if let Some((_, sub)) = detail.split_once("Subfolder:") {
            let path = sub.trim().trim_matches('/');
            if !path.is_empty() {
                host.subfolder = Some(path.into());
            }
        }
        if let Some(endpoint) = detail.split("REST API Endpoint:").nth(1) {
            let url = endpoint.trim();
            let path = url.split_once("://").and_then(|(_, rest)| rest.split_once('/')).map(|(_, p)| p);
            let sub = path.and_then(|p| p.trim_end_matches('/').strip_suffix("api/v4")).map(|s| s.trim_matches('/'));
            if let Some(path) = sub.filter(|s| !s.is_empty()) {
                host.subfolder = Some(path.into());
            }
        }
    }
    hosts.into_iter().filter(|(_, signed_in)| *signed_in).map(|(host, _)| host).collect()
}

fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// `glab: 404 Project Not Found (HTTP 404)` → 404. When the server's answer has no message of its own (an endpoint
/// an older version lacks) glab says only `glab: HTTP 404`.
fn parse_http_status(stderr: &str) -> Option<u16> {
    let at = stderr.rfind("HTTP ")?;
    let digits: String = stderr[at + 5..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|code| (100..600).contains(code))
}

/// The status a failed REST call reported (see [`Glab::api`]).
pub fn http_status(err: &anyhow::Error) -> Option<u16> {
    err.downcast_ref::<HttpStatus>().map(|s| s.0)
}

fn classify(host: &str, stderr: &str, status: Option<u16>) -> UserError {
    let lower = stderr.to_ascii_lowercase();
    if status == Some(401) || lower.contains("glab auth login") || lower.contains("not logged in") {
        let host = if host.is_empty() { GITLAB_COM.to_string() } else { host.to_string() };
        return UserError::GlabSignedOut { host };
    }
    let detail = stderr
        .lines()
        .map(|l| strip_ansi(l).trim().to_string())
        .map(|l| l.strip_prefix("glab:").map(str::trim).map(String::from).unwrap_or(l))
        .find(|l| !l.is_empty() && l != "ERROR")
        .unwrap_or_default();
    UserError::GlabFailed { detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(name: &str, sub: Option<&str>) -> KnownHost {
        KnownHost { host: name.into(), subfolder: sub.map(String::from) }
    }

    fn repo(host: &str, path: &str) -> Option<GitLabRepo> {
        Some(GitLabRepo { host: host.into(), path: path.into() })
    }

    #[test]
    fn gitlab_com_without_signing_in() {
        assert_eq!(GitLabRepo::from_remote("https://gitlab.com/acme/shop.git", &[]), repo("gitlab.com", "acme/shop"));
        assert_eq!(
            GitLabRepo::from_remote("git@gitlab.com:acme/web/shop.git", &[]),
            repo("gitlab.com", "acme/web/shop")
        );
        assert_eq!(GitLabRepo::from_remote("https://gitlab.com/acme", &[]), None, "a group is no project");
        assert_eq!(GitLabRepo::from_remote("https://github.com/acme/shop", &[]), None);
        assert_eq!(GitLabRepo::from_remote("/srv/git/shop.git", &[]), None);
        assert_eq!(GitLabRepo::from_remote("C:\\repos\\shop", &[]), None);
    }

    #[test]
    fn a_self_hosted_instance_once_glab_knows_it() {
        let url = "https://git.corp.example/platform/api/shop.git";
        assert_eq!(GitLabRepo::from_remote(url, &[]), None, "an unknown host isn't taken for GitLab");
        let known = [host("git.corp.example", None)];
        assert_eq!(GitLabRepo::from_remote(url, &known), repo("git.corp.example", "platform/api/shop"));
        assert_eq!(
            GitLabRepo::from_remote("ssh://git@git.corp.example:2222/platform/shop.git", &known),
            repo("git.corp.example", "platform/shop"),
            "an ssh port is only transport"
        );
        assert_eq!(
            GitLabRepo::from_remote("git@GIT.corp.example:platform/shop", &known),
            repo("git.corp.example", "platform/shop")
        );
    }

    #[test]
    fn a_web_port_names_the_instance() {
        let known = [host("localhost:8929", None)];
        assert_eq!(
            GitLabRepo::from_remote("http://localhost:8929/duolo-test/shop.git", &known),
            repo("localhost:8929", "duolo-test/shop")
        );
        assert_eq!(GitLabRepo::from_remote("http://localhost:9000/duolo-test/shop.git", &known), None);
        assert_eq!(
            GitLabRepo::from_remote("ssh://git@localhost:2224/duolo-test/shop.git", &known),
            repo("localhost:8929", "duolo-test/shop")
        );
        let portless = [host("git.corp.example", None)];
        assert!(GitLabRepo::from_remote("https://git.corp.example:8443/a/b", &portless).is_none());
        let multiple = [host("localhost:8929", None), host("localhost:9000", None)];
        assert!(GitLabRepo::from_remote("git@localhost:a/b", &multiple).is_none());
    }

    #[test]
    fn an_instance_under_a_subfolder() {
        let known = [host("corp.example", Some("gitlab"))];
        assert_eq!(
            GitLabRepo::from_remote("https://corp.example/gitlab/team/shop.git", &known),
            repo("corp.example", "team/shop")
        );
        assert_eq!(
            GitLabRepo::from_remote("git@corp.example:team/shop.git", &known),
            repo("corp.example", "team/shop")
        );
        assert_eq!(repo("corp.example", "team/shop").unwrap().web_url(&known), "https://corp.example/gitlab/team/shop");
    }

    #[test]
    fn project_ids_are_encoded() {
        assert_eq!(repo("gitlab.com", "a/b.c/d_e").unwrap().id(), "a%2Fb.c%2Fd_e");
        assert_eq!(encode_segment("feature/x y"), "feature%2Fx%20y");
    }

    #[test]
    fn signed_in_hosts_from_auth_status() {
        let text = "\u{1b}[1mlocalhost:8929\u{1b}[0m\n  ✓ Logged in to localhost:8929 as root (keyring)\n  \
                    ✓ REST API Endpoint: http://localhost:8929/api/v4/\n\
                    corp.example\n  ✓ Logged in to corp.example as me (config)\n  \
                    ✓ REST API Endpoint: https://corp.example/gitlab/api/v4/\n\
                    gitlab.com\n  x gitlab.com: API call failed: 401 Unauthorized\n  ! No token found\n";
        assert_eq!(
            parse_auth_status(text),
            vec![host("localhost:8929", None), host("corp.example", Some("gitlab"))],
            "gitlab.com is signed out"
        );
        assert!(parse_auth_status("No hosts are configured.").is_empty());
    }

    #[test]
    fn explicit_subfolder_and_unknown_output_blocks() {
        let hosts = parse_auth_status("corp.test:8443\n  ✓ Logged in to corp.test:8443\n  ✓ Subfolder: /tools/git/\n  ✓ REST API Endpoint: https://corp.test:8443/api/v4/\nAnother message\n  Subfolder: wrong");
        assert_eq!(hosts, vec![host("corp.test:8443", Some("tools/git"))]);
        assert_eq!(
            GitLabRepo::from_remote("https://corp.test:8443/tools/git/g/a/b.git", &hosts),
            repo("corp.test:8443", "g/a/b")
        );
        assert!(GitLabRepo::from_remote("https://corp.test:8443/g/a/b.git", &hosts).is_none());
    }

    #[test]
    fn glab_failures() {
        assert_eq!(parse_http_status("glab: 404 Project Not Found (HTTP 404)"), Some(404));
        assert_eq!(parse_http_status("Get \"https://x/api/v4\": EOF."), None);
        assert_eq!(parse_http_status("glab: HTTP 404"), Some(404));
        assert_eq!(parse_http_status("glab: HTTP 403\n"), Some(403));
        assert_eq!(parse_http_status("glab: HTTP request failed"), None);
        assert_eq!(
            classify("git.corp", "glab: 401 Unauthorized (HTTP 401)", Some(401)),
            UserError::GlabSignedOut { host: "git.corp".into() }
        );
        assert_eq!(
            classify("x", "          \n   ERROR  \n  Get \"https://x/api/v4/version\": EOF.\n", None),
            UserError::GlabFailed { detail: "Get \"https://x/api/v4/version\": EOF.".into() }
        );
        assert_eq!(
            classify("x", "glab: 404 Project Not Found (HTTP 404)", Some(404)),
            UserError::GlabFailed { detail: "404 Project Not Found (HTTP 404)".into() }
        );
    }

    /// A `glab` that never answers is ended in time.
    #[cfg(unix)]
    #[test]
    fn a_stuck_glab_times_out() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("glab");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let glab = Glab::at(&script).within(Duration::from_secs(1));
        let err = glab.api("gitlab.com", "GET", "user", None).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::GlabTimedOut { seconds: 1 }));
    }

    /// The host goes in `GITLAB_HOST`, the body as JSON on standard input, and an HTTP status comes back with the error.
    #[cfg(unix)]
    #[test]
    fn api_calls_go_to_the_project_s_host() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("glab");
        let log = dir.path().join("log");
        let fake = format!(
            "#!/bin/sh\necho \"$GITLAB_HOST $*\" >> {l}\ncat >> {l}\necho >> {l}\ncase \"$*\" in *missing*) echo 'glab: 404 Not Found (HTTP 404)' >&2; exit 1;; esac\necho '{{\"ok\":1}}'\n",
            l = log.display()
        );
        std::fs::write(&script, fake).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let glab = Glab::at(&script);
        let body = serde_json::json!({ "title": "-x" });
        let out = glab.api("localhost:8929", "POST", "projects/a%2Fb/merge_requests", Some(&body)).unwrap();
        assert_eq!(out, "{\"ok\":1}");
        let err = glab.api("localhost:8929", "GET", "projects/missing", None).unwrap_err();
        assert_eq!(http_status(&err), Some(404));
        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(
            logged.starts_with(
                "localhost:8929 api --method POST projects/a%2Fb/merge_requests --input -\n{\"title\":\"-x\"}"
            ),
            "{logged}"
        );
    }
}
