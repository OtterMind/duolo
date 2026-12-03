//! Project database connections and the protocol used by authorized task sessions.
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The bundled plugin that provides database management and task access.
pub const PLUGIN_ID: &str = "duolo.database";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub target: Target,
    /// 项目里的任务默认能怎么用这个连接；任务自己设过的（[`crate::Task::databases`]）以任务的为准。旧数据里没有：不能用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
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

/// 本机任务工具协议。没有操作时列出当前任务已挂载的连接。
#[derive(Serialize, Deserialize)]
pub struct AgentRequest {
    pub session: String,
    pub connection: Option<String>,
    pub operation: Option<Operation>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reply {
    Data(serde_json::Value),
    Error(String),
}

impl std::fmt::Debug for AgentRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentRequest").field("connection", &self.connection).finish_non_exhaustive()
    }
}
