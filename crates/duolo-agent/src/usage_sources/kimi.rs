//! Kimi Code (`kimi`) account quota via `GET <base_url>/usages` using the CLI's OAuth credentials.
//! Credentials are read-only; expired tokens wait for `kimi` to renew them on its next run.

use std::path::PathBuf;

use sha2::{Digest, Sha256};

use super::*;

#[derive(Debug)]
pub(crate) struct Kimi;

const DEFAULT_OAUTH_HOST: &str = "https://auth.kimi.com";
const DEFAULT_BASE_URL: &str = "https://api.kimi.com/coding/v1";
const WEEK_MINUTES: u32 = 7 * 24 * 60;
const MONTH_MINUTES: u32 = 30 * 24 * 60;

impl UsageSource for Kimi {
    fn query(&self, at: &UsageLocation, now: u64) -> Result<UsageQuery, NoQuery> {
        let kimi_home = at
            .explicit
            .clone()
            .or_else(|| at.env_var("KIMI_CODE_HOME").map(PathBuf::from))
            .unwrap_or_else(|| duolo_core::process::home_dir().join(".kimi-code"));
        let config_toml = std::fs::read_to_string(kimi_home.join("config.toml")).unwrap_or_default();
        let (token_name, usage_url) = resolve_runtime_auth(&config_toml, at);
        let creds =
            read_json(&kimi_home.join("credentials").join(format!("{token_name}.json"))).ok_or(NoQuery::SignedOut)?;
        let token =
            creds.get("access_token").and_then(Value::as_str).filter(|t| !t.is_empty()).ok_or(NoQuery::SignedOut)?;
        // Kimi stores `expires_at` in Unix seconds; leave 5s margin like Orca.
        if let Some(exp) = creds.get("expires_at").and_then(Value::as_u64) {
            if exp <= now + 5 {
                return Err(NoQuery::Expired);
            }
        }
        Ok(UsageQuery {
            url: usage_url,
            headers: vec![
                ("Authorization".into(), format!("Bearer {token}")),
                ("Accept".into(), "application/json".into()),
            ],
            email: None,
            plan: None,
            renews_at: None,
            renewable: true,
            parse: parse_kimi,
        })
    }
}

/// Match Kimi Code 2.x credential resolution (identical to Orca's `resolveKimiCodeRuntimeAuth`).
fn resolve_runtime_auth(config_toml: &str, at: &UsageLocation) -> (String, String) {
    let parsed: Option<toml::Value> = config_toml.parse().ok();
    let managed = parsed.as_ref().and_then(|v| v.get("providers")).and_then(|p| p.get("managed:kimi-code"));
    let cfg_base = managed.and_then(|m| m.get("base_url")).and_then(toml::Value::as_str);
    let cfg_oauth =
        managed.and_then(|m| m.get("oauth")).and_then(|o| o.get("oauth_host")).and_then(toml::Value::as_str);

    let env_base = at.env_var("KIMI_CODE_BASE_URL");
    let env_oauth = at.env_var("KIMI_CODE_OAUTH_HOST").or_else(|| at.env_var("KIMI_OAUTH_HOST"));
    let has_env = env_base.is_some() || env_oauth.is_some();

    let base_raw = env_base.as_deref().or(cfg_base).unwrap_or(DEFAULT_BASE_URL);
    let oauth_raw = if has_env { env_oauth.as_deref() } else { cfg_oauth }.unwrap_or(DEFAULT_OAUTH_HOST);

    let base = base_raw.trim().trim_end_matches('/');
    let oauth = oauth_raw.trim().trim_end_matches('/');
    let token_name = if oauth == DEFAULT_OAUTH_HOST && base == DEFAULT_BASE_URL {
        "kimi-code".to_string()
    } else {
        // Key order matters: matches CLI's JSON.stringify({ oauthHost, baseUrl }).
        let scope = serde_json::json!({ "oauthHost": oauth, "baseUrl": base }).to_string();
        let digest = Sha256::digest(scope.as_bytes());
        let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        format!("kimi-code-env-{hex}")
    };
    (token_name, format!("{base}/usages"))
}

fn parse_kimi(body: &Value) -> UsageReport {
    let mut windows = Vec::new();
    // Pick the rate-limit window closest to 5 hours (300 minutes) from `limits[]`.
    let mut session: Option<(u32, UsageWindow)> = None;
    for entry in body.get("limits").and_then(Value::as_array).into_iter().flatten() {
        let minutes = window_minutes(entry.get("window")).unwrap_or(300);
        let Some(w) = parse_detail(entry.get("detail"), minutes) else { continue };
        let dist = minutes.abs_diff(300);
        if session.as_ref().is_none_or(|(best, _)| dist < *best) {
            session = Some((dist, w));
        }
    }
    if let Some((_, w)) = session {
        windows.push(w);
    }
    if let Some(weekly) = parse_detail(body.get("usage"), WEEK_MINUTES) {
        windows.push(weekly);
    }
    if let Some(month) = body.pointer("/usages/limit_month_total") {
        if let Some(ratio) = num(month.get("used_ratio")) {
            let resets_at =
                month.get("reset_time").or_else(|| month.get("resetTime")).and_then(Value::as_str).and_then(parse_time);
            windows.push(UsageWindow {
                minutes: MONTH_MINUTES,
                percent: (ratio * 100.0).clamp(0.0, 100.0),
                resets_at,
                model: None,
            });
        }
    }
    windows.sort_by_key(|w| w.minutes);
    UsageReport { windows, ..UsageReport::default() }
}

fn window_minutes(window: Option<&Value>) -> Option<u32> {
    let window = window?;
    let duration = num(window.get("duration"))?;
    if duration <= 0.0 {
        return None;
    }
    let unit = window.get("timeUnit").and_then(Value::as_str).unwrap_or("MINUTE").to_ascii_uppercase();
    let mins = match unit.as_str() {
        "SECOND" | "TIME_UNIT_SECOND" => (duration / 60.0).round(),
        "MINUTE" | "TIME_UNIT_MINUTE" => duration.round(),
        "HOUR" | "TIME_UNIT_HOUR" => (duration * 60.0).round(),
        "DAY" | "TIME_UNIT_DAY" => (duration * 1440.0).round(),
        _ => duration.round(),
    };
    u32::try_from((mins as i64).max(1)).ok()
}

fn parse_detail(detail: Option<&Value>, minutes: u32) -> Option<UsageWindow> {
    let detail = detail?;
    let limit = num(detail.get("limit"))?;
    if limit <= 0.0 {
        return None;
    }
    let used = num(detail.get("used")).or_else(|| num(detail.get("remaining")).map(|rem| limit - rem))?;
    let percent = ((used / limit) * 100.0).clamp(0.0, 100.0);
    let resets_at = detail
        .get("resetTime")
        .or_else(|| detail.get("resetAt"))
        .or_else(|| detail.get("reset_time"))
        .and_then(Value::as_str)
        .and_then(parse_time);
    Some(UsageWindow { minutes, percent, resets_at, model: None })
}

fn num(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_kimi_usages_response() {
        let body = json!({
            "usage": {"limit": "100", "used": "25", "resetTime": "2026-12-24T00:00:00Z"},
            "limits": [
                {"window": {"duration": 5, "timeUnit": "HOUR"}, "detail": {"limit": "100", "remaining": "60", "resetAt": "2026-12-17T20:00:00Z"}}
            ],
            "usages": {
                "limit_month_total": {"used_ratio": 0.42, "reset_time": "2027-01-01T00:00:00Z"}
            }
        });
        let report = parse_kimi(&body);
        assert_eq!(report.windows.len(), 3);
        assert_eq!(report.windows[0].minutes, 300);
        assert_eq!(report.windows[0].percent, 40.0);
        assert_eq!(report.windows[1].minutes, 10080);
        assert_eq!(report.windows[1].percent, 25.0);
        assert_eq!(report.windows[2].minutes, 43200);
        assert!((report.windows[2].percent - 42.0).abs() < 0.01);
    }

    #[test]
    fn reads_kimi_credentials_and_checks_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let creds_dir = dir.path().join("credentials");
        std::fs::create_dir_all(&creds_dir).unwrap();
        std::fs::write(creds_dir.join("kimi-code.json"), r#"{"access_token":"tok","expires_at":2000000000}"#).unwrap();
        let at = UsageLocation {
            explicit: Some(dir.path().to_path_buf()),
            default: dir.path().to_path_buf(),
            command: "kimi".into(),
            args: Vec::new(),
            added: false,
            env: Vec::new(),
            env_remove: Vec::new(),
            saved: Vec::new(),
        };
        let q = Kimi.query(&at, 1_900_000_000).unwrap();
        assert_eq!(q.url, "https://api.kimi.com/coding/v1/usages");
        assert!(q.renewable);
        assert_eq!(Kimi.query(&at, 2_000_000_000).err(), Some(NoQuery::Expired));
    }
}
