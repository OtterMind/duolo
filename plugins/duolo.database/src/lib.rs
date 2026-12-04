//! The database plugin (docs/plugin-database.md): a project's connections, the SQL editor's commands and the
//! agents' database tools, on the generic plugin interface. The drivers below run one statement at a time with
//! the same limits for the editor and the agents.
mod detect;
mod model;
mod mysql;
mod pg;
mod plugin;
mod sqlite;

pub use model::*;
pub use plugin::{entry, PLUGIN_ID};

use std::time::{Duration, Instant};

use anyhow::{ensure, Result};
use duolo_core::UserError;
use serde::Serialize;
use serde_json::Value;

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
        return Err(UserError::DatabaseAccess.into());
    }
    let start = Instant::now();
    let result = (|| {
        ensure!(op.sql.len() <= 128 * 1024 && op.params.len() <= 256, "SQL request exceeds limit");
        ensure!(op.action == Action::Schema || !op.sql.trim().is_empty(), "Empty SQL statement");
        match &connection.target {
            Target::Mysql { host, port, database, user, tls } | Target::Mariadb { host, port, database, user, tls } => {
                mysql::run(host, *port, database, user, *tls, password, op)
            }
            Target::Sqlite { path } => sqlite::run(path, op),
            Target::Postgres { host, port, database, user, tls } => {
                pg::run(host, *port, database, user, *tls, password, op)
            }
        }
    })();
    let mut output = result.map_err(|e: anyhow::Error| UserError::DatabaseFailed { detail: format!("{e:#}") })?;
    output.elapsed_ms = start.elapsed().as_millis() as u64;
    Ok(output)
}

fn statement<'a>(op: &'a Operation, tables: &'a str, columns: &'a str, schema: Option<&str>) -> (&'a str, Vec<Value>) {
    if op.action != Action::Schema {
        return (&op.sql, op.params.clone());
    }
    match &op.table {
        None => (tables, vec![]),
        Some(table) => {
            let mut params = vec![Value::String(table.clone())];
            if let Some(schema) = schema {
                params.push(Value::String(schema.into()));
            }
            (columns, params)
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut output = String::from("0x");
    for byte in bytes {
        let _ = write!(output, "{byte:02x}");
    }
    output
}
