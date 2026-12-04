//! A plugin's private key-value store (`storage/*` in the protocol): one JSON file under
//! `plugin-data/<id>/storage.json`, at most [`STORAGE_LIMIT_BYTES`] when written out.

use std::collections::BTreeMap;
use std::path::PathBuf;

use duolo_core::store::{load_json, save_bytes};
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

    /// A damaged file reads as empty rather than breaking the plugin; the next write moves it aside first.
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
        let mut all: BTreeMap<String, Value> = match load_json(&self.file) {
            Ok(all) => all,
            Err(_) => {
                crate::state::set_aside(&self.file).map_err(|e| StorageError::Io(format!("{e:#}")))?;
                BTreeMap::new()
            }
        };
        if value.is_null() {
            all.remove(key);
        } else {
            all.insert(key.to_string(), value);
        }
        let bytes = serde_json::to_vec(&all).map_err(|err| StorageError::Io(err.to_string()))?;
        if bytes.len() > self.limit {
            return Err(StorageError::TooLarge);
        }
        save_bytes(&self.file, &bytes).map_err(|e| StorageError::Io(format!("{e:#}")))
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
    fn a_damaged_store_is_kept_aside_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("storage.json"), "{oops").unwrap();
        let store = Storage::new(dir.path().to_path_buf());
        assert_eq!(store.get("a"), Value::Null);
        store.set("a", json!(1)).unwrap();
        assert_eq!(store.get("a"), json!(1));
        let kept = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().starts_with("storage.json.damaged-"))
            .expect("the damaged file is kept");
        assert_eq!(std::fs::read_to_string(kept.path()).unwrap(), "{oops");
    }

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
    fn quota_counts_the_bytes_actually_saved() {
        let dir = tempfile::tempdir().unwrap();
        let value = json!([1, 2, 3]);
        let limit = serde_json::to_vec(&json!({"list": value})).unwrap().len();
        let store = Storage::with_limit(dir.path().to_owned(), limit);
        store.set("list", value.clone()).unwrap();
        assert!(std::fs::metadata(&store.file).unwrap().len() <= limit as u64);
        assert_eq!(store.set("list", json!([1, 2, 3, 4])), Err(StorageError::TooLarge));
        assert_eq!(store.get("list"), value);
    }

    #[test]
    fn updating_a_legacy_pretty_printed_store_preserves_existing_values() {
        let dir = tempfile::tempdir().unwrap();
        let store = Storage::new(dir.path().to_owned());
        duolo_core::store::save_json(&store.file, &json!({"legacy": {"enabled": true}})).unwrap();
        store.set("new", json!(2)).unwrap();
        assert_eq!(store.get("legacy"), json!({"enabled": true}));
        assert_eq!(store.get("new"), json!(2));
    }

    #[test]
    fn concurrent_updates_preserve_independent_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = Storage::new(dir.path().to_owned());
        std::thread::scope(|scope| {
            for i in 0..8 {
                let store = &store;
                scope.spawn(move || store.set(&i.to_string(), json!(i)).unwrap());
            }
        });
        for i in 0..8 {
            assert_eq!(store.get(&i.to_string()), json!(i));
        }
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
