//! Gemini CLI account quota via Google Cloud Code Assist (`loadCodeAssist` -> `retrieveUserQuota`),
//! reading OAuth credentials from `~/.gemini/oauth_creds.json` (or OpenCode's `auth.json`).
//! Credentials are read-only; expired tokens wait for `gemini` to renew them on its next run.

use std::path::PathBuf;
use std::time::Duration;

use super::*;

#[derive(Debug)]
pub(crate) struct Gemini;

const LOAD_ASSIST_URL: &str = "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";
const QUOTA_URL: &str = "https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota";
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const DAY_MINUTES: u32 = 24 * 60;
const WEEK_MINUTES: u32 = 7 * 24 * 60;

impl UsageSource for Gemini {
    fn plan(&self, at: &UsageLocation, now: u64) -> Result<UsagePlan, NoQuery> {
        let (access_token, fallback_project) = read_gemini_token(at, now)?;
        let stepper = GeminiStepper { access_token, fallback_project, now, stage: Stage::LoadAssist };
        Ok(UsagePlan::Steps { email: None, plan: None, renews_at: None, stepper: Box::new(stepper) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    LoadAssist,
    Quota,
}

struct GeminiStepper {
    access_token: String,
    fallback_project: Option<String>,
    now: u64,
    stage: Stage,
}

impl std::fmt::Debug for GeminiStepper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeminiStepper").field("stage", &self.stage).finish_non_exhaustive()
    }
}

impl GeminiStepper {
    fn post(&self, url: &str, body: Value) -> StepAction {
        StepAction::Http(UsageHttpRequest {
            method: HttpMethod::Post,
            url: url.to_string(),
            headers: vec![
                ("Authorization".into(), format!("Bearer {}", self.access_token)),
                ("Accept".into(), "application/json".into()),
            ],
            body: Some(body.to_string()),
            content_type: Some("application/json"),
            timeout: HTTP_TIMEOUT,
        })
    }
}

impl UsageStepper for GeminiStepper {
    fn start(&mut self) -> StepAction {
        self.post(LOAD_ASSIST_URL, serde_json::json!({"metadata": {"ideType": "GEMINI_CLI", "pluginType": "GEMINI"}}))
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        let (status, body, retry_after) = match input {
            StepInput::Http { status, body, retry_after } => (status, body, retry_after),
            StepInput::HttpError(err) => return StepAction::Failed(err),
            _ => return StepAction::Failed("unexpected step input".into()),
        };
        if status == 401 || status == 403 {
            return StepAction::Expired("gemini oauth token refused");
        }
        if status == 429 {
            return StepAction::RateLimited { retry_after, why: "gemini quota rate limited".into() };
        }
        match self.stage {
            Stage::LoadAssist => {
                let project = (200..=299)
                    .contains(&status)
                    .then(|| serde_json::from_str::<Value>(&body).ok())
                    .flatten()
                    .and_then(|v| {
                        v.get("cloudaicompanionProject")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                    })
                    .or_else(|| self.fallback_project.clone());
                let Some(project) = project else {
                    return StepAction::Failed("could not resolve Cloud AI Companion project".into());
                };
                self.stage = Stage::Quota;
                self.post(QUOTA_URL, serde_json::json!({ "project": project }))
            }
            Stage::Quota => {
                if !(200..=299).contains(&status) {
                    return StepAction::Failed(format!("gemini quota answered {status}"));
                }
                let Ok(value) = serde_json::from_str::<Value>(&body) else {
                    return StepAction::Failed("unreadable gemini quota answer".into());
                };
                let report = parse_gemini_quota(&value, self.now);
                if report.windows.is_empty() {
                    return StepAction::Failed("no gemini quota buckets".into());
                }
                StepAction::Done(report)
            }
        }
    }
}

fn read_gemini_token(at: &UsageLocation, now: u64) -> Result<(String, Option<String>), NoQuery> {
    let mut saw_expired = false;
    // 1. Gemini CLI's own oauth_creds.json.
    let gemini_home = at
        .explicit
        .clone()
        // The folder GEMINI_CLI_HOME names has a .gemini folder in it.
        .map(|home| home.join(".gemini"))
        .or_else(|| at.env_var("GEMINI_CLI_HOME").map(|h| PathBuf::from(h).join(".gemini")))
        .unwrap_or_else(|| duolo_core::process::home_dir().join(".gemini"));
    if let Some(creds) = read_json(&gemini_home.join("oauth_creds.json")) {
        if let Some(tok) = creds.get("access_token").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            let exp = creds.get("expiry_date").and_then(Value::as_u64).map(|ms| ms / 1000);
            if exp.is_some_and(|e| e <= now + EXPIRY_MARGIN) {
                saw_expired = true;
            } else {
                return Ok((tok.to_string(), None));
            }
        }
    }

    // 2. Fallback: OpenCode's auth.json google oauth entry (matching Orca). Not for an account added
    // next to the default one, which that sign-in isn't.
    let shared = if at.added { Vec::new() } else { opencode_auth_paths(at) };
    for path in shared {
        let Some(auth) = read_json(&path) else { continue };
        let Some(google) = auth.get("google").filter(|v| v.get("type").and_then(Value::as_str) == Some("oauth")) else {
            continue;
        };
        let Some(tok) = google.get("access").and_then(Value::as_str).filter(|t| !t.is_empty()) else { continue };
        let exp = google.get("expires").and_then(Value::as_u64).map(|ms| ms / 1000);
        if exp.is_some_and(|e| e <= now + EXPIRY_MARGIN) {
            saw_expired = true;
            continue;
        }
        let fallback_project = google
            .get("refresh")
            .and_then(Value::as_str)
            .and_then(|r| r.split('|').nth(1).or_else(|| r.split('|').nth(2)))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        return Ok((tok.to_string(), fallback_project));
    }

    Err(if saw_expired { NoQuery::Expired } else { NoQuery::SignedOut })
}

fn opencode_auth_paths(at: &UsageLocation) -> Vec<PathBuf> {
    let home = duolo_core::process::home_dir();
    let mut paths = Vec::new();
    if let Some(appdata) = at.env_var("APPDATA") {
        paths.push(PathBuf::from(appdata).join("opencode/auth.json"));
    }
    if let Some(xdg) = at.env_var("XDG_DATA_HOME") {
        paths.push(PathBuf::from(xdg).join("opencode/auth.json"));
    }
    paths.push(home.join(".local/share/opencode/auth.json"));
    paths.push(home.join("Library/Application Support/opencode/auth.json"));
    paths
}

fn parse_gemini_quota(body: &Value, now: u64) -> UsageReport {
    let items = body.as_array().or_else(|| body.get("buckets").and_then(Value::as_array));
    let mut best: Vec<(i64, Option<u64>, bool, String, f64)> = Vec::new();
    for item in items.into_iter().flatten() {
        let Some(rem) = item.get("remainingFraction").and_then(Value::as_f64).filter(|v| v.is_finite()) else {
            continue;
        };
        let percent = ((1.0 - rem) * 100.0).round().clamp(0.0, 100.0);
        let resets_at = item.get("resetTime").and_then(Value::as_str).and_then(parse_time);
        let model_id = item.get("modelId").and_then(Value::as_str).unwrap_or_default();
        let (known, label) = humanize_model(model_id);
        let key_pct = percent as i64;
        // Deduplicate buckets sharing the same (percent, resets_at), preferring known names then shorter labels.
        if let Some(slot) = best.iter_mut().find(|(p, r, _, _, _)| *p == key_pct && *r == resets_at) {
            let better = (known && !slot.2) || (known == slot.2 && label.len() < slot.3.len());
            if better {
                *slot = (key_pct, resets_at, known, label, percent);
            }
        } else {
            best.push((key_pct, resets_at, known, label, percent));
        }
    }
    let windows = best
        .into_iter()
        .map(|(_, resets_at, _, label, percent)| {
            // Code Assist quotas reset daily (24h); use weekly if a bucket resets more than 24h out.
            let minutes = match resets_at {
                Some(at) if at > now.saturating_add(u64::from(DAY_MINUTES) * 60 + 300) => WEEK_MINUTES,
                _ => DAY_MINUTES,
            };
            UsageWindow { minutes, percent, resets_at, model: (!label.is_empty()).then_some(label) }
        })
        .collect();
    UsageReport { windows, ..UsageReport::default() }
}

fn humanize_model(model_id: &str) -> (bool, String) {
    let known = match model_id {
        "gemini-3.1-pro" | "gemini-3.1-pro-preview" => Some("3.1 Pro"),
        "gemini-3-pro" | "gemini-3-pro-preview" => Some("3 Pro"),
        "gemini-3-flash" | "gemini-3-flash-preview" => Some("3 Flash"),
        "gemini-2.5-pro" => Some("2.5 Pro"),
        "gemini-2.5-flash" => Some("2.5 Flash"),
        "gemini-2.5-flash-lite" => Some("2.5 Flash Lite"),
        "gemini-2.0-flash" => Some("2.0 Flash"),
        _ => None,
    };
    if let Some(name) = known {
        return (true, name.to_string());
    }
    let stripped = model_id.trim().strip_prefix("gemini-").unwrap_or(model_id.trim());
    let pretty = stripped
        .split('-')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut chars = p.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    (false, pretty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_deduplicates_gemini_buckets() {
        let body = json!({
            "buckets": [
                {"modelId": "gemini-2.5-pro", "remainingFraction": 0.65, "resetTime": "2026-12-17T18:00:00Z"},
                {"modelId": "gemini-2.5-pro-exp-03-25", "remainingFraction": 0.65, "resetTime": "2026-12-17T18:00:00Z"},
                {"modelId": "gemini-2.5-flash", "remainingFraction": 0.90, "resetTime": "2026-12-17T18:00:00Z"}
            ]
        });
        let now = parse_time("2026-12-17T06:00:00Z").unwrap();
        let report = parse_gemini_quota(&body, now);
        assert_eq!(report.windows.len(), 2);
        assert_eq!(report.windows[0].minutes, DAY_MINUTES);
        assert_eq!(report.windows[0].model.as_deref(), Some("2.5 Pro"));
        assert_eq!(report.windows[0].percent, 35.0);
        assert_eq!(report.windows[1].minutes, DAY_MINUTES);
        assert_eq!(report.windows[1].model.as_deref(), Some("2.5 Flash"));
        assert_eq!(report.windows[1].percent, 10.0);
    }

    #[test]
    fn drives_load_assist_then_quota() {
        let now = parse_time("2026-12-17T06:00:00Z").unwrap();
        let mut stepper =
            GeminiStepper { access_token: "tok".into(), fallback_project: None, now, stage: Stage::LoadAssist };
        let StepAction::Http(first) = stepper.start() else { panic!("expected Http") };
        assert_eq!(first.url, LOAD_ASSIST_URL);
        let next = stepper.step(StepInput::Http {
            status: 200,
            body: r#"{"cloudaicompanionProject":"proj-1"}"#.into(),
            retry_after: None,
        });
        let StepAction::Http(second) = next else { panic!("expected quota Http") };
        assert_eq!(second.url, QUOTA_URL);
        let done = stepper.step(StepInput::Http {
            status: 200,
            body: r#"{"buckets":[{"modelId":"gemini-2.5-pro","remainingFraction":0.8,"resetTime":"2026-12-17T18:00:00Z"}]}"#.into(),
            retry_after: None,
        });
        let StepAction::Done(report) = done else { panic!("expected Done") };
        assert_eq!(report.windows[0].percent, 20.0);
    }
}
