//! The database plugin (docs/plugin-database.md): a project's connections, the SQL editor's commands and the
//! agents' database tools, on the generic plugin interface. The drivers below run one statement at a time with
//! the same limits for the editor and the agents.
mod clickhouse;
mod client;
mod dameng;
mod db2;
mod detect;
mod dial;
mod duckdb;
mod gauss;
mod guard;
mod model;
mod mysql;
mod mysql_text;
mod oracle;
mod pg;
mod plugin;
mod probe;
mod sqlite;
mod sqlserver;
mod trace;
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

/// A server's error from a driver that has no type of its own for it: what the server said, and its number for the log.
#[derive(Debug)]
struct ServerError {
    text: String,
    code: String,
}

impl ServerError {
    fn new(text: impl Into<String>, code: impl std::fmt::Display) -> Self {
        Self { text: text.into(), code: code.to_string() }
    }
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for ServerError {}

fn timed_out(after: Duration) -> String {
    duolo_core::tf("db.timedOut", &[("seconds", &after.as_secs())])
}

const TIMEOUT: Duration = Duration::from_secs(15);
/// For connecting and signing in, where that is timed apart from the statement (MySQL, ClickHouse).
const CONNECT: Duration = Duration::from_secs(10);

/// For all of a statement, from when it was asked for: reading the password, the SSH tunnel, connecting, running it.
/// Duolo stops waiting after 30 seconds and tells the user it failed (`HostOptions::call_timeout`); a change committed
/// after that would be made twice by whoever tries again.
const ANSWER: Duration = Duration::from_secs(27);

/// When a statement that starts now has to be done, of which `until` is the last moment.
fn deadline(until: Instant) -> Instant {
    until.min(Instant::now() + TIMEOUT)
}

/// The time left until `until`; an error when there is none.
fn left(until: Instant) -> Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    ensure!(left >= Duration::from_millis(1), "{}", timed_out(TIMEOUT));
    Ok(left)
}

fn connect_timed_out() -> String {
    duolo_core::tf("db.connectTimedOut", &[("seconds", &CONNECT.as_secs())])
}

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
    traced(connection, secrets, op, access, Instant::now()).result
}

/// How a statement went, with what the log needs to tell why it failed.
struct Traced {
    result: Result<Output>,
    /// Its steps and how long each took (`trace`).
    steps: String,
    /// The kind of failure, without the server's own words: those may quote the statement or the data.
    cause: Option<String>,
}

/// `asked`: when Duolo began to wait for it.
fn traced(connection: &Connection, secrets: &Secrets, op: &Operation, access: Access, asked: Instant) -> Traced {
    trace::start();
    let _doing = duolo_plugin_api::native::doing(connection.target.driver().kind);
    let mut cause = None;
    // A driver may give up on an answer it doesn't expect with a panic, which would end without a word to the user.
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute(connection, secrets, op, access, asked + ANSWER, &mut cause)
    }));
    let result = ran.unwrap_or_else(|panic| {
        let what = panic.downcast_ref::<String>().map(String::as_str).or(panic.downcast_ref::<&str>().copied());
        // The message may quote a value. Where it was is in the record of the panic (`duolo_core::errors`).
        cause = Some("the driver crashed".into());
        Err(Refusal(duolo_core::tf("db.driverCrashed", &[("detail", &what.unwrap_or("panic"))])).into())
    });
    Traced { result, steps: trace::finish(), cause }
}

/// What the PostgreSQL and MySQL clients say of a server without TLS.
const NO_TLS: &str = "server does not support TLS";

/// `e` when TLS is what failed, with what to do about it: the form turns TLS on for a server elsewhere, which many
/// inside a company's network don't have, or have with a certificate they made themselves.
fn tls_refusal(e: &anyhow::Error) -> Option<Refusal> {
    if e.chain().any(|e| e.to_string().contains(NO_TLS)) {
        return Some(Refusal(duolo_core::t("db.noTls")));
    }
    let detail = e.chain().find_map(|e| match e.downcast_ref::<sqlx_core::Error>() {
        Some(sqlx_core::Error::Tls(detail)) => Some(detail.to_string()),
        _ => e.downcast_ref::<native_tls::Error>().map(ToString::to_string),
    })?;
    Some(Refusal(duolo_core::tf("db.tlsFailed", &[("detail", &detail.trim_end_matches('.'))])))
}

/// The kind of failure `e` is: a server's error by its number, a timeout by the step it was in, never their text.
fn cause_of(e: &anyhow::Error) -> String {
    if [timed_out(TIMEOUT), timed_out(ANSWER), connect_timed_out()].contains(&e.to_string()) {
        return format!("timed out: {}", trace::at().unwrap_or("start"));
    }
    for e in e.chain() {
        if let Some(e) = e.downcast_ref::<sqlx_core::Error>() {
            match e {
                sqlx_core::Error::Database(e) => {
                    let number = e.try_downcast_ref::<sqlx_mysql::MySqlDatabaseError>().map(|e| e.number());
                    return format!("server error {} ({})", number.unwrap_or(0), e.code().unwrap_or_default());
                }
                sqlx_core::Error::Protocol(_) => return "unexpected answer".into(),
                sqlx_core::Error::Tls(_) => return "TLS".into(),
                _ => {}
            }
        }
        if let Some(code) = e.downcast_ref::<postgres::Error>().and_then(|e| e.code()) {
            // `statement_timeout`, which every transaction here sets.
            if *code == postgres::error::SqlState::QUERY_CANCELED {
                return format!("timed out: {}", trace::at().unwrap_or("start"));
            }
            return format!("server error {}", code.code());
        }
        if let Some(e) = e.downcast_ref::<ServerError>() {
            return format!("server error {}", e.code);
        }
        if let Some(rusqlite::Error::SqliteFailure(e, _) | rusqlite::Error::SqlInputError { error: e, .. }) =
            e.downcast_ref::<rusqlite::Error>()
        {
            // Only the time limit interrupts a statement.
            if e.code == rusqlite::ErrorCode::OperationInterrupted {
                return "timed out: run".into();
            }
            return format!("server error {}", e.extended_code);
        }
        match e.downcast_ref::<tiberius::error::Error>() {
            Some(tiberius::error::Error::Io { kind, .. }) => return format!("network: {kind:?}"),
            Some(tiberius::error::Error::Tls(_)) => return "TLS".into(),
            Some(tiberius::error::Error::Protocol(_)) => return "unexpected answer".into(),
            _ => {}
        }
        match e.downcast_ref::<ureq::Error>() {
            Some(ureq::Error::Timeout(ureq::Timeout::Resolve | ureq::Timeout::Connect)) => {
                return "timed out: connect".into()
            }
            Some(ureq::Error::Timeout(_)) => return format!("timed out: {}", trace::at().unwrap_or("start")),
            Some(ureq::Error::Io(e)) => return format!("network: {:?}", e.kind()),
            Some(ureq::Error::HostNotFound) => return "network: HostNotFound".into(),
            Some(ureq::Error::ConnectionFailed) => return "network: ConnectionFailed".into(),
            Some(ureq::Error::Tls(_) | ureq::Error::NativeTls(_)) => return "TLS".into(),
            _ => {}
        }
        if e.is::<native_tls::Error>() || e.to_string().contains(NO_TLS) {
            return "TLS".into();
        }
        if let Some(e) = e.downcast_ref::<std::io::Error>() {
            let code = e.raw_os_error().map(|code| format!(" (os error {code})"));
            return format!("network: {:?}{}", e.kind(), code.unwrap_or_default());
        }
    }
    "other".into()
}

fn execute(
    connection: &Connection,
    secrets: &Secrets,
    op: &Operation,
    access: Access,
    until: Instant,
    cause: &mut Option<String>,
) -> Result<Output> {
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
        // It waited too long for its turn, or for the password.
        ensure!(Instant::now() < until, "{}", timed_out(ANSWER));
        let server = match &connection.target {
            Target::File { driver, path } if driver.protocol == Protocol::Duckdb => {
                return duckdb::run(path, op, until)
            }
            Target::File { path, .. } => return sqlite::run(path, op, until),
            Target::Server(server) => server,
        };
        ensure!(
            !server.host.trim().is_empty() && !server.user.trim().is_empty(),
            "{}",
            duolo_core::t("db.missingDetails")
        );
        if server.ssh.is_some() {
            trace::step("SSH tunnel");
        }
        let opening = Instant::now();
        // Held until the statement is done. A tunnel being opened doesn't count as the statement's time.
        let tunnel =
            server.ssh.as_ref().map(|ssh| tunnel::open(ssh, &secrets.ssh, &server.host, server.port)).transpose()?;
        if let Some(ssh) = server.ssh.as_ref().filter(|_| Instant::now() >= until) {
            return Err(tunnel::failed(ssh, timed_out(opening.elapsed())).into());
        }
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
        run(server, via, &secrets.password, op, until).map_err(|e| {
            let refusal = tunnel.as_ref().and_then(tunnel::Lease::refusal);
            match (refusal, &server.ssh) {
                (Some(why), Some(ssh)) => tunnel::failed(ssh, why).into(),
                _ => e,
            }
        })
    })();
    let mut output = result.map_err(|e: anyhow::Error| {
        *cause = Some(cause_of(&e));
        match e.downcast::<Refusal>() {
            Ok(refusal) => refusal,
            Err(e) => tls_refusal(&e).unwrap_or_else(|| Refusal::failed(format!("{e:#}"))),
        }
    })?;
    output.only_cell();
    output.fit_reply();
    output.elapsed_ms = start.elapsed().as_millis() as u64;
    Ok(output)
}

/// How a dialect pages: `LIMIT … OFFSET …`, the standard's `OFFSET … ROWS FETCH NEXT … ROWS ONLY` (SQL Server,
/// Db2), or `ROWNUM` around the statement (Oracle, whose 11g has no row-limiting clause).
#[derive(Clone, Copy)]
enum Paging {
    Limit,
    OffsetFetch,
    Rownum,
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
        Paging::Rownum => {
            let last = op.offset + MAX_ROWS as u32 + 1;
            if op.offset == 0 {
                format!("SELECT * FROM ({sql}) WHERE ROWNUM <= {last}")
            } else {
                // ROWNUM numbers only the rows of the query that selects them; the outer query selects the
                // same columns by name, without the row number.
                let listed = match op.table {
                    None => r#""schema", "name", "type""#,
                    Some(_) => r#""name", "type", "nullable", "pk""#,
                };
                format!(
                    "SELECT {listed} FROM (SELECT t.*, ROWNUM AS \"__duolo_rn\" FROM ({sql}) t WHERE ROWNUM <= {last}) WHERE \"__duolo_rn\" > {}",
                    op.offset
                )
            }
        }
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
    fn a_failure_of_tls_says_what_to_do() {
        let none = anyhow::Error::from(sqlx_core::Error::Tls("server does not support TLS".into()));
        assert_eq!(tls_refusal(&none), Some(Refusal(duolo_core::t("db.noTls"))));
        let untrusted = anyhow::Error::from(sqlx_core::Error::Tls("not trusted.".into()));
        assert_eq!(
            tls_refusal(&untrusted),
            Some(Refusal(duolo_core::tf("db.tlsFailed", &[("detail", &"not trusted")])))
        );
        assert_eq!(tls_refusal(&anyhow::anyhow!("Access denied")), None);
    }

    #[test]
    fn oracle_pages_with_rownum() {
        let mut op = Operation {
            action: Action::Schema,
            offset: 0,
            cell: None,
            search: String::new(),
            table: None,
            schema: None,
            sql: String::new(),
            params: vec![],
        };
        let (sql, _) = statement(&op, "TABLES", "COLUMNS", None, "P", Paging::Rownum);
        assert_eq!(sql, format!("SELECT * FROM (TABLES ORDER BY 1, 2) WHERE ROWNUM <= {}", MAX_ROWS + 1));

        op.offset = 200;
        let (sql, _) = statement(&op, "TABLES", "COLUMNS", None, "P", Paging::Rownum);
        assert_eq!(
            sql,
            format!(
                "SELECT \"schema\", \"name\", \"type\" FROM (SELECT t.*, ROWNUM AS \"__duolo_rn\" FROM (TABLES ORDER BY 1, 2) t WHERE ROWNUM <= {}) WHERE \"__duolo_rn\" > 200",
                200 + MAX_ROWS + 1
            )
        );

        op.table = Some("ORDERS".into());
        op.offset = 0;
        let (sql, params) = statement(&op, "TABLES", "COLUMNS", None, "P", Paging::Rownum);
        assert_eq!(sql, format!("SELECT * FROM (COLUMNS) WHERE ROWNUM <= {}", MAX_ROWS + 1));
        assert_eq!(params, vec![Value::String("ORDERS".into())]);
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
