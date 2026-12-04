//! A project's database connections and what a statement asks for. Connections are kept in the plugin's
//! storage, per project; their passwords in the system's credential store (`secrets:own`).
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub target: Target,
    /// Before the plugin: what the project's tasks could do by default. Now a grant (`grants/*`); read
    /// only when moving old connections.
    #[serde(default, skip_serializing)]
    pub default_access: Option<Access>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    Sqlite { path: PathBuf },
    Postgres { host: String, port: u16, database: String, user: String, tls: bool },
    Mysql { host: String, port: u16, database: String, user: String, tls: bool },
    Mariadb { host: String, port: u16, database: String, user: String, tls: bool },
}

/// 桌面、CLI 和 MCP 从同一份驱动目录读取名称、默认端口和参数占位符。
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
pub const DRIVERS: &[Driver] = &[POSTGRES, SQLITE, MYSQL, MARIADB];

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
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Read,
    Write,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub action: Action,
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
