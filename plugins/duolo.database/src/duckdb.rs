//! DuckDB files, through DuckDB's own library, which `client` finds or installs (it is larger than Duolo). Loaded at
//! run time and called through its C interface. A read opens the file read-only and lets nothing out of it: no other
//! file, no address, no extension.
// Calling a C library; each block says why it is sound.
#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::{mpsc, Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use duolo_core::{t, tf};
use libloading::Library;
use serde_json::Value;

use super::{deadline, left, statement, timed_out, Output, Paging, TIMEOUT};
use crate::model::{Action, Operation};

const TABLES: &str = r#"SELECT table_schema AS "schema", table_name AS "name", table_type AS "type"
    FROM information_schema.tables WHERE table_catalog = current_database()"#;
const COLUMNS: &str = r#"SELECT c.column_name AS "name", c.data_type AS "type", c.is_nullable AS "nullable",
      EXISTS (SELECT 1 FROM duckdb_constraints() k
        WHERE k.constraint_type = 'PRIMARY KEY' AND k.database_name = c.table_catalog
          AND k.schema_name = c.table_schema AND k.table_name = c.table_name
          AND list_contains(k.constraint_column_names, c.column_name)) AS "pk"
    FROM information_schema.columns c
    WHERE c.table_catalog = current_database() AND c.table_name = $1
      AND c.table_schema = COALESCE(NULLIF($2::VARCHAR, ''), current_schema())
    ORDER BY c.ordinal_position"#;

type Handle = *mut c_void;
/// 0 is success.
type State = i32;

/// `duckdb_result`, handed around by its address only.
#[repr(C)]
struct RawResult {
    _counts: [u64; 3],
    _pointers: [Handle; 3],
}

struct Api {
    create_config: unsafe extern "C" fn(*mut Handle) -> State,
    set_config: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> State,
    destroy_config: unsafe extern "C" fn(*mut Handle),
    open: unsafe extern "C" fn(*const c_char, *mut Handle, Handle, *mut *mut c_char) -> State,
    close: unsafe extern "C" fn(*mut Handle),
    connect: unsafe extern "C" fn(Handle, *mut Handle) -> State,
    disconnect: unsafe extern "C" fn(*mut Handle),
    interrupt: unsafe extern "C" fn(Handle),
    prepare: unsafe extern "C" fn(Handle, *const c_char, *mut Handle) -> State,
    prepare_error: unsafe extern "C" fn(Handle) -> *const c_char,
    destroy_prepare: unsafe extern "C" fn(*mut Handle),
    statement_type: unsafe extern "C" fn(Handle) -> i32,
    count_params: unsafe extern "C" fn(Handle) -> u64,
    bind_null: unsafe extern "C" fn(Handle, u64) -> State,
    bind_bool: unsafe extern "C" fn(Handle, u64, bool) -> State,
    bind_int: unsafe extern "C" fn(Handle, u64, i64) -> State,
    bind_double: unsafe extern "C" fn(Handle, u64, f64) -> State,
    bind_text: unsafe extern "C" fn(Handle, u64, *const c_char, u64) -> State,
    execute: unsafe extern "C" fn(Handle, *mut RawResult) -> State,
    result_error: unsafe extern "C" fn(*mut RawResult) -> *const c_char,
    destroy_result: unsafe extern "C" fn(*mut RawResult),
    count_columns: unsafe extern "C" fn(*mut RawResult) -> u64,
    column_name: unsafe extern "C" fn(*mut RawResult, u64) -> *const c_char,
    statement_columns: unsafe extern "C" fn(Handle) -> u64,
    statement_column_type: unsafe extern "C" fn(Handle, u64) -> i32,
    count_rows: unsafe extern "C" fn(*mut RawResult) -> u64,
    rows_changed: unsafe extern "C" fn(*mut RawResult) -> u64,
    value: unsafe extern "C" fn(*mut RawResult, u64, u64) -> *mut c_char,
    free: unsafe extern "C" fn(*mut c_void),
    _library: Library,
}

static API: OnceLock<Api> = OnceLock::new();

/// For [`crate::client::DUCKDB`].
pub(super) fn load(dir: Option<&Path>) -> Result<Option<String>, String> {
    let library = if cfg!(target_os = "macos") {
        "libduckdb.dylib"
    } else if cfg!(windows) {
        "duckdb.dll"
    } else {
        "libduckdb.so"
    };
    let file = dir.map_or_else(|| library.into(), |dir| dir.join(library));
    // SAFETY: the user chose the folder, or the package matched the checksum of the one DuckDB publishes; the types
    // above are those of its header.
    let (api, version) = unsafe {
        Library::new(file).and_then(|l| {
            let version: unsafe extern "C" fn() -> *const c_char = *l.get(b"duckdb_library_version\0")?;
            let version = string(version());
            let api = Api {
                create_config: *l.get(b"duckdb_create_config\0")?,
                set_config: *l.get(b"duckdb_set_config\0")?,
                destroy_config: *l.get(b"duckdb_destroy_config\0")?,
                open: *l.get(b"duckdb_open_ext\0")?,
                close: *l.get(b"duckdb_close\0")?,
                connect: *l.get(b"duckdb_connect\0")?,
                disconnect: *l.get(b"duckdb_disconnect\0")?,
                interrupt: *l.get(b"duckdb_interrupt\0")?,
                prepare: *l.get(b"duckdb_prepare\0")?,
                prepare_error: *l.get(b"duckdb_prepare_error\0")?,
                destroy_prepare: *l.get(b"duckdb_destroy_prepare\0")?,
                statement_type: *l.get(b"duckdb_prepared_statement_type\0")?,
                count_params: *l.get(b"duckdb_nparams\0")?,
                bind_null: *l.get(b"duckdb_bind_null\0")?,
                bind_bool: *l.get(b"duckdb_bind_boolean\0")?,
                bind_int: *l.get(b"duckdb_bind_int64\0")?,
                bind_double: *l.get(b"duckdb_bind_double\0")?,
                bind_text: *l.get(b"duckdb_bind_varchar_length\0")?,
                execute: *l.get(b"duckdb_execute_prepared\0")?,
                result_error: *l.get(b"duckdb_result_error\0")?,
                destroy_result: *l.get(b"duckdb_destroy_result\0")?,
                count_columns: *l.get(b"duckdb_column_count\0")?,
                column_name: *l.get(b"duckdb_column_name\0")?,
                statement_columns: *l.get(b"duckdb_prepared_statement_column_count\0")?,
                statement_column_type: *l.get(b"duckdb_prepared_statement_column_type\0")?,
                count_rows: *l.get(b"duckdb_row_count\0")?,
                rows_changed: *l.get(b"duckdb_rows_changed\0")?,
                value: *l.get(b"duckdb_value_varchar\0")?,
                free: *l.get(b"duckdb_free\0")?,
                _library: l,
            };
            Ok((api, version))
        })
    }
    .map_err(|e| crate::client::reason(&e))?;
    let _ = API.set(api);
    Ok(Some(version.trim_start_matches('v').to_owned()))
}

/// SAFETY: `text` is null or a string that ends in a zero.
unsafe fn string(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    CStr::from_ptr(text).to_string_lossy().into_owned()
}

struct Database {
    api: &'static Api,
    db: Handle,
    connection: Handle,
}

/// Only [`Database::interrupted_after`] uses it from another thread, which the library allows for that call.
struct Interrupt(unsafe extern "C" fn(Handle), Handle);
// SAFETY: as above.
unsafe impl Send for Interrupt {}

impl Database {
    fn open(api: &'static Api, path: &Path, write: bool) -> Result<Self> {
        let path = CString::new(path.to_str().context("The file's path isn't Unicode")?)?;
        let mut settings = vec![(c"access_mode", if write { c"READ_WRITE" } else { c"READ_ONLY" })];
        // Nothing is downloaded unless the statement itself says so.
        settings.push((c"autoinstall_known_extensions", c"false"));
        if !write {
            settings.push((c"enable_external_access", c"false"));
            settings.push((c"memory_limit", c"2GB"));
        }
        // SAFETY: each handle is made before it is used, and freed once (`Drop`, which takes null ones too).
        unsafe {
            let mut config = null_mut();
            let mut ready = (api.create_config)(&mut config) == 0;
            for (name, value) in settings {
                ready = ready && (api.set_config)(config, name.as_ptr(), value.as_ptr()) == 0;
            }
            let mut opened = Self { api, db: null_mut(), connection: null_mut() };
            let mut error = null_mut();
            let state = if ready { (api.open)(path.as_ptr(), &mut opened.db, config, &mut error) } else { 1 };
            (api.destroy_config)(&mut config);
            if state != 0 {
                let text = string(error);
                (api.free)(error.cast());
                bail!(if text.is_empty() { tf("db.openFailed", &[("database", &"DuckDB")]) } else { text });
            }
            ensure!(
                (api.connect)(opened.db, &mut opened.connection) == 0,
                "{}",
                tf("db.openFailed", &[("database", &"DuckDB")])
            );
            Ok(opened)
        }
    }

    fn prepare(&self, sql: &str) -> Result<Prepared> {
        let sql = CString::new(sql)?;
        let mut prepared = Prepared { api: self.api, handle: null_mut() };
        // SAFETY: the connection is alive; a statement that failed is freed as well.
        unsafe {
            if (self.api.prepare)(self.connection, sql.as_ptr(), &mut prepared.handle) != 0 {
                bail!(string((self.api.prepare_error)(prepared.handle)));
            }
        }
        Ok(prepared)
    }

    /// Runs `work`, whose statement is interrupted when it takes longer than `most`.
    fn interrupted_after<T>(&self, most: Duration, work: impl FnOnce() -> Result<T>) -> Result<T> {
        let stop = Interrupt(self.api.interrupt, self.connection);
        let (finished, wait) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let timer = scope.spawn(move || {
                let stop = stop;
                let late = wait.recv_timeout(most) == Err(mpsc::RecvTimeoutError::Timeout);
                if late {
                    // SAFETY: the scope keeps the connection alive until this thread has ended.
                    unsafe { (stop.0)(stop.1) };
                }
                late
            });
            let result = work();
            drop(finished);
            let late = timer.join().unwrap_or(false);
            if late && result.is_err() {
                bail!(timed_out(TIMEOUT));
            }
            result
        })
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        // SAFETY: made in `open`, freed once; both calls take null.
        unsafe {
            (self.api.disconnect)(&mut self.connection);
            (self.api.close)(&mut self.db);
        }
    }
}

struct Prepared {
    api: &'static Api,
    handle: Handle,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        // SAFETY: as for `Database`.
        unsafe { (self.api.destroy_prepare)(&mut self.handle) };
    }
}

impl Prepared {
    /// Whether every column is of a type the library itself writes as text.
    fn plain(&self) -> bool {
        // SAFETY: the statement is alive, and the columns exist.
        unsafe {
            (0..(self.api.statement_columns)(self.handle))
                // Up to DATE, TIME, INTERVAL, HUGEINT and VARCHAR; DECIMAL.
                .all(|i| matches!((self.api.statement_column_type)(self.handle, i), 1..=17 | 19))
        }
    }

    fn bind(&self, params: &[Value]) -> Result<()> {
        let (api, statement) = (self.api, self.handle);
        // SAFETY: the statement is alive; text is copied by the call.
        unsafe {
            ensure!((api.count_params)(statement) == params.len() as u64, "{}", t("db.parameterCount"));
            let text = |i, s: &str| (api.bind_text)(statement, i, s.as_ptr().cast(), s.len() as u64);
            for (value, i) in params.iter().zip(1..) {
                let state = match value {
                    Value::Null => (api.bind_null)(statement, i),
                    Value::Bool(b) => (api.bind_bool)(statement, i, *b),
                    Value::Number(n) => match (n.as_i64(), n.as_f64()) {
                        (Some(n), _) => (api.bind_int)(statement, i, n),
                        (None, Some(f)) if !n.is_u64() => (api.bind_double)(statement, i, f),
                        _ => text(i, &n.to_string()),
                    },
                    Value::String(s) => text(i, s),
                    v => text(i, &v.to_string()),
                };
                ensure!(state == 0, "{}", string((api.prepare_error)(statement)));
            }
        }
        Ok(())
    }

    fn execute(&self, write: bool, mut out: Output) -> Result<Output> {
        let api = self.api;
        let mut result = Rows(api, RawResult { _counts: [0; 3], _pointers: [null_mut(); 3] });
        let raw = &raw mut result.1;
        // SAFETY: the statement is alive, and the result until `result` is dropped; columns and rows are within it.
        unsafe {
            if (api.execute)(self.handle, raw) != 0 {
                bail!(string((api.result_error)(raw)));
            }
            const CHANGES: &[i32] = &[2, 3, 5, 30]; // INSERT, UPDATE, DELETE, MERGE
            let columns = (api.count_columns)(raw);
            let name = |i| string((api.column_name)(raw, i));
            // A change without RETURNING gives its number of rows as one.
            let counted = CHANGES.contains(&(api.statement_type)(self.handle)) && columns == 1 && name(0) == "Count";
            if write && (counted || columns == 0) {
                out.affected = Some((api.rows_changed)(raw));
                return Ok(out);
            }
            out.columns = (0..columns).map(name).collect();
            for row in 0..(api.count_rows)(raw) {
                if out.skips() {
                    continue;
                }
                let cells = (0..columns)
                    .map(|column| {
                        let text = (api.value)(raw, column, row);
                        let cell = (!text.is_null()).then(|| string(text));
                        (api.free)(text.cast());
                        cell
                    })
                    .collect();
                if !out.push(cells) {
                    break;
                }
            }
            if write {
                out.affected = Some((api.count_rows)(raw));
            }
        }
        Ok(out)
    }
}

struct Rows(&'static Api, RawResult);

impl Drop for Rows {
    fn drop(&mut self) {
        // SAFETY: a result, or the zeros it began as; freed once.
        unsafe { (self.0.destroy_result)(&mut self.1) };
    }
}

/// `sql` as it is, then cut before each `;` that only blanks and comments follow. One inside a comment or a string
/// may be among them; the library tells which of them is a query.
fn without_end(sql: &str) -> impl Iterator<Item = &str> {
    let blank = |mut rest: &str| loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ';');
        rest = if rest.is_empty() {
            return true;
        } else if rest.starts_with("--") {
            rest.split_once('\n').map_or("", |(_, after)| after)
        } else if let Some((_, after)) = rest.strip_prefix("/*").and_then(|r| r.split_once("*/")) {
            after
        } else {
            return false;
        };
    };
    let ends = sql.match_indices(';').map(|(at, _)| at).filter(move |at| blank(&sql[at + 1..]));
    std::iter::once(sql).chain(ends.map(|at| &sql[..at]))
}

/// One per file. DuckDB keeps two from writing a file at once with a lock that holds between programs, not within one.
static FILES: Mutex<BTreeMap<PathBuf, Arc<RwLock<()>>>> = Mutex::new(BTreeMap::new());

pub(super) fn run(path: &Path, op: &Operation, until: Instant) -> Result<Output> {
    ensure!(path.is_absolute() && path.is_file(), "{}", tf("db.fileMissing", &[("database", &"DuckDB")]));
    if let Err(e) = crate::client::DUCKDB.load() {
        bail!(crate::Refusal(e));
    }
    let api = API.get().context("The DuckDB library isn't loaded")?;
    let write = op.action == Action::Execute;
    let (sql, params) = statement(
        op,
        TABLES,
        COLUMNS,
        Some(op.schema.as_deref().unwrap_or("")),
        r#"instr(lower("name"), lower($1)) > 0"#,
        Paging::Limit,
    );
    let file = path.canonicalize()?;
    let file = FILES.lock().unwrap_or_else(PoisonError::into_inner).entry(file).or_default().clone();
    // Each statement has a time limit, so the wait has an end.
    let (_reading, _writing);
    if write {
        _writing = file.write().unwrap_or_else(PoisonError::into_inner);
    } else {
        _reading = file.read().unwrap_or_else(PoisonError::into_inner);
    }
    let db = Database::open(api, path, write)?;
    db.interrupted_after(left(deadline(until))?, || {
        // The statement as it was written first, so that an error speaks of that.
        let own = db.prepare(&sql)?;
        const SELECT: i32 = 1;
        const EXPLAIN: i32 = 4;
        // SAFETY: the statement is alive.
        let kind = unsafe { (api.statement_type)(own.handle) };
        ensure!(op.action != Action::Query || [SELECT, EXPLAIN].contains(&kind), "{}", t("db.queryNeedsRows"));
        // The library gives only some types as text, so a query's columns are made text in SQL. That also keeps it
        // from collecting every row of a large result. The order of the rows stays.
        let mut out = Output::of(op);
        let as_text = (kind == SELECT)
            .then(|| {
                // Only a query's page: the table list has its own in the SQL.
                let limit = format!("{} OFFSET {}", out.wanted() - out.skip as usize, out.skip);
                without_end(&sql).find_map(|inner| {
                    db.prepare(&format!("SELECT CAST(COLUMNS(*) AS VARCHAR) FROM ({inner}\n) LIMIT {limit}")).ok()
                })
            })
            .flatten();
        if as_text.is_some() {
            out.skip = 0;
        }
        let statement = as_text.as_ref().unwrap_or(&own);
        ensure!(statement.plain(), "{}", t("db.duckdb.plainOnly"));
        statement.bind(&params)?;
        statement.execute(write && kind != SELECT, out)
    })
}

#[cfg(test)]
mod tests {
    use super::without_end;

    #[test]
    fn a_statement_is_cut_before_its_end() {
        let cuts = |sql| without_end(sql).skip(1).collect::<Vec<_>>();
        assert!(cuts("SELECT 1").is_empty());
        assert_eq!(cuts("SELECT 1 ;\n"), ["SELECT 1 "]);
        assert_eq!(cuts("SELECT ';' ; -- latest; or not\n /* x */"), ["SELECT ';' "]);
        assert!(cuts("SELECT 1; SELECT 2").is_empty());
    }
}
