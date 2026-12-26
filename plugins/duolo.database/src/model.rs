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

/// Where a connection leads. Written as one flat object, `{"kind": …}` with the fields of its sort; which kinds
/// there are is the catalog's ([`DRIVERS`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Wire", into = "Wire")]
pub enum Target {
    /// SQLite, DuckDB: a file on this computer.
    File {
        driver: &'static Driver,
        path: PathBuf,
    },
    Server(Server),
}

/// A database reached over the network.
#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    pub driver: &'static Driver,
    pub host: String,
    pub port: u16,
    /// Oracle: the service name the listener knows the database by (a pluggable database's, for one).
    pub database: String,
    pub user: String,
    pub tls: bool,
    /// The SSH server to go through; `host` and `port` are then as that server sees them.
    pub ssh: Option<Ssh>,
}

/// An SSH server (jump host), reached with the system's `ssh`: what is left out comes from the user's
/// `~/.ssh/config`, and `host` may be an alias in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ssh {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// The private key's file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<PathBuf>,
}

/// [`Target`] as it is stored. Saved passwords are filed under a hash of exactly these bytes (`secret_key`), so the
/// order of the fields stays, and a new one is left out while it is empty.
#[derive(Serialize, Deserialize)]
struct Wire {
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    database: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh: Option<Ssh>,
}

impl TryFrom<Wire> for Target {
    type Error = String;

    fn try_from(w: Wire) -> Result<Self, String> {
        let missing = |field: &str| format!("missing field `{field}`");
        let driver =
            DRIVERS.iter().find(|d| d.kind == w.kind).ok_or_else(|| format!("unknown database kind `{}`", w.kind))?;
        if driver.is_file() {
            return Ok(Self::File { driver, path: w.path.ok_or_else(|| missing("path"))? });
        }
        Ok(Self::Server(Server {
            driver,
            host: w.host.ok_or_else(|| missing("host"))?,
            port: w.port.ok_or_else(|| missing("port"))?,
            database: w.database.ok_or_else(|| missing("database"))?,
            user: w.user.ok_or_else(|| missing("user"))?,
            tls: w.tls.ok_or_else(|| missing("tls"))?,
            ssh: w.ssh,
        }))
    }
}

impl From<Target> for Wire {
    fn from(target: Target) -> Self {
        let kind = target.driver().kind.to_owned();
        match target {
            Target::File { path, .. } => Self {
                kind,
                path: Some(path),
                host: None,
                port: None,
                database: None,
                user: None,
                tls: None,
                ssh: None,
            },
            Target::Server(s) => Self {
                kind,
                path: None,
                host: Some(s.host),
                port: Some(s.port),
                database: Some(s.database),
                user: Some(s.user),
                tls: Some(s.tls),
                ssh: s.ssh,
            },
        }
    }
}

/// The protocol a database speaks, which is the code that talks to it. Many databases share one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Sqlite,
    Duckdb,
    Postgres,
    Mysql,
    Oracle,
    Sqlserver,
    Clickhouse,
    Dameng,
    Db2,
    /// MySQL's, with parameters written into the statement.
    MysqlText,
}

/// How the panel limits a preview: `LIMIT 100`, `FETCH FIRST 100 ROWS ONLY`, or `SELECT TOP 100`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Limit {
    Limit,
    Fetch,
    Top,
}

/// The driver catalog the desktop, the CLI and MCP all read names, default ports, parameter placeholders and
/// dialects from. A database that speaks a protocol already here is one more row.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Driver {
    pub kind: &'static str,
    pub name: &'static str,
    #[serde(skip)]
    pub protocol: Protocol,
    pub default_port: Option<u16>,
    /// Where it listens for TLS, when that is another port.
    pub tls_port: Option<u16>,
    pub parameter: &'static str,
    /// What goes around an identifier; the closing one is doubled inside it.
    pub quote: [&'static str; 2],
    pub limit: Limit,
    /// Whether an account finds its way without the name of a database.
    pub database_optional: bool,
    /// The client library of its maker that it is reached through, which the user may have to install.
    pub client: Option<&'static str>,
    /// The endings of its files, for one that is a file.
    pub extensions: &'static [&'static str],
    /// The schemes of its connection URLs.
    pub schemes: &'static [&'static str],
    /// Whether the server itself refuses changes in a read (a read-only transaction or setting). When it can't,
    /// only statements known to read are let through.
    #[serde(skip)]
    pub read_only: bool,
    /// Asks for the server's version, as any account may.
    #[serde(skip)]
    pub version: &'static str,
}

const POSTGRES: Driver = Driver {
    kind: "postgres",
    name: "PostgreSQL",
    protocol: Protocol::Postgres,
    default_port: Some(5432),
    tls_port: None,
    parameter: "$1",
    quote: ["\"", "\""],
    limit: Limit::Limit,
    database_optional: false,
    client: None,
    extensions: &[],
    schemes: &["postgres", "postgresql"],
    read_only: true,
    version: "SHOW server_version",
};

impl Driver {
    /// Whether it is a file on this computer, not a server.
    pub fn is_file(&self) -> bool {
        self.default_port.is_none()
    }
}

const MYSQL: Driver = Driver {
    kind: "mysql",
    name: "MySQL",
    protocol: Protocol::Mysql,
    default_port: Some(3306),
    parameter: "?",
    quote: ["`", "`"],
    schemes: &["mysql"],
    version: "SELECT VERSION()",
    ..POSTGRES
};
pub const DRIVERS: &[Driver] = &[
    POSTGRES,
    MYSQL,
    Driver {
        kind: "sqlserver",
        name: "SQL Server",
        protocol: Protocol::Sqlserver,
        default_port: Some(1433),
        parameter: "@P1",
        quote: ["[", "]"],
        limit: Limit::Top,
        schemes: &["sqlserver", "mssql"],
        version: "SELECT CAST(SERVERPROPERTY('ProductVersion') AS nvarchar(128))",
        ..POSTGRES
    },
    Driver {
        kind: "oracle",
        name: "Oracle",
        protocol: Protocol::Oracle,
        default_port: Some(1521),
        parameter: ":1",
        limit: Limit::Fetch,
        client: Some("Oracle Instant Client"),
        schemes: &["oracle"],
        // Unlike `v$version`, readable by every account.
        version: "SELECT version FROM product_component_version WHERE product LIKE 'Oracle%'",
        ..POSTGRES
    },
    Driver {
        kind: "sqlite",
        name: "SQLite",
        protocol: Protocol::Sqlite,
        default_port: None,
        parameter: "?1",
        extensions: &["db", "sqlite", "sqlite3", "db3"],
        schemes: &["sqlite"],
        version: "SELECT sqlite_version()",
        ..POSTGRES
    },
    Driver {
        kind: "duckdb",
        name: "DuckDB",
        protocol: Protocol::Duckdb,
        default_port: None,
        client: Some("DuckDB library"),
        extensions: &["duckdb", "ddb", "db"],
        schemes: &["duckdb"],
        version: "SELECT ltrim(library_version, 'v') FROM pragma_version()",
        ..POSTGRES
    },
    Driver { kind: "mariadb", name: "MariaDB", schemes: &["mariadb"], ..MYSQL },
    Driver {
        kind: "clickhouse",
        name: "ClickHouse",
        protocol: Protocol::Clickhouse,
        default_port: Some(8123),
        tls_port: Some(8443),
        parameter: "{p1:String}",
        quote: ["`", "`"],
        schemes: &["clickhouse"],
        version: "SELECT version()",
        ..POSTGRES
    },
    Driver {
        kind: "cockroachdb",
        name: "CockroachDB",
        default_port: Some(26257),
        schemes: &["cockroachdb", "cockroach"],
        ..POSTGRES
    },
    Driver {
        kind: "greenplum",
        name: "Greenplum",
        schemes: &["greenplum"],
        // `server_version` is that of the PostgreSQL it came from.
        version: "SELECT substring(version() from 'Greenplum Database ([^ )]+)')",
        ..POSTGRES
    },
    Driver {
        kind: "yugabytedb",
        name: "YugabyteDB",
        default_port: Some(5433),
        schemes: &["yugabytedb", "yugabyte"],
        ..POSTGRES
    },
    Driver {
        kind: "dameng",
        name: "Dameng DM8",
        protocol: Protocol::Dameng,
        default_port: Some(5236),
        parameter: "?",
        database_optional: true,
        schemes: &["dm", "dameng"],
        version: "SELECT LTRIM(ID_CODE, '-')",
        ..POSTGRES
    },
    Driver {
        kind: "kingbase",
        name: "KingbaseES",
        default_port: Some(54321),
        schemes: &["kingbase8", "kingbase"],
        // `server_version` is that of the PostgreSQL it came from.
        version: "SELECT substring(version() from 'KingbaseES ([^ ]+)')",
        ..POSTGRES
    },
    Driver {
        kind: "gaussdb",
        name: "GaussDB",
        default_port: Some(8000),
        schemes: &["gaussdb"],
        // `server_version` is that of the PostgreSQL it came from.
        version: "SELECT substring(version() from '(?:openGauss|Kernel) ([^ ]+)')",
        ..POSTGRES
    },
    Driver {
        kind: "opengauss",
        name: "openGauss",
        schemes: &["opengauss"],
        version: "SELECT substring(version() from '(?:openGauss|Kernel) ([^ ]+)')",
        ..POSTGRES
    },
    Driver {
        kind: "db2",
        name: "IBM Db2",
        protocol: Protocol::Db2,
        default_port: Some(50000),
        parameter: "?",
        limit: Limit::Fetch,
        client: Some("IBM Data Server Driver"),
        schemes: &["db2"],
        version: "SELECT REPLACE(service_level, 'DB2 v', '') FROM TABLE(sysproc.env_get_inst_info())",
        read_only: false,
        ..POSTGRES
    },
    Driver { kind: "tidb", name: "TiDB", default_port: Some(4000), schemes: &["tidb"], read_only: false, ..MYSQL },
    Driver { kind: "oceanbase", name: "OceanBase", default_port: Some(2881), schemes: &["oceanbase"], ..MYSQL },
    Driver {
        kind: "starrocks",
        name: "StarRocks",
        protocol: Protocol::MysqlText,
        default_port: Some(9030),
        schemes: &["starrocks"],
        version: "SELECT current_version()",
        read_only: false,
        ..MYSQL
    },
    Driver {
        kind: "doris",
        name: "Apache Doris",
        protocol: Protocol::MysqlText,
        default_port: Some(9030),
        schemes: &["doris"],
        version: "SELECT regexp_extract(@@version_comment, 'doris-([0-9.]+)', 1)",
        read_only: false,
        ..MYSQL
    },
];

impl Target {
    pub fn needs_password(&self) -> bool {
        matches!(self, Self::Server(_))
    }

    pub fn ssh(&self) -> Option<&Ssh> {
        match self {
            Self::Server(s) => s.ssh.as_ref(),
            Self::File { .. } => None,
        }
    }

    pub fn driver(&self) -> &'static Driver {
        match self {
            Self::Server(s) => s.driver,
            Self::File { driver, .. } => driver,
        }
    }
}

/// What a connection signs in with, from the system's credential store.
#[derive(Clone, Default)]
pub struct Secrets {
    pub password: String,
    /// The SSH server's password, or the passphrase of its key; empty when `ssh` signs in without one.
    pub ssh: String,
}

/// Never shows them.
impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secrets")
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Passwords are filed under a hash of these bytes: another spelling would lose every saved password.
    #[test]
    fn targets_keep_the_bytes_they_were_saved_with() {
        for saved in [
            r#"{"kind":"postgres","host":"db","port":5432,"database":"shop","user":"app","tls":true}"#,
            r#"{"kind":"oracle","host":"db","port":1521,"database":"X","user":"app","tls":false}"#,
            r#"{"kind":"sqlite","path":"/data/app.db"}"#,
            r#"{"kind":"mysql","host":"db","port":3306,"database":"shop","user":"app","tls":true,"ssh":{"host":"jump"}}"#,
        ] {
            let target: Target = serde_json::from_str(saved).unwrap();
            assert_eq!(serde_json::to_string(&target).unwrap(), saved);
        }
        for bad in [r#"{"kind":"nosuch","host":"db"}"#, r#"{"kind":"postgres","host":"db"}"#, r#"{"kind":"sqlite"}"#] {
            assert!(serde_json::from_str::<Target>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_catalog_names_each_kind_and_scheme_once() {
        let mut seen = std::collections::HashSet::new();
        for d in DRIVERS {
            assert!(seen.insert(("kind", d.kind)), "{}", d.kind);
            assert!(d.schemes.iter().all(|s| seen.insert(("scheme", s))), "{}", d.kind);
            assert_eq!(d.default_port.is_none(), [Protocol::Sqlite, Protocol::Duckdb].contains(&d.protocol));
        }
    }
}
