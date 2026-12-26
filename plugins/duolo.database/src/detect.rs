//! Database addresses written in a project's `.env` files, offered when adding a connection.

use serde::Serialize;

use crate::model::DRIVERS;

/// A database address written in a project's `.env` (one click fills the form when adding a connection).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    /// 哪个文件，例如 `.env.local`。
    pub file: String,
    /// 哪个变量，例如 `DATABASE_URL`。
    pub key: String,
    pub url: String,
}

/// Only the usual `.env` files at the project's root, for variables whose value is the address of a database in the
/// catalog. A scheme may name a client library too (`mssql+pyodbc://`), and JDBC's come after `jdbc:`.
pub fn detect(root: &std::path::Path) -> Vec<Found> {
    const FILES: &[&str] = &[".env", ".env.local", ".env.development", ".env.development.local"];
    let address = |url: &str| {
        let url = url.strip_prefix("jdbc:").unwrap_or(url);
        let Some((scheme, rest)) = url.split_once(':') else { return false };
        let scheme = scheme.split('+').next().unwrap_or_default();
        DRIVERS.iter().any(|d| d.schemes.contains(&scheme) && (d.is_file() || rest.starts_with("//")))
    };
    let mut found = Vec::new();
    for file in FILES {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else { continue };
        for line in text.lines() {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            let Some((key, value)) = line.split_once('=') else { continue };
            let url = value.trim().trim_matches(|c| c == '"' || c == '\'');
            if !key.trim_start().starts_with('#') && address(url) {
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
            "export CACHE_DB='sqlite:./data/cache.db'\nDATABASE_URL=postgres://app:secret@localhost:5432/shop\nERP_DB=oracle://erp@db.example:1521/ORCLPDB1\nCRM=sqlserver://crm:1433;database=crm\nPY=mssql+pyodbc://u@h/d\nDM=jdbc:dm://h:5236?schema=ERP\nDUCK=duckdb:shop.duckdb\nSITE=https://example.com\n",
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
                (".env.local", "CRM", "sqlserver://crm:1433;database=crm"),
                (".env.local", "PY", "mssql+pyodbc://u@h/d"),
                (".env.local", "DM", "jdbc:dm://h:5236?schema=ERP"),
                (".env.local", "DUCK", "duckdb:shop.duckdb"),
            ]
        );
    }
}
