//! What the user typed for a host.

use duolo_core::UserError;
use serde::{Deserialize, Serialize};

/// A name from `~/.ssh/config`, or `user@host`, with a port when it isn't the usual one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

impl Target {
    /// Reads `name`, `user@host`, `host:2222`, `[::1]:22`, `ssh://user@host:22`, or the command people copy from a
    /// server's page: `ssh user@host -p 2222`.
    pub fn parse(text: &str) -> Result<Self, UserError> {
        Self::read(text.trim()).ok_or_else(|| UserError::SshBadTarget { target: text.trim().to_string() })
    }

    fn read(text: &str) -> Option<Self> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut words = match words.as_slice() {
            ["ssh", rest @ ..] => rest.iter(),
            [_] => words.iter(),
            _ => return None,
        };
        let (mut place, mut user, mut port) = (None, None, None);
        while let Some(word) = words.next() {
            match *word {
                "-p" => port = Some(words.next()?.parse().ok()?),
                "-l" => user = Some(words.next()?.to_string()),
                option if option.starts_with('-') => return None,
                host if place.is_none() => place = Some(host),
                _ => return None,
            }
        }
        let place = place?;
        let place = place.strip_prefix("ssh://").map(|p| p.trim_end_matches('/')).unwrap_or(place);
        let (at, host) = match place.rsplit_once('@') {
            Some((user, host)) => (Some(user.to_string()), host),
            None => (None, place),
        };
        let (host, given) = split_port(host)?;
        let user = at.or(user);
        let word = |text: &str| {
            !text.is_empty() && !text.starts_with('-') && !text.chars().any(|c| c.is_control() || c.is_whitespace())
        };
        // Characters no host name has, which something reading it as a path or a command would take for more.
        let plain = |text: &str| !text.contains(['/', '\\', '"', '\'', '`', '$', ';', '&', '|', '<', '>', '(', ')']);
        if !word(host) || !plain(host) || !user.as_deref().is_none_or(|u| word(u) && plain(u)) {
            return None;
        }
        Some(Self { user, host: host.to_string(), port: given.or(port).filter(|p| *p != 0) })
    }

    /// `user@host`, as `ssh` takes it.
    pub fn destination(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }
}

/// `host:2222` and `[::1]:2222` as the host and the port; a bare IPv6 address has colons and no port.
fn split_port(text: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = text.strip_prefix('[') {
        let (host, port) = rest.split_once(']')?;
        return match port {
            "" => Some((host, None)),
            port => Some((host, Some(port.strip_prefix(':')?.parse().ok()?))),
        };
    }
    match text.split_once(':') {
        Some((host, port)) if !port.contains(':') => Some((host, Some(port.parse().ok()?))),
        _ => Some((text, None)),
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(user) = &self.user {
            write!(f, "{user}@")?;
        }
        match self.port {
            Some(port) if self.host.contains(':') => write!(f, "[{}]:{port}", self.host),
            Some(port) => write!(f, "{}:{port}", self.host),
            None => f.write_str(&self.host),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_people_type() {
        let read = |text: &str| Target::parse(text).map(|t| t.to_string()).ok();
        for (typed, want) in [
            ("devbox", "devbox"),
            (" me@10.0.0.5 ", "me@10.0.0.5"),
            ("me@host.example:2222", "me@host.example:2222"),
            ("ssh://me@host:22/", "me@host:22"),
            ("ssh me@host -p 2222", "me@host:2222"),
            ("ssh -p 2222 -l me host", "me@host:2222"),
            ("::1", "::1"),
            ("me@[fe80::1]:2222", "me@[fe80::1]:2222"),
            ("first.last@corp@host", "first.last@corp@host"),
        ] {
            assert_eq!(read(typed).as_deref(), Some(want), "{typed}");
        }
        // Read back the same.
        assert_eq!(read("me@[fe80::1]:2222").as_deref().and_then(read).as_deref(), Some("me@[fe80::1]:2222"));
    }

    /// Nothing typed becomes an option of `ssh` or a second command.
    #[test]
    fn refuses_what_is_no_host() {
        for typed in [
            "",
            " ",
            "-oProxyCommand=x",
            "me@-oProxyCommand=x",
            "two hosts",
            "ssh host uptime",
            "ssh -A host",
            "host:port",
            "host;reboot",
            "$(x)",
            "me@",
            "ssh",
            "a/b",
        ] {
            assert_eq!(Target::parse(typed).unwrap_err().code(), "sshBadTarget", "{typed}");
        }
    }
}
