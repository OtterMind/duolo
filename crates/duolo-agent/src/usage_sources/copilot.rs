//! GitHub Copilot CLI quota via `gh api /copilot_internal/user`, with fallback to Copilot CLI's
//! local `copilot-user-cache.json` (matching Orca's Copilot provider).

use std::path::PathBuf;
use std::time::Duration;

use duolo_core::process::OneShot;

use super::*;

#[derive(Debug)]
pub(crate) struct Copilot;

const GH_TIMEOUT: Duration = Duration::from_secs(8);
const MONTH_MINUTES: u32 = 30 * 24 * 60;
const MAX_CACHE_AGE_SECS: u64 = 7 * 24 * 60 * 60;

impl UsageSource for Copilot {
    fn plan(&self, at: &UsageLocation, now: u64) -> Result<UsagePlan, NoQuery> {
        let Some((login, host)) = read_expected_login(at) else {
            return Err(NoQuery::SignedOut);
        };
        let cache_paths = cache_candidates(at);
        let stepper = CopilotStepper { login: login.clone(), host, env: at.env.clone(), cache_paths, now };
        Ok(UsagePlan::Steps { email: Some(login), plan: None, renews_at: None, stepper: Box::new(stepper) })
    }
}

#[derive(Debug)]
struct CopilotStepper {
    login: String,
    host: String,
    env: Vec<(String, String)>,
    cache_paths: Vec<PathBuf>,
    now: u64,
}

impl UsageStepper for CopilotStepper {
    fn start(&mut self) -> StepAction {
        let mut argv = vec!["gh".to_string(), "api".into(), "/copilot_internal/user".into()];
        if !self.host.eq_ignore_ascii_case("github.com") {
            argv.push("--hostname".into());
            argv.push(self.host.clone());
        }
        let mut env = self.env.clone();
        env.push(("GH_HOST".into(), self.host.clone()));
        StepAction::Command(Box::new(UsageCommandRequest {
            command: OneShot { argv, env, ..Default::default() },
            timeout: GH_TIMEOUT,
        }))
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        let live_error = match input {
            StepInput::Command { success: true, stdout, .. } => {
                if let Ok(body) = serde_json::from_str::<Value>(stdout.trim()) {
                    let resp_login = body.get("login").and_then(Value::as_str).unwrap_or_default();
                    if resp_login.eq_ignore_ascii_case(&self.login) {
                        let report = parse_copilot_user(&body);
                        if !report.windows.is_empty() {
                            return StepAction::Done(report);
                        }
                    }
                    "gh account did not match copilot login".to_string()
                } else {
                    "unreadable gh api response".to_string()
                }
            }
            StepInput::Command { success: false, stdout, stderr } => {
                let lower = format!("{stdout}\n{stderr}").to_ascii_lowercase();
                if lower.contains("not logged") || lower.contains("auth login") || lower.contains("401") {
                    "gh not signed in".to_string()
                } else {
                    "gh api /copilot_internal/user failed".to_string()
                }
            }
            StepInput::CommandError(err) => err,
            _ => "unexpected step input".to_string(),
        };

        if let Some(report) = read_cached_usage(&self.cache_paths, &self.login, &self.host, self.now) {
            return StepAction::Done(report);
        }
        StepAction::Failed(live_error)
    }
}

/// Read `{ login, host }` from Copilot CLI's `config.json` (JSONC).
fn read_expected_login(at: &UsageLocation) -> Option<(String, String)> {
    let mut candidates = Vec::new();
    if let Some(dir) = at.env_var("COPILOT_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
        candidates.push(dir.join("config.json"));
    }
    let default_dir = at.explicit.clone().unwrap_or_else(|| at.home_dir().join(".copilot"));
    candidates.push(default_dir.join("config.json"));
    #[cfg(target_os = "linux")]
    if let Some(xdg) = at.env_var("XDG_CONFIG_HOME") {
        candidates.push(PathBuf::from(xdg).join("copilot/config.json"));
    }
    for path in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else { continue };
        let stripped = strip_jsonc(&raw);
        let Ok(cfg) = serde_json::from_str::<Value>(&stripped) else { continue };
        let user = cfg
            .get("lastLoggedInUser")
            .or_else(|| cfg.get("loggedInUsers").and_then(Value::as_array).and_then(|a| a.first()))
            .or_else(|| cfg.get("logged_in_users").and_then(Value::as_array).and_then(|a| a.first()));
        let Some(user) = user else { continue };
        let Some(login) = user.get("login").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let host =
            user.get("host").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("github.com");
        return Some((login.to_string(), normalize_host(host)));
    }
    None
}

fn cache_candidates(at: &UsageLocation) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = at.env_var("COPILOT_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
        paths.push(dir.join("copilot-user-cache.json"));
    }
    let home = at.home_dir();
    if let Some(cache) = at.env_var("XDG_CACHE_HOME") {
        paths.push(PathBuf::from(cache).join("copilot/copilot-user-cache.json"));
    }
    #[cfg(target_os = "macos")]
    if !at.is_isolated() {
        paths.push(home.join("Library/Caches/copilot/copilot-user-cache.json"));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = at.env_var("LOCALAPPDATA") {
            paths.push(PathBuf::from(local).join("copilot/copilot-user-cache.json"));
        }
        paths.push(home.join("AppData/Local/copilot/copilot-user-cache.json"));
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        paths.push(home.join(".cache/copilot/copilot-user-cache.json"));
    }
    paths
}

fn read_cached_usage(paths: &[PathBuf], login: &str, host: &str, now: u64) -> Option<UsageReport> {
    for path in paths {
        let Some(cache) = read_json(path) else { continue };
        let retrieved = cache.get("retrievedAt").and_then(|v| match v {
            Value::Number(n) => n.as_u64().map(|t| if t > 100_000_000_000 { t / 1000 } else { t }),
            Value::String(s) => parse_time(s),
            _ => None,
        });
        if retrieved.is_some_and(|at| now.saturating_sub(at) > MAX_CACHE_AGE_SECS) {
            continue;
        }
        let response = cache.get("response").unwrap_or(&cache);
        let resp_login = response.get("login").and_then(Value::as_str).unwrap_or_default();
        if !resp_login.eq_ignore_ascii_case(login) {
            continue;
        }
        if let Some(api) = response.pointer("/endpoints/api").and_then(Value::as_str) {
            if !api_host_matches(api, host) {
                continue;
            }
        }
        let report = parse_copilot_user(response);
        if report.windows.is_empty() {
            continue;
        }
        // Only serve cached readings whose quota window has not already reset.
        if report.windows.iter().any(|w| w.resets_at.is_some_and(|r| r <= now)) {
            continue;
        }
        return Some(report);
    }
    None
}

fn normalize_host(raw: &str) -> String {
    raw.trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("github.com")
        .to_ascii_lowercase()
}

fn api_host_matches(api_url: &str, expected_host: &str) -> bool {
    let api_host = normalize_host(api_url);
    let expected = normalize_host(expected_host);
    api_host == expected || api_host == format!("api.{expected}")
}

fn parse_copilot_user(body: &Value) -> UsageReport {
    let resets_at = body
        .get("quota_reset_date_utc")
        .or_else(|| body.get("quota_reset_date"))
        .and_then(Value::as_str)
        .and_then(parse_time);
    let mut windows = Vec::new();
    if let Some(snaps) = body.get("quota_snapshots").and_then(Value::as_object) {
        for (key, label) in [("premium_interactions", "Premium"), ("chat", "Chat"), ("completions", "Completions")] {
            let Some(snap) = snaps.get(key).filter(|v| v.is_object()) else { continue };
            if let Some(percent) = snapshot_used_percent(snap) {
                windows.push(UsageWindow { minutes: MONTH_MINUTES, percent, resets_at, model: Some(label.into()) });
            }
        }
    }
    let plan = normalize_plan(
        body.get("access_type_sku").and_then(Value::as_str),
        body.get("copilot_plan").and_then(Value::as_str),
    );
    let email = body.get("login").and_then(Value::as_str).map(String::from);
    UsageReport { windows, plan, email, ..UsageReport::default() }
}

fn snapshot_used_percent(snap: &Value) -> Option<f64> {
    let unlimited = snap.get("unlimited").and_then(Value::as_bool).unwrap_or(false);
    let has_quota = snap.get("has_quota").and_then(Value::as_bool);
    if unlimited {
        // Exhausted org budget reports unlimited=true with has_quota=false.
        return Some(if has_quota == Some(false) { 100.0 } else { 0.0 });
    }
    let entitlement = snap.get("entitlement").and_then(Value::as_f64);
    if entitlement == Some(0.0) {
        return None;
    }
    if let Some(rem) = snap.get("percent_remaining").and_then(Value::as_f64).filter(|v| v.is_finite()) {
        return Some(((100.0 - rem) * 10.0).round() / 10.0).map(|v| v.clamp(0.0, 100.0));
    }
    let ent = entitlement.filter(|v| *v > 0.0)?;
    let rem = snap
        .get("remaining")
        .or_else(|| snap.get("quota_remaining"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())?;
    Some((((ent - rem) / ent * 100.0) * 10.0).round() / 10.0).map(|v| v.clamp(0.0, 100.0))
}

fn normalize_plan(sku: Option<&str>, plan: Option<&str>) -> Option<String> {
    if sku == Some("free_limited_copilot") {
        return Some("Free".into());
    }
    match plan?.trim().to_ascii_lowercase().as_str() {
        "individual_max" | "copilot_max" => Some("Max".into()),
        "individual_pro_plus" | "copilot_pro_plus" => Some("Pro+".into()),
        "individual_pro" | "individual" | "copilot_pro" => Some("Pro".into()),
        "individual_free" | "free" => Some("Free".into()),
        "business" | "copilot_for_business" => Some("Business".into()),
        "enterprise" | "copilot_for_enterprise" => Some("Enterprise".into()),
        other if !other.is_empty() => plan_name(other),
        _ => None,
    }
}

/// Strip `//` line comments from JSONC while leaving strings intact.
fn strip_jsonc(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_str = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == '/' && chars.peek() == Some(&'/') {
            for next in chars.by_ref() {
                if next == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_copilot_user_quotas_and_plan() {
        let body = json!({
            "login": "octocat",
            "copilot_plan": "individual_pro",
            "quota_reset_date_utc": "2027-01-01T00:00:00Z",
            "quota_snapshots": {
                "premium_interactions": {"entitlement": 300, "remaining": 225, "percent_remaining": 75.0, "unlimited": false},
                "chat": {"unlimited": true, "has_quota": true},
                "completions": {"entitlement": 0}
            }
        });
        let report = parse_copilot_user(&body);
        assert_eq!(report.plan.as_deref(), Some("Pro"));
        assert_eq!(report.email.as_deref(), Some("octocat"));
        assert_eq!(report.windows.len(), 2);
        assert_eq!(report.windows[0].model.as_deref(), Some("Premium"));
        assert_eq!(report.windows[0].percent, 25.0);
        assert_eq!(report.windows[1].model.as_deref(), Some("Chat"));
        assert_eq!(report.windows[1].percent, 0.0);
    }

    #[test]
    fn falls_back_to_local_user_cache_when_gh_fails() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("copilot-user-cache.json");
        let now = 1_795_000_000u64;
        std::fs::write(
            &cache,
            json!({
                "retrievedAt": now - 60,
                "response": {
                    "login": "octocat",
                    "copilot_plan": "individual_pro_plus",
                    "endpoints": {"api": "https://api.github.com"},
                    "quota_reset_date_utc": "2027-01-01T00:00:00Z",
                    "quota_snapshots": {
                        "premium_interactions": {"entitlement": 1500, "percent_remaining": 80.0, "unlimited": false}
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let mut stepper = CopilotStepper {
            login: "octocat".into(),
            host: "github.com".into(),
            env: Vec::new(),
            cache_paths: vec![cache],
            now,
        };
        let _ = stepper.start();
        let outcome =
            stepper.step(StepInput::Command { success: false, stdout: String::new(), stderr: "not logged in".into() });
        let StepAction::Done(report) = outcome else { panic!("expected cached Done, got {outcome:?}") };
        assert_eq!(report.plan.as_deref(), Some("Pro+"));
        assert_eq!(report.windows[0].percent, 20.0);
    }
}
