//! Databases that speak MySQL's protocol but prepare few statements or none, as StarRocks and Doris do: the statement
//! goes as text, with the parameters written into it. They have no read-only transactions either, so a query is looked
//! through first; so is one for TiDB.
use std::net::SocketAddr;
use std::time::Instant;

use anyhow::{ensure, Result};
use duolo_core::t;
use futures_util::TryStreamExt;
use serde_json::Value;
use sqlx_core::{column::Column, executor::Executor, row::Row, type_info::TypeInfo, value::ValueRef, Either};
use sqlx_mysql::{MySqlConnection, MySqlRow};
use tokio::time::{timeout, timeout_at};

use super::{deadline, guard, hex, mysql, statement, timed_out, trace, Output, Paging, TIMEOUT};
use crate::model::{Action, Operation, Server};

/// The unique key of their tables is what the primary key is elsewhere: a row with the same one replaces the other.
const COLUMNS: &str = "SELECT column_name AS name, column_type AS type, is_nullable AS nullable,
    column_key IN ('PRI', 'UNI') AS pk FROM information_schema.columns
    WHERE table_name=? AND table_schema=? ORDER BY ordinal_position";

/// Part of a statement, as the server sees it.
#[derive(Debug, PartialEq)]
enum Token<'a> {
    Word(&'a str),
    /// A `?` outside strings and comments, and where it is.
    Parameter(usize),
    Symbol(char),
}

/// The words and symbols of `sql`, without what is in strings and comments. `None` when servers don't agree on what
/// is in one. `escapes`: whether a `\` in a string escapes what follows.
fn tokens(sql: &str, escapes: bool) -> Option<Vec<Token<'_>>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(c) = sql[at..].chars().next() {
        let rest = &sql[at..];
        if let Some(after) = rest.strip_prefix("/*") {
            let inside = &after[..after.find("*/")?];
            // `/*! … */` runs, and so does TiDB's `/*T! … */`; some nest comments; a hint may hold strings.
            let runs = ["!", "T!", "M!"].iter().any(|start| inside.starts_with(start));
            if runs || inside.contains("/*") || (inside.starts_with('+') && inside.contains(['\'', '"', '`'])) {
                return None;
            }
            at += inside.len() + 4;
        } else if c == '#' || rest.starts_with("--") {
            // `--1` is a comment to some, and a number with two signs to others.
            if c == '-' && rest[2..].chars().next().is_some_and(|c| !c.is_whitespace()) {
                return None;
            }
            at += guard::line_comment(rest)?;
        } else if matches!(c, '\'' | '"' | '`') {
            let mut chars = rest[1..].char_indices();
            // A doubled quote ends one string and starts the next at once, which comes to the same.
            at += loop {
                match chars.next()? {
                    // Under `ANSI_QUOTES` this is a name, which ends here: a `\` is nothing special in one.
                    (_, '\\') if escapes && c == '"' => {
                        if chars.next()?.1 == '"' {
                            return None;
                        }
                    }
                    (_, '\\') if escapes && c != '`' => drop(chars.next()),
                    (i, inner) if inner == c => break i + 2,
                    _ => {}
                }
            };
        } else if c.is_ascii_digit() {
            at += guard::number(rest);
        } else if c.is_alphabetic() || c == '_' {
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
            found.push(Token::Word(&rest[..end]));
            at += end;
        } else {
            match c {
                '?' => found.push(Token::Parameter(at)),
                c if c.is_whitespace() => {}
                c => found.push(Token::Symbol(c)),
            }
            at += c.len_utf8();
        }
    }
    Some(found)
}

/// Whether `sql` is one statement that only reads.
pub(super) fn reads(sql: &str, escapes: bool) -> bool {
    let Some(mut tokens) = tokens(sql, escapes) else { return false };
    while tokens.last() == Some(&Token::Symbol(';')) {
        tokens.pop();
    }
    if tokens.contains(&Token::Symbol(';')) {
        return false;
    }
    let words: Vec<String> = tokens
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let Token::Word(word) = t else { return None };
            let word = word.to_uppercase();
            // Functions as well as statements: `REPLACE(name, 'a', 'b')`, `INSERT(name, 1, 2, 'x')`.
            let called =
                matches!(word.as_str(), "INSERT" | "REPLACE") && tokens.get(i + 1) == Some(&Token::Symbol('('));
            (!called).then_some(word)
        })
        .collect();
    let has = |any: &[&str]| words.iter().any(|w| any.contains(&w.as_str()));
    match words.first().map(String::as_str) {
        // `SELECT … INTO OUTFILE` writes a file on the server.
        Some("SELECT" | "TABLE" | "VALUES") => !has(&["INTO"]),
        // What follows the named queries may be a change.
        Some("WITH") => !has(&["INTO", "INSERT", "UPDATE", "DELETE", "REPLACE", "MERGE"]),
        // `EXPLAIN ANALYZE` runs what it explains.
        Some("EXPLAIN" | "DESCRIBE" | "DESC") => !has(&["ANALYZE"]),
        Some("SHOW") => true,
        _ => false,
    }
}

/// Whether a `\` escapes in this session's strings (`NO_BACKSLASH_ESCAPES`).
pub(super) async fn escapes(conn: &mut MySqlConnection) -> Result<bool> {
    // `'\\'` is a whole string either way: of one character, or of two.
    let row = conn.fetch_one(r"SELECT LENGTH('\\')").await?;
    Ok(row.try_get_unchecked::<String, _>(0)? == "1")
}

/// A value as the server reads it in SQL.
fn literal(value: &Value, escapes: bool) -> String {
    let quoted = |s: &str| {
        let s = s.replace('\'', "''");
        format!("'{}'", if escapes { s.replace('\\', r"\\") } else { s })
    };
    match value {
        Value::Null => "NULL".into(),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
        Value::String(s) => quoted(s),
        v => quoted(&v.to_string()),
    }
}

/// `sql` with each `?` replaced by its value. Refused, with the reason's key: more than one statement or one servers read
/// in different ways, and another number of values.
fn fill(sql: &str, params: &[Value], escapes: bool) -> Result<String, &'static str> {
    const UNCLEAR: &str = "db.unclearSql";
    let tokens = tokens(sql, escapes).ok_or(UNCLEAR)?;
    let end = tokens.iter().rposition(|t| *t != Token::Symbol(';')).map_or(0, |i| i + 1);
    let places: Vec<usize> =
        tokens.iter().filter_map(|t| if let Token::Parameter(at) = t { Some(*at) } else { None }).collect();
    if tokens[..end].contains(&Token::Symbol(';')) {
        return Err(UNCLEAR);
    }
    if places.len() != params.len() {
        return Err("db.parameterCount");
    }
    let mut out = String::new();
    let mut from = 0;
    for (at, value) in places.into_iter().zip(params) {
        out += &sql[from..at];
        // Apart from what is around it: `-?` with -1 would start a comment.
        out += &format!(" {} ", literal(value, escapes));
        from = at + 1;
    }
    Ok(out + &sql[from..])
}

/// The value as the server wrote it.
fn cell(row: &MySqlRow, i: usize) -> Result<Option<String>> {
    if row.try_get_raw(i)?.is_null() {
        return Ok(None);
    }
    let bytes = row.try_get_unchecked::<&[u8], _>(i)?;
    let binary = matches!(row.column(i).type_info().name(), "BINARY" | "VARBINARY");
    Ok(Some(match std::str::from_utf8(bytes) {
        Ok(text) if !binary => text.to_owned(),
        _ => hex(bytes),
    }))
}

async fn execute(conn: &mut MySqlConnection, s: &Server, op: &Operation, seconds: u64) -> Result<Output> {
    trace::step("set limits");
    // The server ends what takes longer by itself: there is no transaction to undo it with.
    conn.execute(format!("SET query_timeout = {seconds}").as_str()).await?;
    // For changes, where that has a limit of its own.
    let _ = conn.execute(format!("SET insert_timeout = {seconds}").as_str()).await;
    let escapes = escapes(conn).await?;
    let (sql, params) = statement(
        op,
        mysql::TABLES,
        COLUMNS,
        Some(op.schema.as_deref().unwrap_or(&s.database)),
        "locate(lower(?), lower(name)) > 0",
        Paging::Limit,
    );
    let sql = fill(&sql, &params, escapes).map_err(|why| anyhow::anyhow!(t(why)))?;
    ensure!(op.action == Action::Execute || reads(&sql, escapes), "{}", t("db.queryNeedsRows"));
    let mut out = Output::of(op);
    trace::step("run");
    let mut stream = conn.fetch_many(sql.as_str());
    while let Some(item) = stream.try_next().await? {
        match item {
            Either::Right(row) if !out.truncated => {
                if out.columns.is_empty() {
                    out.columns = row.columns().iter().map(|c| c.name().to_owned()).collect();
                }
                if out.skips() {
                    continue;
                }
                if !out.push((0..row.len()).map(|i| cell(&row, i)).collect::<Result<_>>()?)
                    && op.action != Action::Execute
                {
                    return Ok(out);
                }
            }
            Either::Left(result) if op.action == Action::Execute => out.affected = Some(result.rows_affected()),
            _ => {}
        }
    }
    drop(stream);
    if out.columns.is_empty() && op.action != Action::Execute {
        // Without rows the names of the columns are only in the description of the statement, where there is one.
        if let Ok(Ok(described)) = timeout(std::time::Duration::from_secs(2), conn.describe(&sql)).await {
            out.columns = described.columns().iter().map(|c| c.name().to_owned()).collect();
        }
    }
    Ok(out)
}

/// Whether a server's error is about the limit set above. StarRocks and Doris have no error number of their own
/// for it: "Query exceeded time limit of 15 seconds", "query timeout".
fn ran_out(e: &anyhow::Error) -> bool {
    let Some(sqlx_core::Error::Database(e)) = e.downcast_ref::<sqlx_core::Error>() else { return false };
    let text = e.message().to_lowercase();
    text.contains("timeout") || text.contains("time limit")
}

pub(super) fn run(
    s: &Server,
    via: Option<SocketAddr>,
    password: &str,
    op: &Operation,
    until: Instant,
) -> Result<Output> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let result = runtime.block_on(async {
        let (mut conn, _) = mysql::connect(s, via, password, until).await?;
        let deadline = deadline(until);
        let seconds = deadline.saturating_duration_since(Instant::now()).as_secs().max(1);
        let late = || anyhow::anyhow!(timed_out(TIMEOUT));
        let begun = Instant::now();
        // A moment more than the server has, for its own message.
        let work = execute(&mut conn, s, op, seconds);
        let result =
            timeout_at((deadline + std::time::Duration::from_secs(2)).into(), work).await.map_err(|_| late())?;
        // Its words alone don't tell: they quote the statement, which may have a column named `timeout`.
        let spent = begun.elapsed().as_secs() + 1 >= seconds;
        result.map_err(|e| if spent && ran_out(&e) { late() } else { e })
    });
    runtime.shutdown_background();
    result
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn statements_that_only_read() {
        for sql in [
            "SELECT 'go into', `into` FROM t -- into\n",
            "# note\r\nWITH a AS (SELECT 1) SELECT * FROM a",
            "(SELECT 1);",
            "SHOW TABLES",
            "EXPLAIN SELECT 1",
            r"SELECT 'it\'s into', 'a''into; b'",
            r#"SELECT "a\\", "b\n into", 1e5, 0x1f, t1into FROM t"#,
        ] {
            assert!(reads(sql, true), "{sql}");
        }
        for sql in [
            "",
            "DELETE FROM t",
            "SELECT 1; DROP TABLE t",
            "SELECT 1 INTO OUTFILE '/tmp/x'",
            "SELECT 1 /*!50000 INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*T! INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /* /* */ ' */ INTO OUTFILE '/tmp/x'",
            "SELECT /*+ SET_VAR(a='*/ x') */ 1 INTO OUTFILE '/tmp/x'",
            "SELECT 5--1 INTO OUTFILE '/tmp/x'",
            "SELECT 1e5INTO OUTFILE '/tmp/x'",
            "SELECT 1.5e-3INTO OUTFILE '/tmp/x'",
            "SELECT 0x1e5INTO OUTFILE '/tmp/x'",
            "SELECT 1INTO OUTFILE '/tmp/x'",
            r#"SELECT 1 AS "a\" INTO OUTFILE '/tmp/x' -- ""#,
            "WITH a AS (SELECT 1) -- \r DELETE FROM t USING a",
            "SELECT 'open",
            "EXPLAIN ANALYZE DELETE FROM t",
            "WITH a AS (SELECT 1) DELETE FROM t USING a",
            "SET @a = 1",
        ] {
            assert!(!reads(sql, true), "{sql}");
        }
        let escaped = r"SELECT '\' INTO OUTFILE '/tmp/x'";
        assert!(!reads(escaped, false));
    }

    #[test]
    fn parameters_go_in_as_values() {
        let sql = "SELECT '?', `a?`, ? /* ? */ FROM t WHERE a=? AND b=-? -- ?";
        let params = [json!(r"it's \' OR 1=1"), json!(null), json!(-1)];
        assert_eq!(
            fill(sql, &params, true).unwrap(),
            r"SELECT '?', `a?`,  'it''s \\'' OR 1=1'  /* ? */ FROM t WHERE a= NULL  AND b=- -1  -- ?"
        );
        assert!(fill(sql, &params, false).unwrap().contains(r"'it''s \'' OR 1=1'"));
        assert_eq!(fill(sql, &params[..2], true), Err("db.parameterCount"));
        for unclear in ["DELETE FROM t; DELETE FROM u", "SELECT 5--1", "DELETE /*! x */ FROM t"] {
            assert_eq!(fill(unclear, &[], true), Err("db.unclearSql"), "{unclear}");
        }
        assert!(reads("WITH a AS (SELECT 1) SELECT REPLACE(b, 'x', 'y'), INSERT(b, 1, 1, 'z') FROM a", true));
        assert!(!reads("WITH a AS (SELECT 1) INSERT INTO t SELECT * FROM a", true));
        assert_eq!(fill("DELETE FROM t;", &[], true).unwrap(), "DELETE FROM t;");
    }
}
