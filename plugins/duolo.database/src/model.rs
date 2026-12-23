//! The user's database connections and what a statement asks for. Connections are kept in the plugin's
//! storage, one library for the whole app, each linked to the projects whose tasks may use it; their passwords
//! in the system's credential store (`secrets:own`).
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub target: Target,
    /// The projects it is linked to: only their tasks may be granted it. None: kept in the library for the
    /// user's own queries, out of every agent's reach.
    #[serde(default)]
    pub projects: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    Sqlite {
        path: PathBuf,
    },
    Postgres {
        host: String,
        port: u16,
        database: String,
        user: String,
        tls: bool,
    },
    Mysql {
        host: String,
        port: u16,
        database: String,
        user: String,
        tls: bool,
    },
    Mariadb {
        host: String,
        port: u16,
        database: String,
        user: String,
        tls: bool,
    },
    /// `database`: the service name the listener knows the database by (a pluggable database's, for one).
    Oracle {
        host: String,
        port: u16,
        database: String,
        user: String,
        tls: bool,
    },
}

/// The driver catalog the desktop, the CLI and MCP all read names, default ports and parameter placeholders from.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Driver {
    pub kind: &'static str,
    pub name: &'static str,
    pub default_port: Option<u16>,
    pub parameter: &'static str,
}

const POSTGRES: Driver = Driver { kind: "postgres", name: "PostgreSQL", default_port: Some(5432), parameter: "$1" };
const SQLITE: Driver = Driver { kind: "sqlite", name: "SQLite", default_port: None, parameter: "?1" };
const MYSQL: Driver = Driver { kind: "mysql", name: "MySQL", default_port: Some(3306), parameter: "?" };
const MARIADB: Driver = Driver { kind: "mariadb", name: "MariaDB", ..MYSQL };
const ORACLE: Driver = Driver { kind: "oracle", name: "Oracle", default_port: Some(1521), parameter: ":1" };
pub const DRIVERS: &[Driver] = &[POSTGRES, SQLITE, MYSQL, MARIADB, ORACLE];

impl Target {
    pub fn needs_password(&self) -> bool {
        !matches!(self, Self::Sqlite { .. })
    }

    pub fn driver(&self) -> Driver {
        match self {
            Self::Postgres { .. } => POSTGRES,
            Self::Sqlite { .. } => SQLITE,
            Self::Mysql { .. } => MYSQL,
            Self::Mariadb { .. } => MARIADB,
            Self::Oracle { .. } => ORACLE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Read,
    Ask,
    Write,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub action: Action,
    #[serde(default)]
    pub offset: u32,
    #[serde(default)]
    pub search: String,
    #[serde(default)]
    pub table: Option<String>,
    #[serde(default)]
    pub schema: Option<String>,
    #[serde(default)]
    pub sql: String,
    #[serde(default)]
    pub params: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Schema,
    Query,
    Execute,
}
