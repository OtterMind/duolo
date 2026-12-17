//! TOML configuration file and security validation for `duolo serve` (`server.toml`).
//!
//! Example `server.toml`:
//! ```toml
//! listen = "0.0.0.0:7500"
//! data_dir = "/var/lib/duolo-server"
//!
//! [[users]]
//! id = "userA"
//! name = "User A"
//! token = "duolo_tok_userA_secret"
//! workspace = "/data/userA"
//!
//! [[users]]
//! id = "userB"
//! name = "User B"
//! token = "duolo_tok_userB_secret"
//! workspace = "/data/userB"
//! ```

use std::collections::HashSet;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use duolo_core::UserError;
use serde::{Deserialize, Serialize};

use crate::server::auth::{Authenticator, SingleUserAuth, StaticAuth, UserConfig};

/// Default listen address when neither `--listen` nor `listen` in `server.toml` is specified.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7500";

/// Parsed `server.toml` file for a multi-user Duolo server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfigFile {
    /// Socket address to listen on (e.g. `0.0.0.0:7500` or `127.0.0.1:7500`).
    pub listen: Option<String>,
    /// Root directory for per-user state (`<data_dir>/users/<id>/...`).
    pub data_dir: Option<PathBuf>,
    /// Optional Duolo relay server URL (e.g. `https://duolo.ottermind.cn`) for NAT-traversal invite links.
    pub relay: Option<String>,
    /// Declared users, tokens and default workspaces.
    pub users: Vec<UserEntry>,
}

/// One `[[users]]` entry in `server.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserEntry {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub token: String,
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    #[serde(default)]
    pub data_dir: Option<PathBuf>,
    #[serde(default)]
    pub agent_home: Option<PathBuf>,
}

impl UserEntry {
    pub fn into_user_config(self) -> UserConfig {
        let name = if self.name.trim().is_empty() { self.id.clone() } else { self.name };
        UserConfig {
            id: self.id,
            name,
            workspace: self.workspace,
            data_dir: self.data_dir,
            agent_home: self.agent_home,
            isolated_home: true,
        }
    }
}

impl ServerConfigFile {
    /// Reads, parses and normalizes relative/`~` paths in a `server.toml` file from disk.
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("cannot read server config {}", path.display()))?;
        let mut parsed = Self::parse(&text).with_context(|| format!("invalid server config {}", path.display()))?;
        let base_dir = std::path::absolute(path)
            .ok()
            .and_then(|abs| abs.parent().map(Path::to_path_buf))
            .or_else(|| path.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        parsed.normalize_paths(&base_dir);
        Ok(parsed)
    }

    /// Parses a TOML string into a [`ServerConfigFile`].
    pub fn parse(text: &str) -> Result<Self> {
        Ok(toml::from_str(text)?)
    }

    /// Expands leading `~` and resolves relative paths against `base_dir`.
    pub fn normalize_paths(&mut self, base_dir: &Path) {
        self.data_dir = self.data_dir.take().map(|p| normalize_config_path(p, base_dir));
        for entry in &mut self.users {
            entry.workspace = entry.workspace.take().map(|p| normalize_config_path(p, base_dir));
            entry.data_dir = entry.data_dir.take().map(|p| normalize_config_path(p, base_dir));
            entry.agent_home = entry.agent_home.take().map(|p| normalize_config_path(p, base_dir));
        }
    }

    /// Validates all configured users and builds a [`StaticAuth`] authenticator.
    pub fn build_auth(&self) -> Result<StaticAuth> {
        ensure!(!self.users.is_empty(), "server config must declare at least one [[users]] entry");
        let mut seen_ids = HashSet::new();
        let mut seen_tokens = HashSet::new();
        let mut auth = StaticAuth::new();
        for entry in &self.users {
            let token = entry.token.trim();
            ensure!(!token.is_empty(), "user {:?} has an empty token", entry.id);
            let user = entry.clone().into_user_config();
            user.validate().map_err(anyhow::Error::from)?;
            ensure!(
                seen_ids.insert(user.id.to_ascii_lowercase()),
                "duplicate user id {:?} (user ids must be case-insensitively unique)",
                user.id
            );
            ensure!(seen_tokens.insert(token.to_string()), "duplicate token configured for user {:?}", user.id);
            auth.add_user(token.to_string(), user);
        }
        Ok(auth)
    }
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else { return path.to_path_buf() };
    if text == "~" {
        let home = duolo_core::process::home_dir();
        if !home.as_os_str().is_empty() {
            return home;
        }
    } else if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        let home = duolo_core::process::home_dir();
        if !home.as_os_str().is_empty() {
            return home.join(rest);
        }
    }
    path.to_path_buf()
}

pub(crate) fn normalize_config_path(raw: PathBuf, base_dir: &Path) -> PathBuf {
    let expanded = expand_tilde(&raw);
    let resolved =
        if expanded.is_absolute() || base_dir.as_os_str().is_empty() { expanded } else { base_dir.join(expanded) };
    duolo_core::paths::native(resolved)
}

/// Validated runtime options for starting a network [`crate::server::Server`].
pub struct ResolvedServer {
    pub listen: String,
    pub data_dir: PathBuf,
    pub auth: Box<dyn Authenticator>,
    pub requires_token: bool,
    pub relay: Option<String>,
    pub default_user: UserConfig,
    pub users: Vec<UserConfig>,
}

impl std::fmt::Debug for ResolvedServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedServer")
            .field("listen", &self.listen)
            .field("data_dir", &self.data_dir)
            .field("requires_token", &self.requires_token)
            .field("relay", &self.relay)
            .finish()
    }
}

impl Authenticator for Box<dyn Authenticator> {
    fn authenticate(&self, token: Option<&str>) -> Result<UserConfig, crate::Error> {
        (**self).authenticate(token)
    }
}

/// Returns `<default_root>/server.toml` when present on disk so `duolo serve` and Desktop UI auto-discover the user's
/// default multi-user server configuration without requiring `--config`.
pub fn default_server_toml(default_root: &Path) -> Option<PathBuf> {
    let candidate = default_root.join("server.toml");
    candidate.is_file().then_some(candidate)
}

/// Resolves the server data directory using precedence:
/// 1. `data_dir` in `server.toml` (when `config_file` is given or `<default_root>/server.toml` exists)
/// 2. `server_data_dir` in `<default_root>/settings.json` (set via Desktop UI)
/// 3. `server_data_dir` in `<default_root>/config.toml` (hand-written config)
/// 4. `<default_root>/server`
pub fn resolve_data_dir(default_root: &Path, config_file: Option<&Path>) -> Result<PathBuf> {
    resolve_data_dir_with(default_root, config_file, None)
}

/// Like [`resolve_data_dir`], allowing an explicit CLI `--data-dir` override to take highest precedence.
pub fn resolve_data_dir_with(
    default_root: &Path,
    config_file: Option<&Path>,
    data_dir_flag: Option<&Path>,
) -> Result<PathBuf> {
    if let Some(dir) = data_dir_flag.filter(|p| !p.as_os_str().is_empty()) {
        return Ok(normalize_dir_path(dir));
    }
    let auto_cfg = if config_file.is_none() { default_server_toml(default_root) } else { None };
    if let Some(path) = config_file.or(auto_cfg.as_deref()) {
        let file = ServerConfigFile::load(path)?;
        if let Some(dir) = file.data_dir.filter(|p| !p.as_os_str().is_empty()) {
            return Ok(normalize_dir_path(&dir));
        }
    }
    Ok(configured_data_dir(default_root).unwrap_or_else(|| default_root.join("server")))
}

/// Reads the persisted server data directory from `settings.json` (UI preference) or `config.toml` (hand-written
/// config), returning `None` when neither overrides the default `<default_root>/server`.
pub fn configured_data_dir(default_root: &Path) -> Option<PathBuf> {
    let paths = duolo_core::Paths::at(default_root);
    let from_settings = duolo_core::Settings::load(&paths.settings_file())
        .ok()
        .and_then(|s| s.server_data_dir)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(dir) = from_settings {
        return Some(normalize_dir_path(Path::new(&dir)));
    }
    let from_config = duolo_core::Config::load(&paths.config_file())
        .ok()
        .and_then(|c| c.server_data_dir)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    from_config.map(|dir| normalize_dir_path(Path::new(&dir)))
}

fn normalize_dir_path(path: &Path) -> PathBuf {
    let expanded = if let Some(raw) = path.to_str() {
        if raw == "~" {
            duolo_core::process::home_dir()
        } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
            duolo_core::process::home_dir().join(rest)
        } else {
            path.to_path_buf()
        }
    } else {
        path.to_path_buf()
    };
    std::path::absolute(&expanded).unwrap_or(expanded)
}

/// Combines optional CLI flags with an optional `server.toml` file (auto-discovering `<default_root>/server.toml` when
/// no single-user `--token` / `--workspace` flags were passed) and enforces exposure safety rules.
pub fn resolve_server(
    default_root: &Path,
    config_file: Option<&Path>,
    listen_flag: Option<String>,
    token_flag: Option<String>,
    workspace_flag: Option<PathBuf>,
) -> Result<ResolvedServer> {
    resolve_server_with_options(default_root, config_file, listen_flag, token_flag, workspace_flag, None, None)
}

/// Like [`resolve_server`], also resolving an optional `--relay` URL override.
pub fn resolve_server_with_relay(
    default_root: &Path,
    config_file: Option<&Path>,
    listen_flag: Option<String>,
    token_flag: Option<String>,
    workspace_flag: Option<PathBuf>,
    relay_flag: Option<String>,
) -> Result<ResolvedServer> {
    resolve_server_with_options(default_root, config_file, listen_flag, token_flag, workspace_flag, relay_flag, None)
}

/// Full server option resolver supporting `--relay` and `--data-dir` overrides alongside `server.toml`,
/// `settings.json`, and `config.toml`.
pub fn resolve_server_with_options(
    default_root: &Path,
    config_file: Option<&Path>,
    listen_flag: Option<String>,
    token_flag: Option<String>,
    workspace_flag: Option<PathBuf>,
    relay_flag: Option<String>,
    data_dir_flag: Option<&Path>,
) -> Result<ResolvedServer> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| default_root.to_path_buf());
    let clean_token = token_flag.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let auto_cfg = if config_file.is_none() && clean_token.is_none() && workspace_flag.is_none() {
        default_server_toml(default_root)
    } else {
        None
    };
    let mut resolved = match config_file.or(auto_cfg.as_deref()) {
        Some(path) => {
            let file = ServerConfigFile::load(path)?;
            let auth: Box<dyn Authenticator> = Box::new(file.build_auth()?);
            let users: Vec<UserConfig> = file.users.iter().cloned().map(UserEntry::into_user_config).collect();
            let default_user = users.first().cloned().unwrap_or_else(|| UserConfig::new("default"));
            let listen = listen_flag.or(file.listen).unwrap_or_else(|| DEFAULT_LISTEN.to_string());
            let data_dir = match data_dir_flag.filter(|p| !p.as_os_str().is_empty()) {
                Some(dir) => normalize_dir_path(dir),
                None => file
                    .data_dir
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| normalize_dir_path(&p))
                    .or_else(|| configured_data_dir(default_root))
                    .unwrap_or_else(|| default_root.join("server")),
            };
            let relay = relay_flag.or(file.relay);
            ResolvedServer { listen, data_dir, auth, requires_token: true, relay, default_user, users }
        }
        None => {
            let listen = listen_flag.unwrap_or_else(|| DEFAULT_LISTEN.to_string());
            let data_dir = resolve_data_dir_with(default_root, None, data_dir_flag)?;
            let mut user = UserConfig::new("default");
            if let Some(ws) = workspace_flag {
                user.workspace = Some(normalize_config_path(ws, &cwd));
            }
            let requires_token = clean_token.is_some();
            let auth: Box<dyn Authenticator> = match clean_token {
                Some(tok) => Box::new(SingleUserAuth::with_token(user.clone(), tok)),
                None => Box::new(SingleUserAuth::open(user.clone())),
            };
            ResolvedServer {
                listen,
                data_dir,
                auth,
                requires_token,
                relay: relay_flag,
                default_user: user,
                users: Vec::new(),
            }
        }
    };

    resolved.relay = match resolved.relay.map(|r| r.trim().to_string()).filter(|r| !r.is_empty()) {
        Some(url) => Some(crate::server::normalize_relay_url(&url)?),
        None => None,
    };
    check_listen_security(&resolved.listen, resolved.requires_token)?;
    Ok(resolved)
}

/// Refuses to expose an unauthenticated server on a non-loopback network interface.
pub fn check_listen_security(listen: &str, requires_token: bool) -> Result<()> {
    let addrs: Vec<SocketAddr> =
        listen.to_socket_addrs().with_context(|| format!("cannot resolve listen address {listen:?}"))?.collect();
    ensure!(!addrs.is_empty(), "listen address {listen:?} resolved to no socket addresses");
    if !requires_token && addrs.iter().any(|addr| !addr.ip().to_canonical().is_loopback()) {
        return Err(UserError::ServerTokenRequired { addr: listen.to_string() }.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_user_toml_and_authenticates_each_user() {
        let toml = r#"
            listen = "0.0.0.0:7500"
            data_dir = "/var/lib/duolo"

            [[users]]
            id = "userA"
            name = "Alice"
            token = "tok-alice"
            workspace = "/data/userA"

            [[users]]
            id = "userB"
            token = "tok-bob"
            workspace = "/data/userB"
        "#;
        let cfg = ServerConfigFile::parse(toml).unwrap();
        assert_eq!(cfg.listen.as_deref(), Some("0.0.0.0:7500"));
        let auth = cfg.build_auth().unwrap();
        let a = auth.authenticate(Some("tok-alice")).unwrap();
        let b = auth.authenticate(Some("tok-bob")).unwrap();
        assert_eq!(
            (a.id.as_str(), a.name.as_str(), a.workspace),
            ("userA", "Alice", Some(PathBuf::from("/data/userA")))
        );
        assert_eq!(
            (b.id.as_str(), b.name.as_str(), b.workspace),
            ("userB", "userB", Some(PathBuf::from("/data/userB")))
        );
        assert!(auth.authenticate(Some("wrong")).is_err());
    }

    #[test]
    fn rejects_duplicate_users_empty_tokens_and_public_unauthenticated_bind() {
        let empty_tok = r#"[[users]]
            id = "userA"
            token = "   "
        "#;
        assert!(ServerConfigFile::parse(empty_tok).unwrap().build_auth().is_err());

        let dup_id = r#"
            [[users]]
            id = "userA"
            token = "t1"
            [[users]]
            id = "userA"
            token = "t2"
        "#;
        assert!(ServerConfigFile::parse(dup_id).unwrap().build_auth().is_err());

        assert!(check_listen_security("0.0.0.0:7500", false).is_err());
        assert!(check_listen_security("0.0.0.0:7500", true).is_ok());
        assert!(check_listen_security("127.0.0.1:7500", false).is_ok());
    }

    #[test]
    fn resolves_data_dir_precedence_across_cli_server_toml_settings_and_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("duolo-home");
        std::fs::create_dir_all(&root).unwrap();

        // 1. Default fallback: `<root>/server`.
        assert_eq!(resolve_data_dir_with(&root, None, None).unwrap(), root.join("server"));

        // 2. Hand-written `config.toml` (`server_data_dir`) overrides default.
        let from_config = dir.path().join("from-config");
        std::fs::write(
            root.join("config.toml"),
            format!("server_data_dir = {:?}\n", from_config.display().to_string()),
        )
        .unwrap();
        assert_eq!(resolve_data_dir_with(&root, None, None).unwrap(), from_config);

        // 3. Desktop UI `settings.json` (`server_data_dir`) overrides `config.toml`.
        let from_settings = dir.path().join("from-settings");
        duolo_core::Settings::update(&root.join("settings.json"), |s| {
            s.server_data_dir = Some(from_settings.display().to_string());
        })
        .unwrap();
        assert_eq!(resolve_data_dir_with(&root, None, None).unwrap(), from_settings);

        // 4. `server.toml` (`data_dir`) overrides `settings.json`.
        let from_server_toml = dir.path().join("from-server-toml");
        let server_toml_path = dir.path().join("server.toml");
        std::fs::write(
            &server_toml_path,
            format!(
                "data_dir = {:?}\n\n[[users]]\nid = \"userA\"\ntoken = \"tok\"\n",
                from_server_toml.display().to_string()
            ),
        )
        .unwrap();
        assert_eq!(resolve_data_dir_with(&root, Some(&server_toml_path), None).unwrap(), from_server_toml);

        // 5. CLI `--data-dir` overrides `server.toml`.
        let from_cli = dir.path().join("from-cli");
        assert_eq!(resolve_data_dir_with(&root, Some(&server_toml_path), Some(&from_cli)).unwrap(), from_cli);
    }
}
