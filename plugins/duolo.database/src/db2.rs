//! IBM Db2, through IBM's own client library (the Data Server Driver for ODBC and CLI), which `client` finds or
//! installs. It is loaded at run time and called directly: no ODBC driver manager has to be there. Parameters are
//! `?`, sent apart from the SQL. Db2 for Linux, Unix and Windows; 11.1 is the first that pages results.
// Calling a C library; each block says why it is sound.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::net::SocketAddr;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use duolo_core::t;
use libloading::Library;
use serde_json::Value;

use super::guard::one_query;
use super::{deadline, hex, left, statement, timed_out, trace, Output, Paging, MAX_BYTES, TIMEOUT};
use crate::model::{Action, Operation, Server};

const TABLES: &str = r#"SELECT RTRIM(tabschema) AS "schema", tabname AS "name",
      CASE type WHEN 'V' THEN 'VIEW' ELSE 'TABLE' END AS "type"
    FROM syscat.tables WHERE type IN ('T', 'V', 'S') AND tabschema NOT LIKE 'SYS%'"#;
const COLUMNS: &str = r#"SELECT colname AS "name",
      typename || CASE
        WHEN typename IN ('VARCHAR', 'CHARACTER', 'VARGRAPHIC', 'GRAPHIC', 'BINARY', 'VARBINARY', 'CLOB', 'BLOB', 'DBCLOB')
          THEN '(' || length || ')'
        WHEN typename = 'DECIMAL' THEN '(' || length || ',' || scale || ')'
        ELSE '' END AS "type",
      CASE nulls WHEN 'Y' THEN 'YES' ELSE 'NO' END AS "nullable",
      CASE WHEN keyseq IS NULL THEN 0 ELSE 1 END AS "pk"
    FROM syscat.columns
    WHERE tabname = ? AND tabschema = COALESCE(NULLIF(CAST(? AS VARCHAR(128)), ''), CURRENT SCHEMA)
    ORDER BY colno"#;

// CLI's own names and numbers, from its `sqlcli.h` and `sqlext.h`.
type Handle = *mut c_void;
type Code = i16;
const ENV: i16 = 1;
const DBC: i16 = 2;
const STMT: i16 = 3;
const SUCCESS: Code = 0;
const SUCCESS_WITH_INFO: Code = 1;
const NO_DATA: Code = 100;
const NULL_DATA: i32 = -1;
const C_WCHAR: i16 = -8;
const C_BINARY: i16 = -2;
const C_DOUBLE: i16 = 8;
const VARCHAR: i16 = 12;

/// The functions used. The library counts lengths in 32 bits on macOS and Linux and in 64 on Windows (and its handles
/// likewise): they are passed as 64 here, which either reads right, and read back by [`length`].
struct Cli {
    alloc: unsafe extern "system" fn(i16, Handle, *mut Handle) -> Code,
    free: unsafe extern "system" fn(i16, Handle) -> Code,
    set_env: unsafe extern "system" fn(Handle, i32, usize, i32) -> Code,
    set_connection: unsafe extern "system" fn(Handle, i32, usize, i32) -> Code,
    set_statement: unsafe extern "system" fn(Handle, i32, usize, i32) -> Code,
    connect: unsafe extern "system" fn(Handle, Handle, *const u16, i16, *mut u16, i16, *mut i16, u16) -> Code,
    disconnect: unsafe extern "system" fn(Handle) -> Code,
    prepare: unsafe extern "system" fn(Handle, *const u16, i32) -> Code,
    count_params: unsafe extern "system" fn(Handle, *mut i16) -> Code,
    describe_param: unsafe extern "system" fn(Handle, u16, *mut i16, *mut i64, *mut i16, *mut i16) -> Code,
    #[allow(clippy::type_complexity)]
    bind: unsafe extern "system" fn(Handle, u16, i16, i16, i16, i64, i16, *const c_void, i64, *mut i64) -> Code,
    execute: unsafe extern "system" fn(Handle) -> Code,
    count_columns: unsafe extern "system" fn(Handle, *mut i16) -> Code,
    #[allow(clippy::type_complexity)]
    describe_column:
        unsafe extern "system" fn(Handle, u16, *mut u16, i16, *mut i16, *mut i16, *mut i64, *mut i16, *mut i16) -> Code,
    fetch: unsafe extern "system" fn(Handle) -> Code,
    get_data: unsafe extern "system" fn(Handle, u16, i16, *mut c_void, i64, *mut i64) -> Code,
    count_rows: unsafe extern "system" fn(Handle, *mut i64) -> Code,
    end: unsafe extern "system" fn(i16, Handle, i16) -> Code,
    diagnose: unsafe extern "system" fn(i16, Handle, i16, *mut u16, *mut i32, *mut u16, i16, *mut i16) -> Code,
    _library: Library,
}

static CLI: OnceLock<Cli> = OnceLock::new();

/// For [`crate::client::DB2`].
pub(super) fn load(dir: Option<&Path>) -> Result<Option<String>, String> {
    let file = match dir {
        Some(dir) => dir.join(crate::client::DB2.library()),
        None if cfg!(target_os = "macos") => "libdb2.dylib".into(),
        None if cfg!(windows) => "db2cli64.dll".into(),
        None => "libdb2.so.1".into(),
    };
    // SAFETY: the user chose the folder, or the package matched the checksum of the one IBM publishes; the types
    // above are those of its headers.
    let cli = unsafe {
        #[cfg(windows)]
        let library = {
            use libloading::os::windows::Library as Dll;
            // The libraries it needs are looked for beside it.
            const ALTERED_SEARCH_PATH: u32 = 8;
            let load = |file: &Path| match dir {
                Some(_) => Dll::load_with_flags(file, ALTERED_SEARCH_PATH),
                None => Dll::new(file),
            };
            // The C runtimes that it and its encryption need come along in folders where only IBM's own programs
            // look (without them signing in fails, with SQL1042C). Once loaded they are found by name.
            for (folder, runtime) in [
                ("amd64.VC14.CRT", "vcruntime140.dll"),
                ("amd64.VC14.CRT", "vcruntime140_1.dll"),
                ("amd64.VC14.CRT", "msvcp140.dll"),
                ("amd64.VC12.CRT", "msvcr120.dll"),
                ("amd64.VC12.CRT", "msvcp120.dll"),
            ] {
                let own = file.with_file_name(folder).join(runtime);
                if let Ok(found) = Dll::new(runtime).or_else(|_| load(&own)) {
                    // For as long as the process runs, as the client.
                    std::mem::forget(found);
                }
            }
            let library = load(&file);
            library.map(Library::from)
        };
        #[cfg(not(windows))]
        let library = Library::new(&file);
        library.and_then(|l| {
            Ok(Cli {
                alloc: *l.get(b"SQLAllocHandle\0")?,
                free: *l.get(b"SQLFreeHandle\0")?,
                set_env: *l.get(b"SQLSetEnvAttr\0")?,
                set_connection: *l.get(b"SQLSetConnectAttrW\0")?,
                set_statement: *l.get(b"SQLSetStmtAttrW\0")?,
                connect: *l.get(b"SQLDriverConnectW\0")?,
                disconnect: *l.get(b"SQLDisconnect\0")?,
                prepare: *l.get(b"SQLPrepareW\0")?,
                count_params: *l.get(b"SQLNumParams\0")?,
                describe_param: *l.get(b"SQLDescribeParam\0")?,
                bind: *l.get(b"SQLBindParameter\0")?,
                execute: *l.get(b"SQLExecute\0")?,
                count_columns: *l.get(b"SQLNumResultCols\0")?,
                describe_column: *l.get(b"SQLDescribeColW\0")?,
                fetch: *l.get(b"SQLFetch\0")?,
                get_data: *l.get(b"SQLGetData\0")?,
                count_rows: *l.get(b"SQLRowCount\0")?,
                end: *l.get(b"SQLEndTran\0")?,
                diagnose: *l.get(b"SQLGetDiagRecW\0")?,
                _library: l,
            })
        })
    }
    .map_err(|e| crate::client::reason(&e))?;
    let _ = CLI.set(cli);
    Ok(None)
}

/// A length the library wrote into a zeroed 64-bit value, all of it or the low half. None is near 2 GB.
fn length(written: i64) -> i32 {
    written as i32
}

/// One of the library's objects, freed when dropped (before the one it was made from: fields drop in order).
struct Object {
    cli: &'static Cli,
    kind: i16,
    handle: Handle,
}

impl Object {
    fn new(cli: &'static Cli, kind: i16, from: Handle) -> Result<Self> {
        let mut handle = null_mut();
        // SAFETY: `from` is null or alive, `handle` takes the new one.
        let code = unsafe { (cli.alloc)(kind, from, &mut handle) };
        ensure!([SUCCESS, SUCCESS_WITH_INFO].contains(&code), "The Db2 client is out of handles");
        Ok(Self { cli, kind, handle })
    }

    /// `code`, unless it is a failure.
    fn check(&self, code: Code) -> Result<Code> {
        if [SUCCESS, SUCCESS_WITH_INFO, NO_DATA].contains(&code) {
            return Ok(code);
        }
        let (mut state, mut native, mut text, mut len) = ([0u16; 6], 0i32, [0u16; 2048], 0i16);
        // SAFETY: the buffers are as long as said.
        let found = unsafe {
            (self.cli.diagnose)(
                self.kind,
                self.handle,
                1,
                state.as_mut_ptr(),
                &mut native,
                text.as_mut_ptr(),
                text.len() as i16,
                &mut len,
            )
        };
        ensure!([SUCCESS, SUCCESS_WITH_INFO].contains(&found), "The Db2 client failed without a message ({code})");
        let len = text.iter().position(|c| *c == 0).unwrap_or(text.len());
        // SQL0952N: the statement ran out of the time it was given.
        if native == -952 {
            bail!(timed_out(TIMEOUT));
        }
        bail!(crate::ServerError::new(message(&String::from_utf16_lossy(&text[..len])), native))
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: made by `new`, freed once.
        unsafe { (self.cli.free)(self.kind, self.handle) };
    }
}

/// The server's message as it wrote it, without the parts it passed through: `[IBM][CLI Driver][DB2/LINUXX8664] …`.
fn message(text: &str) -> &str {
    let mut rest = text.trim();
    while let Some((_, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        rest = after.trim_start();
    }
    rest
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Signed in, with nothing committed until [`Connection::end`]; dropped, what it did is undone.
struct Connection {
    dbc: Object,
    _env: Object,
}

impl Connection {
    fn open(cli: &'static Cli, string: &str, wait: Duration) -> Result<Self> {
        let env = Object::new(cli, ENV, null_mut())?;
        const ODBC_VERSION: i32 = 200;
        // SAFETY: attributes that take a number, on handles that are alive; the string ends in a zero.
        unsafe {
            env.check((cli.set_env)(env.handle, ODBC_VERSION, 3, 0))?;
            let dbc = Object::new(cli, DBC, env.handle)?;
            const LOGIN_TIMEOUT: i32 = 103;
            const AUTOCOMMIT: i32 = 102;
            // Ends a connection whose server has gone silent, which the query's own limit can't.
            const RECEIVE_TIMEOUT: i32 = 2547;
            for (attribute, value) in
                [(LOGIN_TIMEOUT, wait.as_secs().max(1)), (AUTOCOMMIT, 0), (RECEIVE_TIMEOUT, wait.as_secs() + 5)]
            {
                dbc.check((cli.set_connection)(dbc.handle, attribute, value as usize, 0))?;
            }
            const ENDS_AT_ZERO: i16 = -3;
            let string = wide(string);
            let code =
                (cli.connect)(dbc.handle, null_mut(), string.as_ptr(), ENDS_AT_ZERO, null_mut(), 0, null_mut(), 0);
            dbc.check(code)?;
            Ok(Self { dbc, _env: env })
        }
    }

    fn end(&self, commit: bool) -> Result<()> {
        // SAFETY: the connection is alive. 0 commits, 1 rolls back.
        let code = unsafe { (self.dbc.cli.end)(DBC, self.dbc.handle, (!commit).into()) };
        self.dbc.check(code).map(drop)
    }

    /// Runs `sql`, reading rows until a result is full. (Told a limit, the library adds a `FETCH FIRST` of its own to
    /// the SQL, which breaks one that has it.)
    fn run(&self, sql: &str, params: Vec<Value>, op: &Operation, left: Duration) -> Result<Output> {
        let cli = self.dbc.cli;
        let stmt = Object::new(cli, STMT, self.dbc.handle)?;
        // The library reads the parameters when it executes: both outlive that.
        let texts: Vec<Option<Vec<u16>>> = params.into_iter().map(text).collect();
        let mut lengths: Vec<i64> =
            texts.iter().map(|t| t.as_ref().map_or(NULL_DATA.into(), |t| (t.len() - 1) as i64 * 2)).collect();
        let mut out = Output::of(op);
        // SAFETY: every pointer is to a live buffer of the length said, or null where that is allowed.
        unsafe {
            const QUERY_TIMEOUT: i32 = 0;
            let seconds = left.as_secs().max(1) as usize;
            stmt.check((cli.set_statement)(stmt.handle, QUERY_TIMEOUT, seconds, 0))?;
            let sql: Vec<u16> = sql.encode_utf16().collect();
            stmt.check((cli.prepare)(stmt.handle, sql.as_ptr(), sql.len() as i32))?;
            let mut wanted = 0;
            stmt.check((cli.count_params)(stmt.handle, &mut wanted))?;
            ensure!(usize::try_from(wanted) == Ok(texts.len()), "{}", t("db.parameterCount"));
            for (i, (text, length)) in texts.iter().zip(&mut lengths).enumerate() {
                let n = i as u16 + 1;
                let (mut kind, mut size, mut digits, mut nullable) = (0, 0, 0, 0);
                let code = (cli.describe_param)(stmt.handle, n, &mut kind, &mut size, &mut digits, &mut nullable);
                if ![SUCCESS, SUCCESS_WITH_INFO].contains(&code) || kind == 0 {
                    (kind, digits) = (VARCHAR, 0);
                    size = text.as_ref().map_or(1, |t| t.len() as i64 * 3);
                }
                let data = text.as_ref().map_or(null(), |t| t.as_ptr());
                let space = text.as_ref().map_or(0, |t| t.len() as i64 * 2);
                const INPUT: i16 = 1;
                let code = (cli.bind)(
                    stmt.handle,
                    n,
                    INPUT,
                    C_WCHAR,
                    kind,
                    length_of(size),
                    digits,
                    data.cast(),
                    space,
                    length,
                );
                stmt.check(code)?;
            }
            stmt.check((cli.execute)(stmt.handle))?;
            let mut columns = 0;
            stmt.check((cli.count_columns)(stmt.handle, &mut columns))?;
            if columns <= 0 {
                ensure!(op.action != Action::Query, "{}", t("db.queryNeedsRows"));
                let mut affected = 0;
                stmt.check((cli.count_rows)(stmt.handle, &mut affected))?;
                out.affected = Some(u64::try_from(length(affected)).unwrap_or(0));
                return Ok(out);
            }
            let mut kinds = Vec::new();
            for n in 1..=columns as u16 {
                let (mut name, mut len, mut kind) = ([0u16; 512], 0i16, 0i16);
                let (mut size, mut digits, mut nullable) = (0i64, 0i16, 0i16);
                let code = (cli.describe_column)(
                    stmt.handle,
                    n,
                    name.as_mut_ptr(),
                    name.len() as i16,
                    &mut len,
                    &mut kind,
                    &mut size,
                    &mut digits,
                    &mut nullable,
                );
                stmt.check(code)?;
                let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
                out.columns.push(String::from_utf16_lossy(&name[..len]));
                kinds.push(kind);
            }
            while stmt.check((cli.fetch)(stmt.handle))? != NO_DATA {
                if out.skips() {
                    continue;
                }
                let row = kinds.iter().zip(1..).map(|(kind, n)| cell(&stmt, n, *kind)).collect::<Result<Vec<_>>>()?;
                if !out.push(row) {
                    break;
                }
            }
        }
        Ok(out)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // It can't be closed in the middle of a transaction.
        let _ = self.end(false);
        // SAFETY: the connection is alive, and freed after.
        unsafe { (self.dbc.cli.disconnect)(self.dbc.handle) };
    }
}

/// A size as the library gave it, in the 64 bits it takes one in.
fn length_of(size: i64) -> i64 {
    length(size).into()
}

/// A parameter as text, which Db2 converts to the type it expects there.
fn text(value: Value) -> Option<Vec<u16>> {
    match value {
        Value::Null => None,
        Value::String(s) => Some(wide(&s)),
        Value::Bool(b) => Some(wide(if b { "1" } else { "0" })),
        v => Some(wide(&v.to_string())),
    }
}

/// Column `n` of the current row. At most what a result may hold is read, and a bit more, so a larger value marks the
/// result truncated.
fn cell(stmt: &Object, n: u16, kind: i16) -> Result<Option<String>> {
    const REAL: i16 = 7;
    const FLOAT: i16 = 6;
    const BLOB: i16 = -98;
    let get = stmt.cli.get_data;
    // As text these come as `1.50000000000000E+000`.
    if [REAL, FLOAT, C_DOUBLE].contains(&kind) {
        let (mut value, mut len) = (0f64, 0);
        // SAFETY: room for one double.
        stmt.check(unsafe { get(stmt.handle, n, C_DOUBLE, (&raw mut value).cast(), 8, &mut len) })?;
        return Ok((length(len) != NULL_DATA).then(|| {
            if kind == REAL {
                (value as f32).to_string()
            } else {
                value.to_string()
            }
        }));
    }
    let binary = [C_BINARY, -3, -4, BLOB].contains(&kind);
    let mut data: Vec<u16> = Vec::new();
    let mut bytes: Vec<u8> = Vec::new();
    let mut buffer = [0u16; 8192];
    let space = std::mem::size_of_val(&buffer);
    while data.len() + bytes.len() <= MAX_BYTES {
        let mut len = 0;
        let form = if binary { C_BINARY } else { C_WCHAR };
        // SAFETY: the buffer has `space` bytes.
        let code =
            stmt.check(unsafe { get(stmt.handle, n, form, buffer.as_mut_ptr().cast(), space as i64, &mut len) })?;
        let len = length(len);
        if len == NULL_DATA {
            return Ok(None);
        }
        if code == NO_DATA {
            break;
        }
        // More than fits: the buffer is full, with a zero at the end of text.
        let there = usize::try_from(len).unwrap_or(usize::MAX);
        if binary {
            bytes.extend(buffer.iter().flat_map(|w| w.to_ne_bytes()).take(there.min(space)));
        } else {
            data.extend(&buffer[..(there / 2).min(buffer.len() - 1)]);
        }
        if code == SUCCESS {
            break;
        }
    }
    Ok(Some(if binary { hex(&bytes) } else { String::from_utf16_lossy(&data) }))
}

/// A local address that leads to `host` over TLS, checked as the other drivers do: against the system's certificates.
/// IBM's client would need a store of its own set up. It takes one connection.
fn over_tls(host: &str, port: u16, via: Option<SocketAddr>, deadline: Instant) -> Result<SocketAddr> {
    let host = host.to_owned();
    let (tx, ready) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime,
            Err(e) => return drop(tx.send(Err(e.into()))),
        };
        runtime.block_on(async {
            let open = async {
                let tcp = match via {
                    Some(tunnel) => tokio::net::TcpStream::connect(tunnel).await?,
                    None => crate::dial::dial(&host, port).await?,
                };
                let tls = tokio_native_tls::TlsConnector::from(native_tls::TlsConnector::new()?);
                let server = tls.connect(&host, tcp).await?;
                let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
                anyhow::Ok((server, listener.local_addr()?, listener))
            };
            let (mut server, listener) = match tokio::time::timeout_at(deadline.into(), open).await {
                Ok(Ok((server, address, listener))) => {
                    let _ = tx.send(Ok(address));
                    (server, listener)
                }
                Ok(Err(e)) => return drop(tx.send(Err(e))),
                Err(e) => return drop(tx.send(Err(e.into()))),
            };
            if let Ok(Ok((mut client, _))) = tokio::time::timeout(TIMEOUT, listener.accept()).await {
                drop(listener);
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            }
        });
    });
    ready.recv().context("TLS")?
}

/// The values go in as they are, so nothing in them may start another setting.
fn connection_string(s: &Server, host: &str, port: u16, password: &str) -> Result<String> {
    let plain = |v: &str| !v.is_empty() && !v.contains([';', '{', '}', '=', '"', '\'', '\0']);
    ensure!(plain(host) && plain(s.database.trim()), "{}", t("db.invalidAddress"));
    ensure!(plain(s.user.trim()), "{}", t("db.invalidAddress"));
    // Nothing quotes a `;` in it: braces and quotes count as part of the password.
    ensure!(!password.contains([';', '\0']), "{}", t("db.db2.semicolon"));
    Ok(format!(
        "DATABASE={};HOSTNAME={host};PORT={port};PROTOCOL=TCPIP;UID={};PWD={password};",
        s.database.trim(),
        s.user.trim()
    ))
}

/// Who has the last word on a statement: the thread running it, once it commits, or the one that waited in vain.
#[derive(Default)]
struct Turn(AtomicBool);

impl Turn {
    /// True for the first to ask.
    fn take(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }
}

pub(super) fn run(
    s: &Server,
    via: Option<SocketAddr>,
    password: &str,
    op: &Operation,
    until: Instant,
) -> Result<Output> {
    ensure!(!s.database.trim().is_empty(), "{}", duolo_core::t("db.missingDetails"));
    if let Err(e) = crate::client::DB2.load() {
        bail!(crate::Refusal(e));
    }
    let deadline = deadline(until);
    trace::step("connect");
    let address = if s.tls { Some(over_tls(s.host.trim(), s.port, via, deadline)?) } else { via };
    let (host, port) = address.map_or_else(|| (s.host.trim().to_owned(), s.port), |a| (a.ip().to_string(), a.port()));
    let string = connection_string(s, &host, port, password)?;
    // The library's own limit ends a query, not a procedure that waits: that one is left behind on a thread of its
    // own, where it is undone once the server answers.
    trace::step("request");
    let turn = Arc::new(Turn::default());
    let (tx, done) = mpsc::channel();
    let (op, theirs) = (op.clone(), turn.clone());
    std::thread::spawn(move || drop(tx.send(work(&string, &op, deadline, &theirs))));
    let late = || anyhow::anyhow!(timed_out(TIMEOUT));
    // A second more, for the message of a query the library ended.
    match done.recv_timeout(deadline.saturating_duration_since(Instant::now()) + Duration::from_secs(1)) {
        Ok(result) => result,
        Err(_) if turn.take() => Err(late()),
        // It is just being committed.
        Err(_) => done.recv().unwrap_or_else(|_| Err(late())),
    }
}

fn work(string: &str, op: &Operation, deadline: Instant, turn: &Turn) -> Result<Output> {
    let cli = CLI.get().context("The Db2 client isn't loaded")?;
    let connection = Connection::open(cli, string, left(deadline)?)?;
    let (sql, params) = statement(
        op,
        TABLES,
        COLUMNS,
        Some(op.schema.as_deref().unwrap_or("")),
        r#"LOCATE(LOWER(CAST(? AS VARCHAR(1024))), LOWER("name")) > 0"#,
        Paging::OffsetFetch,
    );
    let left = deadline.saturating_duration_since(Instant::now());
    if op.action == Action::Execute {
        let sql = sql.trim_end();
        // Db2 takes no `;` after a statement; a routine's body ends in `END`, without one.
        let out = connection.run(sql.strip_suffix(';').unwrap_or(sql), params, op, left)?;
        // Else it was given up on, and dropping the connection undoes it.
        if turn.take() {
            connection.end(true)?;
        }
        return Ok(out);
    }
    // Db2 has no read-only transaction. Only one query gets through, and it is rolled back: that undoes everything
    // in Db2, the definitions of tables too.
    let Some(query) = one_query(&sql) else { bail!("{}", t("db.queryNeedsRows")) };
    connection.run(query, params, op, left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Target;

    #[test]
    fn a_connection_string_takes_no_settings_from_its_values() {
        let server = |database: &str, user: &str| {
            let target =
                serde_json::json!({"kind":"db2","host":"h","port":50000,"database":database,"user":user,"tls":false});
            match serde_json::from_value(target).unwrap() {
                Target::Server(s) => s,
                Target::File { .. } => unreachable!(),
            }
        };
        let good = server("SHOP", "app");
        assert_eq!(
            connection_string(&good, "h", 50000, "a{b=c").unwrap(),
            "DATABASE=SHOP;HOSTNAME=h;PORT=50000;PROTOCOL=TCPIP;UID=app;PWD=a{b=c;"
        );
        assert!(connection_string(&good, "h", 1, "a;SERVICENAME=x").is_err());
        assert!(connection_string(&good, "h;UID=x", 1, "a").is_err());
        assert!(connection_string(&server("SHOP;UID=x", "app"), "h", 1, "a").is_err());
        assert!(connection_string(&server("SHOP", "app;x"), "h", 1, "a").is_err());
    }

    #[test]
    fn messages_lose_the_parts_they_passed_through() {
        assert_eq!(message("[IBM][CLI Driver][DB2/LINUXX8664] SQL0204N  \"A.B\" is"), "SQL0204N  \"A.B\" is");
        assert_eq!(message("plain"), "plain");
    }
}
