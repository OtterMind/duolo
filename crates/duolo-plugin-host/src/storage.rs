//! A plugin's private key-value store (`storage/*` in the protocol): one JSON file under
//! `plugin-data/<id>/storage.json`, at most [`STORAGE_LIMIT_BYTES`] when written out.

use std::collections::BTreeMap;
use std::path::PathBuf;

use duolo_core::store::{load_json, save_json};
use duolo_plugin_api::protocol::STORAGE_LIMIT_BYTES;
use serde_json::Value;

/// Keys longer than this are refused; they are names, not data.
pub const MAX_KEY_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageError {
    /// The key is empty or too long.
    BadKey,
    /// Saving this would make the store larger than the limit.
    TooLarge,
    /// The file could not be written.
    Io(String),
}

#[derive(Debug, Clone)]
pub struct Storage {
    file: PathBuf,
    limit: usize,
}

impl Storage {
    /// The store of the plugin whose data folder is `dir`.
    pub fn new(dir: PathBuf) -> Self {
        Self::with_limit(dir, STORAGE_LIMIT_BYTES)
    }

    pub fn with_limit(dir: PathBuf, limit: usize) -> Self {
        Self { file: dir.join("storage.json"), limit }
    }

    /// A damaged file reads as empty rather than breaking the plugin; the next write replaces it.
    fn load(&self) -> BTreeMap<String, Value> {
        load_json(&self.file).unwrap_or_default()
    }

    pub fn get(&self, key: &str) -> Value {
        self.load().remove(key).unwrap_or(Value::Null)
    }

    pub fn keys(&self) -> Vec<String> {
        self.load().into_keys().collect()
    }

    /// Sets a value; `null` deletes the key.
    pub fn set(&self, key: &str, value: Value) -> Result<(), StorageError> {
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return Err(StorageError::BadKey);
        }
        let _lock = duolo_core::store::Store::new(&self.file).lock().map_err(|e| StorageError::Io(e.to_string()))?;
        let mut all = self.load();
        if value.is_null() {
            all.remove(key);
        } else {
            all.insert(key.to_string(), value);
        }
        let size = serde_json::to_vec(&all).map(|v| v.len()).unwrap_or(usize::MAX);
        if size > self.limit {
            return Err(StorageError::TooLarge);
        }
        save_json(&self.file, &all).map_err(|e| StorageError::Io(format!("{e:#}")))
    }

    pub fn delete(&self, key: &str) -> Result<(), StorageError> {
        self.set(key, Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn set_get_delete_and_keys() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::new(dir.path().join("acme.x"));
        assert_eq!(storage.get("webhook"), Value::Null);
        storage.set("webhook", json!("https://x")).unwrap();
        storage.set("count", json!(3)).unwrap();
        assert_eq!(storage.get("webhook"), json!("https://x"));
        assert_eq!(storage.keys(), ["count", "webhook"]);
        storage.delete("count").unwrap();
        storage.set("webhook", Value::Null).unwrap();
        assert!(storage.keys().is_empty());
    }

    #[test]
    fn the_store_has_a_size_limit() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::with_limit(dir.path().to_path_buf(), 100);
        storage.set("a", json!("x".repeat(40))).unwrap();
        assert_eq!(storage.set("b", json!("y".repeat(80))), Err(StorageError::TooLarge));
        assert_eq!(storage.get("b"), Value::Null, "nothing written when refused");
        // Replacing a value with a smaller one is always fine.
        storage.set("a", json!("z")).unwrap();
        storage.set("b", json!("y".repeat(60))).unwrap();
    }

    #[test]
    fn keys_must_be_short_names() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::new(dir.path().to_path_buf());
        assert_eq!(storage.set("", json!(1)), Err(StorageError::BadKey));
        assert_eq!(storage.set(&"k".repeat(MAX_KEY_BYTES + 1), json!(1)), Err(StorageError::BadKey));
    }

    #[test]
    fn a_damaged_file_reads_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("storage.json"), "{oops").unwrap();
        let storage = Storage::new(dir.path().to_path_buf());
        assert!(storage.keys().is_empty());
        storage.set("a", json!(1)).unwrap();
        assert_eq!(storage.get("a"), json!(1));
    }
}
