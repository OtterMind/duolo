//! Database addresses written in a project's `.env` files, offered when adding a connection.

use serde::Serialize;

/// A database address written in a project's `.env` (one click fills the form when adding a connection).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    /// 哪个文件，例如 `.env.local`。
    pub file: String,
    /// 哪个变量，例如 `DATABASE_URL`。
    pub key: String,
    pub url: String,
}

/// Only the usual `.env` files at the project's root, for variables whose value is a postgres / mysql / mariadb /
/// oracle / sqlite address.
pub fn detect(root: &std::path::Path) -> Vec<Found> {
    const FILES: &[&str] = &[".env", ".env.local", ".env.development", ".env.development.local"];
    const SCHEMES: &[&str] = &["postgres://", "postgresql://", "mysql://", "mariadb://", "oracle://", "sqlite:"];
    let mut found = Vec::new();
    for file in FILES {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else { continue };
        for line in text.lines() {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            let Some((key, value)) = line.split_once('=') else { continue };
            let url = value.trim().trim_matches(|c| c == '"' || c == '\'');
            if !key.trim_start().starts_with('#') && SCHEMES.iter().any(|s| url.starts_with(s)) {
                let entry = Found { file: (*file).into(), key: key.trim().into(), url: url.into() };
                // Listed once when several files hold the same address.
                if !found.iter().any(|f: &Found| f.url == entry.url) {
                    found.push(entry);
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_database_urls_in_env_files() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join(".env"),
            "PORT=3000\nDATABASE_URL=\"postgres://app:secret@localhost:5432/shop\"\n# OLD_URL=mysql://x@y/z\n",
        )
        .unwrap();
        fs::write(
            root.path().join(".env.local"),
            "export CACHE_DB='sqlite:./data/cache.db'\nDATABASE_URL=postgres://app:secret@localhost:5432/shop\nERP_DB=oracle://erp@db.example:1521/ORCLPDB1\n",
        )
        .unwrap();
        let found = detect(root.path());
        let keys: Vec<_> = found.iter().map(|f| (f.file.as_str(), f.key.as_str(), f.url.as_str())).collect();
        assert_eq!(
            keys,
            [
                (".env", "DATABASE_URL", "postgres://app:secret@localhost:5432/shop"),
                (".env.local", "CACHE_DB", "sqlite:./data/cache.db"),
                (".env.local", "ERP_DB", "oracle://erp@db.example:1521/ORCLPDB1"),
            ]
        );
    }
}
