//! Oracle Database, through Oracle's own client library (Instant Client), which `client` finds or installs.
//! Parameters are bound by position (`:1`, `:2`) and sent apart from the SQL.
use std::io::Read;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::model::{Action, Operation, Server};
use anyhow::{bail, ensure, Result};
use duolo_core::t;
use oracle::sql_type::{Blob, Clob, OracleType, ToSql};
use oracle::{Connection, Connector, SqlValue};
use serde_json::Value as Json;

use super::{deadline, hex, left, statement, timed_out, trace, Output, Paging, MAX_BYTES, MAX_ROWS, TIMEOUT};

// Every schema not maintained by Oracle itself, as PostgreSQL lists every schema but its catalogs. Aliases are
// quoted so the columns come back lower case, as from the other drivers.
const TABLES: &str = r#"SELECT owner AS "schema", table_name AS "name", 'TABLE' AS "type" FROM all_tables
      WHERE owner IN (SELECT username FROM all_users WHERE oracle_maintained = 'N') AND (dropped IS NULL OR dropped = 'NO')
    UNION ALL
    SELECT owner, view_name, 'VIEW' FROM all_views
      WHERE owner IN (SELECT username FROM all_users WHERE oracle_maintained = 'N')"#;
// Before 12c `all_users` has no `oracle_maintained` column, so Oracle's own accounts are named directly.
const TABLES_BEFORE_12C: &str = r#"SELECT owner AS "schema", table_name AS "name", 'TABLE' AS "type" FROM all_tables
      WHERE owner NOT IN ('ANONYMOUS', 'APEX_030200', 'APEX_040000', 'APEX_040200', 'APEX_PUBLIC_USER', 'APPQOSSYS', 'AUDSYS', 'CTXSYS', 'DBSFWUSER', 'DBSNMP', 'DIP', 'DVSYS', 'DVF', 'EXFSYS', 'FLOWS_FILES', 'GSMADMIN_INTERNAL', 'GSMCATUSER', 'GSMROOTUSER', 'GSMUSER', 'LBACSYS', 'MDDATA', 'MDSYS', 'MGMT_VIEW', 'OJVMSYS', 'OLAPSYS', 'ORACLE_OCM', 'ORDDATA', 'ORDPLUGINS', 'ORDSYS', 'OUTLN', 'OWBSYS', 'OWBSYS_AUDIT', 'REMOTE_SCHEDULER_AGENT', 'SI_INFORMTN_SCHEMA', 'SPATIAL_CSW_ADMIN_USR', 'SPATIAL_WFS_ADMIN_USR', 'SYS', 'SYS$UMF', 'SYSBACKUP', 'SYSDG', 'SYSKM', 'SYSRAC', 'SYSTEM', 'TSMSYS', 'WMSYS', 'XDB', 'XS$NULL') AND (dropped IS NULL OR dropped = 'NO')
    UNION ALL
    SELECT owner, view_name, 'VIEW' FROM all_views
      WHERE owner NOT IN ('ANONYMOUS', 'APEX_030200', 'APEX_040000', 'APEX_040200', 'APEX_PUBLIC_USER', 'APPQOSSYS', 'AUDSYS', 'CTXSYS', 'DBSFWUSER', 'DBSNMP', 'DIP', 'DVSYS', 'DVF', 'EXFSYS', 'FLOWS_FILES', 'GSMADMIN_INTERNAL', 'GSMCATUSER', 'GSMROOTUSER', 'GSMUSER', 'LBACSYS', 'MDDATA', 'MDSYS', 'MGMT_VIEW', 'OJVMSYS', 'OLAPSYS', 'ORACLE_OCM', 'ORDDATA', 'ORDPLUGINS', 'ORDSYS', 'OUTLN', 'OWBSYS', 'OWBSYS_AUDIT', 'REMOTE_SCHEDULER_AGENT', 'SI_INFORMTN_SCHEMA', 'SPATIAL_CSW_ADMIN_USR', 'SPATIAL_WFS_ADMIN_USR', 'SYS', 'SYS$UMF', 'SYSBACKUP', 'SYSDG', 'SYSKM', 'SYSRAC', 'SYSTEM', 'TSMSYS', 'WMSYS', 'XDB', 'XS$NULL')"#;
// Without a schema the session's own: an empty string binds as NULL in Oracle, which NVL replaces.
const COLUMNS: &str = r#"SELECT c.column_name AS "name",
      c.data_type || CASE
        WHEN c.data_type IN ('VARCHAR2', 'NVARCHAR2', 'CHAR', 'NCHAR') THEN '(' || c.char_length || ')'
        WHEN c.data_type = 'RAW' THEN '(' || c.data_length || ')'
        WHEN c.data_type = 'NUMBER' AND c.data_precision IS NOT NULL
          THEN '(' || c.data_precision || ',' || c.data_scale || ')'
      END AS "type",
      CASE c.nullable WHEN 'Y' THEN 'YES' ELSE 'NO' END AS "nullable",
      CASE WHEN EXISTS (SELECT 1 FROM all_constraints k
                        JOIN all_cons_columns kc ON kc.owner = k.owner AND kc.constraint_name = k.constraint_name
                        WHERE k.constraint_type = 'P' AND k.owner = c.owner AND k.table_name = c.table_name
                          AND kc.column_name = c.column_name) THEN 1 ELSE 0 END AS "pk"
    FROM all_tab_columns c
    WHERE c.table_name = :1 AND c.owner = NVL(:2, SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA'))
    ORDER BY c.column_id"#;

/// The statement without the comments and blanks before it, and without the `;` people end SQL with (Oracle
/// refuses it outside PL/SQL, whose `END;` keeps it).
fn trim(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    loop {
        if let Some(line) = rest.strip_prefix("--") {
            rest = line.split_once('\n').map_or("", |(_, r)| r).trim_start();
        } else if let Some(block) = rest.strip_prefix("/*") {
            rest = block.split_once("*/").map_or("", |(_, r)| r).trim_start();
        } else {
            break;
        }
    }
    let rest = rest.trim_end();
    if first_word(rest) == "BEGIN" || first_word(rest) == "DECLARE" {
        return rest.strip_suffix('/').map_or(rest, str::trim_end);
    }
    rest.strip_suffix(';').map_or(rest, str::trim_end)
}

fn first_word(sql: &str) -> String {
    sql.trim_start_matches('(')
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase()
}

/// A read is one query. Oracle commits before and after any DDL, which a read-only transaction can't hold back, and
/// a PL/SQL block can run an autonomous transaction; so only `SELECT` and `WITH` (without PL/SQL in it) qualify.
fn readable(sql: &str) -> bool {
    match first_word(sql).as_str() {
        "SELECT" => true,
        "WITH" => {
            let next = sql.trim_start_matches('(')[4..].trim_start();
            !["FUNCTION", "PROCEDURE"].contains(&first_word(next).as_str())
        }
        _ => false,
    }
}

fn bind(v: Json) -> Box<dyn ToSql> {
    match v {
        Json::Null => Box::new(None::<String>),
        Json::Bool(b) => Box::new(i64::from(b)),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Box::new(i),
            // Past i64 the text keeps every digit; Oracle converts it to the column's NUMBER.
            None if n.is_u64() => Box::new(n.to_string()),
            None => Box::new(n.as_f64().unwrap_or_default()),
        },
        Json::String(s) => Box::new(s),
        v => Box::new(v.to_string()),
    }
}

/// At most what a result may hold of a LOB, plus a byte so a larger one marks the result truncated.
fn read_lob(mut lob: impl Read) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    lob.by_ref().take(MAX_BYTES as u64 + 1).read_to_end(&mut data)?;
    Ok(data)
}

fn cell(value: &SqlValue) -> Result<Option<String>> {
    if value.is_null()? {
        return Ok(None);
    }
    Ok(Some(match value.oracle_type()? {
        OracleType::CLOB | OracleType::NCLOB => String::from_utf8_lossy(&read_lob(value.get::<Clob>()?)?).into_owned(),
        OracleType::BLOB => hex(&read_lob(value.get::<Blob>()?)?),
        OracleType::Raw(_) | OracleType::LongRaw => hex(&value.get::<Vec<u8>>()?),
        // NUMBER as Oracle wrote it, every digit kept; dates, timestamps (with their offset), ROWIDs and the rest
        // as they display.
        _ => value.to_string(),
    }))
}

fn rows(result: oracle::ResultSet<oracle::Row>, out: &mut Output) -> Result<()> {
    for row in result {
        let row = row?;
        if out.skips() {
            continue;
        }
        let cells = row.sql_values().iter().map(cell).collect::<Result<Vec<_>>>()?;
        // One row past the limit was fetched only to say the result was cut short.
        if !out.push(cells) {
            break;
        }
    }
    Ok(())
}

/// Oracle has no statement timeout of its own: each round trip gets what is left until the deadline, and the
/// server rolls back whatever a session cut short hadn't committed.
fn limit(conn: &Connection, deadline: Instant) -> Result<()> {
    conn.set_call_timeout(Some(left(deadline)?))?;
    Ok(())
}

fn execute(conn: &Connection, op: &Operation, deadline: Instant) -> Result<Output> {
    // `oracle_maintained` in `all_users` exists only since 12c; earlier releases use the named list of Oracle's
    // own accounts. Reading the version takes no round trip: the client keeps it from the sign-in.
    let (version, _) = conn.server_version()?;
    let tables = if version.major() >= 12 { TABLES } else { TABLES_BEFORE_12C };
    let (sql, params) = statement(
        op,
        tables,
        COLUMNS,
        Some(op.schema.as_deref().unwrap_or("")),
        r#"instr(lower("name"), lower(:1)) > 0"#,
        Paging::Rownum,
    );
    let sql = trim(&sql);
    let params: Vec<_> = params.into_iter().map(bind).collect();
    let params: Vec<&dyn ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let prepare = || {
        conn.statement(sql)
            .prefetch_rows(MAX_ROWS as u32 + 2)
            .fetch_array_size(MAX_ROWS as u32 + 1)
            .lob_locator()
            .build()
    };
    let mut out = Output::of(op);
    let columns = |info: &[oracle::ColumnInfo]| info.iter().map(|c| c.name().to_owned()).collect();
    if op.action == Action::Execute {
        limit(conn, deadline)?;
        let mut stmt = prepare()?;
        if stmt.is_query() {
            let result = stmt.query(&params)?;
            out.columns = columns(result.column_info());
            rows(result, &mut out)?;
        } else {
            stmt.execute(&params)?;
            out.affected = Some(stmt.row_count()?);
        }
        // Not once Duolo has told that it failed.
        limit(conn, deadline)?;
        conn.commit()?;
        return Ok(out);
    }
    ensure!(readable(sql), "{}", t("db.queryNeedsRows"));
    let mut retried = false;
    loop {
        limit(conn, deadline)?;
        // Has to open the transaction, before the query: Oracle then refuses every change and `SELECT … FOR UPDATE`.
        conn.execute("SET TRANSACTION READ ONLY", &[])?;
        let mut stmt = prepare()?;
        match stmt.query(&params) {
            // ORA-01466: a read-only transaction can't read a table created or altered in the last seconds (the
            // server tracks the time of a change only that closely). Once more, a moment later.
            Err(e) if !retried && e.db_error().is_some_and(|d| d.code() == 1466) => {
                retried = true;
                conn.rollback()?;
                std::thread::sleep(Duration::from_secs(3));
            }
            result => {
                let result = result?;
                out.columns = columns(result.column_info());
                rows(result, &mut out)?;
                break;
            }
        }
    }
    conn.rollback()?;
    Ok(out)
}

/// The server's message as it wrote it, from its `ORA-` code on, without the driver's "OCI Error:" before it.
fn message(e: anyhow::Error) -> anyhow::Error {
    match e.downcast::<oracle::Error>() {
        Ok(e) => match e.db_error() {
            Some(db) => crate::ServerError::new(db.message(), db.code()).into(),
            None => e.into(),
        },
        Err(e) => e,
    }
}

/// A connect descriptor rather than an Easy Connect string: every client since 12c reads it, and it carries the
/// connect timeout. The values go in as they are, so nothing in them may close or open a clause.
fn descriptor(host: &str, port: u16, service: &str, tls: bool, wait: Duration) -> Result<String> {
    let plain = |s: &str| !s.contains(['(', ')', '=', '"', '\'', '\\']) && !s.chars().any(char::is_whitespace);
    ensure!(plain(host) && plain(service), "{}", t("db.invalidAddress"));
    let protocol = if tls { "TCPS" } else { "TCP" };
    Ok(format!(
        "(DESCRIPTION=(CONNECT_TIMEOUT={})(ADDRESS=(PROTOCOL={protocol})(HOST={host})(PORT={port}))(CONNECT_DATA=(SERVICE_NAME={service})))",
        wait.as_secs().max(1)
    ))
}

pub(super) fn run(
    s: &Server,
    via: Option<SocketAddr>,
    password: &str,
    op: &Operation,
    until: Instant,
) -> Result<Output> {
    ensure!(!s.database.trim().is_empty(), "{}", duolo_core::t("db.missingDetails"));
    if let Err(e) = crate::client::ORACLE.load() {
        bail!(crate::Refusal(e));
    }
    let deadline = deadline(until);
    let (host, port) = via.map_or_else(|| (s.host.trim().to_owned(), s.port), |a| (a.ip().to_string(), a.port()));
    trace::step("connect and sign in");
    let conn = Connector::new(&s.user, password, descriptor(&host, port, s.database.trim(), s.tls, left(deadline)?)?)
        .driver_name("Duolo")
        .connect()
        .map_err(|e| message(e.into()))?;
    trace::step("run");
    let result = execute(&conn, op, deadline);
    let _ = conn.close();
    result.map_err(|e| match e.downcast_ref::<oracle::Error>() {
        // DPI-1067 / ORA-03156: the call ran out of the time it was given.
        Some(err) if matches!(err.dpi_code(), Some(1067)) || err.db_error().is_some_and(|d| d.code() == 3156) => {
            anyhow::anyhow!(timed_out(TIMEOUT))
        }
        _ => message(e),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_comments_and_the_closing_semicolon() {
        assert_eq!(trim("  -- note\n/* x */ SELECT 1 FROM dual ;  "), "SELECT 1 FROM dual");
        assert_eq!(trim("BEGIN NULL; END;"), "BEGIN NULL; END;");
        assert_eq!(trim("BEGIN NULL; END;\n/"), "BEGIN NULL; END;");
    }

    #[test]
    fn only_plain_queries_are_reads() {
        for sql in [
            "SELECT 1 FROM dual",
            "select * from t",
            "(SELECT 1 FROM dual)",
            "WITH a AS (SELECT 1 x FROM dual) SELECT * FROM a",
        ] {
            assert!(readable(sql), "{sql}");
        }
        for sql in [
            "DELETE FROM t",
            "CREATE TABLE t (n NUMBER)",
            "BEGIN NULL; END;",
            "CALL p()",
            "WITH FUNCTION f RETURN NUMBER IS BEGIN RETURN 1; END; SELECT f FROM dual",
            "SELECTED",
        ] {
            assert!(!readable(sql), "{sql}");
        }
    }

    #[test]
    fn a_descriptor_takes_no_clauses_from_its_values() {
        assert!(descriptor("db.example.com", 1521, "ORCLPDB1", false, TIMEOUT)
            .unwrap()
            .contains("(SERVICE_NAME=ORCLPDB1)"));
        assert!(descriptor("db", 2484, "x", true, TIMEOUT).unwrap().contains("(PROTOCOL=TCPS)(HOST=db)(PORT=2484)"));
        assert!(descriptor("db)(HOST=evil", 1521, "x", false, TIMEOUT).is_err());
        assert!(descriptor("db", 1521, "x)(SID=y", false, TIMEOUT).is_err());
    }
}
