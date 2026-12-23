//! The database plugin (docs/plugin-database.md): a project's connections, the SQL editor's commands and the
//! agents' database tools, on the generic plugin interface. The drivers below run one statement at a time with
//! the same limits for the editor and the agents.
mod client;
mod detect;
mod model;
mod mysql;
mod oracle;
mod pg;
mod plugin;
mod sqlite;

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

pub fn run(connection: &Connection, password: &str, op: &Operation, access: Access) -> Result<Output> {
    if op.action == Action::Execute && access != Access::Write {
        return Err(Refusal::access().into());
    }
    let start = Instant::now();
    let result = (|| {
        ensure!(
            op.sql.len() <= 128 * 1024 && op.params.len() <= 256 && op.search.len() <= 1024,
            "SQL request exceeds limit"
        );
        ensure!(op.action == Action::Schema || !op.sql.trim().is_empty(), "Empty SQL statement");
        match &connection.target {
            Target::Mysql { host, port, database, user, tls } | Target::Mariadb { host, port, database, user, tls } => {
                mysql::run(host, *port, database, user, *tls, password, op)
            }
            Target::Sqlite { path } => sqlite::run(path, op),
            Target::Postgres { host, port, database, user, tls } => {
                pg::run(host, *port, database, user, *tls, password, op)
            }
            Target::Oracle { host, port, database, user, tls } => {
                oracle::run(host, *port, database, user, *tls, password, op)
            }
        }
    })();
    let mut output = result.map_err(|e: anyhow::Error| Refusal::failed(format!("{e:#}")))?;
    output.elapsed_ms = start.elapsed().as_millis() as u64;
    Ok(output)
}

/// How a dialect pages: `LIMIT … OFFSET …`, or the standard's `OFFSET … ROWS FETCH NEXT … ROWS ONLY` (Oracle).
#[derive(Clone, Copy)]
enum Paging {
    Limit,
    OffsetFetch,
}

/// Only plugin-owned metadata statements receive paging clauses. The lookahead row
/// distinguishes a full last page from a page that has a successor.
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
            format!("SELECT * FROM ({tables}) catalog WHERE {predicate} ORDER BY 1,2"),
            vec![Value::String(op.search.clone())],
        ),
        None => (tables.to_owned(), vec![]),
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
