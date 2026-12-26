//! OpenCode local token usage from SQLite (`opencode*.db`, honoring WAL mode and Orca's 3-tier
//! schema fallback: `session_message` -> `message` -> `session_v2`/`session` aggregates),
//! using an incremental `time_updated`/`time_created` watermark so WAL writes only query new/updated rows,
//! plus legacy `storage/message/<session>/<msg>.json` files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use duolo_core::tokens::Tokens;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use super::{Entry, Format, Usage, UsageState, WholeFileUsage};

#[derive(Debug)]
pub(super) struct OpenCode;

impl Format for OpenCode {
    fn watches(&self) -> bool {
        false
    }

    fn has_entries(&self) -> bool {
        false
    }

    fn locate(&self, _data: &Path, _worktree: &Path, _since: SystemTime) -> Vec<PathBuf> {
        Vec::new()
    }

    fn session_id(&self, _path: &Path) -> Option<String> {
        None
    }

    fn parse(&self, _line: &Value) -> Vec<Entry> {
        Vec::new()
    }

    fn usage_roots(&self, data: &Path) -> Vec<PathBuf> {
        let mut roots = vec![data.join("opencode")];
        if let Some(raw) = duolo_core::process::var_os("OPENCODE_DB").and_then(|v| v.into_string().ok()) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && trimmed != ":memory:" {
                let p = PathBuf::from(trimmed);
                let full = if p.is_absolute() { p } else { data.join("opencode").join(p) };
                if let Some(parent) = full.parent() {
                    roots.push(parent.to_path_buf());
                }
            }
        }
        roots
    }

    fn has_whole_file_usage(&self) -> bool {
        true
    }

    /// Match `opencode*.db` directly in the data dir, or legacy `storage/message/<session>/<msg>.json`.
    fn usage_file(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
        if name.starts_with("opencode") && name.ends_with(".db") {
            return true;
        }
        if path.extension().is_some_and(|e| e == "json") {
            let grand = path.parent().and_then(Path::parent).and_then(|p| p.file_name());
            return grand.is_some_and(|n| n == "message");
        }
        false
    }

    /// Canonical `opencode.db` claims sessions before sibling backups `opencode-*.db` and legacy JSON files.
    fn usage_file_priority(&self, path: &Path) -> u8 {
        match path.file_name().and_then(|n| n.to_str()) {
            Some("opencode.db") => 0,
            Some(n) if n.ends_with(".db") => 1,
            _ => 2,
        }
    }

    /// The session's folder is in the database, not in the legacy files beside it (their folder is named by its id).
    fn usage_folder(&self, _path: &Path) -> Option<PathBuf> {
        None
    }

    fn own_usage_keys(
        &self,
        path: &Path,
        since: u64,
        own: &dyn Fn(&str, &Path) -> bool,
    ) -> Option<anyhow::Result<Vec<String>>> {
        if path.extension().is_none_or(|e| e != "db") {
            return None;
        }
        // Deleted since its records were read: whose they were can't be known any more.
        if !path.exists() {
            return Some(Ok(Vec::new()));
        }
        Some(own_keys(path, since, own).map_err(Into::into))
    }

    fn read_usage_file(
        &self,
        path: &Path,
        modified_secs: u64,
        cutoff_secs: u64,
        now_secs: u64,
        state: &mut UsageState,
    ) -> Option<WholeFileUsage> {
        if path.extension().is_some_and(|e| e == "db") {
            return Some(read_sqlite_usage(path, cutoff_secs, now_secs, state));
        }
        if path.extension().is_some_and(|e| e == "json") {
            return Some(WholeFileUsage {
                records: read_legacy_message_json(path, modified_secs).into_iter().collect(),
                incremental: false,
            });
        }
        None
    }
}

/// The keys [`read_sqlite_usage`] gives the replies since `since` of the sessions `own` picks, and of the ones they
/// started (subagents).
fn own_keys(path: &Path, since: u64, own: &dyn Fn(&str, &Path) -> bool) -> rusqlite::Result<Vec<String>> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(Duration::from_millis(500))?;
    // One snapshot for all of it, and an error now when it is locked: the looks at the tables below take that for a
    // table that isn't there.
    conn.execute_batch("BEGIN")?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
    let mut sessions: Vec<(String, Option<String>, String)> = Vec::new();
    for table in ["session_v2", "session"] {
        if !column_exists(&conn, table, "id") {
            continue;
        }
        let column = |name: &str| if column_exists(&conn, table, name) { name.to_string() } else { "NULL".to_string() };
        let sql = format!("SELECT id, {}, COALESCE({}, '') FROM {table}", column("parent_id"), column("directory"));
        let mut rows = conn.prepare(&sql)?;
        let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        for row in rows {
            sessions.push(row?);
        }
    }
    let mut mine: HashSet<String> =
        sessions.iter().filter(|(id, _, dir)| own(id, Path::new(dir))).map(|(id, ..)| id.clone()).collect();
    loop {
        let started = |parent: &Option<String>| parent.as_ref().is_some_and(|p| mine.contains(p));
        let more: Vec<String> = sessions
            .iter()
            .filter(|(id, parent, _)| !mine.contains(id) && started(parent))
            .map(|(id, ..)| id.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        mine.extend(more);
    }
    let mut keys: Vec<String> = mine.iter().map(|id| format!("session:{id}")).collect();
    for table in ["session_message", "message"] {
        if !table_exists(&conn, table) {
            continue;
        }
        let time_filter = TIME_PREDICATE.replace("{alias}", "m");
        let mut rows = conn.prepare(&format!("SELECT m.id, m.session_id FROM {table} m WHERE {time_filter}"))?;
        let rows = rows.query_map([since.saturating_mul(1000) as i64, since as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, session) = row?;
            if mine.contains(&session) {
                keys.push(format!("{session}:{id}"));
            }
        }
    }
    Ok(keys)
}

/// Lookback overlap subtracted from the time watermark on incremental SQLite scans so concurrent
/// commits, streaming updates, and minor clock skew cannot be missed between polls.
const WATERMARK_OVERLAP_MS: u64 = 5 * 60 * 1000;
/// Maximum forward clock tolerance when advancing the time watermark so a bogus future timestamp cannot starve later rows.
const FUTURE_SKEW_MS: u64 = 5_000;

fn read_sqlite_usage(path: &Path, cutoff_secs: u64, now_secs: u64, state: &mut UsageState) -> WholeFileUsage {
    let Ok(conn) =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
    else {
        return WholeFileUsage::default();
    };
    let _ = conn.busy_timeout(Duration::from_millis(500));
    // Hold one consistent WAL snapshot across metadata probes, watermark checks, and the row query.
    let _ = conn.execute_batch("BEGIN");

    let session_tables: Vec<&str> = ["session_v2", "session"]
        .into_iter()
        .filter(|t| table_exists(&conn, t) && column_exists(&conn, t, "id"))
        .collect();
    if session_tables.is_empty() {
        return WholeFileUsage::default();
    }

    let session_source = build_session_source(&conn, &session_tables);
    let tier = pick_tier(&conn, &session_tables);
    let Some(tier) = tier else {
        return WholeFileUsage::default();
    };

    // Only reuse watermarks when reading the same schema tier and the DB has not rolled back or been replaced.
    let same_tier = state.session.as_deref() == Some(tier);
    let prev_watermark = if same_tier { state.total } else { None };
    let prev_rowid = if same_tier { state.rowid } else { None };
    let db_max_ms = max_row_timestamp_ms(&conn, tier, &session_source);
    let table_has_rowid = matches!(tier, "session_message" | "message") && has_rowid(&conn, tier);
    let db_max_rowid = if table_has_rowid { max_table_rowid(&conn, tier) } else { None };

    let time_ok = match (prev_watermark, db_max_ms) {
        (Some(prev), Some(db_max)) => db_max >= prev,
        (Some(_), None) => true,
        _ => false,
    };
    let rowid_ok = match (prev_rowid, db_max_rowid) {
        (Some(prev), Some(db_max)) => db_max >= prev,
        (Some(_), None) => !table_has_rowid,
        _ => true,
    };
    let incremental = time_ok && rowid_ok;

    let cutoff_ms = cutoff_secs.saturating_mul(1000);
    let max_valid_ms = (now_secs > 0).then(|| now_secs.saturating_mul(1000).saturating_add(FUTURE_SKEW_MS));
    let min_ms = if incremental {
        cutoff_ms.max(prev_watermark.unwrap_or(0).saturating_sub(WATERMARK_OVERLAP_MS))
    } else {
        cutoff_ms
    };
    let min_secs = min_ms / 1000;
    let min_rowid = if incremental && table_has_rowid { prev_rowid } else { None };

    let (records, seen_max_ms) = match tier {
        "session_message" => query_message_table(
            &conn,
            "session_message",
            &session_source,
            true,
            cutoff_secs,
            min_ms,
            min_secs,
            min_rowid,
            max_valid_ms,
        ),
        "message" => query_message_table(
            &conn,
            "message",
            &session_source,
            false,
            cutoff_secs,
            min_ms,
            min_secs,
            min_rowid,
            max_valid_ms,
        ),
        "session" => query_session_aggregates(&conn, &session_source, cutoff_secs, min_ms, min_secs, max_valid_ms),
        _ => (Vec::new(), None),
    };

    state.session = Some(tier.to_string());
    state.total = match (prev_watermark.filter(|_| incremental), seen_max_ms) {
        (Some(prev), Some(seen)) => Some(prev.max(seen)),
        (None, Some(seen)) => Some(seen),
        (Some(prev), None) => Some(prev),
        (None, None) => None,
    };
    state.rowid = if table_has_rowid { db_max_rowid } else { None };
    WholeFileUsage { records, incremental }
}

fn pick_tier(conn: &Connection, session_tables: &[&str]) -> Option<&'static str> {
    if table_exists(conn, "session_message") && has_assistant_session_messages(conn) {
        return Some("session_message");
    }
    if table_exists(conn, "message") && has_assistant_messages(conn) {
        return Some("message");
    }
    if has_session_usage_columns(conn, session_tables) {
        return Some("session");
    }
    None
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1", [table], |_| Ok(()))
        .is_ok()
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> bool {
    let sql = format!("PRAGMA table_info({table})");
    let Ok(mut stmt) = conn.prepare(&sql) else { return false };
    stmt.query_map([], |row| row.get::<_, String>(1)).is_ok_and(|rows| rows.flatten().any(|c| c == column))
}

fn has_assistant_session_messages(conn: &Connection) -> bool {
    let pred = if column_exists(conn, "session_message", "type") {
        "type = 'assistant' AND CASE WHEN json_valid(data) THEN json_extract(data, '$.tokens.input') END IS NOT NULL"
    } else {
        "CASE WHEN json_valid(data) THEN json_extract(data, '$.tokens.input') END IS NOT NULL"
    };
    let sql = format!("SELECT 1 FROM session_message WHERE {pred} LIMIT 1");
    conn.query_row(&sql, [], |_| Ok(())).is_ok()
}

fn has_assistant_messages(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT 1 FROM message WHERE CASE WHEN json_valid(data) THEN json_extract(data, '$.role') END = 'assistant' LIMIT 1",
        [],
        |_| Ok(()),
    )
    .is_ok()
}

fn has_session_usage_columns(conn: &Connection, tables: &[&str]) -> bool {
    tables.iter().any(|t| {
        ["tokens_input", "tokens_output", "tokens_reasoning", "tokens_cache_read"]
            .iter()
            .all(|col| column_exists(conn, t, col))
    })
}

fn has_rowid(conn: &Connection, table: &str) -> bool {
    conn.prepare(&format!("SELECT rowid FROM {table} LIMIT 0")).is_ok()
}

fn max_table_rowid(conn: &Connection, table: &str) -> Option<i64> {
    conn.query_row(&format!("SELECT MAX(rowid) FROM {table}"), [], |row| row.get::<_, Option<i64>>(0)).ok().flatten()
}

fn max_row_timestamp_ms(conn: &Connection, tier: &str, session_source: &str) -> Option<u64> {
    let sql = match tier {
        "session_message" => {
            "SELECT MAX(COALESCE(NULLIF(time_updated, 0), time_created)) FROM session_message".to_string()
        }
        "message" => "SELECT MAX(COALESCE(NULLIF(time_updated, 0), time_created)) FROM message".to_string(),
        "session" => format!("SELECT MAX(COALESCE(NULLIF(s.time_updated, 0), s.time_created)) FROM {session_source} s"),
        _ => return None,
    };
    let raw = conn.query_row(&sql, [], |row| row.get::<_, Option<i64>>(0)).ok().flatten()?;
    normalize_ms(Some(raw))
}

fn build_session_source(conn: &Connection, tables: &[&str]) -> String {
    let selects: Vec<String> = tables
        .iter()
        .enumerate()
        .map(|(idx, table)| {
            let meta_col = |name: &str, default: &str| {
                if column_exists(conn, table, name) {
                    format!("COALESCE(t.{name}, {default}) AS {name}")
                } else {
                    format!("{default} AS {name}")
                }
            };
            let usage_col = |name: &str| {
                if column_exists(conn, table, name) {
                    format!("COALESCE(t.{name}, 0) AS {name}")
                } else {
                    format!("0 AS {name}")
                }
            };
            let exclusions: Vec<String> = tables[..idx]
                .iter()
                .map(|other| format!("NOT EXISTS (SELECT 1 FROM {other} o WHERE o.id = t.id)"))
                .collect();
            let where_clause =
                if exclusions.is_empty() { String::new() } else { format!(" WHERE {}", exclusions.join(" AND ")) };
            format!(
                "SELECT t.id, {}, {}, {}, {}, {}, {}, {}, {} FROM {table} t{where_clause}",
                meta_col("model", "NULL"),
                meta_col("time_created", "0"),
                meta_col("time_updated", "NULL"),
                usage_col("tokens_input"),
                usage_col("tokens_output"),
                usage_col("tokens_reasoning"),
                usage_col("tokens_cache_read"),
                usage_col("tokens_cache_write"),
            )
        })
        .collect();
    format!("({})", selects.join(" UNION ALL "))
}

/// Filter expression matching either millisecond timestamps (`>= ?1`) or second timestamps (`>= ?2`).
const TIME_PREDICATE: &str = "(COALESCE(NULLIF({alias}.time_updated, 0), {alias}.time_created, 0) >= ?1 \
     OR (COALESCE(NULLIF({alias}.time_updated, 0), {alias}.time_created, 0) < 10000000000 \
         AND COALESCE(NULLIF({alias}.time_updated, 0), {alias}.time_created, 0) >= ?2))";

#[allow(clippy::too_many_arguments)]
fn query_message_table(
    conn: &Connection,
    table: &str,
    session_source: &str,
    is_v2: bool,
    cutoff_secs: u64,
    min_ms: u64,
    min_secs: u64,
    min_rowid: Option<i64>,
    max_valid_ms: Option<u64>,
) -> (Vec<(u64, Usage)>, Option<u64>) {
    let pred = if is_v2 {
        if column_exists(conn, table, "type") {
            "m.type = 'assistant'"
        } else {
            "CASE WHEN json_valid(m.data) THEN json_extract(m.data, '$.tokens.input') END IS NOT NULL"
        }
    } else {
        "CASE WHEN json_valid(m.data) THEN json_extract(m.data, '$.role') END = 'assistant'"
    };
    let time_filter = TIME_PREDICATE.replace("{alias}", "m");
    let incremental_filter = if min_rowid.is_some() { format!("({time_filter} OR m.rowid > ?3)") } else { time_filter };
    let sql = format!(
        "SELECT m.id, m.session_id, m.time_created, m.time_updated, m.data, s.model \
         FROM {table} m \
         JOIN {session_source} s ON s.id = m.session_id \
         WHERE {pred} AND {incremental_filter} \
         ORDER BY m.time_created, m.id"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else { return (Vec::new(), None) };
    let map_row = |row: &rusqlite::Row<'_>| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<i64>>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    };
    let collected: Vec<_> = match min_rowid {
        Some(rowid) => {
            let Ok(rows) = stmt.query_map([min_ms as i64, min_secs as i64, rowid], map_row) else {
                return (Vec::new(), None);
            };
            rows.flatten().collect()
        }
        None => {
            let Ok(rows) = stmt.query_map([min_ms as i64, min_secs as i64], map_row) else {
                return (Vec::new(), None);
            };
            rows.flatten().collect()
        }
    };
    let mut out = Vec::new();
    let mut max_ms: Option<u64> = None;
    for (msg_id, session_id, time_created, time_updated, data_str, session_model) in collected {
        let Ok(data) = serde_json::from_str::<Value>(&data_str) else { continue };
        let Some(tokens) = extract_tokens(&data["tokens"]) else { continue };
        if let Some(ms) = normalize_ms(time_updated).or_else(|| normalize_ms(time_created)) {
            if max_valid_ms.is_none_or(|limit| ms <= limit) {
                max_ms = Some(max_ms.map_or(ms, |prev| prev.max(ms)));
            }
        }
        let at = extract_timestamp(&data, time_updated, time_created).unwrap_or(0);
        if at < cutoff_secs {
            continue;
        }
        let model = extract_model(&data, session_model.as_deref());
        let key = Some(format!("{session_id}:{msg_id}"));
        out.push((at, Usage { tokens, model, key }));
    }
    (out, max_ms)
}

fn query_session_aggregates(
    conn: &Connection,
    session_source: &str,
    cutoff_secs: u64,
    min_ms: u64,
    min_secs: u64,
    max_valid_ms: Option<u64>,
) -> (Vec<(u64, Usage)>, Option<u64>) {
    let time_filter = TIME_PREDICATE.replace("{alias}", "s");
    let sql = format!(
        "SELECT s.id, s.time_created, s.time_updated, s.model, \
                s.tokens_input, s.tokens_output, s.tokens_reasoning, s.tokens_cache_read, s.tokens_cache_write \
         FROM {session_source} s \
         WHERE (s.tokens_input + s.tokens_output + s.tokens_reasoning + s.tokens_cache_read + s.tokens_cache_write) > 0 \
           AND {time_filter} \
         ORDER BY s.time_created, s.id"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else { return (Vec::new(), None) };
    let Ok(rows) = stmt.query_map([min_ms as i64, min_secs as i64], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, i64>(6)?,
            row.get::<_, i64>(7)?,
            row.get::<_, i64>(8)?,
        ))
    }) else {
        return (Vec::new(), None);
    };
    let mut out = Vec::new();
    let mut max_ms: Option<u64> = None;
    for row in rows.flatten() {
        let (id, created, updated, session_model, inp, out_t, reas, cr, cw) = row;
        let at = normalize_secs(updated).or_else(|| normalize_secs(created)).unwrap_or(0);
        if at < cutoff_secs {
            continue;
        }
        // OpenCode stores uncached input separately from cache_read/cache_write and reasoning separately from output.
        let tokens = Tokens {
            input: inp.max(0) as u64,
            cache_read: cr.max(0) as u64,
            cache_write: cw.max(0) as u64,
            output: (out_t.max(0) + reas.max(0)) as u64,
        };
        if tokens.is_empty() {
            continue;
        }
        if let Some(ms) = normalize_ms(updated).or_else(|| normalize_ms(created)) {
            if max_valid_ms.is_none_or(|limit| ms <= limit) {
                max_ms = Some(max_ms.map_or(ms, |prev| prev.max(ms)));
            }
        }
        let model = session_model.as_deref().and_then(parse_model_string);
        out.push((at, Usage { tokens, model, key: Some(format!("session:{id}")) }));
    }
    (out, max_ms)
}

fn read_legacy_message_json(path: &Path, modified_secs: u64) -> Option<(u64, Usage)> {
    let raw = std::fs::read_to_string(path).ok()?;
    let data: Value = serde_json::from_str(&raw).ok()?;
    if data.get("role").and_then(Value::as_str) != Some("assistant") {
        return None;
    }
    let tokens = extract_tokens(&data["tokens"])?;
    let at = extract_timestamp(&data, None, None).unwrap_or(modified_secs);
    let model = extract_model(&data, None);
    let session_id = path.parent()?.file_name()?.to_string_lossy();
    let msg_id = path.file_stem()?.to_string_lossy();
    Some((at, Usage { tokens, model, key: Some(format!("{session_id}:{msg_id}")) }))
}

fn extract_tokens(v: &Value) -> Option<Tokens> {
    if !v.is_object() {
        return None;
    }
    let n = |val: &Value| val.as_u64().or_else(|| val.as_f64().map(|f| f.max(0.0) as u64)).unwrap_or(0);
    let cache = &v["cache"];
    let tokens = Tokens {
        input: n(&v["input"]),
        cache_read: n(&cache["read"]),
        cache_write: n(&cache["write"]),
        output: n(&v["output"]) + n(&v["reasoning"]),
    };
    (!tokens.is_empty()).then_some(tokens)
}

fn extract_timestamp(data: &Value, time_updated: Option<i64>, time_created: Option<i64>) -> Option<u64> {
    let from_json = |ptr: &str| data.pointer(ptr).and_then(Value::as_i64).and_then(|v| normalize_secs(Some(v)));
    from_json("/time/completed")
        .or_else(|| from_json("/time/created"))
        .or_else(|| normalize_secs(time_updated))
        .or_else(|| normalize_secs(time_created))
}

fn normalize_secs(v: Option<i64>) -> Option<u64> {
    let n = v.filter(|&x| x > 0)? as u64;
    Some(if n >= 10_000_000_000 { n / 1000 } else { n })
}

fn normalize_ms(v: Option<i64>) -> Option<u64> {
    let n = v.filter(|&x| x > 0)? as u64;
    Some(if n >= 10_000_000_000 { n } else { n.saturating_mul(1000) })
}

fn extract_model(data: &Value, session_model: Option<&str>) -> Option<String> {
    let direct_model = data
        .get("modelID")
        .or_else(|| data.get("modelId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(m) = direct_model {
        let provider = data
            .get("providerID")
            .or_else(|| data.get("providerId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        return Some(match provider {
            Some(p) => format!("{p}/{m}"),
            None => m.to_string(),
        });
    }
    if let Some(m) = data.get("model").and_then(parse_model_value) {
        return Some(m);
    }
    session_model.and_then(parse_model_string)
}

fn parse_model_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') {
        serde_json::from_str::<Value>(trimmed).ok().as_ref().and_then(parse_model_value)
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_model_value(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_string());
    }
    let id =
        v.get("modelID").or_else(|| v.get("id")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
    let provider = v.get("providerID").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    Some(match provider {
        Some(p) => format!("{p}/{id}"),
        None => id.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_opencode_sqlite_incrementally_by_watermark() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("opencode.db");
        let conn = Connection::open(&db_path).unwrap();
        // m1 is 10 minutes before m2 (outside the 5-minute overlap window).
        conn.execute_batch(
            "CREATE TABLE session (id TEXT PRIMARY KEY, model TEXT, time_created INTEGER, time_updated INTEGER, \
             tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER);
             CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);
             INSERT INTO session VALUES ('s1', '{\"id\":\"deepseek-v4\",\"providerID\":\"opencode\"}', 1795430000000, 1795431072000, 1500, 90, 40, 1800, 0);
             INSERT INTO message VALUES ('m1', 's1', 1795430000000, 1795430000000, \
             '{\"role\":\"assistant\",\"modelID\":\"deepseek-v4\",\"providerID\":\"opencode\",\"tokens\":{\"input\":500,\"output\":10,\"reasoning\":0,\"cache\":{\"read\":100,\"write\":0}}}');
             INSERT INTO message VALUES ('m2', 's1', 1795431072000, 1795431072000, \
             '{\"role\":\"assistant\",\"modelID\":\"deepseek-v4\",\"providerID\":\"opencode\",\"tokens\":{\"input\":1500,\"output\":90,\"reasoning\":40,\"cache\":{\"read\":1800,\"write\":0}}}');",
        )
        .unwrap();

        let now_secs = 1_795_431_100;
        let mut state = UsageState::default();
        let first = read_sqlite_usage(&db_path, 0, now_secs, &mut state);
        assert!(!first.incremental);
        assert_eq!(first.records.len(), 2);
        assert_eq!(state.total, Some(1_795_431_072_000));
        assert_eq!(state.rowid, Some(2));

        // Append a newer message, a late-committed row with an older timestamp (caught via rowid),
        // and a bogus future-timestamped row that must not poison the watermark.
        conn.execute_batch(
            "INSERT INTO message VALUES ('m3', 's1', 1795431090000, 1795431090000, \
             '{\"role\":\"assistant\",\"modelID\":\"deepseek-v4\",\"providerID\":\"opencode\",\"tokens\":{\"input\":200,\"output\":20,\"reasoning\":0,\"cache\":{\"read\":0,\"write\":0}}}');
             INSERT INTO message VALUES ('m_backdated', 's1', 1795430100000, 1795430100000, \
             '{\"role\":\"assistant\",\"modelID\":\"deepseek-v4\",\"providerID\":\"opencode\",\"tokens\":{\"input\":75,\"output\":5,\"reasoning\":0,\"cache\":{\"read\":0,\"write\":0}}}');
             INSERT INTO message VALUES ('m_future', 's1', 2500000000000, 2500000000000, \
             '{\"role\":\"assistant\",\"modelID\":\"deepseek-v4\",\"providerID\":\"opencode\",\"tokens\":{\"input\":10,\"output\":1,\"reasoning\":0,\"cache\":{\"read\":0,\"write\":0}}}');",
        )
        .unwrap();
        let second = read_sqlite_usage(&db_path, 0, now_secs, &mut state);
        assert!(second.incremental);
        assert!(second.records.iter().all(|(_, u)| u.key.as_deref() != Some("s1:m1")));
        assert!(second.records.iter().any(|(_, u)| u.key.as_deref() == Some("s1:m3")));
        assert!(second.records.iter().any(|(_, u)| u.key.as_deref() == Some("s1:m_backdated")));
        assert_eq!(state.total, Some(1_795_431_090_000));
        assert_eq!(state.rowid, Some(5));

        // An in-place update to m2 with a timestamp slightly behind the watermark (within overlap) is still picked up.
        conn.execute(
            "UPDATE message SET time_updated = 1795431080000, data = \
             '{\"role\":\"assistant\",\"modelID\":\"deepseek-v4\",\"providerID\":\"opencode\",\"tokens\":{\"input\":1800,\"output\":120,\"reasoning\":40,\"cache\":{\"read\":1800,\"write\":0}}}' \
             WHERE id = 'm2'",
            [],
        )
        .unwrap();
        let third = read_sqlite_usage(&db_path, 0, now_secs, &mut state);
        assert!(third.incremental);
        assert!(third.records.iter().all(|(_, u)| u.key.as_deref() != Some("s1:m1")));
        assert!(third.records.iter().any(|(_, u)| u.key.as_deref() == Some("s1:m2") && u.tokens.input == 1800));
    }

    #[test]
    fn falls_back_to_session_aggregates_when_no_messages() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("opencode.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, model TEXT, time_created INTEGER, time_updated INTEGER, \
             tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER);
             INSERT INTO session_v2 VALUES ('s2', '{\"id\":\"claude-sonnet\",\"providerID\":\"anthropic\"}', 1795431000000, 1795431072000, 500, 100, 50, 2000, 300);",
        )
        .unwrap();
        drop(conn);

        let mut state = UsageState::default();
        let items = read_sqlite_usage(&db_path, 0, 1_795_431_100, &mut state).records;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].1.model.as_deref(), Some("anthropic/claude-sonnet"));
        assert_eq!(items[0].1.tokens, Tokens { input: 500, cache_read: 2000, cache_write: 300, output: 150 });
    }
}
