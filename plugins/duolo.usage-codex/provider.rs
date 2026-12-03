use super::*;

#[derive(Debug)]
pub(crate) struct ChatGpt;

const CHATGPT_USAGE: &str = "https://chatgpt.com/backend-api/wham/usage";

impl UsageSource for ChatGpt {
    fn query(&self, at: &UsageLocation, now: u64) -> Option<UsageQuery> {
        let auth = read_json(&at.dir().join("auth.json"))?;
        let tokens = auth.get("tokens")?;
        let token = tokens.get("access_token")?.as_str().filter(|t| !t.is_empty())?;
        if jwt_claims(token).and_then(|c| c.get("exp")?.as_u64()).is_some_and(|exp| exp <= now + EXPIRY_MARGIN) {
            return None;
        }
        let mut headers = vec![("Authorization", format!("Bearer {token}"))];
        if let Some(account) = tokens.get("account_id").and_then(Value::as_str).filter(|a| !a.is_empty()) {
            headers.push(("chatgpt-account-id", account.to_string()));
        }
        let claims = tokens.get("id_token").and_then(Value::as_str).and_then(jwt_claims).unwrap_or_default();
        let email = claims.get("email").and_then(Value::as_str).filter(|e| !e.is_empty()).map(String::from);
        let auth = claims.get("https://api.openai.com/auth");
        let plan = auth.and_then(|a| a.get("chatgpt_plan_type")?.as_str()).and_then(plan_name);
        let renews_at = auth.and_then(|a| a.get("chatgpt_subscription_active_until")).and_then(|v| match v {
            Value::String(text) => parse_time(text),
            Value::Number(n) => n.as_u64(),
            _ => None,
        });
        Some(UsageQuery { url: CHATGPT_USAGE, headers, email, plan, renews_at, parse: parse_chatgpt })
    }
}

fn parse_chatgpt(body: &Value) -> UsageReport {
    let mut windows: Vec<UsageWindow> = ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|key| {
            let window = body.get("rate_limit")?.get(key)?;
            let percent = window.get("used_percent")?.as_f64()?;
            let seconds = window.get("limit_window_seconds")?.as_u64().filter(|s| *s >= 60)?;
            Some(UsageWindow {
                minutes: u32::try_from(seconds / 60).ok()?,
                percent: percent.clamp(0.0, 100.0),
                resets_at: window.get("reset_at").and_then(Value::as_u64),
                model: None,
            })
        })
        .collect();
    windows.sort_by_key(|w| w.minutes);
    let credits = body.get("credits");
    let flag = |key: &str| credits.and_then(|c| c.get(key)?.as_bool()).unwrap_or(false);
    let extra = (flag("has_credits") || flag("unlimited")).then(|| {
        let balance = credits.and_then(|c| match c.get("balance")? {
            Value::String(text) => text.trim().parse().ok(),
            Value::Number(n) => n.as_f64(),
            _ => None,
        });
        Extra::Credits { balance: balance.unwrap_or(0.0), unlimited: flag("unlimited") }
    });
    UsageReport {
        windows,
        extra,
        plan: body.get("plan_type").and_then(Value::as_str).and_then(plan_name),
        reset_credits: body
            .pointer("/rate_limit_reset_credits/available_count")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
    }
}

fn jwt_claims(token: &str) -> Option<Value> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_795_000_000;

    fn place(dir: &Path) -> UsageLocation {
        UsageLocation { explicit: Some(dir.to_path_buf()), default: dir.join("unused") }
    }

    fn jwt(claims: &Value) -> String {
        use base64::Engine as _;
        let encode = |v: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
        format!("{}.{}.sig", encode(br#"{"alg":"none"}"#), encode(claims.to_string().as_bytes()))
    }

    fn w(minutes: u32, percent: f64, resets_at: Option<u64>, model: Option<&str>) -> UsageWindow {
        UsageWindow { minutes, percent, resets_at, model: model.map(String::from) }
    }

    #[test]
    fn reads_chatgpt_usage() {
        let weekly = json!({
            "plan_type": "pro",
            "rate_limit": {
                "allowed": true,
                "limit_reached": false,
                "primary_window": {"used_percent": 6, "limit_window_seconds": 604800, "reset_after_seconds": 338439, "reset_at": 1796225375},
                "secondary_window": null
            },
            "credits": {"has_credits": false, "unlimited": false, "balance": "0"},
            "rate_limit_reset_credits": {"available_count": 4, "applicable_available_count": 0}
        });
        let report = parse_chatgpt(&weekly);
        assert_eq!(report.windows, [w(10080, 6.0, Some(1796225375), None)]);
        assert_eq!(report.plan.as_deref(), Some("Pro"));
        assert_eq!(report.reset_credits, Some(4));
        assert_eq!(report.extra, None, "omit unavailable credits");
        let both = json!({
            "rate_limit": {
                "primary_window": {"used_percent": 12.5, "limit_window_seconds": 604800, "reset_at": 1796225375},
                "secondary_window": {"used_percent": 81, "limit_window_seconds": 18000, "reset_at": 1795003600}
            },
            "credits": {"has_credits": true, "unlimited": false, "balance": "37.5"}
        });
        let report = parse_chatgpt(&both);
        let minutes: Vec<u32> = report.windows.iter().map(|w| w.minutes).collect();
        assert_eq!(minutes, [300, 10080]);
        assert_eq!(report.extra, Some(Extra::Credits { balance: 37.5, unlimited: false }));
        assert!(parse_chatgpt(&json!({"detail": "Unauthorized"})).windows.is_empty());
    }

    #[test]
    fn chatgpt_credentials() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let at = place(dir);
        assert!(ChatGpt.query(&at, NOW).is_none());
        let write = |exp: u64| {
            let auth = json!({
                "auth_mode": "chatgpt",
                "tokens": {
                    "access_token": jwt(&json!({"exp": exp})),
                    "id_token": jwt(&json!({"email": "me@example.com", "https://api.openai.com/auth": {
                        "chatgpt_plan_type": "plus", "chatgpt_subscription_active_until": "2026-12-20T08:00:00+00:00"
                    }})),
                    "account_id": "acc-1"
                }
            });
            std::fs::write(dir.join("auth.json"), auth.to_string()).unwrap();
        };
        write(NOW + 3600);
        let query = ChatGpt.query(&at, NOW).unwrap();
        assert_eq!(query.email.as_deref(), Some("me@example.com"));
        assert_eq!(query.plan.as_deref(), Some("Plus"));
        assert_eq!(query.renews_at, Some(1_797_753_600));
        let names: Vec<_> = query.headers().map(|(k, _)| k).collect();
        assert_eq!(names, ["Authorization", "chatgpt-account-id"]);
        write(NOW - 1);
        assert!(ChatGpt.query(&at, NOW).is_none());
        std::fs::write(dir.join("auth.json"), r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-x","tokens":null}"#)
            .unwrap();
        assert!(ChatGpt.query(&at, NOW).is_none());
    }
}
