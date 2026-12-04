//! Plugins' passwords (`secrets:own`): kept in the system's credential store (Keychain, Windows Credential
//! Manager, Secret Service) under a service of each plugin's own, so no plugin reads another's. Never in
//! `plugins.json`, the plugin's storage or its log. A Duolo with its own data folder (`DUOLO_HOME`: tests, a
//! second copy) has its own services too, so tidying up there never deletes a password the main one uses.

use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::Result;

/// Longest key and value a plugin may keep.
pub const MAX_KEY: usize = 200;
pub const MAX_VALUE: usize = 4096;

pub trait Secrets: Send + Sync + std::fmt::Debug {
    fn get(&self, plugin: &str, key: &str) -> Result<Option<String>>;
    fn set(&self, plugin: &str, key: &str, value: &str) -> Result<()>;
    /// Nothing saved under the key is fine.
    fn delete(&self, plugin: &str, key: &str) -> Result<()>;
}

/// The system's credential store.
#[derive(Debug)]
pub struct Keychain {
    /// The data folder when it is not the usual one, as part of every service name.
    home: Option<String>,
}

impl Default for Keychain {
    fn default() -> Self {
        Self::for_home(std::env::var_os(duolo_core::paths::HOME_ENV).filter(|dir| !dir.is_empty()).map(Into::into))
    }
}

impl Keychain {
    /// `home` is `DUOLO_HOME`; `None` for the usual data folder, whose services keep their names.
    pub fn for_home(home: Option<std::path::PathBuf>) -> Self {
        Self { home: home.map(|dir| dir.display().to_string()) }
    }

    fn service(&self, plugin: &str) -> String {
        match &self.home {
            Some(home) => format!("io.duolo.plugin.{plugin} ({home})"),
            None => format!("io.duolo.plugin.{plugin}"),
        }
    }

    fn entry(&self, plugin: &str, key: &str) -> Result<keyring::Entry> {
        Ok(keyring::Entry::new(&self.service(plugin), key)?)
    }
}

impl Secrets for Keychain {
    fn get(&self, plugin: &str, key: &str) -> Result<Option<String>> {
        match self.entry(plugin, key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn set(&self, plugin: &str, key: &str, value: &str) -> Result<()> {
        Ok(self.entry(plugin, key)?.set_password(value)?)
    }

    fn delete(&self, plugin: &str, key: &str) -> Result<()> {
        match self.entry(plugin, key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// In memory, for tests and tools that must not touch the user's credential store.
#[derive(Debug, Default)]
pub struct MemorySecrets(Mutex<HashMap<(String, String), String>>);

impl MemorySecrets {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), String>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Secrets for MemorySecrets {
    fn get(&self, plugin: &str, key: &str) -> Result<Option<String>> {
        Ok(self.map().get(&(plugin.into(), key.into())).cloned())
    }

    fn set(&self, plugin: &str, key: &str, value: &str) -> Result<()> {
        self.map().insert((plugin.into(), key.into()), value.into());
        Ok(())
    }

    fn delete(&self, plugin: &str, key: &str) -> Result<()> {
        self.map().remove(&(plugin.into(), key.into()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_data_folder_has_its_own_services() {
        assert_eq!(Keychain::for_home(None).service("duolo.database"), "io.duolo.plugin.duolo.database");
        let test = Keychain::for_home(Some("/tmp/duolo-test".into()));
        assert_eq!(test.service("duolo.database"), "io.duolo.plugin.duolo.database (/tmp/duolo-test)");
    }
}
