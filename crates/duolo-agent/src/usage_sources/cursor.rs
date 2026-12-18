//! Cursor CLI account quota via `https://cursor.com/api/usage-summary` (with conditional
//! `/api/dashboard/get-current-period-usage` and legacy `/api/usage?user=...` fallbacks,
//! matching Orca's Cursor provider). Credentials are read-only and never refreshed.

use std::path::PathBuf;
use std::time::Duration;

use super::*;

#[derive(Debug)]
pub(crate) struct Cursor;

const SUMMARY_URL: &str = "https://cursor.com/api/usage-summary";
const PERIOD_URL: &str = "https://cursor.com/api/dashboard/get-current-period-usage";
const LEGACY_URL: &str = "https://cursor.com/api/usage?user=";
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const MONTH_MINUTES: u32 = 30 * 24 * 60;

#[derive(Clone)]
struct CursorCandidate {
    cookie: String,
    subject: String,
    email: Option<String>,
}

impl std::fmt::Debug for CursorCandidate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CursorCandidate").field("email", &self.email).finish_non_exhaustive()
    }
}

impl UsageSource for Cursor {
    fn plan(&self, at: &UsageLocation, now: u64) -> Result<UsagePlan, NoQuery> {
        let (candidates, saw_expired) = collect_candidates(at, now);
        if candidates.is_empty() {
            return Err(if saw_expired { NoQuery::Expired } else { NoQuery::SignedOut });
        }
        let email = candidates.first().and_then(|c| c.email.clone());
        let stepper = CursorStepper {
            candidates,
            index: 0,
            stage: Stage::Summary,
            summary_plan: None,
            summary_windows: Vec::new(),
            on_demand: None,
            summary_unlimited: false,
            summary_unified: false,
        };
        Ok(UsagePlan::Steps { email, plan: None, renews_at: None, stepper: Box::new(stepper) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Summary,
    CurrentPeriod,
    Legacy,
}

#[derive(Debug)]
struct CursorStepper {
    candidates: Vec<CursorCandidate>,
    index: usize,
    stage: Stage,
    summary_plan: Option<String>,
    summary_windows: Vec<UsageWindow>,
    on_demand: Option<UsageWindow>,
    summary_unlimited: bool,
    summary_unified: bool,
}

impl CursorStepper {
    fn current(&self) -> &CursorCandidate {
        &self.candidates[self.index]
    }

    fn base_headers(&self) -> Vec<(String, String)> {
        vec![
            ("Accept".into(), "application/json".into()),
            ("Origin".into(), "https://cursor.com".into()),
            ("Referer".into(), "https://cursor.com/dashboard".into()),
            ("Cookie".into(), self.current().cookie.clone()),
        ]
    }

    fn request_summary(&self) -> StepAction {
        StepAction::Http(UsageHttpRequest {
            method: HttpMethod::Get,
            url: SUMMARY_URL.into(),
            headers: self.base_headers(),
            body: None,
            content_type: None,
            timeout: HTTP_TIMEOUT,
        })
    }

    fn request_current_period(&self) -> StepAction {
        StepAction::Http(UsageHttpRequest {
            method: HttpMethod::Post,
            url: PERIOD_URL.into(),
            headers: self.base_headers(),
            body: Some("{}".into()),
            content_type: Some("application/json"),
            timeout: HTTP_TIMEOUT,
        })
    }

    fn request_legacy(&self) -> StepAction {
        StepAction::Http(UsageHttpRequest {
            method: HttpMethod::Get,
            url: format!("{LEGACY_URL}{}", percent_encode(&self.current().subject)),
            headers: self.base_headers(),
            body: None,
            content_type: None,
            timeout: HTTP_TIMEOUT,
        })
    }
}

impl UsageStepper for CursorStepper {
    fn start(&mut self) -> StepAction {
        self.request_summary()
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        let (status, body, retry_after) = match input {
            StepInput::Http { status, body, retry_after } => (status, body, retry_after),
            StepInput::HttpError(err) => return StepAction::Failed(err),
            _ => return StepAction::Failed("unexpected step input".into()),
        };
        if status == 429 {
            return StepAction::RateLimited { retry_after, why: "cursor rate limited".into() };
        }
        if status == 401 && self.stage == Stage::Summary {
            if self.index + 1 < self.candidates.len() {
                self.index += 1;
                return self.request_summary();
            }
            return StepAction::SignedOut("cursor session rejected");
        }
        match self.stage {
            Stage::Summary => {
                if !(200..=299).contains(&status) {
                    return StepAction::Failed(format!("cursor usage-summary answered {status}"));
                }
                let Ok(val) = serde_json::from_str::<Value>(&body) else {
                    return StepAction::Failed("unreadable cursor usage-summary".into());
                };
                let parsed = parse_usage_summary(&val);
                self.summary_plan = parsed.plan;
                self.summary_windows = parsed.windows;
                self.on_demand = parsed.on_demand;
                self.summary_unlimited = parsed.unlimited;
                self.summary_unified = parsed.unified;

                let all_zero =
                    !self.summary_windows.is_empty() && self.summary_windows.iter().all(|w| w.percent <= 0.0);
                if self.summary_unified || (!self.summary_unlimited && (self.summary_windows.is_empty() || all_zero)) {
                    self.stage = Stage::CurrentPeriod;
                    return self.request_current_period();
                }
                self.finish_from_summary()
            }
            Stage::CurrentPeriod => {
                if (200..=299).contains(&status) {
                    if let Ok(val) = serde_json::from_str::<Value>(&body) {
                        if let Some(mut windows) = parse_current_period(&val, self.summary_unified) {
                            if let Some(od) = self.on_demand.clone() {
                                windows.push(od);
                            }
                            return StepAction::Done(UsageReport {
                                windows,
                                plan: self.summary_plan.clone(),
                                email: self.current().email.clone(),
                                ..UsageReport::default()
                            });
                        }
                    }
                }
                if !self.summary_windows.is_empty() || self.on_demand.is_some() || self.summary_unlimited {
                    return self.finish_from_summary();
                }
                self.stage = Stage::Legacy;
                self.request_legacy()
            }
            Stage::Legacy => {
                if !(200..=299).contains(&status) {
                    return StepAction::Failed(format!("cursor legacy usage answered {status}"));
                }
                let Ok(val) = serde_json::from_str::<Value>(&body) else {
                    return StepAction::Failed("unreadable cursor legacy usage".into());
                };
                let windows = parse_legacy_usage(&val);
                if windows.is_empty() {
                    return StepAction::Failed("no cursor usage allowance".into());
                }
                StepAction::Done(UsageReport {
                    windows,
                    plan: self.summary_plan.clone(),
                    email: self.current().email.clone(),
                    ..UsageReport::default()
                })
            }
        }
    }
}

impl CursorStepper {
    fn finish_from_summary(&self) -> StepAction {
        let mut windows = self.summary_windows.clone();
        if let Some(od) = self.on_demand.clone() {
            windows.push(od);
        }
        let extra = self.summary_unlimited.then_some(Extra::Credits { balance: 0.0, unlimited: true });
        if windows.is_empty() && extra.is_none() {
            return StepAction::Failed("no cursor usage windows".into());
        }
        StepAction::Done(UsageReport {
            windows,
            extra,
            plan: self.summary_plan.clone(),
            email: self.current().email.clone(),
            ..UsageReport::default()
        })
    }
}

struct SummaryParsed {
    plan: Option<String>,
    windows: Vec<UsageWindow>,
    on_demand: Option<UsageWindow>,
    unlimited: bool,
    unified: bool,
}

fn parse_usage_summary(body: &Value) -> SummaryParsed {
    let raw_plan = body.get("membershipType").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let unified = raw_plan.is_some_and(|p| p.starts_with("unified_"));
    let plan = raw_plan.and_then(|p| plan_name(p.trim_start_matches("unified_")));
    let unlimited = body.get("isUnlimited").and_then(Value::as_bool).unwrap_or(false);
    let (minutes, resets_at) = cycle_window(body.get("billingCycleStart"), body.get("billingCycleEnd"));

    let indiv = body.get("individualUsage");
    let plan_pool = indiv.and_then(|i| {
        let p = i.get("plan");
        let o = i.get("overall");
        if p.and_then(|v| v.get("enabled")).and_then(Value::as_bool) == Some(false)
            && o.and_then(|v| v.get("enabled")).and_then(Value::as_bool) == Some(true)
        {
            o
        } else {
            p.or(o)
        }
    });
    let windows = plan_pool.map(|pool| extract_pool_windows(pool, minutes, resets_at)).unwrap_or_default();
    let on_demand = indiv
        .and_then(|i| i.get("onDemand"))
        .filter(|v| v.get("enabled").and_then(Value::as_bool) == Some(true))
        .and_then(|od| {
            pool_percent(od).map(|percent| UsageWindow { minutes, percent, resets_at, model: Some("On-demand".into()) })
        });

    SummaryParsed { plan, windows, on_demand, unlimited, unified }
}

fn parse_current_period(body: &Value, unified: bool) -> Option<Vec<UsageWindow>> {
    let pool = body.get("planUsage")?;
    let (minutes, resets_at) = cycle_window(body.get("billingCycleStart"), body.get("billingCycleEnd"));
    let windows = extract_pool_windows(pool, minutes, resets_at);
    if windows.is_empty() {
        return None;
    }
    let shorter_period = minutes < 27 * 24 * 60;
    let non_zero = windows.iter().any(|w| w.percent > 0.0);
    (unified || shorter_period || non_zero).then_some(windows)
}

fn extract_pool_windows(pool: &Value, minutes: u32, resets_at: Option<u64>) -> Vec<UsageWindow> {
    let mut windows = Vec::new();
    if let Some(percent) = pool_percent(pool) {
        windows.push(UsageWindow { minutes, percent, resets_at, model: None });
    }
    if let Some(auto) = pool.get("autoPercentUsed").and_then(Value::as_f64).filter(|v| v.is_finite()) {
        windows.push(UsageWindow { minutes, percent: auto.clamp(0.0, 100.0), resets_at, model: Some("Auto".into()) });
    }
    if let Some(api) = pool.get("apiPercentUsed").and_then(Value::as_f64).filter(|v| v.is_finite()) {
        windows.push(UsageWindow { minutes, percent: api.clamp(0.0, 100.0), resets_at, model: Some("API".into()) });
    }
    windows
}

fn pool_percent(pool: &Value) -> Option<f64> {
    if let Some(pct) = pool.get("totalPercentUsed").and_then(Value::as_f64).filter(|v| v.is_finite()) {
        return Some(pct.clamp(0.0, 100.0));
    }
    let used = pool.get("used").and_then(Value::as_f64).filter(|v| v.is_finite())?;
    let limit = pool.get("limit").and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0)?;
    Some((used / limit * 100.0).clamp(0.0, 100.0))
}

fn parse_legacy_usage(body: &Value) -> Vec<UsageWindow> {
    let Some(obj) = body.as_object() else { return Vec::new() };
    let resets_at = body.get("startOfMonth").and_then(parse_flex_time).map(|s| s + 30 * 86_400);
    let pick = obj.get("gpt-4").and_then(legacy_ratio).or_else(|| {
        obj.values()
            .filter_map(|v| {
                let max = v.get("maxRequestUsage").and_then(Value::as_f64).filter(|m| *m > 0.0)?;
                let pct = legacy_ratio(v)?;
                Some((max, pct))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, pct)| pct)
    });
    pick.into_iter().map(|percent| UsageWindow { minutes: MONTH_MINUTES, percent, resets_at, model: None }).collect()
}

fn legacy_ratio(v: &Value) -> Option<f64> {
    let used = v.get("numRequests").and_then(Value::as_f64)?;
    let max = v.get("maxRequestUsage").and_then(Value::as_f64).filter(|m| *m > 0.0)?;
    Some((used / max * 100.0).clamp(0.0, 100.0))
}

fn cycle_window(start: Option<&Value>, end: Option<&Value>) -> (u32, Option<u64>) {
    let start_s = start.and_then(parse_flex_time);
    let end_s = end.and_then(parse_flex_time);
    let minutes = match (start_s, end_s) {
        (Some(s), Some(e)) if e > s => {
            u32::try_from(((e - s) + 30) / 60).ok().filter(|&m| m >= 60).unwrap_or(MONTH_MINUTES)
        }
        _ => MONTH_MINUTES,
    };
    (minutes, end_s)
}

fn parse_flex_time(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64().map(|t| if t > 100_000_000_000 { t / 1000 } else { t }),
        Value::String(s) => {
            let trimmed = s.trim();
            if let Ok(n) = trimmed.parse::<u64>() {
                Some(if n > 100_000_000_000 { n / 1000 } else { n })
            } else {
                parse_time(trimmed)
            }
        }
        _ => None,
    }
}

/// Collect candidate Cursor JWT sessions from OS keychain, CLI auth.json, and Cursor IDE state.vscdb.
fn collect_candidates(at: &UsageLocation, now: u64) -> (Vec<CursorCandidate>, bool) {
    let mut out = Vec::new();
    let mut saw_expired = false;
    let cli_dir = cli_config_dir(at);
    let cli_email = read_json(&cli_dir.join("cli-config.json"))
        .and_then(|v| v.pointer("/authInfo/email").and_then(Value::as_str).map(String::from))
        .filter(|s| !s.is_empty());

    let mut push_token = |raw: &str, email: Option<String>| {
        let token = raw.trim();
        if token.is_empty() || token.starts_with("cursor-safe-storage:") {
            return;
        }
        let Some(claims) = jwt_claims(token) else { return };
        if claims.get("exp").and_then(Value::as_u64).is_some_and(|exp| exp <= now + EXPIRY_MARGIN) {
            saw_expired = true;
            return;
        }
        let Some(sub) = claims.get("sub").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return };
        let cookie = format!("WorkosCursorSessionToken={}%3A%3A{token}", percent_encode(sub));
        if !out.iter().any(|c: &CursorCandidate| c.cookie == cookie) {
            out.push(CursorCandidate { cookie, subject: sub.to_string(), email });
        }
    };

    // 1. OS Keychain (macOS, skipped in isolated multi-user tenant homes)
    #[cfg(target_os = "macos")]
    if !at.is_isolated() {
        if let Some(secret) = macos_keychain_secret("cursor-access-token", "cursor-user") {
            let extracted = serde_json::from_str::<Value>(&secret)
                .ok()
                .and_then(|v| v.get("accessToken").and_then(Value::as_str).map(String::from))
                .unwrap_or(secret);
            push_token(&extracted, cli_email.clone());
        }
    }

    // 2. CLI auth.json
    if let Some(auth) = read_json(&cli_dir.join("auth.json")) {
        if let Some(tok) = auth.get("accessToken").and_then(Value::as_str) {
            push_token(tok, cli_email.clone());
        }
    }

    // 3. Cursor IDE Desktop SQLite DB (plaintext JWT entries; skipped in isolated multi-user tenant homes)
    if !at.is_isolated() {
        if let Some(db_path) = desktop_state_db(at).filter(|p| p.is_file()) {
            if let Some((tok, email)) = read_desktop_sqlite_token(&db_path) {
                push_token(&tok, email.or(cli_email));
            }
        }
    }

    (out, saw_expired)
}

fn cli_config_dir(at: &UsageLocation) -> PathBuf {
    if let Some(explicit) = &at.explicit {
        return explicit.clone();
    }
    let home = at.home_dir();
    #[cfg(target_os = "macos")]
    {
        home.join(".cursor")
    }
    #[cfg(target_os = "windows")]
    {
        at.env_var("APPDATA")
            .map(|a| PathBuf::from(a).join("Cursor"))
            .unwrap_or_else(|| home.join("AppData/Roaming/Cursor"))
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        at.env_var("XDG_CONFIG_HOME")
            .map(|x| PathBuf::from(x).join("cursor"))
            .unwrap_or_else(|| home.join(".config/cursor"))
    }
}

fn desktop_state_db(at: &UsageLocation) -> Option<PathBuf> {
    if at.is_isolated() {
        return None;
    }
    let home = at.home_dir();
    #[cfg(target_os = "macos")]
    {
        let _ = at;
        Some(home.join("Library/Application Support/Cursor/User/globalStorage/state.vscdb"))
    }
    #[cfg(target_os = "windows")]
    {
        let base = at.env_var("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Roaming"));
        Some(base.join("Cursor/User/globalStorage/state.vscdb"))
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let base = at.env_var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        Some(base.join("Cursor/User/globalStorage/state.vscdb"))
    }
}

fn read_desktop_sqlite_token(path: &Path) -> Option<(String, Option<String>)> {
    use rusqlite::{Connection, OpenFlags};
    let conn =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(500));
    let mut stmt = conn
        .prepare("SELECT key, value FROM ItemTable WHERE key IN ('cursorAuth/accessToken', 'cursorAuth/cachedEmail')")
        .ok()?;
    let mut token = None;
    let mut email = None;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))).ok()?;
    for row in rows.flatten() {
        match row.0.as_str() {
            "cursorAuth/accessToken" => token = Some(row.1),
            "cursorAuth/cachedEmail" => email = Some(row.1).filter(|s| !s.is_empty()),
            _ => {}
        }
    }
    Some((token?, email))
}

#[cfg(target_os = "macos")]
fn macos_keychain_secret(service: &str, account: &str) -> Option<String> {
    use duolo_core::process::{output_within, OneShot, Prompted};
    let argv = ["security", "find-generic-password", "-s", service, "-a", account, "-w"];
    let read = OneShot { argv: argv.iter().map(|s| s.to_string()).collect(), ..Default::default() };
    let (exit, out) = output_within(Prompted::new(&read, None)?, Duration::from_secs(4)).ok()?;
    exit.success().then(|| out.trim().to_string()).filter(|s| !s.is_empty())
}

fn jwt_claims(token: &str) -> Option<Value> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_cursor_usage_summary_and_on_demand() {
        let summary = json!({
            "membershipType": "pro",
            "isUnlimited": false,
            "billingCycleStart": "2026-12-01T00:00:00Z",
            "billingCycleEnd": "2026-12-31T00:00:00Z",
            "individualUsage": {
                "plan": {"enabled": true, "totalPercentUsed": 44.5, "autoPercentUsed": 20.0, "apiPercentUsed": 10.0},
                "onDemand": {"enabled": true, "used": 15, "limit": 100}
            }
        });
        let parsed = parse_usage_summary(&summary);
        assert_eq!(parsed.plan.as_deref(), Some("Pro"));
        assert_eq!(parsed.windows.len(), 3);
        assert_eq!(parsed.windows[0].minutes, 43200);
        assert_eq!(parsed.windows[0].percent, 44.5);
        assert_eq!(parsed.on_demand.as_ref().map(|w| w.percent), Some(15.0));
    }

    #[test]
    fn fetches_current_period_for_unified_plans() {
        let mut stepper = CursorStepper {
            candidates: vec![CursorCandidate {
                cookie: "WorkosCursorSessionToken=sub%3A%3Atok".into(),
                subject: "auth0|user_1".into(),
                email: Some("me@example.com".into()),
            }],
            index: 0,
            stage: Stage::Summary,
            summary_plan: None,
            summary_windows: Vec::new(),
            on_demand: None,
            summary_unlimited: false,
            summary_unified: false,
        };
        let _ = stepper.start();
        let next = stepper.step(StepInput::Http {
            status: 200,
            body: json!({
                "membershipType": "unified_pro",
                "isUnlimited": false,
                "individualUsage": {"plan": {"totalPercentUsed": 0.0}}
            })
            .to_string(),
            retry_after: None,
        });
        let StepAction::Http(req) = next else { panic!("expected CurrentPeriod POST, got {next:?}") };
        assert_eq!(req.url, PERIOD_URL);
        let done = stepper.step(StepInput::Http {
            status: 200,
            body: json!({
                "billingCycleStart": 1_795_000_000u64,
                "billingCycleEnd": 1_795_604_800u64,
                "planUsage": {"totalPercentUsed": 35.0}
            })
            .to_string(),
            retry_after: None,
        });
        let StepAction::Done(report) = done else { panic!("expected Done, got {done:?}") };
        assert_eq!(report.plan.as_deref(), Some("Pro"));
        assert_eq!(report.windows[0].minutes, 10080);
        assert_eq!(report.windows[0].percent, 35.0);
    }
}
