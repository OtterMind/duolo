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
mod wire;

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
/// How much of a value a page of rows shows. The rest is asked for by itself (`Operation::cell`).
const MAX_CELL: usize = 64 * 1024;
/// The largest row that is taken in at all, to cut its values: a value of hundreds of megabytes would take several times
/// that in memory.
const MAX_ROW: usize = 32 * 1024 * 1024;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub affected: Option<u64>,
    /// There are more rows than these.
    pub truncated: bool,
    /// The values cut short, by row and column.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cut: Vec<[usize; 2]>,
    pub elapsed_ms: u64,
    #[serde(skip)]
    bytes: usize,
    /// Rows still to pass over, before the page asked for.
    #[serde(skip)]
    skip: u32,
    /// The only column wanted, of the first row.
    #[serde(skip)]
    cell: Option<usize>,
}

/// Cuts `text` to at most `most` bytes; whether it had to.
fn shorten(text: &mut String, most: usize) -> bool {
    if text.len() <= most {
        return false;
    }
    let end = (0..=most).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    text.truncate(end);
    // What it was made in may be many times larger.
    text.shrink_to_fit();
    true
}

/// `text`, but no more of it than any result takes: a copy of all of it may not fit in memory twice.
fn beginning(text: &str) -> String {
    text.chars().scan(0, |len, c| (*len <= MAX_BYTES).then(|| *len += c.len_utf8()).map(|()| c)).collect()
}

fn row_too_large() -> Refusal {
    Refusal(duolo_core::tf("db.rowTooLarge", &[("size", &format!("{} MB", MAX_ROW >> 20))]))
}

impl Output {
    /// For the rows of `op`: a query's pages are the same statement run again, with the rows before them passed over.
    /// That works for every statement and database, and keeps the order the statement has.
    fn of(op: &Operation) -> Self {
        let query = op.action == Action::Query;
        Self {
            skip: if query { op.offset } else { 0 },
            cell: op.cell.filter(|_| query).map(|c| c as usize),
            ..Self::default()
        }
    }

    /// Whether the next row is one before the page; its values needn't be read then.
    fn skips(&mut self) -> bool {
        let skips = self.skip > 0;
        self.skip = self.skip.saturating_sub(1);
        skips
    }

    /// How many rows to ask for: one more than are kept tells whether there are more.
    fn wanted(&self) -> usize {
        self.skip as usize + self.most_rows() + 1
    }

    fn most_rows(&self) -> usize {
        if self.cell.is_some() {
            1
        } else {
            MAX_ROWS
        }
    }

    fn most_of(&self, column: usize) -> usize {
        match self.cell {
            None => MAX_CELL,
            Some(wanted) if wanted == column => MAX_BYTES,
            Some(_) => 0,
        }
    }

    /// Takes a row; false once there is no room for more. A page always has at least one, its values cut as far as
    /// that takes, or the pages after it couldn't be reached.
    fn push(&mut self, mut row: Vec<Option<String>>) -> bool {
        let at = self.rows.len();
        let mut cut = Vec::new();
        for (column, value) in row.iter_mut().enumerate() {
            if value.as_mut().is_some_and(|v| shorten(v, self.most_of(column))) {
                cut.push([at, column]);
            }
        }
        let size = |row: &[Option<String>]| row.iter().map(|v| 8 + v.as_ref().map_or(0, String::len)).sum::<usize>();
        if at == 0 && self.cell.is_none() && size(&row) > MAX_BYTES {
            let most = (MAX_BYTES / row.len()).saturating_sub(8);
            for (column, value) in row.iter_mut().enumerate() {
                if value.as_mut().is_some_and(|v| shorten(v, most)) && !cut.contains(&[at, column]) {
                    cut.push([at, column]);
                }
            }
        }
        self.bytes += size(&row);
        if at == self.most_rows() || (at > 0 && self.bytes > MAX_BYTES) {
            self.truncated = true;
            return false;
        }
        self.rows.push(row);
        self.cut.append(&mut cut);
        true
    }

    /// Replaces a value of a row that was taken.
    fn set(&mut self, row: usize, column: usize, mut value: Option<String>) {
        self.cut.retain(|at| *at != [row, column]);
        if value.as_mut().is_some_and(|v| shorten(v, self.most_of(column))) {
            self.cut.push([row, column]);
        }
        self.rows[row][column] = value;
    }

    /// Leaves only the value that was asked for.
    fn only_cell(&mut self) {
        let Some(column) = self.cell else { return };
        self.columns = self.columns.drain(..).skip(column).take(1).collect();
        self.rows =
            self.rows.drain(..).filter_map(|mut r| (column < r.len()).then(|| vec![r.swap_remove(column)])).collect();
        self.cut = self.cut.iter().filter(|at| at[1] == column).map(|at| [at[0], 0]).collect();
        self.truncated = false;
    }

    /// A control character can take six bytes in JSON. Check the final text, including values the
    /// server formatted after the rows were collected, before handing it to the plugin host.
    fn fit_reply(&mut self) {
        // Room for the RPC envelope and the fixed fields of Output. Each cell also needs delimiters
        // and possibly a [row, column] marker in cut.
        let mut left = duolo_plugin_api::protocol::MAX_MESSAGE_BYTES - 4096;
        for name in &self.columns {
            left = left.saturating_sub(3 + json_bytes(name));
        }
        for (i, row) in self.rows.iter_mut().enumerate() {
            let overhead = 3 + 20 * row.len();
            let needed = overhead + row.iter().flatten().map(|text| json_bytes(text)).sum::<usize>();
            if needed <= left {
                left -= needed;
                continue;
            }
            // A later row belongs on the next page. The first must fit even if it is a single
            // expanded cell, so shorten its values instead.
            if i == 0 {
                let share = left.saturating_sub(overhead) / row.len().max(1);
                for (column, value) in row.iter_mut().enumerate() {
                    let Some(text) = value else { continue };
                    let mut budget = share;
                    let end = text
                        .bytes()
                        .take_while(|&b| {
                            let Some(rest) = budget.checked_sub(json_width(b)) else { return false };
                            budget = rest;
                            true
                        })
                        .count();
                    if shorten(text, end) && !self.cut.contains(&[0, column]) {
                        self.cut.push([0, column]);
                    }
                }
            }
            let keep = i.max(1);
            self.truncated |= self.rows.len() > keep;
            self.rows.truncate(keep);
            self.cut.retain(|at| at[0] < keep);
            break;
        }
    }
}

fn json_width(byte: u8) -> usize {
    match byte {
        b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
        0..=31 => 6,
        _ => 1,
    }
}

fn json_bytes(text: &str) -> usize {
    text.bytes().map(json_width).sum()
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
        ensure!(
            !server.host.trim().is_empty() && !server.user.trim().is_empty(),
            "{}",
            duolo_core::t("db.missingDetails")
        );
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
    output.only_cell();
    output.fit_reply();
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
    // No result takes more of it.
    for byte in bytes.iter().take(MAX_BYTES) {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(size: usize) -> Option<String> {
        Some("数".repeat(size / 3))
    }

    #[test]
    fn a_page_cuts_long_values_and_always_has_a_row() {
        let mut out = Output::default();
        assert!(out.push(vec![Some("1".into()), text(3 * MAX_CELL)]));
        assert_eq!((out.cut.as_slice(), out.truncated), (&[[0, 1]][..], false));
        assert!(out.rows[0][1].as_ref().unwrap().len() > MAX_CELL - 3);

        // More long values in one row than a page holds.
        let mut out = Output::default();
        assert!(out.push((0..100).map(|_| text(MAX_CELL)).collect()));
        assert_eq!(out.cut.len(), 100);
        assert!(out.bytes <= MAX_BYTES);
        assert!(!out.push(vec![text(MAX_CELL)]));
        assert!(out.truncated && out.rows.len() == 1);
    }

    #[test]
    fn one_value_comes_by_itself_and_longer() {
        let mut out = Output { cell: Some(1), columns: vec!["id".into(), "body".into()], ..Output::default() };
        assert!(out.push(vec![Some("1".into()), text(3 * MAX_CELL)]));
        assert!(!out.push(vec![Some("2".into()), None]));
        out.only_cell();
        assert_eq!((out.columns.as_slice(), out.rows.len(), out.truncated), (&["body".to_string()][..], 1, false));
        assert_eq!(out.rows[0][0], text(3 * MAX_CELL));
        assert!(out.cut.is_empty());
    }

    #[test]
    fn a_copy_is_never_much_larger_than_a_result() {
        assert_eq!(beginning("数据"), "数据");
        let long = beginning(&"数".repeat(MAX_BYTES));
        assert!((MAX_BYTES + 1..MAX_BYTES + 4).contains(&long.len()));
        assert!(hex(&vec![0; 4 * MAX_BYTES]).len() > MAX_BYTES);
    }
}
