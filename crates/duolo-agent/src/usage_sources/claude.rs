use super::*;

#[derive(Debug)]
pub(crate) struct ClaudeOauth;

/// Fixed destination for the account token.
const CLAUDE_USAGE: &str = "https://api.anthropic.com/api/oauth/usage";
/// The same, answering with the usage-limit resets the account holds (as Claude Code asks for them).
const CLAUDE_RESETS: &str = "https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1";

impl UsageSource for ClaudeOauth {
    fn plan(&self, at: &UsageLocation, now: u64) -> Result<UsagePlan, NoQuery> {
        let query = self.query(at, now)?;
        let (email, plan, renews_at) = (query.email.clone(), query.plan.clone(), query.renews_at);
        Ok(UsagePlan::Steps { email, plan, renews_at, stepper: Box::new(ClaudeSteps { query, now, report: None }) })
    }

    fn query(&self, at: &UsageLocation, now: u64) -> Result<UsageQuery, NoQuery> {
        let credentials = claude_credentials(at).ok_or(NoQuery::SignedOut)?;
        let oauth = credentials.get("claudeAiOauth").ok_or(NoQuery::SignedOut)?;
        let token = oauth.get("accessToken").and_then(Value::as_str).filter(|t| !t.is_empty());
        let token = token.ok_or(NoQuery::SignedOut)?;
        let renewable = oauth.get("refreshToken").and_then(Value::as_str).is_some_and(|t| !t.is_empty());
        let expires = oauth.get("expiresAt").and_then(Value::as_u64).map(|ms| ms / 1000);
        if expires.is_some_and(|at| at <= now + EXPIRY_MARGIN) {
            return Err(if renewable { NoQuery::Expired } else { NoQuery::SignedOut });
        }
        let email = read_json(&profile(at))
            .and_then(|v| v.pointer("/oauthAccount/emailAddress")?.as_str().map(str::to_string))
            .filter(|e| !e.is_empty());
        let text = |key: &str| oauth.get(key).and_then(Value::as_str).unwrap_or_default();
        Ok(UsageQuery {
            url: CLAUDE_USAGE.to_string(),
            headers: vec![
                ("Authorization".into(), format!("Bearer {token}")),
                ("anthropic-beta".into(), "oauth-2025-04-20".into()),
            ],
            email,
            plan: claude_plan(text("subscriptionType"), text("rateLimitTier")),
            renews_at: None,
            renewable,
            parse: parse_claude,
        })
    }

    fn login(&self, at: &UsageLocation) -> Option<String> {
        login_in(&profile(at), |profile| {
            let account = profile.get("oauthAccount")?;
            let user = account.get("accountUuid")?.as_str().filter(|u| !u.is_empty())?;
            // One person can be in several organizations, each with its own quota.
            let organization = account.get("organizationUuid").and_then(Value::as_str).unwrap_or_default();
            Some(format!("{user}\n{organization}"))
        })
    }
}

/// The account's usage, then, once a limit is used up, how many usage-limit resets it holds: until then there is nothing
/// to use one on, and usage is read every few minutes for every account. The second is extra: whatever it answers, the
/// usage stands.
#[derive(Debug)]
struct ClaudeSteps {
    query: UsageQuery,
    now: u64,
    report: Option<UsageReport>,
}

impl ClaudeSteps {
    fn get(&self, url: &str) -> StepAction {
        StepAction::Http(UsageHttpRequest {
            method: HttpMethod::Get,
            url: url.to_string(),
            headers: self.query.headers.clone(),
            body: None,
            content_type: None,
            timeout: std::time::Duration::from_secs(10),
        })
    }
}

impl UsageStepper for ClaudeSteps {
    fn start(&mut self) -> StepAction {
        self.get(&self.query.url)
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        if let Some(mut report) = self.report.take() {
            if let StepInput::Http { status: 200..=299, body, .. } = input {
                report.reset_credits = serde_json::from_str(&body).ok().and_then(|body| claude_resets(&body, self.now));
            }
            return StepAction::Done(report);
        }
        let (status, body, retry_after) = match input {
            StepInput::Http { status, body, retry_after } => (status, body, retry_after),
            StepInput::HttpError(why) => return StepAction::Failed(why),
            _ => return StepAction::Failed("unexpected answer".into()),
        };
        match status {
            401 | 403 if self.query.renewable => StepAction::Expired("the token was refused"),
            401 | 403 => StepAction::SignedOut("the token was refused"),
            429 => StepAction::RateLimited { retry_after, why: "too many requests".into() },
            200..=299 => match serde_json::from_str(&body) {
                Ok(body) => {
                    let report = self.query.parse(&body);
                    if report.windows.iter().all(|w| w.percent < 100.0) {
                        return StepAction::Done(report);
                    }
                    self.report = Some(report);
                    self.get(CLAUDE_RESETS)
                }
                Err(err) => StepAction::Failed(format!("unreadable answer: {err}")),
            },
            status => StepAction::Failed(format!("answered {status}")),
        }
    }
}

/// How many usage-limit resets the account holds, without paused and expired ones. None when the provider doesn't say:
/// not the same as none left.
fn claude_resets(body: &Value, now: u64) -> Option<u32> {
    let held = body.get("cedar_ember")?;
    if held.get("eligible").and_then(Value::as_bool) != Some(true) {
        return Some(0);
    }
    let left = |grant: &Value| -> Option<u32> {
        let paused = grant.get("paused").and_then(Value::as_bool) == Some(true);
        let ends = grant.get("ends_at").and_then(Value::as_str).and_then(parse_time);
        let left = u32::try_from(grant.get("resets_left")?.as_u64()?).ok()?;
        (!paused && ends.is_none_or(|at| at > now)).then_some(left)
    };
    Some(held.get("grants")?.as_array()?.iter().filter_map(left).fold(0, u32::saturating_add))
}

/// Claude's profile: who is signed in (`oauthAccount`), next to the default folder rather than in it.
fn profile(at: &UsageLocation) -> std::path::PathBuf {
    match &at.explicit {
        Some(dir) => dir.join(".claude.json"),
        None => duolo_core::process::home_dir().join(".claude.json"),
    }
}

fn claude_credentials(at: &UsageLocation) -> Option<Value> {
    #[cfg(target_os = "macos")]
    if let Some(found) = keychain(&claude_keychain_service(at.explicit.as_deref())) {
        return Some(found);
    }
    read_json(&at.dir().join(".credentials.json"))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn claude_keychain_service(explicit: Option<&Path>) -> String {
    use sha2::{Digest, Sha256};
    match explicit {
        None => "Claude Code-credentials".to_string(),
        Some(dir) => {
            let hash = Sha256::digest(dir.display().to_string().as_bytes());
            let hex: String = hash.iter().take(4).map(|b| format!("{b:02x}")).collect();
            format!("Claude Code-credentials-{hex}")
        }
    }
}

#[cfg(target_os = "macos")]
fn keychain(service: &str) -> Option<Value> {
    use duolo_core::process::{output_within, OneShot, Prompted};
    let argv = ["security", "find-generic-password", "-s", service, "-w"];
    let read = OneShot { argv: argv.iter().map(|s| s.to_string()).collect(), ..Default::default() };
    let (exit, out) = output_within(Prompted::new(&read, None)?, std::time::Duration::from_secs(5)).ok()?;
    exit.success().then(|| serde_json::from_str(out.trim()).ok()).flatten()
}

fn claude_plan(subscription: &str, tier: &str) -> Option<String> {
    for (mark, name) in [("max_20x", "Max 20x"), ("max_5x", "Max 5x")] {
        if tier.contains(mark) {
            return Some(name.into());
        }
    }
    plan_name(subscription)
}
fn parse_claude(body: &Value) -> UsageReport {
    let window = |value: &Value, minutes: u32, model: Option<&str>, key: &str| -> Option<UsageWindow> {
        let percent = value.get(key)?.as_f64()?;
        let resets_at = value.get("resets_at").and_then(Value::as_str).and_then(parse_time);
        Some(UsageWindow { minutes, percent: percent.clamp(0.0, 100.0), resets_at, model: model.map(String::from) })
    };
    let mut windows: Vec<UsageWindow> = [("five_hour", 300), ("seven_day", WEEK)]
        .into_iter()
        .filter_map(|(key, minutes)| window(body.get(key)?, minutes, None, "utilization"))
        .collect();
    for (key, model) in [("seven_day_opus", "Opus"), ("seven_day_sonnet", "Sonnet")] {
        if let Some(w) = body.get(key).and_then(|v| window(v, WEEK, Some(model), "utilization")) {
            windows.push(w);
        }
    }
    for limit in body.get("limits").and_then(Value::as_array).into_iter().flatten() {
        if limit.get("kind").and_then(Value::as_str) != Some("weekly_scoped") {
            continue;
        }
        let Some(model) = limit.pointer("/scope/model/display_name").and_then(Value::as_str) else { continue };
        if windows.iter().any(|w| w.model.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(model))) {
            continue;
        }
        if let Some(w) = window(limit, WEEK, Some(model), "percent") {
            windows.push(w);
        }
    }
    UsageReport { windows, extra: claude_spend(body), plan: None, email: None, reset_credits: None }
}

const WEEK: u32 = 7 * 24 * 60;

fn claude_spend(body: &Value) -> Option<Extra> {
    let money = |value: Option<&Value>| -> Option<(f64, String)> {
        let value = value?;
        let minor = value.get("amount_minor")?.as_f64()?;
        let exponent = value.get("exponent").and_then(Value::as_i64).filter(|e| (0..=6).contains(e)).unwrap_or(2);
        let currency = value.get("currency").and_then(Value::as_str).unwrap_or("USD").to_string();
        Some((minor / 10f64.powi(exponent as i32), currency))
    };
    if let Some(spend) = body.get("spend").filter(|s| s.is_object()) {
        if spend.get("enabled").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        let (spent, currency) = money(spend.get("used")).unwrap_or((0.0, "USD".into()));
        let limit = money(spend.get("limit")).or_else(|| money(spend.pointer("/cap/money"))).map(|m| m.0);
        return Some(Extra::Spend { currency, spent, limit });
    }
    let extra = body.get("extra_usage")?;
    if extra.get("is_enabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let exponent = extra.get("decimal_places").and_then(Value::as_i64).filter(|e| (0..=6).contains(e)).unwrap_or(2);
    let major = |key: &str| extra.get(key).and_then(Value::as_f64).map(|v| v / 10f64.powi(exponent as i32));
    let currency = extra.get("currency").and_then(Value::as_str).unwrap_or("USD").to_string();
    Some(Extra::Spend { currency, spent: major("used_credits").unwrap_or(0.0), limit: major("monthly_limit") })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_795_000_000;

    fn place(dir: &Path) -> UsageLocation {
        UsageLocation {
            explicit: Some(dir.to_path_buf()),
            default: dir.join("unused"),
            command: "claude".into(),
            args: Vec::new(),
            added: false,
            env: Vec::new(),
            env_remove: Vec::new(),
            saved: Vec::new(),
        }
    }

    fn w(minutes: u32, percent: f64, resets_at: Option<u64>, model: Option<&str>) -> UsageWindow {
        UsageWindow { minutes, percent, resets_at, model: model.map(String::from) }
    }

    #[test]
    fn reads_claude_usage() {
        let body = json!({
            "five_hour": {"utilization": 26.0, "resets_at": "2026-11-28T22:10:00.841270+00:00", "limit_dollars": null},
            "seven_day": {"utilization": 40.0, "resets_at": "2026-12-01T12:00:00.841289+00:00"},
            "seven_day_opus": {"utilization": 12.0, "resets_at": "2026-12-01T12:00:00.841289+00:00"},
            "seven_day_sonnet": null,
            "extra_usage": {"is_enabled": false, "utilization": null},
            "limits": [
                {"kind": "session", "percent": 26, "resets_at": "2026-11-28T22:10:00.841270+00:00"},
                {"kind": "weekly_scoped", "percent": 70, "resets_at": null, "scope": {"model": {"display_name": "Fable"}}},
                {"kind": "weekly_scoped", "percent": 12, "scope": {"model": {"display_name": "opus"}}}
            ],
            "spend": {"used": {"amount_minor": 0, "currency": "USD", "exponent": 2}, "limit": null, "enabled": false}
        });
        let report = parse_claude(&body);
        assert_eq!(
            report.windows,
            [
                w(300, 26.0, Some(1_795_903_800), None),
                w(10080, 40.0, Some(1_796_126_400), None),
                w(10080, 12.0, Some(1_796_126_400), Some("Opus")),
                w(10080, 70.0, None, Some("Fable")),
            ],
            "deduplicate per-model windows"
        );
        assert_eq!(report.extra, None, "omit disabled extra usage");
        let partial = json!({"five_hour": {"utilization": 0.0, "resets_at": null}, "seven_day": {"utilization": 120.5}, "seven_day_opus": {"utilization": null}});
        assert_eq!(parse_claude(&partial).windows, [w(300, 0.0, None, None), w(10080, 100.0, None, None)]);
        assert!(parse_claude(&json!({"error": {"type": "authentication_error"}})).windows.is_empty());
    }

    #[test]
    fn reads_claude_extra_usage() {
        let spend = json!({"spend": {
            "used": {"amount_minor": 1234, "currency": "USD", "exponent": 2},
            "limit": {"amount_minor": 5000, "currency": "USD", "exponent": 2},
            "enabled": true
        }});
        assert_eq!(
            claude_spend(&spend),
            Some(Extra::Spend { currency: "USD".into(), spent: 12.34, limit: Some(50.0) })
        );
        let legacy = json!({"extra_usage": {"is_enabled": true, "used_credits": 250, "monthly_limit": 2000, "currency": "EUR", "decimal_places": 2}});
        assert_eq!(claude_spend(&legacy), Some(Extra::Spend { currency: "EUR".into(), spent: 2.5, limit: Some(20.0) }));
        let off = json!({"extra_usage": {"is_enabled": false, "used_credits": 250}});
        assert_eq!(claude_spend(&off), None);
    }

    #[test]
    fn counts_the_resets_an_account_holds() {
        let held = json!({"cedar_ember": {"eligible": true, "grants": [
            {"id": "a", "resets_left": 2, "usable_now": true},
            {"id": "b", "resets_left": 1, "ends_at": "2026-12-01T12:00:00Z"},
            {"id": "gone", "resets_left": 4, "ends_at": "2020-01-01T00:00:00Z"},
            {"id": "off", "resets_left": 4, "paused": true},
            {"id": "odd", "resets_left": "many"}
        ]}});
        assert_eq!(claude_resets(&held, NOW), Some(3));
        for none in [
            json!({"cedar_ember": {"eligible": false, "ineligible_reason": "surface", "grants": [{"resets_left": 1}]}}),
            json!({"cedar_ember": {"eligible": true, "grants": [{"resets_left": 0}]}}),
            json!({"cedar_ember": null}),
        ] {
            assert_eq!(claude_resets(&none, NOW), Some(0), "{none}");
        }
        for unsaid in [json!({"five_hour": {"utilization": 1.0}}), json!({"cedar_ember": {"eligible": true}})] {
            assert_eq!(claude_resets(&unsaid, NOW), None, "{unsaid}");
        }
    }

    /// Asking for the resets never costs the usage already read.
    #[test]
    fn the_usage_stands_whatever_is_said_of_resets() {
        let query = || UsageQuery {
            url: CLAUDE_USAGE.into(),
            headers: vec![("Authorization".into(), "Bearer tok".into())],
            email: None,
            plan: None,
            renews_at: None,
            renewable: true,
            parse: parse_claude,
        };
        let http = |status, body: Value| StepInput::Http { status, body: body.to_string(), retry_after: None };
        let usage = || http(200, json!({"five_hour": {"utilization": 100.0}}));
        let resets = json!({"cedar_ember": {"eligible": true, "grants": [{"resets_left": 1}]}});
        for (second, count) in [
            (http(200, resets), Some(1)),
            (http(429, json!({})), None),
            (http(401, json!({})), None),
            (StepInput::HttpError("offline".into()), None),
        ] {
            let mut steps = ClaudeSteps { query: query(), now: NOW, report: None };
            assert!(matches!(steps.start(), StepAction::Http(first) if first.url == CLAUDE_USAGE));
            assert!(matches!(steps.step(usage()), StepAction::Http(next) if next.url == CLAUDE_RESETS));
            let StepAction::Done(report) = steps.step(second) else { panic!("not done") };
            assert_eq!((report.windows.len(), report.reset_credits), (1, count));
        }
        let mut steps = ClaudeSteps { query: query(), now: NOW, report: None };
        steps.start();
        assert!(matches!(steps.step(http(401, json!({}))), StepAction::Expired(_)));
        // With usage left there is nothing to reset: one request.
        let mut steps = ClaudeSteps { query: query(), now: NOW, report: None };
        steps.start();
        let left = http(200, json!({"five_hour": {"utilization": 99.5}}));
        assert!(matches!(steps.step(left), StepAction::Done(report) if report.reset_credits.is_none()));
    }

    #[test]
    fn claude_plan_names() {
        assert_eq!(claude_plan("max", "default_claude_max_20x").as_deref(), Some("Max 20x"));
        assert_eq!(claude_plan("max", "default_claude_max_5x").as_deref(), Some("Max 5x"));
        assert_eq!(claude_plan("pro", "default_claude_ai").as_deref(), Some("Pro"));
        assert_eq!(claude_plan("", ""), None);
    }

    #[test]
    fn keychain_service_follows_claude_code() {
        assert_eq!(claude_keychain_service(None), "Claude Code-credentials");
        let dir = Path::new("/Users/me/.duolo/accounts/claude/1");
        let service = claude_keychain_service(Some(dir));
        assert_eq!(service.len(), "Claude Code-credentials-".len() + 8);
        assert!(service.starts_with("Claude Code-credentials-"));
        assert_ne!(service, claude_keychain_service(Some(Path::new("/Users/me/.claude"))));
        assert_eq!(claude_keychain_service(Some(Path::new("abc"))), "Claude Code-credentials-ba7816bf");
    }

    #[test]
    fn claude_credentials_from_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let at = place(dir);
        assert_eq!(ClaudeOauth.query(&at, NOW).err(), Some(NoQuery::SignedOut));
        let write_with = |expires_ms: u64, refresh: &str| {
            let creds = json!({"claudeAiOauth": {
                "accessToken": "tok", "refreshToken": refresh, "expiresAt": expires_ms,
                "subscriptionType": "max", "rateLimitTier": "default_claude_max_20x"
            }});
            std::fs::write(dir.join(".credentials.json"), creds.to_string()).unwrap();
        };
        let write = |expires_ms: u64| write_with(expires_ms, "r");
        write((NOW + 3600) * 1000);
        std::fs::write(dir.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"me@example.com"}}"#).unwrap();
        let query = ClaudeOauth.query(&at, NOW).unwrap();
        assert_eq!(query.url, CLAUDE_USAGE);
        assert_eq!(query.email.as_deref(), Some("me@example.com"));
        assert_eq!(query.plan.as_deref(), Some("Max 20x"));
        let headers: Vec<_> = query.headers().collect();
        assert_eq!(headers, [("Authorization", "Bearer tok"), ("anthropic-beta", "oauth-2025-04-20")]);
        assert!(!format!("{query:?}").contains("tok"), "debug output redacts tokens");
        assert!(query.renewable);
        write((NOW + 10) * 1000);
        assert_eq!(ClaudeOauth.query(&at, NOW).err(), Some(NoQuery::Expired), "Claude renews it when it next runs");
        write_with((NOW + 10) * 1000, "");
        assert_eq!(ClaudeOauth.query(&at, NOW).err(), Some(NoQuery::SignedOut), "nothing to renew it with");
    }
}
