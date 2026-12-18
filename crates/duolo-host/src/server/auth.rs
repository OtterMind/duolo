//! User identity, workspace configuration and authentication for [`crate::server::Server`].

use std::path::{Path, PathBuf};

use duolo_core::UserError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Error;

/// One user's configuration on a Duolo server: their identity, optional default workspace directory (such as
/// `/data/userA`, non-mandatory) and isolated data/agent-home overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserConfig {
    /// Stable unique identifier for this user (letters, digits, `-`, `_`, `.`; must not contain path separators).
    pub id: String,
    /// Display name; defaults to `id` when empty.
    #[serde(default)]
    pub name: String,
    /// Non-mandatory default workspace folder on the server (e.g. `/data/userA`). New folders, repository discovery
    /// and folder browsing start here while still allowing the user to open other accessible paths.
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    /// Optional override for this user's Duolo data directory (`state.json`, `wt/`, `events/`). Defaults to
    /// `<server_root>/users/<id>/duolo`.
    #[serde(default)]
    pub data_dir: Option<PathBuf>,
    /// Optional override for this user's agent home directory (`.claude`, `.codex`, session transcripts). Defaults to
    /// `<server_root>/users/<id>/agent-home`.
    #[serde(default)]
    pub agent_home: Option<PathBuf>,
    /// True when this user's agent configuration, credentials, and workspace should be isolated from the server
    /// operator's OS `$HOME` (always true for multi-user `server.toml` entries, even if a user is named `"default"`).
    #[serde(default)]
    pub isolated_home: bool,
}

impl UserConfig {
    pub fn new(id: impl Into<String>) -> Self {
        let id = id.into();
        let isolated_home = id != "default";
        Self { id: id.clone(), name: id, workspace: None, data_dir: None, agent_home: None, isolated_home }
    }

    pub fn with_isolated_home(mut self, isolated: bool) -> Self {
        self.isolated_home = isolated;
        self
    }

    pub fn with_workspace(mut self, workspace: impl Into<PathBuf>) -> Self {
        self.workspace = Some(workspace.into());
        self
    }

    pub fn with_data_dir(mut self, data_dir: impl Into<PathBuf>) -> Self {
        self.data_dir = Some(data_dir.into());
        self
    }

    pub fn with_agent_home(mut self, agent_home: impl Into<PathBuf>) -> Self {
        self.agent_home = Some(agent_home.into());
        self
    }

    /// Validates that `id` is a safe single path segment so derived paths cannot escape `<server_root>/users/` or map
    /// onto reserved device names on Windows.
    pub fn validate(&self) -> Result<(), Error> {
        if !is_valid_user_id(&self.id) {
            return Err(UserError::InvalidUserId { id: self.id.clone() }.into());
        }
        Ok(())
    }

    /// Resolves `(duolo_data_dir, agent_home_dir)` under `server_root` when explicit overrides are not set.
    pub fn resolve_dirs(&self, server_root: &Path) -> Result<(PathBuf, PathBuf), Error> {
        self.validate()?;
        let base = server_root.join("users").join(&self.id);
        let data = self.data_dir.clone().unwrap_or_else(|| base.join("duolo"));
        let agent_home = self.agent_home.clone().unwrap_or_else(|| base.join("agent-home"));
        Ok((data, agent_home))
    }
}

/// Resolves a client connection's credential (such as a Bearer token or `hello` handshake token) into a [`UserConfig`].
pub trait Authenticator: Send + Sync + 'static {
    fn authenticate(&self, token: Option<&str>) -> Result<UserConfig, Error>;
}

/// Token-based multi-user authenticator backed by a configured list of `(secret_token, UserConfig)` entries.
#[derive(Debug, Clone, Default)]
pub struct StaticAuth {
    entries: Vec<(String, UserConfig)>,
}

impl StaticAuth {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a user and their access token. Empty tokens are rejected by [`StaticAuth::authenticate`].
    pub fn with_user(mut self, token: impl Into<String>, user: UserConfig) -> Self {
        self.entries.push((token.into(), user));
        self
    }

    pub fn add_user(&mut self, token: impl Into<String>, user: UserConfig) {
        self.entries.push((token.into(), user));
    }
}

impl Authenticator for StaticAuth {
    fn authenticate(&self, token: Option<&str>) -> Result<UserConfig, Error> {
        let Some(given) = token.map(str::trim).filter(|t| !t.is_empty()) else {
            return Err(Error::unauthorized("missing authentication token"));
        };
        let mut matched: Option<&UserConfig> = None;
        for (expected, user) in &self.entries {
            if !expected.is_empty() && constant_time_eq(expected.as_bytes(), given.as_bytes()) {
                matched = Some(user);
            }
        }
        let user = matched.cloned().ok_or_else(|| Error::unauthorized("invalid authentication token"))?;
        user.validate()?;
        Ok(user)
    }
}

/// Single-user authenticator for a local daemon where transport access itself (such as a `0600` Unix socket) already
/// proves the caller's identity, optionally still requiring a shared token when configured.
#[derive(Debug, Clone)]
pub struct SingleUserAuth {
    user: UserConfig,
    token: Option<String>,
}

impl SingleUserAuth {
    pub fn open(user: UserConfig) -> Self {
        Self { user, token: None }
    }

    pub fn with_token(user: UserConfig, token: impl Into<String>) -> Self {
        Self { user, token: Some(token.into()) }
    }
}

impl Authenticator for SingleUserAuth {
    fn authenticate(&self, token: Option<&str>) -> Result<UserConfig, Error> {
        if let Some(expected) = &self.token {
            let Some(given) = token.map(str::trim).filter(|t| !t.is_empty()) else {
                return Err(Error::unauthorized("missing authentication token"));
            };
            if !constant_time_eq(expected.as_bytes(), given.as_bytes()) {
                return Err(Error::unauthorized("invalid authentication token"));
            }
        }
        self.user.validate()?;
        Ok(self.user.clone())
    }
}

pub fn is_valid_user_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 {
        return false;
    }
    if id.starts_with('.') || id.ends_with('.') {
        return false;
    }
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@')) {
        return false;
    }
    let stem = id.split('.').next().unwrap_or(id);
    !matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Constant-time byte comparison: hashes both inputs with SHA-256 first so neither token length nor byte prefixes leak
/// through comparison timing.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let ha = Sha256::digest(a);
    let hb = Sha256::digest(b);
    let mut diff = 0u8;
    for (&x, &y) in ha.iter().zip(hb.iter()) {
        diff |= std::hint::black_box(x ^ y);
    }
    std::hint::black_box(diff) == 0 && a == b
}
