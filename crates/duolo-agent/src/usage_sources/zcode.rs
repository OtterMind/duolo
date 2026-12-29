//! GLM Coding Plan quota (ZCode) via `GET <site>/api/monitor/usage/quota/limit`, as Orca reads it, with an API key: the
//! one the user saved in Settings, else the one in the plain config of older ZCode versions
//! (`~/.zcode/cli/config.json`). The sign-in of newer ones is encrypted for ZCode alone and not read.
//!
//! A key without a plan of its own may belong to a team's: then the account's team projects are looked up and asked.

use std::time::Duration;

use super::*;

#[derive(Debug)]
pub(crate) struct Zcode;

const GLOBAL: &str = "https://api.z.ai";
const CHINA: &str = "https://open.bigmodel.cn";
/// The team projects asked in one reading.
const TEAMS: usize = 3;

impl UsageSource for Zcode {
    fn plan(&self, at: &UsageLocation, now: u64) -> Result<UsagePlan, NoQuery> {
        let (key, site) = match at.env_var("ZCODE_API_KEY") {
            Some(key) => (key, if at.env_var("ZCODE_REGION").is_some_and(|r| r == "china") { CHINA } else { GLOBAL }),
            None => {
                let file = duolo_core::process::home_dir().join(".zcode/cli/config.json");
                read_json(&file).as_ref().and_then(config_key).ok_or(NoQuery::SignedOut)?
            }
        };
        let stepper = ZcodeStepper { site, key, now, teams: None, asked: Asked::Quota };
        Ok(UsagePlan::Steps { email: None, plan: None, renews_at: None, stepper: Box::new(stepper) })
    }
}

/// The key of the provider the main model is on, when it is one of these sites.
fn config_key(config: &Value) -> Option<(String, &'static str)> {
    let model = &config["model"];
    let (provider, _) = model.as_str().or(model["main"].as_str())?.split_once('/')?;
    let options = &config["provider"][provider]["options"];
    let url = options["baseURL"].as_str()?;
    let on = |site: &str| url.strip_prefix(site).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    let site = [GLOBAL, CHINA].into_iter().find(|site| on(site))?;
    let key = options["apiKey"].as_str()?.trim();
    (!key.is_empty()).then(|| (key.to_string(), site))
}

struct Team {
    organization: String,
    project: String,
}

enum Asked {
    Quota,
    Teams,
}

struct ZcodeStepper {
    site: &'static str,
    key: String,
    now: u64,
    /// The team projects still to ask, once looked up.
    teams: Option<std::vec::IntoIter<Team>>,
    asked: Asked,
}

// The key must never appear in debug output.
impl std::fmt::Debug for ZcodeStepper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZcodeStepper").field("site", &self.site).finish_non_exhaustive()
    }
}

impl ZcodeStepper {
    fn get(&self, path: &str, team: Option<Team>) -> StepAction {
        let mut headers = vec![
            ("Authorization".into(), self.key.clone()),
            ("Accept".into(), "application/json".into()),
            // The answers' messages are in this language.
            ("Accept-Language".into(), "en-US,en".into()),
        ];
        if let Some(team) = team {
            headers.push(("bigmodel-organization".into(), team.organization));
            headers.push(("bigmodel-project".into(), team.project));
        }
        StepAction::Http(UsageHttpRequest {
            method: HttpMethod::Get,
            url: format!("{}{path}", self.site),
            headers,
            body: None,
            content_type: None,
            timeout: Duration::from_secs(12),
        })
    }

    fn next_team(&mut self, why: &str) -> StepAction {
        match self.teams.as_mut().and_then(Iterator::next) {
            Some(team) => {
                self.asked = Asked::Quota;
                self.get("/api/monitor/usage/quota/limit?type=2", Some(team))
            }
            None => StepAction::Failed(why.to_string()),
        }
    }
}

impl UsageStepper for ZcodeStepper {
    fn start(&mut self) -> StepAction {
        self.get("/api/monitor/usage/quota/limit", None)
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        let body = match input {
            StepInput::Http { status: 401 | 403, .. } => return StepAction::SignedOut("the key was refused"),
            StepInput::Http { status: 429, retry_after, .. } => {
                return StepAction::RateLimited { retry_after, why: "too many requests".into() }
            }
            StepInput::Http { status, body, .. } if (200..=299).contains(&status) => body,
            StepInput::Http { status, .. } => return StepAction::Failed(format!("answered {status}")),
            StepInput::HttpError(err) => return StepAction::Failed(err),
            _ => return StepAction::Failed("unexpected step input".into()),
        };
        let Ok(body) = serde_json::from_str::<Value>(&body) else {
            return StepAction::Failed("unreadable answer".into());
        };
        if matches!(self.asked, Asked::Teams) {
            self.teams = Some(teams(&body["data"]).into_iter());
            return self.next_team("no plan for this key");
        }
        let code = body["code"].as_i64();
        if body["success"] == true && matches!(code, None | Some(0 | 200)) {
            let report = report(&body["data"], self.now);
            return if report.windows.is_empty() {
                StepAction::Failed("no limits in the answer".into())
            } else {
                StepAction::Done(report)
            };
        }
        // An expired or made-up key is told with a 200 too.
        if matches!(code, Some(401 | 1000..=1004)) {
            return StepAction::SignedOut("the key was refused");
        }
        let why = format!("answered code {}", code.unwrap_or_default());
        if self.teams.is_some() {
            return self.next_team(&why);
        }
        if code == Some(500) && body["msg"].as_str().is_some_and(no_own_plan) {
            self.asked = Asked::Teams;
            return self.get("/api/biz/customer/getCustomerInfo", None);
        }
        StepAction::Failed(why)
    }
}

/// How the provider says that the key has no plan of its own; in Chinese "coding plan" follows "does not exist".
fn no_own_plan(message: &str) -> bool {
    let message = message.to_lowercase();
    message.contains("no coding plan")
        || message
            .split_once("\u{4e0d}\u{5b58}\u{5728}")
            .is_some_and(|(_, m)| m.trim_start().starts_with("coding plan"))
}

fn teams(data: &Value) -> Vec<Team> {
    // They go into headers.
    let id = |v: &Value| {
        let id = v.as_str()?.trim();
        (!id.is_empty() && id.chars().all(|c| c.is_ascii_graphic())).then(|| id.to_string())
    };
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut found = Vec::new();
    for organization in list(&data["organizations"]) {
        let Some(name) = id(&organization["organizationId"]) else { continue };
        for project in list(&organization["projects"]) {
            if project["projectType"] == 2 || project["projectType"] == "2" {
                let project = id(&project["projectId"]);
                found.extend(project.map(|project| Team { organization: name.clone(), project }));
            }
        }
    }
    found.truncate(TEAMS);
    found
}

fn report(data: &Value, now: u64) -> UsageReport {
    let mut windows: Vec<UsageWindow> =
        data["limits"].as_array().into_iter().flatten().filter_map(|limit| window(limit, now)).collect();
    windows.sort_by_key(|w| (w.model.is_some(), w.minutes));
    UsageReport { windows, plan: data["level"].as_str().and_then(plan_name), ..UsageReport::default() }
}

fn window(limit: &Value, now: u64) -> Option<UsageWindow> {
    // The plan's own limits, and its web tools' (search, reading pages), which it counts apart.
    let tools = match limit["type"].as_str()? {
        "TOKENS_LIMIT" | "CREDIT_LIMIT" => false,
        "TIME_LIMIT" => true,
        _ => return None,
    };
    let (unit, count) = (limit["unit"].as_u64()?, u32::try_from(limit["number"].as_u64()?).ok()?);
    let minutes = match unit {
        // The month of the web tools is written as one minute.
        5 if tools && count == 1 => 30 * 24 * 60,
        1 => count.checked_mul(24 * 60)?,
        3 => count.checked_mul(60)?,
        5 => count,
        6 => count.checked_mul(7 * 24 * 60)?,
        _ => return None,
    };
    let counted = || {
        let total = limit["usage"].as_f64().filter(|total| *total > 0.0)?;
        let used = limit["currentValue"].as_f64().or_else(|| Some(total - limit["remaining"].as_f64()?))?;
        Some(used / total * 100.0)
    };
    let percent = counted().or_else(|| limit["percentage"].as_f64())?.clamp(0.0, 100.0);
    let resets_at = limit["nextResetTime"].as_u64().filter(|ms| *ms > 0).map(|ms| ms / 1000);
    // Later than its length: the window hasn't started.
    let resets_at = resets_at.filter(|at| minutes != 300 || *at <= now + 301 * 60);
    Some(UsageWindow { minutes, percent, resets_at, model: tools.then(|| "MCP".to_string()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_795_000_000;

    fn stepper() -> ZcodeStepper {
        ZcodeStepper { site: GLOBAL, key: "secret".into(), now: NOW, teams: None, asked: Asked::Quota }
    }

    fn ok(body: Value) -> StepInput {
        StepInput::Http { status: 200, body: body.to_string(), retry_after: None }
    }

    fn quota() -> Value {
        json!({"code": 200, "success": true, "data": {"level": "pro", "limits": [
            {"type": "TIME_LIMIT", "unit": 5, "number": 1, "usage": 1000, "currentValue": 250, "remaining": 750, "percentage": 25},
            {"type": "TOKENS_LIMIT", "unit": 6, "number": 1, "percentage": 40, "nextResetTime": (NOW + 86_400) * 1000},
            {"type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 100, "nextResetTime": (NOW + 3600) * 1000},
        ]}})
    }

    #[test]
    fn reads_the_plans_windows_then_its_tools() {
        let mut stepper = stepper();
        let StepAction::Http(first) = stepper.start() else { panic!() };
        assert_eq!(first.url, "https://api.z.ai/api/monitor/usage/quota/limit");
        assert!(first.headers.contains(&("Authorization".into(), "secret".into())), "no Bearer");
        assert!(!format!("{first:?} {stepper:?}").contains("secret"));
        let StepAction::Done(report) = stepper.step(ok(quota())) else { panic!() };
        let seen: Vec<_> = report.windows.iter().map(|w| (w.minutes, w.percent, w.model.as_deref())).collect();
        assert_eq!(seen, [(300, 100.0, None), (10080, 40.0, None), (43200, 25.0, Some("MCP"))]);
        assert_eq!((report.windows[0].resets_at, report.plan.as_deref()), (Some(NOW + 3600), Some("Pro")));
    }

    #[test]
    fn a_key_of_a_team_is_asked_with_the_teams_project() {
        let mut stepper = stepper();
        stepper.start();
        let missing = json!({"code": 500, "success": false, "msg": "No coding plan"});
        let StepAction::Http(who) = stepper.step(ok(missing.clone())) else { panic!() };
        assert!(who.url.ends_with("/api/biz/customer/getCustomerInfo"));
        let info = json!({"code": 200, "data": {"organizations": [{"organizationId": "org1", "projects": [
            {"projectId": "own", "projectType": 1}, {"projectId": "a", "projectType": 2}, {"projectId": "b", "projectType": "2"}]}]}});
        let StepAction::Http(first) = stepper.step(ok(info)) else { panic!() };
        assert!(first.headers.contains(&("bigmodel-project".into(), "a".into())), "only team projects");
        let StepAction::Http(second) = stepper.step(ok(missing.clone())) else { panic!() };
        assert!(second.headers.contains(&("bigmodel-project".into(), "b".into())));
        assert!(matches!(stepper.step(ok(missing)), StepAction::Failed(_)), "none is left");
    }

    #[test]
    fn an_older_config_gives_the_key_of_the_model_in_use() {
        let config = json!({"model": {"main": "glm/glm-5"}, "provider": {
            "glm": {"options": {"apiKey": "k", "baseURL": "https://open.bigmodel.cn/api/coding"}},
            "other": {"options": {"apiKey": "o", "baseURL": "https://api.z.ai.example.com"}}}});
        assert_eq!(config_key(&config), Some(("k".into(), CHINA)));
        let mut other = config;
        other["model"] = json!("other/x");
        assert_eq!(config_key(&other), None, "another site never gets asked with its key");
    }

    #[test]
    fn a_refused_key_is_signed_out() {
        let mut stepper = stepper();
        stepper.start();
        let refused = json!({"code": 401, "success": false, "msg": "token expired or incorrect"});
        assert!(matches!(stepper.step(ok(refused)), StepAction::SignedOut(_)));
    }
}
