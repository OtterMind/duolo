//! Plugins' passwords (`secrets:own`): kept in the system's credential store (Keychain, Windows Credential
//! Manager, Secret Service) under a service of each plugin's own, so no plugin reads another's. Never in
//! `plugins.json`, the plugin's storage or its log.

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
#[derive(Debug, Default)]
pub struct Keychain;

impl Keychain {
    fn entry(plugin: &str, key: &str) -> Result<keyring::Entry> {
        Ok(keyring::Entry::new(&format!("io.duolo.plugin.{plugin}"), key)?)
    }
}

impl Secrets for Keychain {
    fn get(&self, plugin: &str, key: &str) -> Result<Option<String>> {
        match Self::entry(plugin, key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn set(&self, plugin: &str, key: &str, value: &str) -> Result<()> {
        Ok(Self::entry(plugin, key)?.set_password(value)?)
    }

    fn delete(&self, plugin: &str, key: &str) -> Result<()> {
        match Self::entry(plugin, key)?.delete_credential() {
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
