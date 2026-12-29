//! Microsoft SQL Server and Azure SQL, over TDS. Parameters are `@P1`, `@P2`, sent apart from the SQL.
use std::net::SocketAddr;

use crate::model::{Action, Operation, Server};
use anyhow::{bail, ensure, Result};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, SubsecRound, TimeDelta};
use duolo_core::t;
use futures_util::TryStreamExt;
use serde_json::Value;
use tiberius::{
    AuthMethod, Client, ColumnData, ColumnType, Config, EncryptionLevel, Query, QueryItem, QueryStream, Row,
};
use tokio::net::TcpStream;
use tokio::time::timeout_at;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use super::{deadline, hex, statement, timed_out, trace, Output, Paging, MAX_BYTES, TIMEOUT};

const TABLES: &str =
    "SELECT s.name AS [schema], o.name AS name, CASE o.type WHEN 'V' THEN 'VIEW' ELSE 'TABLE' END AS type
    FROM sys.objects o JOIN sys.schemas s ON s.schema_id = o.schema_id
    WHERE o.type IN ('U', 'V') AND o.is_ms_shipped = 0";
// Without a schema the account's default one. `max_length` counts bytes, two for each character of an N type.
const COLUMNS: &str = "SELECT c.name AS name,
      TYPE_NAME(c.user_type_id) + CASE
        WHEN y.name IN ('nvarchar', 'nchar', 'varchar', 'char', 'varbinary', 'binary') AND c.user_type_id = c.system_type_id
          THEN '(' + CASE WHEN c.max_length = -1 THEN 'max'
            ELSE CAST(c.max_length / CASE WHEN y.name LIKE 'n%' THEN 2 ELSE 1 END AS varchar(10)) END + ')'
        WHEN y.name IN ('decimal', 'numeric') AND c.user_type_id = c.system_type_id
          THEN '(' + CAST(c.precision AS varchar(10)) + ',' + CAST(c.scale AS varchar(10)) + ')'
        ELSE '' END AS type,
      CASE c.is_nullable WHEN 1 THEN 'YES' ELSE 'NO' END AS nullable,
      CASE WHEN EXISTS (SELECT 1 FROM sys.indexes i
                        JOIN sys.index_columns k ON k.object_id = i.object_id AND k.index_id = i.index_id
                        WHERE i.is_primary_key = 1 AND i.object_id = c.object_id AND k.column_id = c.column_id)
        THEN 1 ELSE 0 END AS pk
    FROM sys.columns c
    JOIN sys.objects o ON o.object_id = c.object_id
    JOIN sys.types y ON y.user_type_id = c.system_type_id
    WHERE o.name = @P1 AND o.schema_id = SCHEMA_ID(ISNULL(NULLIF(@P2, ''), SCHEMA_NAME()))
    ORDER BY c.column_id";

/// The parts of a statement that tell what it does: words in upper case and punctuation, without comments, strings
/// and quoted names.
#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Mark(char),
}

fn tokens(sql: &str) -> Vec<Token> {
    let chars: Vec<char> = sql.chars().collect();
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '-' && at(i + 1) == '-' {
            // A carriage return alone ends it too; no other character does.
            while i < chars.len() && !matches!(chars[i], '\n' | '\r') {
                i += 1;
            }
        } else if c == '/' && at(i + 1) == '*' {
            // Block comments nest in T-SQL.
            let mut depth = 1;
            i += 2;
            while i < chars.len() && depth > 0 {
                match (chars[i], at(i + 1)) {
                    ('/', '*') => (depth, i) = (depth + 1, i + 2),
                    ('*', '/') => (depth, i) = (depth - 1, i + 2),
                    _ => i += 1,
                }
            }
        } else if let Some(close) = match c {
            '\'' | '"' => Some(c),
            '[' => Some(']'),
            _ => None,
        } {
            i += 1;
            while i < chars.len() && (chars[i] != close || at(i + 1) == close) {
                i += if chars[i] == close { 2 } else { 1 };
            }
            i += 1;
        } else if c.is_ascii_digit() {
            // A word may follow a number with nothing between them: `SELECT 1COMMIT` is two statements.
            if c == '0' && matches!(at(i + 1), 'x' | 'X') {
                i += 2;
                while at(i).is_ascii_hexdigit() {
                    i += 1;
                }
                continue;
            }
            while at(i).is_ascii_digit() || at(i) == '.' {
                i += 1;
            }
            if matches!(at(i), 'e' | 'E') {
                i += 1;
                if matches!(at(i), '+' | '-') {
                    i += 1;
                }
                while at(i).is_ascii_digit() {
                    i += 1;
                }
            }
        } else if c.is_alphabetic() || matches!(c, '_' | '@' | '#') {
            let start = i;
            while at(i).is_alphanumeric() || matches!(at(i), '_' | '@' | '#' | '$') {
                i += 1;
            }
            out.push(Token::Word(chars[start..i].iter().collect::<String>().to_uppercase()));
        } else {
            if !c.is_whitespace() {
                out.push(Token::Mark(c));
            }
            i += 1;
        }
    }
    out
}

/// Reserved words that begin, or belong to, something other than one query. Being reserved they are never a bare
/// name, so a query has no other use for them; `MERGE` and `OPENROWSET` are looked at apart.
const NOT_IN_A_READ: &[&str] = &[
    "ALTER",
    "BACKUP",
    "BEGIN",
    "CHECKPOINT",
    "COMMIT",
    "CREATE",
    "DBCC",
    "DEALLOCATE",
    "DECLARE",
    "DELETE",
    "DENY",
    "DROP",
    "DUMP",
    "EXEC",
    "EXECUTE",
    "GOTO",
    "GRANT",
    "IF",
    "INSERT",
    "INTO",
    "KILL",
    "LOAD",
    "OPENQUERY",
    "PRINT",
    "RAISERROR",
    "RECONFIGURE",
    "RESTORE",
    "RETURN",
    "REVERT",
    "REVOKE",
    "ROLLBACK",
    "SAVE",
    "SET",
    "SHUTDOWN",
    "TRAN",
    "TRANSACTION",
    "TRUNCATE",
    "UPDATE",
    "UPDATETEXT",
    "WAITFOR",
    "WHILE",
    "WRITETEXT",
];

/// Whether it is one query. A batch holds several statements with nothing between them, one of which could end the
/// transaction that holds a read back.
fn readable(tokens: &[Token]) -> bool {
    let semicolon = Token::Mark(';');
    let mut rest = tokens;
    // `;WITH …` is a habit; the closing one is anyone's.
    while let Some(after) = rest.strip_prefix(std::slice::from_ref(&semicolon)) {
        rest = after;
    }
    while let Some(before) = rest.strip_suffix(std::slice::from_ref(&semicolon)) {
        rest = before;
    }
    let first = rest.iter().find(|t| **t != Token::Mark('('));
    let word = |i: usize| match rest.get(i) {
        Some(Token::Word(w)) => w.as_str(),
        _ => "",
    };
    matches!(first, Some(Token::Word(w)) if w == "SELECT" || w == "WITH")
        && !rest.contains(&semicolon)
        && (0..rest.len()).all(|i| match word(i) {
            // As a join or union hint only.
            "MERGE" => matches!(word(i + 1), "JOIN" | "UNION"),
            // Reading a file, not a statement sent to another server.
            "OPENROWSET" => word(i + 2) == "BULK",
            // Moves a sequence on, which no rollback takes back.
            "NEXT" => word(i + 1) != "VALUE",
            w => !NOT_IN_A_READ.contains(&w),
        })
}

/// The highest `@P…` the statement names.
fn parameters(tokens: &[Token]) -> usize {
    let number = |t: &Token| match t {
        Token::Word(w) => w.strip_prefix("@P").and_then(|n| n.parse().ok()),
        Token::Mark(_) => None,
    };
    tokens.iter().filter_map(number).max().unwrap_or(0)
}

/// The type a parameter is declared with, as the driver sends it.
fn declared(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "bit",
        Value::Number(n) if n.is_i64() => "bigint",
        Value::Number(n) if !n.is_u64() => "float",
        _ => "nvarchar(max)",
    }
}

fn bind(q: &mut Query<'_>, v: Value) {
    match v {
        Value::Null => q.bind(None::<String>),
        Value::Bool(b) => q.bind(b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => q.bind(i),
            // Past i64 the text keeps every digit; the server converts it to the column's type.
            None if n.is_u64() => q.bind(n.to_string()),
            None => q.bind(n.as_f64()),
        },
        Value::String(s) => q.bind(s),
        v => q.bind(v.to_string()),
    }
}

/// Every digit, trailing zeros included.
fn decimal(value: i128, scale: usize) -> String {
    let digits = format!("{:0width$}", value.unsigned_abs(), width = scale + 1);
    let (whole, part) = digits.split_at(digits.len() - scale);
    let sign = if value < 0 { "-" } else { "" };
    if part.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{part}")
    }
}

fn cells(row: &Row) -> Result<Vec<Option<String>>> {
    let cell = |(i, (column, data)): (usize, (&tiberius::Column, &ColumnData<'static>))| {
        macro_rules! display {
            ($t:ty) => {
                row.try_get::<$t, _>(i)?.map(|v| v.to_string())
            };
        }
        Ok(match data {
            ColumnData::U8(v) => v.map(|v| v.to_string()),
            ColumnData::I16(v) => v.map(|v| v.to_string()),
            ColumnData::I32(v) => v.map(|v| v.to_string()),
            ColumnData::I64(v) => v.map(|v| v.to_string()),
            ColumnData::F32(v) => v.map(|v| v.to_string()),
            // The driver hands money over as a float, exact to its four decimals up to 900 billion.
            ColumnData::F64(v) if matches!(column.column_type(), ColumnType::Money | ColumnType::Money4) => {
                v.map(|v| format!("{v:.4}"))
            }
            ColumnData::F64(v) => v.map(|v| v.to_string()),
            // As it is written in T-SQL, which has no `true`.
            ColumnData::Bit(v) => v.map(|v| u8::from(v).to_string()),
            ColumnData::String(v) => v.as_ref().map(|v| v.to_string()),
            ColumnData::Guid(v) => v.map(|v| v.to_string()),
            ColumnData::Binary(v) => v.as_ref().map(|v| hex(v)),
            ColumnData::Numeric(v) => v.map(|v| decimal(v.value(), v.scale().into())),
            ColumnData::Xml(v) => v.as_ref().map(|v| v.to_string()),
            // Counted in 1/300 s and shown rounded to the millisecond: .003, .007, .010.
            ColumnData::DateTime(_) => row
                .try_get::<NaiveDateTime, _>(i)?
                .map(|v| (v + TimeDelta::microseconds(500)).trunc_subsecs(3).to_string()),
            ColumnData::SmallDateTime(_) | ColumnData::DateTime2(_) => display!(NaiveDateTime),
            ColumnData::Time(_) => display!(NaiveTime),
            ColumnData::Date(_) => display!(NaiveDate),
            ColumnData::DateTimeOffset(_) => display!(DateTime<FixedOffset>),
        })
    };
    row.cells().enumerate().map(cell).collect()
}

type Conn = Client<Compat<TcpStream>>;

/// Runs a batch to its end, keeping the first result (a procedure may return several). Without `all` it stops at
/// the first row a result has no room for.
async fn collect(mut stream: QueryStream<'_>, all: bool, out: &mut Output) -> Result<()> {
    while let Some(item) = stream.try_next().await? {
        match item {
            QueryItem::Metadata(meta) if meta.result_index() == 0 => {
                out.columns = meta.columns().iter().map(|c| c.name().to_owned()).collect();
            }
            QueryItem::Row(row) if row.result_index() == 0 && !out.truncated => {
                if out.skips() {
                    continue;
                }
                let more = out.push(cells(&row)?);
                if !more && !all {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// SQL Server has no read-only transaction. But in one that an error has doomed it refuses every write and the
/// commit (error 3930), and goes on answering queries: so a read runs in the handler of an error raised for that,
/// and is rolled back. Only a rollback in the statement itself could get out, which `readable` doesn't let through.
async fn read(conn: &mut Conn, sql: String, params: Vec<Value>, mut out: Output) -> Result<Output> {
    let names: Vec<String> = params.iter().enumerate().map(|(i, v)| format!("@P{} {}", i + 1, declared(v))).collect();
    let values: String = (0..params.len()).map(|i| format!(", @P{}", i + 2)).collect();
    let declaration = if names.is_empty() { String::new() } else { format!(", N'{}'", names.join(", ")) };
    // Values are cut a little past what a result holds (counted in bytes, two for each character of an N type).
    let mut q = Query::new(format!(
        "SET NOCOUNT ON; SET XACT_ABORT ON; SET LOCK_TIMEOUT 10000; SET TEXTSIZE {};
         BEGIN TRANSACTION;
         BEGIN TRY THROW 50000, N'read only', 1; END TRY
         BEGIN CATCH
           EXEC sys.sp_executesql @P1{declaration}{values};
           IF @@TRANCOUNT > 0 ROLLBACK;
         END CATCH",
        2 * (MAX_BYTES + 1)
    ));
    q.bind(sql);
    params.into_iter().for_each(|v| bind(&mut q, v));
    // Stopped early, the connection is dropped, and with it the transaction.
    collect(q.query(conn).await?, false, &mut out).await?;
    ensure!(!out.columns.is_empty(), "{}", t("db.queryNeedsRows"));
    Ok(out)
}

/// Committed only when all of it worked: a connection dropped before that is rolled back by the server.
async fn write(conn: &mut Conn, sql: String, params: Vec<Value>) -> Result<Output> {
    conn.simple_query("SET XACT_ABORT ON; SET LOCK_TIMEOUT 10000; BEGIN TRANSACTION").await?.into_results().await?;
    let mut out = Output::default();
    if params.is_empty() {
        // As a batch of its own, which `CREATE PROCEDURE` and `CREATE VIEW` have to be.
        collect(conn.simple_query(sql).await?, true, &mut out).await?;
    } else {
        let mut q = Query::new(sql);
        params.into_iter().for_each(|v| bind(&mut q, v));
        collect(q.query(conn).await?, true, &mut out).await?;
    }
    // The statement may have ended the transaction itself.
    let done = "DECLARE @n bigint = ROWCOUNT_BIG(); IF @@TRANCOUNT > 0 COMMIT; SELECT @n";
    let affected = conn.simple_query(done).await?.into_row().await?;
    out.affected = affected.and_then(|r| r.get::<i64, _>(0)).and_then(|n| u64::try_from(n).ok());
    Ok(out)
}

async fn connect(s: &Server, via: Option<SocketAddr>, password: &str) -> Result<Conn> {
    let mut config = Config::new();
    config.host(s.host.trim());
    config.port(s.port);
    config.database(s.database.trim());
    config.application_name("Duolo");
    config.authentication(AuthMethod::sql_server(&s.user, password));
    if s.tls {
        config.encryption(EncryptionLevel::Required);
    } else {
        // The sign-in is still encrypted, as in Microsoft's own clients: every server has a certificate for it, if
        // only one it made itself.
        config.encryption(EncryptionLevel::Off);
        config.trust_cert();
    }
    let mut address = via.map_or_else(|| (s.host.trim().to_owned(), s.port), |a| (a.ip().to_string(), a.port()));
    for _ in 0..3 {
        let tcp = crate::dial::dial(&address.0, address.1).await?;
        tcp.set_nodelay(true)?;
        match Client::connect(config.clone(), tcp.compat_write()).await {
            // Azure SQL may send the client on to the machine that has the database.
            Err(tiberius::error::Error::Routing { host, port }) if via.is_none() => {
                config.host(&host);
                config.port(port);
                address = (host, port);
            }
            Err(tiberius::error::Error::Tls(detail)) if s.tls => {
                bail!(crate::Refusal(duolo_core::tf("db.tlsUnverified", &[("detail", &detail)])))
            }
            result => return Ok(result?),
        }
    }
    bail!("Redirected too many times")
}

pub(super) fn run(
    s: &Server,
    via: Option<SocketAddr>,
    password: &str,
    op: &Operation,
    until: std::time::Instant,
) -> Result<Output> {
    let (sql, params) = statement(
        op,
        TABLES,
        COLUMNS,
        Some(op.schema.as_deref().unwrap_or("")),
        "charindex(lower(@P1), lower(name)) > 0",
        Paging::OffsetFetch,
    );
    let found = tokens(&sql);
    ensure!(op.action == Action::Execute || readable(&found), "{}", t("db.queryNeedsRows"));
    ensure!(parameters(&found) == params.len(), "{}", t("db.parameterCount"));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let work = async {
        trace::step("connect and sign in");
        let mut conn = connect(s, via, password).await?;
        trace::step("run");
        if op.action == Action::Execute {
            write(&mut conn, sql, params).await
        } else {
            read(&mut conn, sql, params, Output::of(op)).await
        }
    };
    let result = runtime.block_on(async { timeout_at(deadline(until).into(), work).await });
    // Looking up a name can't be stopped, and isn't waited for.
    runtime.shutdown_background();
    let Ok(result) = result else { bail!(timed_out(TIMEOUT)) };
    result.map_err(|e| match e.downcast::<tiberius::error::Error>() {
        // The server's message as it wrote it, with its number to look it up by.
        Ok(tiberius::error::Error::Server(e)) => {
            crate::ServerError::new(format!("{} ({})", e.message(), e.code()), e.code()).into()
        }
        Ok(e) => e.into(),
        Err(e) => e,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_plain_query_is_a_read() {
        for sql in [
            "SELECT 1",
            "-- note\n/* a /* b */ c */ select * from [delete] where \"update\" = 'x; DROP TABLE t';",
            ";WITH a AS (SELECT 1 x) SELECT * FROM a",
            "(SELECT 1) UNION (SELECT 2)",
            "SELECT * FROM a INNER MERGE JOIN b ON a.x = b.x OPTION (MERGE JOIN)",
            "SELECT * FROM t ORDER BY x OFFSET 1 ROWS FETCH NEXT 5 ROWS ONLY",
            "SELECT * FROM OPENROWSET(BULK 'f.csv', SINGLE_CLOB) x",
            "SELECT a]]b, [x]]COMMIT] FROM t",
        ] {
            assert!(readable(&tokens(sql)), "{sql}");
        }
        for sql in [
            "",
            "DELETE FROM t",
            "SELECT 1; SELECT 2",
            "SELECT 1 DELETE FROM t",
            "SELECT 1COMMIT",
            "SELECT 1 --\r ROLLBACK; DELETE FROM t",
            "SELECT 1e5ROLLBACK",
            "SELECT 0xCOMMIT DROP TABLE t",
            "SELECT 'a''b' COMMIT",
            "SELECT 1 /* /* */ */ ROLLBACK",
            "SELECT * INTO u FROM t",
            "WITH a AS (SELECT 1 x) DELETE FROM a",
            "SELECT 1 MERGE t USING s ON 1=1 WHEN MATCHED THEN DELETE;",
            "SELECT * FROM OPENQUERY(other, 'DELETE FROM t')",
            "SELECT * FROM OPENROWSET('MSOLEDBSQL', 'x', 'DELETE FROM t')",
            "SELECT NEXT VALUE FOR s",
            "EXEC p",
        ] {
            assert!(!readable(&tokens(sql)), "{sql}");
        }
    }

    #[test]
    fn parameters_are_counted_outside_strings() {
        assert_eq!(parameters(&tokens("SELECT @P1, @p3, '@P9', @page -- @P7")), 3);
        assert_eq!(parameters(&tokens("SELECT 1")), 0);
    }

    #[test]
    fn decimals_keep_every_digit() {
        assert_eq!(decimal(-5, 2), "-0.05");
        assert_eq!(decimal(1_234_500, 4), "123.4500");
        assert_eq!(decimal(42, 0), "42");
    }
}
