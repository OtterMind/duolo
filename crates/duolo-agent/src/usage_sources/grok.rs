//! Grok Build (`grok`) account quota: supports both Grok Build 2.0 (`cursor::session` via
//! `grok usage --json`) and xAI OAuth billing (`GET <base>/billing?format=credits` with fallback
//! `GET <base>/billing`), matching Orca's Grok provider.

use std::path::PathBuf;
use std::time::Duration;

use duolo_core::process::OneShot;

use super::*;

#[derive(Debug)]
pub(crate) struct Grok;

const DEFAULT_BASE_URL: &str = "https://cli-chat-proxy.grok.com/v1";
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const HELP_TIMEOUT: Duration = Duration::from_secs(3);
const CLI_TIMEOUT: Duration = Duration::from_secs(8);
const WEEK_MINUTES: u32 = 7 * 24 * 60;
const MONTH_MINUTES: u32 = 30 * 24 * 60;
const FRESH_MARGIN_SECS: u64 = 5 * 60;

impl UsageSource for Grok {
    fn plan(&self, at: &UsageLocation, now: u64) -> Result<UsagePlan, NoQuery> {
        let grok_home = at
            .explicit
            .clone()
            .or_else(|| at.env_var("GROK_HOME").map(PathBuf::from))
            .unwrap_or_else(|| at.home_dir().join(".grok"));
        let auth = read_json(&grok_home.join("auth.json")).ok_or(NoQuery::SignedOut)?;
        let map = auth.as_object().ok_or(NoQuery::SignedOut)?;

        let cursor_entry = map.get("cursor::session").filter(|v| has_key(v));
        let cursor_fresh = cursor_entry.is_some_and(|v| is_fresh(v, now));

        let xai_entry = map
            .iter()
            .filter(|(k, v)| (*k == "https://auth.x.ai" || k.starts_with("https://auth.x.ai::")) && has_key(v))
            .max_by_key(|(_, v)| is_fresh(v, now))
            .or_else(|| {
                map.iter().filter(|(k, v)| *k != "cursor::session" && has_key(v)).max_by_key(|(_, v)| is_fresh(v, now))
            })
            .map(|(_, v)| v);
        let xai_fresh = xai_entry.is_some_and(|v| is_fresh(v, now));

        // Prefer Grok Build 2.0 CLI usage when cursor::session is the active/only fresh login.
        if (cursor_fresh && !xai_fresh) || (cursor_entry.is_some() && xai_entry.is_none()) {
            let command = if at.command.is_empty() { "grok".to_string() } else { at.command.clone() };
            let mut env = at.env.clone();
            env.push(("GROK_HOME".into(), grok_home.display().to_string()));
            let stepper = GrokCliStepper { command, env, checked_help: false };
            return Ok(UsagePlan::Steps { email: None, plan: None, renews_at: None, stepper: Box::new(stepper) });
        }

        let Some(entry) = xai_entry else {
            return Err(NoQuery::SignedOut);
        };
        if !xai_fresh {
            return Err(NoQuery::Expired);
        }
        let token = entry.get("key").and_then(Value::as_str).ok_or(NoQuery::SignedOut)?.to_string();
        let user_id = entry.get("user_id").and_then(Value::as_str).map(String::from);
        let email = entry.get("email").and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
        let base_url = at
            .env_var("GROK_CLI_CHAT_PROXY_BASE_URL")
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
            .trim_end_matches('/')
            .to_string();

        let stepper = GrokHttpStepper { base_url, token, user_id, tried_fallback: false };
        Ok(UsagePlan::Steps { email, plan: None, renews_at: None, stepper: Box::new(stepper) })
    }
}

fn has_key(entry: &Value) -> bool {
    entry.get("key").and_then(Value::as_str).is_some_and(|k| !k.trim().is_empty())
}

fn is_fresh(entry: &Value, now: u64) -> bool {
    match entry.get("expires_at").and_then(Value::as_str).and_then(parse_time) {
        Some(exp) => exp > now + FRESH_MARGIN_SECS,
        None => true,
    }
}

#[derive(Debug)]
struct GrokCliStepper {
    command: String,
    env: Vec<(String, String)>,
    checked_help: bool,
}

impl UsageStepper for GrokCliStepper {
    fn start(&mut self) -> StepAction {
        StepAction::Command(Box::new(UsageCommandRequest {
            command: OneShot {
                argv: vec![self.command.clone(), "--help".into()],
                env: self.env.clone(),
                ..Default::default()
            },
            timeout: HELP_TIMEOUT,
        }))
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        let (success, stdout, stderr) = match input {
            StepInput::Command { success, stdout, stderr } => (success, stdout, stderr),
            StepInput::CommandError(err) => return StepAction::Failed(err),
            _ => return StepAction::Failed("unexpected step input".into()),
        };
        if !self.checked_help {
            self.checked_help = true;
            if !help_lists_subcommand(&format!("{stdout}\n{stderr}"), "usage") {
                return StepAction::Failed("installed grok version does not support `grok usage`".into());
            }
            return StepAction::Command(Box::new(UsageCommandRequest {
                command: OneShot {
                    argv: vec![self.command.clone(), "usage".into(), "--json".into()],
                    env: self.env.clone(),
                    ..Default::default()
                },
                timeout: CLI_TIMEOUT,
            }));
        }
        let lower = format!("{stdout}\n{stderr}").to_ascii_lowercase();
        if !success
            && (lower.contains("not logged in") || lower.contains("not signed in") || lower.contains("unauthorized"))
        {
            return StepAction::SignedOut("not signed in");
        }
        let Ok(body) = serde_json::from_str::<Value>(stdout.trim()) else {
            return StepAction::Failed(if success {
                "unreadable grok usage output".into()
            } else {
                "grok usage failed".into()
            });
        };
        parse_grok_cli(&body)
    }
}

fn parse_grok_cli(body: &Value) -> StepAction {
    if body.get("status").and_then(Value::as_str) != Some("ok") {
        return StepAction::Failed("grok usage unavailable".into());
    }
    let Some(percent) = body.get("usedPercent").and_then(Value::as_f64).filter(|v| v.is_finite()) else {
        return StepAction::Failed("missing usedPercent in grok usage".into());
    };
    let minutes = match body.get("period").and_then(Value::as_str) {
        Some("monthly") => MONTH_MINUTES,
        _ => WEEK_MINUTES,
    };
    let resets_at = body.get("resetsAt").and_then(Value::as_str).and_then(parse_time);
    let plan = body.get("plan").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    StepAction::Done(UsageReport {
        windows: vec![UsageWindow { minutes, percent: percent.clamp(0.0, 100.0), resets_at, model: None }],
        plan,
        ..UsageReport::default()
    })
}

struct GrokHttpStepper {
    base_url: String,
    token: String,
    user_id: Option<String>,
    tried_fallback: bool,
}

impl std::fmt::Debug for GrokHttpStepper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrokHttpStepper").field("base_url", &self.base_url).finish_non_exhaustive()
    }
}

impl GrokHttpStepper {
    fn request(&self, path: &str) -> StepAction {
        let mut headers = vec![
            ("Authorization".into(), format!("Bearer {}", self.token)),
            ("X-XAI-Token-Auth".into(), "xai-grok-cli".into()),
            ("Accept".into(), "application/json".into()),
        ];
        if let Some(uid) = &self.user_id {
            headers.push(("x-userid".into(), uid.clone()));
        }
        StepAction::Http(UsageHttpRequest {
            method: HttpMethod::Get,
            url: format!("{}{path}", self.base_url),
            headers,
            body: None,
            content_type: None,
            timeout: HTTP_TIMEOUT,
        })
    }
}

impl UsageStepper for GrokHttpStepper {
    fn start(&mut self) -> StepAction {
        self.request("/billing?format=credits")
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        let (status, body, retry_after) = match input {
            StepInput::Http { status, body, retry_after } => (status, body, retry_after),
            StepInput::HttpError(err) => return StepAction::Failed(err),
            _ => return StepAction::Failed("unexpected step input".into()),
        };
        if status == 401 || status == 403 {
            return StepAction::Expired("grok token refused");
        }
        if status == 429 {
            return StepAction::RateLimited { retry_after, why: "grok billing rate limited".into() };
        }
        if !(200..=299).contains(&status) {
            return StepAction::Failed(format!("grok billing answered {status}"));
        }
        let Ok(value) = serde_json::from_str::<Value>(&body) else {
            return StepAction::Failed("unreadable grok billing answer".into());
        };
        let report = parse_grok_billing(&value);
        if !report.windows.is_empty() {
            return StepAction::Done(report);
        }
        if !self.tried_fallback {
            self.tried_fallback = true;
            return self.request("/billing");
        }
        StepAction::Failed("no grok billing usage windows".into())
    }
}

fn parse_grok_billing(body: &Value) -> UsageReport {
    let cfg = body.get("config").filter(|v| v.is_object()).unwrap_or(body);
    let mut windows = Vec::new();
    let resets_at = cfg
        .pointer("/currentPeriod/end")
        .or_else(|| cfg.get("billingPeriodEnd"))
        .and_then(Value::as_str)
        .and_then(parse_time);

    if let Some(pct) = cfg.get("creditUsagePercent").and_then(Value::as_f64).filter(|v| v.is_finite()) {
        windows.push(UsageWindow { minutes: WEEK_MINUTES, percent: pct.clamp(0.0, 100.0), resets_at, model: None });
    }
    if let (Some(used), Some(limit)) =
        (val_number(cfg.get("used")), val_number(cfg.get("monthlyLimit")).filter(|l| *l > 0.0))
    {
        windows.push(UsageWindow {
            minutes: MONTH_MINUTES,
            percent: (used / limit * 100.0).clamp(0.0, 100.0),
            resets_at,
            model: None,
        });
    }
    // Synthesize 0% weekly only for paid weekly periods with no spend reported yet (matching Orca).
    if windows.is_empty() {
        let tier = cfg.get("subscriptionTier").and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
        let is_free = tier == "free" || tier == "subscription_tier_free";
        let is_weekly = cfg.pointer("/currentPeriod/type").and_then(Value::as_str) == Some("USAGE_PERIOD_TYPE_WEEKLY");
        if !is_free && is_weekly && resets_at.is_some() {
            windows.push(UsageWindow { minutes: WEEK_MINUTES, percent: 0.0, resets_at, model: None });
        }
    }
    UsageReport { windows, ..UsageReport::default() }
}

fn val_number(value: Option<&Value>) -> Option<f64> {
    let v = value?;
    match v {
        Value::Object(map) => map.get("val").and_then(|inner| match inner {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }),
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_grok_cli_and_billing_responses() {
        let cli = json!({"status": "ok", "plan": "SuperGrok", "period": "weekly", "usedPercent": 26.5, "resetsAt": "2026-12-24T00:00:00Z"});
        let StepAction::Done(report) = parse_grok_cli(&cli) else { panic!("expected Done") };
        assert_eq!(report.plan.as_deref(), Some("SuperGrok"));
        assert_eq!(report.windows[0].minutes, 10080);
        assert_eq!(report.windows[0].percent, 26.5);

        let billing = json!({
            "config": {
                "creditUsagePercent": 52.0,
                "currentPeriod": {"type": "USAGE_PERIOD_TYPE_WEEKLY", "end": "2026-12-24T00:00:00Z"},
                "used": {"val": "15"},
                "monthlyLimit": {"val": "100"}
            }
        });
        let report = parse_grok_billing(&billing);
        assert_eq!(report.windows.len(), 2);
        assert_eq!(report.windows[0].percent, 52.0);
        assert_eq!(report.windows[1].minutes, 43200);
        assert_eq!(report.windows[1].percent, 15.0);
    }

    #[test]
    fn gates_grok_cli_usage_on_help() {
        let mut old = GrokCliStepper { command: "grok".into(), env: Vec::new(), checked_help: false };
        let StepAction::Command(help) = old.start() else { panic!("expected --help") };
        assert_eq!(help.command.argv, ["grok", "--help"]);
        let refused = old.step(StepInput::Command {
            success: true,
            stdout: "Commands:\n  login  Sign in\n".into(),
            stderr: String::new(),
        });
        assert!(matches!(refused, StepAction::Failed(_)));

        let mut modern = GrokCliStepper { command: "grok".into(), env: Vec::new(), checked_help: false };
        let _ = modern.start();
        let next = modern.step(StepInput::Command {
            success: true,
            stdout: "Commands:\n  usage  Show usage\n".into(),
            stderr: String::new(),
        });
        let StepAction::Command(cmd) = next else { panic!("expected grok usage command") };
        assert_eq!(cmd.command.argv, ["grok", "usage", "--json"]);
    }
}
