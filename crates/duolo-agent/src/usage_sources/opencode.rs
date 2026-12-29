//! OpenCode Go account quota via `GET https://opencode.ai/zen/go/v1/usage`, resolving API keys
//! from OpenCode's V2 SQLite `credential` table, `OPENCODE_AUTH_CONTENT`, `auth.json`, or
//! `OPENCODE_API_KEY` (matching Orca's keyed OpenCode Go path). With a cookie of opencode.ai saved in Settings instead,
//! the console's own numbers and the prepaid balance ([`Console`]).

use std::path::PathBuf;
use std::time::Duration;

use super::*;

#[derive(Debug)]
pub(crate) struct OpenCode;

const OPENCODE_GO_USAGE: &str = "https://opencode.ai/zen/go/v1/usage";
const WEEK_MINUTES: u32 = 7 * 24 * 60;
const MONTH_MINUTES: u32 = 30 * 24 * 60;

impl UsageSource for OpenCode {
    fn plan(&self, at: &UsageLocation, now: u64) -> Result<UsagePlan, NoQuery> {
        let cookie = at.saved("OPENCODE_COOKIE").filter(|_| at.saved("OPENCODE_API_KEY").is_none());
        let Some(cookie) = cookie else { return self.query(at, now).map(UsagePlan::Http) };
        let cookie = auth_cookies(&cookie).ok_or(NoQuery::SignedOut)?;
        let workspaces = at.saved("OPENCODE_WORKSPACE").filter(|id| is_workspace(id)).map(|id| vec![id]);
        let stepper = Console { cookie, workspaces, current: String::new(), windows: Vec::new(), asked: Asked::Orgs };
        Ok(UsagePlan::Steps { email: None, plan: None, renews_at: None, stepper: Box::new(stepper) })
    }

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
    // The one the user saved for this.
    if let Some(key) = at.saved("OPENCODE_API_KEY") {
        return Some((key, None));
    }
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
    at.dir().join("opencode")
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
    // An added account's may be the default one's, for its conversations: the sign-in in it isn't this account's.
    if let Some(override_db) = at.env_var("OPENCODE_DB").filter(|_| !at.added) {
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

const CONSOLE: &str = "https://opencode.ai/console";
/// The workspaces asked in one reading.
const WORKSPACES: usize = 3;

/// Only the cookies that sign in to the console, of whatever the user pasted: a whole `Cookie` header, or one value.
fn auth_cookies(pasted: &str) -> Option<String> {
    const NAMES: [&str; 3] = ["auth", "__Host-auth", "__Host-console_session"];
    let pasted = pasted.strip_prefix("Cookie:").unwrap_or(pasted).trim();
    let pairs: Vec<String> = pasted
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(name, value)| NAMES.contains(name) && !value.is_empty())
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    if !pairs.is_empty() {
        return Some(pairs.join("; "));
    }
    // A sealed value is the older cookie's.
    if pasted.starts_with("Fe26.2**") && !pasted.contains(';') {
        return Some(format!("auth={pasted}"));
    }
    let bare = !pasted.is_empty() && pasted.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c));
    bare.then(|| format!("__Host-console_session={pasted}"))
}

fn is_workspace(id: &str) -> bool {
    id.split_once('_').is_some_and(|(kind, rest)| {
        matches!(kind, "org" | "wrk" | "wk") && !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

enum Asked {
    Orgs,
    Status,
    Billing,
}

/// The console's API, which the user's browser session opens: the workspaces, then each one's plan and balance until one
/// has either.
struct Console {
    cookie: String,
    /// Those left to ask; None until they are known.
    workspaces: Option<Vec<String>>,
    current: String,
    windows: Vec<UsageWindow>,
    asked: Asked,
}

// The cookie must never appear in debug output.
impl std::fmt::Debug for Console {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Console").finish_non_exhaustive()
    }
}

impl Console {
    fn get(&mut self, asked: Asked, path: &str, seconds: u64) -> StepAction {
        self.asked = asked;
        let mut headers = vec![
            ("Cookie".into(), self.cookie.clone()),
            ("Accept".into(), "application/json".into()),
            ("Origin".into(), "https://opencode.ai".into()),
            ("Referer".into(), CONSOLE.into()),
        ];
        if !self.current.is_empty() {
            headers.push(("x-org-id".into(), self.current.clone()));
        }
        StepAction::Http(UsageHttpRequest {
            method: HttpMethod::Get,
            url: format!("{CONSOLE}/api/{path}"),
            headers,
            body: None,
            content_type: None,
            timeout: Duration::from_secs(seconds),
        })
    }

    fn next_workspace(&mut self) -> StepAction {
        let Some(left) = self.workspaces.as_mut().filter(|left| !left.is_empty()) else {
            return StepAction::Failed("no workspace with a plan or a balance".into());
        };
        self.current = left.remove(0);
        self.get(Asked::Status, "go/status", 12)
    }
}

impl UsageStepper for Console {
    fn start(&mut self) -> StepAction {
        match self.workspaces {
            Some(_) => self.next_workspace(),
            None => self.get(Asked::Orgs, "orgs", 12),
        }
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        let body = match input {
            StepInput::Http { status: 401 | 403, .. } if !matches!(self.asked, Asked::Billing) => {
                return StepAction::SignedOut("the cookie was refused")
            }
            StepInput::Http { status: 429, retry_after, .. } if !matches!(self.asked, Asked::Billing) => {
                return StepAction::RateLimited { retry_after, why: "too many requests".into() }
            }
            StepInput::Http { status, body, .. } if (200..=299).contains(&status) => serde_json::from_str(&body).ok(),
            // The balance is an extra: without it, what the plan has left still counts.
            _ if matches!(self.asked, Asked::Billing) => None,
            StepInput::Http { status, .. } => return StepAction::Failed(format!("answered {status}")),
            StepInput::HttpError(err) => return StepAction::Failed(err),
            _ => return StepAction::Failed("unexpected step input".into()),
        };
        let body: Value = body.unwrap_or_default();
        match self.asked {
            Asked::Orgs => {
                let ids = body.as_array().into_iter().flatten().filter_map(|org| org["id"].as_str());
                let ids = ids.filter(|id| is_workspace(id)).take(WORKSPACES).map(str::to_string);
                self.workspaces = Some(ids.collect());
                self.next_workspace()
            }
            Asked::Status => {
                self.windows = meters(&body["access"]["meters"]);
                self.get(Asked::Billing, "billing/status", 5)
            }
            Asked::Billing => {
                let extra = balance(&body).map(|balance| Extra::Balance { currency: "USD".into(), balance });
                let windows = std::mem::take(&mut self.windows);
                if windows.is_empty() && extra.is_none() {
                    return self.next_workspace();
                }
                let plan = (!windows.is_empty()).then(|| "Go".to_string());
                StepAction::Done(UsageReport { windows, extra, plan, ..UsageReport::default() })
            }
        }
    }
}

/// A number, or one written as text (the console's amounts).
fn amount(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.trim().parse().ok()).filter(|v: &f64| v.is_finite())
}

fn meters(meters: &Value) -> Vec<UsageWindow> {
    [("fiveHour", 300), ("week", WEEK_MINUTES), ("month", MONTH_MINUTES)]
        .into_iter()
        .filter_map(|(name, minutes)| {
            let meter = &meters[name];
            let limit = amount(&meter["limitMicroCents"]).filter(|limit| *limit > 0.0)?;
            let percent = (amount(&meter["usedMicroCents"])? / limit * 100.0).clamp(0.0, 100.0);
            let resets_at = meter["resetsAt"].as_str().and_then(parse_time);
            Some(UsageWindow { minutes, percent, resets_at, model: None })
        })
        .collect()
}

/// The prepaid balance in dollars.
fn balance(body: &Value) -> Option<f64> {
    if body["billingMode"] != "prepaid" || body["mode"] != "pay-as-you-go" {
        return None;
    }
    amount(&body["balanceMicroCents"]).map(|micro_cents| micro_cents / 100_000_000.0)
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
        std::fs::create_dir(dir.path().join("opencode")).unwrap();
        let auth = r#"{"opencode-go":{"type":"api","key":"oc-secret"}}"#;
        std::fs::write(dir.path().join("opencode/auth.json"), auth).unwrap();
        let at = UsageLocation {
            explicit: Some(dir.path().to_path_buf()),
            default: dir.path().to_path_buf(),
            command: "opencode".into(),
            args: Vec::new(),
            added: false,
            env: Vec::new(),
            env_remove: Vec::new(),
            saved: Vec::new(),
        };
        let q = OpenCode.query(&at, 0).unwrap();
        assert_eq!(q.url, OPENCODE_GO_USAGE);
        assert!(!format!("{q:?}").contains("oc-secret"));

        // An added account runs on the default one's database: not on the key in it.
        let shared = dir.path().join("shared.db");
        let conn = rusqlite::Connection::open(&shared).unwrap();
        conn.execute_batch(
            "CREATE TABLE credential (integration_id TEXT, value TEXT, active INTEGER, time_updated INTEGER);
             INSERT INTO credential VALUES ('opencode-go', '{\"key\":\"theirs\"}', 1, 1);",
        )
        .unwrap();
        let env = vec![("OPENCODE_DB".to_string(), shared.display().to_string())];
        let default = UsageLocation { env, ..at };
        assert_eq!(resolve_api_key(&default).unwrap().0, "theirs");
        let added = UsageLocation { added: true, ..default };
        assert_eq!(resolve_api_key(&added).unwrap().0, "oc-secret");
    }

    #[test]
    fn the_console_is_asked_with_the_sign_in_cookies_only() {
        assert_eq!(
            auth_cookies("Cookie: a=1; auth=x; __Host-console_session=y").as_deref(),
            Some("auth=x; __Host-console_session=y")
        );
        assert_eq!(auth_cookies("Fe26.2**seal*x").as_deref(), Some("auth=Fe26.2**seal*x"));
        assert_eq!(auth_cookies("abc.DEF-1").as_deref(), Some("__Host-console_session=abc.DEF-1"));
        assert_eq!(auth_cookies("theme=dark; other=1"), None);
    }

    #[test]
    fn the_console_gives_the_first_workspace_with_a_plan_or_a_balance() {
        let ok = |body: Value| StepInput::Http { status: 200, body: body.to_string(), retry_after: None };
        let mut console = Console {
            cookie: "auth=secret".into(),
            workspaces: None,
            current: String::new(),
            windows: Vec::new(),
            asked: Asked::Orgs,
        };
        let next = |action: StepAction| match action {
            StepAction::Http(request) => {
                assert!(!format!("{request:?}").contains("secret"));
                let org = request.headers.iter().find(|(name, _)| name == "x-org-id").map(|(_, id)| id.clone());
                (request.url.trim_start_matches(CONSOLE).to_string(), org.unwrap_or_default())
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(next(console.start()), ("/api/orgs".into(), String::new()));
        let orgs = json!([{"id": "wrk_1"}, {"id": "../x"}, {"id": "org_2"}]);
        assert_eq!(next(console.step(ok(orgs))), ("/api/go/status".into(), "wrk_1".into()));
        assert_eq!(next(console.step(ok(json!({"access": null})))).0, "/api/billing/status");
        let failed = StepInput::Http { status: 500, body: String::new(), retry_after: None };
        assert_eq!(next(console.step(failed)), ("/api/go/status".into(), "org_2".into()));
        let meter =
            |used: &str| json!({"usedMicroCents": used, "limitMicroCents": "200", "resetsAt": "2026-12-30T00:00:00Z"});
        console.step(ok(json!({"access": {"meters": {"fiveHour": meter("50"), "week": meter("200")}}})));
        let billing = json!({"billingMode": "prepaid", "mode": "pay-as-you-go", "balanceMicroCents": "1250000000"});
        let StepAction::Done(report) = console.step(ok(billing)) else { panic!() };
        assert_eq!(report.windows.iter().map(|w| w.percent).collect::<Vec<_>>(), [25.0, 100.0]);
        assert_eq!(report.extra, Some(Extra::Balance { currency: "USD".into(), balance: 12.5 }));
    }

    /// `OPENCODE_AUTH_CONTENT` among the user's variables is the default account's sign-in, not an added one's.
    #[test]
    fn an_added_account_is_read_with_its_own_key_whatever_the_environment_holds() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("2");
        std::fs::create_dir_all(own.join("opencode")).unwrap();
        std::fs::write(own.join("opencode/auth.json"), r#"{"opencode-go":{"type":"api","key":"own"}}"#).unwrap();
        let theirs = r#"{"opencode-go":{"type":"api","key":"theirs"}}"#;
        let mut settings = duolo_core::Settings::default();
        let given = [("OPENCODE_AUTH_CONTENT".to_string(), theirs.to_string())];
        settings.agent_env.insert("opencode".into(), given.into());
        let set = settings.env_for("opencode");
        let plugin = crate::Registry::builtin().get(&duolo_core::AgentKind("opencode".into())).unwrap().clone();
        let key = |account: &crate::Account| {
            resolve_api_key(&plugin.usage_location(&crate::Home::User, account, &set).unwrap()).unwrap().0
        };
        assert_eq!(key(&crate::Account::default_account()), "theirs");
        assert_eq!(key(&crate::Account { dir: Some(own), source: crate::AccountSource::Duolo }), "own");
    }
}
