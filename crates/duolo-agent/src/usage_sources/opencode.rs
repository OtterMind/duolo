//! OpenCode Go account quota via `GET https://opencode.ai/zen/go/v1/usage`, resolving API keys
//! from OpenCode's V2 SQLite `credential` table, `OPENCODE_AUTH_CONTENT`, `auth.json`, or
//! `OPENCODE_API_KEY` (matching Orca's keyed OpenCode Go path).

use std::path::PathBuf;
use std::time::Duration;

use super::*;

#[derive(Debug)]
pub(crate) struct OpenCode;

const OPENCODE_GO_USAGE: &str = "https://opencode.ai/zen/go/v1/usage";
const WEEK_MINUTES: u32 = 7 * 24 * 60;
const MONTH_MINUTES: u32 = 30 * 24 * 60;

impl UsageSource for OpenCode {
    fn query(&self, at: &UsageLocation, _now: u64) -> Result<UsageQuery, NoQuery> {
        let (api_key, org_id) = resolve_api_key(at).ok_or(NoQuery::SignedOut)?;
        let mut headers =
            vec![("Authorization".into(), format!("Bearer {api_key}")), ("Accept".into(), "application/json".into())];
        if let Some(org) = org_id {
            headers.push(("x-opencode-org-id".into(), org));
        }
        Ok(UsageQuery {
            url: OPENCODE_GO_USAGE.to_string(),
            headers,
            email: None,
            plan: Some("Go".into()),
            renews_at: None,
            renewable: false,
            parse: parse_opencode_go,
        })
    }
}

fn resolve_api_key(at: &UsageLocation) -> Option<(String, Option<String>)> {
    let data_dir = opencode_data_dir(at);

    // 1. OpenCode V2 SQLite credential table (`opencode*.db`).
    if let Some(found) = read_sqlite_credential(&data_dir, at) {
        return Some(found);
    }

    // 2. OPENCODE_AUTH_CONTENT inline JSON.
    if let Some(raw) = at.env_var("OPENCODE_AUTH_CONTENT") {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(key) = extract_auth_json_key(&val) {
                return Some((key, None));
            }
        }
    }

    // 3. OpenCode V1 auth.json.
    if let Some(val) = read_json(&data_dir.join("auth.json")) {
        if let Some(key) = extract_auth_json_key(&val) {
            return Some((key, None));
        }
    }

    // 4. OPENCODE_API_KEY env var.
    if let Some(key) = at.env_var("OPENCODE_API_KEY") {
        return Some((key, None));
    }

    None
}

fn opencode_data_dir(at: &UsageLocation) -> PathBuf {
    if let Some(explicit) = &at.explicit {
        return explicit.clone();
    }
    let base = at.env_var("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| at.home_dir().join(".local/share"));
    base.join("opencode")
}

fn extract_auth_json_key(val: &Value) -> Option<String> {
    let entry = val.get("opencode-go")?;
    if entry.get("type").and_then(Value::as_str) != Some("api") {
        return None;
    }
    entry.get("key").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

fn read_sqlite_credential(data_dir: &Path, at: &UsageLocation) -> Option<(String, Option<String>)> {
    use rusqlite::{Connection, OpenFlags};

    let mut dbs = Vec::new();
    if let Some(override_db) = at.env_var("OPENCODE_DB") {
        if override_db == ":memory:" {
            return None;
        }
        let p = PathBuf::from(&override_db);
        let full = if p.is_absolute() { p } else { data_dir.join(p) };
        if full.is_file() {
            dbs.push(full);
        }
    } else if let Ok(entries) = std::fs::read_dir(data_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with("opencode") && name.ends_with(".db") && entry.path().is_file() {
                dbs.push(entry.path());
            }
        }
        dbs.sort_by(|a, b| {
            let rank = |p: &Path| usize::from(p.file_name().is_none_or(|n| n != "opencode.db"));
            rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
        });
    }

    for db in dbs {
        let Ok(conn) =
            Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        else {
            continue;
        };
        let _ = conn.busy_timeout(Duration::from_millis(500));
        let Ok(mut stmt) = conn.prepare(
            "SELECT integration_id, value FROM credential WHERE integration_id = 'opencode-go' AND (active IS NULL OR active != 0) ORDER BY time_updated DESC LIMIT 1",
        ) else {
            continue;
        };
        let mut rows = match stmt.query([]) {
            Ok(r) => r,
            Err(_) => continue,
        };
        if let Ok(Some(row)) = rows.next() {
            let Ok(raw_val) = row.get::<_, String>(1) else { continue };
            if let Some(key) = parse_credential_value(&raw_val) {
                return Some((key, None));
            }
        }
    }
    None
}

fn parse_credential_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(key) = val
            .get("key")
            .or_else(|| val.get("apiKey"))
            .or_else(|| val.get("token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(key.to_string());
        }
    }
    (!trimmed.starts_with('{')).then(|| trimmed.to_string())
}

fn parse_opencode_go(body: &Value) -> UsageReport {
    let Some(usage) = body.get("usage").filter(|v| v.is_object()) else {
        return UsageReport::default();
    };
    let mut windows = Vec::new();
    for (key, minutes) in [("rolling", 300u32), ("weekly", WEEK_MINUTES), ("monthly", MONTH_MINUTES)] {
        let Some(w) = usage.get(key).filter(|v| v.is_object()) else { continue };
        let Some(percent) = w.get("percent").and_then(Value::as_f64).filter(|v| v.is_finite()) else { continue };
        let resets_at = w.get("resetsAt").and_then(Value::as_str).and_then(parse_time);
        windows.push(UsageWindow { minutes, percent: percent.clamp(0.0, 100.0), resets_at, model: None });
    }
    UsageReport { windows, plan: Some("Go".into()), ..UsageReport::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_opencode_go_usage_response() {
        let body = json!({
            "usage": {
                "rolling": {"percent": 12.5, "resetsAt": "2026-12-17T20:00:00Z"},
                "weekly": {"percent": 40.0, "resetsAt": "2026-12-24T00:00:00Z"},
                "monthly": {"percent": 7.0, "resetsAt": "2027-01-01T00:00:00Z"}
            }
        });
        let report = parse_opencode_go(&body);
        assert_eq!(report.windows.len(), 3);
        assert_eq!(report.windows[0].minutes, 300);
        assert_eq!(report.windows[0].percent, 12.5);
        assert_eq!(report.windows[1].minutes, 10080);
        assert_eq!(report.windows[2].minutes, 43200);
    }

    #[test]
    fn resolves_key_from_auth_json() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("auth.json"), r#"{"opencode-go":{"type":"api","key":"oc-secret"}}"#).unwrap();
        let at = UsageLocation {
            explicit: Some(dir.path().to_path_buf()),
            default: dir.path().to_path_buf(),
            command: "opencode".into(),
            ..Default::default()
        };
        let q = OpenCode.query(&at, 0).unwrap();
        assert_eq!(q.url, OPENCODE_GO_USAGE);
        assert!(!format!("{q:?}").contains("oc-secret"));
    }
}
