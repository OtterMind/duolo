//! The database plugin (docs/plugin-database.md): a project's connections, the SQL editor's commands and the
//! agents' database tools, on the generic plugin interface. The drivers below run one statement at a time with
//! the same limits for the editor and the agents.
mod clickhouse;
mod client;
mod dameng;
mod db2;
mod detect;
mod duckdb;
mod gauss;
mod guard;
mod model;
mod mysql;
mod mysql_text;
mod oracle;
mod pg;
mod plugin;
mod sqlite;
mod sqlserver;
mod tunnel;

pub use model::*;
pub use plugin::{entry, PLUGIN_ID};

use std::time::{Duration, Instant};

use anyhow::{ensure, Result};
use serde::Serialize;
use serde_json::Value;

/// Why a statement was refused or failed, already in the user's language: it reaches the panel or the agent as
/// it is. (Duolo's own error codes are for Duolo's own errors.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl Refusal {
    /// The task may not do this with the connection.
    pub fn access() -> Self {
        Self(duolo_core::t("db.error.access"))
    }

    pub fn failed(detail: impl std::fmt::Display) -> Self {
        Self(duolo_core::tf("db.error.failed", &[("detail", &detail)]))
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

fn timed_out(after: Duration) -> String {
    duolo_core::tf("db.timedOut", &[("seconds", &after.as_secs())])
}

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ROWS: usize = 200;
const MAX_BYTES: usize = 512 * 1024;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub affected: Option<u64>,
    pub truncated: bool,
    pub elapsed_ms: u64,
    #[serde(skip)]
    bytes: usize,
}

impl Output {
    fn push(&mut self, row: Vec<Option<String>>) -> bool {
        self.bytes += row.iter().map(|v| 8 + v.as_ref().map_or(0, String::len)).sum::<usize>();
        if self.rows.len() == MAX_ROWS || self.bytes > MAX_BYTES {
            self.truncated = true;
            return false;
        }
        self.rows.push(row);
        true
    }
}

pub fn run(connection: &Connection, secrets: &Secrets, op: &Operation, access: Access) -> Result<Output> {
    if op.action == Action::Execute && access != Access::Write {
        return Err(Refusal::access().into());
    }
    let mut start = Instant::now();
    let result = (|| {
        ensure!(
            op.sql.len() <= 128 * 1024 && op.params.len() <= 256 && op.search.len() <= 1024,
            "SQL request exceeds limit"
        );
        ensure!(op.action == Action::Schema || !op.sql.trim().is_empty(), "Empty SQL statement");
        let server = match &connection.target {
            Target::File { driver, path } if driver.protocol == Protocol::Duckdb => return duckdb::run(path, op),
            Target::File { path, .. } => return sqlite::run(path, op),
            Target::Server(server) => server,
        };
        ensure!(!server.host.trim().is_empty() && !server.user.trim().is_empty(), "Missing connection details");
        // Held until the statement is done. A tunnel being opened doesn't count as the statement's time.
        let tunnel =
            server.ssh.as_ref().map(|ssh| tunnel::open(ssh, &secrets.ssh, &server.host, server.port)).transpose()?;
        start = Instant::now();
        let via = tunnel.as_ref().map(tunnel::Lease::address);
        let run = match server.driver.protocol {
            Protocol::Postgres => pg::run,
            Protocol::Mysql => mysql::run,
            Protocol::Oracle => oracle::run,
            Protocol::Sqlserver => sqlserver::run,
            Protocol::Clickhouse => clickhouse::run,
            Protocol::Dameng => dameng::run,
            Protocol::Db2 => db2::run,
            Protocol::MysqlText => mysql_text::run,
            Protocol::Sqlite | Protocol::Duckdb => unreachable!("its target is a file"),
        };
        run(server, via, &secrets.password, op).map_err(|e| {
            let refusal = tunnel.as_ref().and_then(tunnel::Lease::refusal);
            match (refusal, &server.ssh) {
                (Some(why), Some(ssh)) => tunnel::failed(ssh, why).into(),
                _ => e,
            }
        })
    })();
    let mut output = result.map_err(|e: anyhow::Error| match e.downcast::<Refusal>() {
        Ok(refusal) => refusal,
        Err(e) => Refusal::failed(format!("{e:#}")),
    })?;
    output.elapsed_ms = start.elapsed().as_millis() as u64;
    Ok(output)
}

/// How a dialect pages: `LIMIT … OFFSET …`, or the standard's `OFFSET … ROWS FETCH NEXT … ROWS ONLY` (Oracle,
/// SQL Server).
#[derive(Clone, Copy)]
enum Paging {
    Limit,
    OffsetFetch,
}

/// Only plugin-owned metadata statements receive paging clauses. The lookahead row
/// distinguishes a full last page from a page that has a successor. `tables` comes without an order, which SQL
/// Server allows no derived table.
fn statement(
    op: &Operation,
    tables: &str,
    columns: &str,
    schema: Option<&str>,
    predicate: &str,
    paging: Paging,
) -> (String, Vec<Value>) {
    if op.action != Action::Schema {
        return (op.sql.clone(), op.params.clone());
    }
    let (sql, params) = match &op.table {
        None if !op.search.is_empty() => (
            // No `AS` before a derived table's alias: Oracle refuses it, the others don't need it.
            format!("SELECT * FROM ({tables}) catalog WHERE {predicate} ORDER BY 1, 2"),
            vec![Value::String(op.search.clone())],
        ),
        None => (format!("{tables} ORDER BY 1, 2"), vec![]),
        Some(table) => {
            let mut params = vec![Value::String(table.clone())];
            if let Some(schema) = schema {
                params.push(Value::String(schema.into()));
            }
            (columns.to_owned(), params)
        }
    };
    let sql = match paging {
        Paging::Limit => format!("{sql} LIMIT {} OFFSET {}", MAX_ROWS + 1, op.offset),
        Paging::OffsetFetch => format!("{sql} OFFSET {} ROWS FETCH NEXT {} ROWS ONLY", op.offset, MAX_ROWS + 1),
    };
    (sql, params)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut output = String::from("0x");
    for byte in bytes {
        let _ = write!(output, "{byte:02x}");
    }
    output
}
