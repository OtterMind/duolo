//! MiniMax Coding Plan quota via `GET /v1/api/openplatform/coding_plan/remains`.
//! Supports API key (`MINIMAX_API_KEY`) or the console's session cookie (`MINIMAX_COOKIE`), and overseas
//! (`platform.minimax.io`) or CN (`www.minimaxi.com`) endpoints. A CN cookie is first asked of the newer console
//! (`www.minimax.cn`), as Orca does.

use std::time::Duration;

use super::*;

#[derive(Debug)]
pub(crate) struct MiniMax;

const OVERSEAS_URL: &str = "https://platform.minimax.io/v1/api/openplatform/coding_plan/remains";
const CN_URL: &str = "https://www.minimaxi.com/v1/api/openplatform/coding_plan/remains";
const CN_CONSOLE_URL: &str = "https://www.minimax.cn/backend/account/token_plan/remains_percent";
const OVERSEAS_REFERER: &str = "https://platform.minimax.io/console/usage";
const CN_REFERER: &str = "https://platform.minimaxi.com/console/usage";
const CN_CONSOLE_REFERER: &str = "https://platform.minimax.cn/console/usage";
/// The console answers its cookie only to a browser (Orca).
const BROWSER: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:152.0) Gecko/20100101 Firefox/152.0";
const WEEK_MINUTES: u32 = 7 * 24 * 60;

impl UsageSource for MiniMax {
    fn plan(&self, at: &UsageLocation, now: u64) -> Result<UsagePlan, NoQuery> {
        let cn = match at.env_var("MINIMAX_ENDPOINT_MODE") {
            Some(mode) => mode.eq_ignore_ascii_case("cn") || mode == "china",
            None => at.env_var("MINIMAX_BASE_URL").is_some_and(|u| u.contains("minimaxi.com")),
        };
        // What the user saved goes before the environment: a saved cookie also before a key found there.
        let key = at
            .saved("MINIMAX_API_KEY")
            .or_else(|| at.saved("MINIMAX_COOKIE").is_none().then(|| at.env_var("MINIMAX_API_KEY")).flatten());
        let asks = if let Some(key) = key {
            let headers =
                vec![("Authorization".into(), format!("Bearer {key}")), ("Accept".into(), "application/json".into())];
            vec![(if cn { CN_URL } else { OVERSEAS_URL }, headers)]
        } else {
            let cookie = at.env_var("MINIMAX_COOKIE").ok_or(NoQuery::SignedOut)?;
            let cookie = cookie.strip_prefix("Cookie:").unwrap_or(&cookie).trim().to_string();
            let group = at.env_var("MINIMAX_GROUP_ID").or_else(|| extract_cookie(&cookie, "minimax_group_id_v2"));
            let headers = |referer: &str| {
                let mut headers = vec![
                    ("Cookie".into(), cookie.clone()),
                    ("Accept".into(), "application/json, text/plain, */*".into()),
                    ("Referer".into(), referer.to_string()),
                    ("User-Agent".into(), BROWSER.into()),
                ];
                headers.extend(group.clone().map(|group| ("X-Group-Id".into(), group)));
                headers
            };
            if cn {
                vec![(CN_CONSOLE_URL, headers(CN_CONSOLE_REFERER)), (CN_URL, headers(CN_REFERER))]
            } else {
                vec![(OVERSEAS_URL, headers(OVERSEAS_REFERER))]
            }
        };
        let stepper = MiniMaxStepper { asks: asks.into(), now };
        Ok(UsagePlan::Steps { email: None, plan: None, renews_at: None, stepper: Box::new(stepper) })
    }
}

struct MiniMaxStepper {
    /// The addresses to ask and with what, one after the other until one has the usage.
    asks: std::collections::VecDeque<(&'static str, Vec<(String, String)>)>,
    now: u64,
}

impl std::fmt::Debug for MiniMaxStepper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MiniMaxStepper").field("left", &self.asks.len()).finish_non_exhaustive()
    }
}

impl UsageStepper for MiniMaxStepper {
    fn start(&mut self) -> StepAction {
        let Some((url, headers)) = self.asks.pop_front() else {
            return StepAction::Failed("nothing to ask".into());
        };
        StepAction::Http(UsageHttpRequest {
            method: HttpMethod::Get,
            url: url.to_string(),
            headers,
            body: None,
            content_type: None,
            timeout: Duration::from_secs(12),
        })
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        let read = self.read(input);
        if !matches!(read, StepAction::Done(_)) && !self.asks.is_empty() {
            return self.start();
        }
        read
    }
}

impl MiniMaxStepper {
    fn read(&self, input: StepInput) -> StepAction {
        match input {
            StepInput::Http { status: 401 | 403, .. } => StepAction::SignedOut("token refused"),
            StepInput::Http { status: 429, retry_after, .. } => {
                StepAction::RateLimited { retry_after, why: "too many requests".into() }
            }
            StepInput::Http { status, body, .. } if (200..=299).contains(&status) => {
                let Ok(value) = serde_json::from_str::<Value>(&body) else {
                    return StepAction::Failed("unreadable MiniMax usage answer".into());
                };
                parse_minimax(&value, self.now)
            }
            StepInput::Http { status, .. } => StepAction::Failed(format!("answered {status}")),
            StepInput::HttpError(err) => StepAction::Failed(err),
            _ => StepAction::Failed("unexpected step input".into()),
        }
    }
}

fn parse_minimax(body: &Value, now: u64) -> StepAction {
    if let Some(code) = body.pointer("/base_resp/status_code").and_then(Value::as_i64) {
        // 1016: the newer console, also for a cookie.
        if matches!(code, 1004 | 1016) {
            return StepAction::SignedOut("MiniMax credentials expired");
        }
        if code != 0 {
            let msg = body.pointer("/base_resp/status_msg").and_then(Value::as_str).unwrap_or("MiniMax API error");
            return StepAction::Failed(format!("MiniMax error {code}: {msg}"));
        }
    }
    let Some(items) = body.get("model_remains").and_then(Value::as_array) else {
        return StepAction::Failed("no model_remains in answer".into());
    };
    let chosen = items
        .iter()
        .find(|item| item.get("model_name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case("general")))
        .or_else(|| items.first());
    let Some(item) = chosen else {
        return StepAction::Failed("empty model_remains".into());
    };

    let mut windows = Vec::new();
    if let Some(percent) = used(item, "current_interval") {
        let resets_at =
            item.get("end_time").and_then(Value::as_u64).map(|t| if t > 100_000_000_000 { t / 1000 } else { t });
        windows.push(UsageWindow { minutes: 300, percent, resets_at, model: None });
    }
    if let Some(percent) = used(item, "current_weekly") {
        let ends = item.get("weekly_end_time").and_then(Value::as_u64).filter(|ms| *ms > 0).map(|ms| ms / 1000);
        let left = || item.get("weekly_remains_time").and_then(Value::as_u64).map(|ms| now + ms / 1000);
        windows.push(UsageWindow { minutes: WEEK_MINUTES, percent, resets_at: ends.or_else(left), model: None });
    }
    if windows.is_empty() {
        return StepAction::Failed("no usage windows in MiniMax answer".into());
    }
    StepAction::Done(UsageReport { windows, ..UsageReport::default() })
}

/// How much of a window is used, from what is left or else from what was used: a number, or text with a `%`; negative is
/// a limit the plan doesn't have.
fn used(item: &Value, window: &str) -> Option<f64> {
    let read = |what: &str| {
        let value = item.get(format!("{window}_{what}_percent"))?;
        let number = value.as_f64().or_else(|| value.as_str()?.trim().trim_end_matches('%').parse().ok())?;
        (number.is_finite() && number >= 0.0).then_some(number)
    };
    let percent = read("remaining").map(|left| 100.0 - left).or_else(|| {
        let total = read("total").filter(|total| *total > 0.0).unwrap_or(100.0);
        Some(read("used")? / total * 100.0)
    })?;
    Some(percent.clamp(0.0, 100.0))
}

fn extract_cookie(header: &str, name: &str) -> Option<String> {
    header.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k.trim() == name).then(|| v.trim().to_string()).filter(|v| !v.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_minimax_coding_plan_remains() {
        let body = json!({
            "base_resp": {"status_code": 0, "status_msg": ""},
            "model_remains": [{
                "model_name": "general",
                "current_interval_remaining_percent": 62.0,
                "end_time": 1_795_010_000_000u64,
                "current_weekly_remaining_percent": 80.0,
                "weekly_remains_time": 3_600_000u64
            }]
        });
        let StepAction::Done(report) = parse_minimax(&body, 1_795_000_000) else { panic!("expected Done") };
        assert_eq!(report.windows.len(), 2);
        assert_eq!(report.windows[0].minutes, 300);
        assert_eq!(report.windows[0].percent, 38.0);
        assert_eq!(report.windows[0].resets_at, Some(1_795_010_000));
        assert_eq!(report.windows[1].minutes, 10080);
        assert_eq!(report.windows[1].percent, 20.0);
        assert_eq!(report.windows[1].resets_at, Some(1_795_003_600));
    }

    fn asked(saved: &[(&str, &str)], env: &[(&str, &str)]) -> Box<dyn UsageStepper> {
        let pairs = |list: &[(&str, &str)]| list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let at = UsageLocation {
            explicit: None,
            default: "/tmp".into(),
            command: "mcode".into(),
            args: Vec::new(),
            added: false,
            env: pairs(env),
            env_remove: Vec::new(),
            saved: pairs(saved),
        };
        let Ok(UsagePlan::Steps { stepper, .. }) = MiniMax.plan(&at, 0) else { panic!("nothing to ask") };
        stepper
    }

    #[test]
    fn a_saved_cookie_goes_before_the_environments_key_and_tries_both_china_consoles() {
        let saved = [("MINIMAX_COOKIE", "Cookie: _token=t; minimax_group_id_v2=7"), ("MINIMAX_ENDPOINT_MODE", "china")];
        let mut stepper = asked(&saved, &[("MINIMAX_API_KEY", "k")]);
        let StepAction::Http(first) = stepper.start() else { panic!() };
        assert_eq!(first.url, CN_CONSOLE_URL);
        assert!(first.headers.contains(&("Cookie".into(), "_token=t; minimax_group_id_v2=7".into())));
        assert!(first.headers.contains(&("X-Group-Id".into(), "7".into())));
        let refused =
            || StepInput::Http { status: 200, body: r#"{"base_resp":{"status_code":1016}}"#.into(), retry_after: None };
        let StepAction::Http(second) = stepper.step(refused()) else { panic!() };
        assert_eq!(second.url, CN_URL);
        // Nothing in the first one's answer: the other is asked as well.
        let mut empty = asked(&saved, &[]);
        empty.start();
        let none = StepInput::Http { status: 200, body: r#"{"model_remains":[]}"#.into(), retry_after: None };
        assert!(matches!(empty.step(none), StepAction::Http(next) if next.url == CN_URL));
        assert!(matches!(stepper.step(refused()), StepAction::SignedOut(_)));

        let StepAction::Http(key) = asked(&[("MINIMAX_API_KEY", "mine")], &[("MINIMAX_API_KEY", "k")]).start() else {
            panic!()
        };
        assert_eq!((key.url.as_str(), &key.headers[0].1), (OVERSEAS_URL, &"Bearer mine".to_string()));
    }

    #[test]
    fn percentages_come_as_text_and_as_used() {
        let item = json!({"a_remaining_percent": "62%", "b_remaining_percent": -1, "b_used_percent": "30%", "b_total_percent": "0%", "c_remaining_percent": "-1%"});
        assert_eq!((used(&item, "a"), used(&item, "b"), used(&item, "c")), (Some(38.0), Some(30.0), None));
    }

    #[test]
    fn treats_status_code_1004_as_signed_out() {
        let body = json!({"base_resp": {"status_code": 1004, "status_msg": "cookie expired"}});
        assert!(matches!(parse_minimax(&body, 0), StepAction::SignedOut(_)));
    }
}
