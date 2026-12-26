//! What reads are held to on databases whose own read-only mode isn't enough. [`one_query`]: one query, and nothing after
//! it, in standard SQL as Dameng and Db2 write it; the MySQL family and SQL Server have rules of their own.
//! [`reaches_out`]: no functions that act outside the transaction, for PostgreSQL.

/// How long the comment `text` starts with is, its line's end included. `None` with a carriage return alone in it, which
/// ends it for some servers and not for others.
pub(super) fn line_comment(text: &str) -> Option<usize> {
    let line = text.split_inclusive('\n').next().unwrap_or_default();
    let comment = line.strip_suffix("\r\n").unwrap_or(line);
    (!comment.contains('\r')).then_some(line.len())
}

/// How long the number `text` starts with is. A word may follow it with nothing in between: `1e5INTO` is a number and
/// `INTO` to a server.
pub(super) fn number(text: &str) -> usize {
    let digits = |text: &str, radix: u32| text.find(|c: char| !c.is_digit(radix)).unwrap_or(text.len());
    let lower = text.as_bytes().get(..2).map(<[u8]>::to_ascii_lowercase);
    match lower.as_deref() {
        Some(b"0x") => return 2 + digits(&text[2..], 16),
        Some(b"0b") => return 2 + digits(&text[2..], 2),
        _ => {}
    }
    let mut len = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    if len > 0 && text[len..].starts_with(['e', 'E']) {
        len += 1;
        let signed = usize::from(text[len..].starts_with(['+', '-']));
        let exponent = digits(&text[len + signed..], 10);
        if exponent > 0 {
            len += signed + exponent;
        }
    }
    len
}

/// `sql` when it is a single `SELECT` or `WITH`, without the `;` people end SQL with. Where the servers might read
/// a text another way than this does (comments in comments, other ways of quoting), it doesn't count as one.
pub(super) fn one_query(sql: &str) -> Option<&str> {
    let mut words: Vec<String> = Vec::new();
    // Where the statement ended: only blanks and comments may follow.
    let mut end = None;
    let mut i = 0;
    while let Some(c) = sql[i..].chars().next() {
        let rest = &sql[i..];
        if rest.starts_with("--") {
            i += line_comment(rest)?;
            continue;
        }
        // Its end is looked for after its opening: `/*/` doesn't close itself.
        if let Some(inside) = rest.strip_prefix("/*") {
            let len = inside.find("*/")?;
            if inside[..len].contains("/*") {
                return None;
            }
            i += len + 4;
            continue;
        }
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        if end.is_some() {
            return None;
        }
        if c == ';' {
            end = Some(i);
            i += 1;
        } else if c == '\'' || c == '"' {
            // A doubled quote only starts the next string at once, which comes to the same.
            let len = rest[1..].find(c)?;
            if rest[1..=len].ends_with('\\') {
                return None;
            }
            i += len + 2;
        } else if c.is_ascii_digit() {
            i += number(rest);
            // `1d` and `1f` are numbers as well; what follows may be a word either way.
            let suffix = sql[i..].strip_prefix(['d', 'D', 'f', 'F']).unwrap_or_default();
            let len = suffix.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(suffix.len());
            words.push(suffix[..len].to_uppercase());
        } else if c.is_alphanumeric() || matches!(c, '_' | '$' | '#') {
            let len = rest.find(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '$' | '#')).unwrap_or(rest.len());
            let word = rest[..len].to_uppercase();
            // `q'[…]'` ends where its bracket does.
            if matches!(word.as_str(), "Q" | "NQ") && rest[len..].starts_with('\'') {
                return None;
            }
            i += len;
            // Functions too, on Db2 and Dameng: `TRUNCATE(n, 2)`, `INSERT(text, 1, 2, 'x')`. No change is written so.
            if !(matches!(word.as_str(), "TRUNCATE" | "INSERT") && sql[i..].trim_start().starts_with('(')) {
                words.push(word);
            }
        } else {
            i += c.len_utf8();
        }
    }
    let begins = match words.first().map(String::as_str) {
        Some("SELECT") => true,
        // Code can come before the query of a `WITH`.
        Some("WITH") => !matches!(words.get(1).map(String::as_str), Some("FUNCTION" | "PROCEDURE")),
        _ => false,
    };
    // `SELECT … INTO` makes a table; `SELECT … FROM FINAL TABLE (DELETE …)` changes one.
    let changes =
        words.iter().any(|w| ["INTO", "INSERT", "UPDATE", "DELETE", "MERGE", "TRUNCATE"].contains(&w.as_str()));
    (begins && !changes).then(|| sql[..end.unwrap_or(sql.len())].trim())
}

/// PostgreSQL functions that do something a read-only transaction lets through: read and write files on the server, end
/// other sessions, reload its settings, change this session's, or run SQL elsewhere or from a text put together at run
/// time. `*`: and whatever begins like it. KingbaseES has its own names for the `pg_` ones, with `sys_`.
const REACH_OUT: &[&str] = &[
    "dblink*",
    "http",
    "http_*",
    "lo_*",
    "lowrite",
    "pg_advisory_lock*",
    "pg_backup_*",
    "pg_cancel_backend",
    "pg_copy_*",
    "pg_create_*",
    "pg_drop_*",
    "pg_file_*",
    "pg_log_*",
    "pg_logical_*",
    "pg_ls_*",
    "pg_notify",
    "pg_promote",
    "pg_read_*",
    "pg_reload_conf",
    "pg_replication_*",
    "pg_rotate_logfile*",
    "pg_start_backup",
    "pg_stat_file",
    "pg_stat_reset*",
    "pg_stat_statements_reset",
    "pg_stop_backup",
    "pg_switch_*",
    "pg_terminate_backend",
    "pg_try_advisory_lock*",
    "pg_wal_replay_*",
    "pg_xlog_replay_*",
    "cursor_to_xml*",
    "query_export_to_s3",
    "query_to_xml*",
    "set_config",
    "table_import_from_s3",
    "ts_rewrite",
    "ts_stat",
];

/// The first such function `sql` calls. It looks in strings and comments too: what is in a string may be run, and
/// telling strings apart as the server does is where a check like this goes wrong. It can't know every function (a
/// database may have its own): what surely holds is an account that may only read.
pub(super) fn reaches_out(sql: &str) -> Option<String> {
    let sql = sql.to_lowercase();
    // Names written in escapes.
    if sql.contains("u&\"") {
        return Some("U&\"…\"".into());
    }
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    let mut at = 0;
    while let Some(start) = sql[at..].find(part).map(|i| at + i) {
        let end = sql[start..].find(|c| !part(c)).map_or(sql.len(), |i| start + i);
        at = end;
        let rest = sql[end..].trim_start_matches('"').trim_start();
        // A comment may stand between the name and what it is called with.
        if !["(", "/*", "--"].iter().any(|next| rest.starts_with(next)) {
            continue;
        }
        let word = &sql[start..end];
        let name = word.strip_prefix("sys_").map_or_else(|| word.to_owned(), |rest| format!("pg_{rest}"));
        let listed = |known: &&str| known.strip_suffix('*').map_or(name == **known, |begin| name.starts_with(begin));
        if REACH_OUT.iter().any(listed) {
            return Some(word.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{one_query, reaches_out};

    #[test]
    fn finds_functions_a_read_only_transaction_lets_through() {
        for (sql, name) in [
            ("SELECT pg_read_file('/etc/passwd')", "pg_read_file"),
            ("select PG_CATALOG.Pg_Reload_Conf ()", "pg_reload_conf"),
            ("SELECT \"dblink_exec\" ('x', 'DROP TABLE t')", "dblink_exec"),
            ("SELECT * FROM dblink('x', 'SELECT 1') AS t(a int)", "dblink"),
            ("SELECT pg_terminate_backend/* */(1)", "pg_terminate_backend"),
            ("SELECT pg_switch_wal--\n()", "pg_switch_wal"),
            ("SELECT crosstab('SELECT pg_read_file(''x'')')", "pg_read_file"),
            ("SELECT query_to_xml('x', true, true, '')", "query_to_xml"),
            ("SELECT U&\"pg_read_\\0066ile\"('x')", "U&\"…\""),
            ("SELECT sys_terminate_backend(1)", "sys_terminate_backend"),
            ("SELECT set_config('role', 'none', true)", "set_config"),
        ] {
            assert_eq!(reaches_out(sql).as_deref(), Some(name), "{sql}");
        }
        for sql in [
            "SELECT pid, pg_blocking_pids(pid) FROM pg_stat_activity",
            "SELECT pg_get_viewdef('v'::regclass), pg_size_pretty(pg_table_size('t'))",
            "SELECT proname FROM pg_proc WHERE proname = 'pg_read_file'",
            "SELECT http, set_config FROM t WHERE lo_id IN (1, 2)",
            "SELECT my_pg_read_file(1), 数据(2)",
        ] {
            assert_eq!(reaches_out(sql), None, "{sql}");
        }
    }

    #[test]
    fn takes_one_query_and_drops_its_end() {
        assert_eq!(one_query(" SELECT 1 FROM t ; -- done\n"), Some("SELECT 1 FROM t"));
        assert_eq!(one_query("-- a\r\nSELECT 1 FROM t"), Some("-- a\r\nSELECT 1 FROM t"));
        for sql in [
            "select ';' as \"a;b\" from t",
            "/* a; b */ SELECT 'it''s' FROM t -- ; DROP TABLE t",
            "(SELECT 1 FROM t) UNION (SELECT 2 FROM t)",
            "WITH a AS (SELECT 1 x FROM t) SELECT * FROM a",
            "SELECT updated_at, \"delete\" FROM t",
            "SELECT 1e5, 0x1F, 2.5d, t1into, x_2into FROM t2",
            "SELECT TRUNCATE(n, 2), insert (name, 1, 2, 'x') FROM t",
        ] {
            assert_eq!(one_query(sql), Some(sql), "{sql}");
        }
    }

    #[test]
    fn refuses_what_does_more_or_reads_two_ways() {
        for sql in [
            "",
            "DELETE FROM t",
            "BEGIN NULL; END;",
            "SELECT 1; DELETE FROM t",
            "SELECT 1 FROM t -- \r; DELETE FROM t",
            "SELECT 1;;",
            "SELECT * INTO x FROM t",
            "SELECT 1INTO x FROM t",
            "SELECT 1e5INTO x FROM t",
            "SELECT 1.5E-3INTO x FROM t",
            "SELECT 0x1fINTO x FROM t",
            "SELECT 1dINTO x FROM t",
            "SELECT * FROM FINAL TABLE (DELETE FROM t)",
            "SELECT * FROM FINAL TABLE (INSERT INTO t VALUES (1))",
            "WITH FUNCTION f RETURN INT AS BEGIN RETURN 1; END; SELECT f() FROM t",
            "SELECT 1 /* a /* b */ ; DELETE FROM t --*/",
            "SELECT 1 /*/ -- */ ; COMMIT; DELETE FROM t",
            "SELECT 1 /*/",
            "SELECT q'[']' ; DELETE FROM t --'",
            r"SELECT '\' ; DELETE FROM t --'",
            "SELECT 'open",
            "SELECT 1 /* open",
        ] {
            assert_eq!(one_query(sql), None, "{sql}");
        }
    }
}
