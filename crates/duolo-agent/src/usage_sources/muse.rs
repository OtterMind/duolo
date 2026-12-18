//! Muse Code (`muse`) account quota via `muse usage --json` (requires `muse >= 1.4.13`,
//! gated by `--help` so older builds never interpret `usage` as a prompt).

use std::time::Duration;

use duolo_core::process::OneShot;

use super::*;

#[derive(Debug)]
pub(crate) struct Muse;

const HELP_TIMEOUT: Duration = Duration::from_secs(3);
const USAGE_TIMEOUT: Duration = Duration::from_secs(8);
const WEEK_MINUTES: u32 = 7 * 24 * 60;

impl UsageSource for Muse {
    fn plan(&self, at: &UsageLocation, _now: u64) -> Result<UsagePlan, NoQuery> {
        if at.is_isolated() && at.env_var("HOME").is_none() {
            return Err(NoQuery::SignedOut);
        }
        let command = if at.command.is_empty() { "muse".to_string() } else { at.command.clone() };
        let mut env = at.env.clone();
        env.push(("MUSE_NO_AUTO_UPDATE".into(), "1".into()));
        env.push(("MUSE_LOGIN".into(), "0".into()));
        env.push(("MUSE_LAUNCHER_INSTALL".into(), "0".into()));
        let stepper = MuseStepper { command, env, checked_help: false };
        Ok(UsagePlan::Steps { email: None, plan: None, renews_at: None, stepper: Box::new(stepper) })
    }
}

#[derive(Debug)]
struct MuseStepper {
    command: String,
    env: Vec<(String, String)>,
    checked_help: bool,
}

impl UsageStepper for MuseStepper {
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
                return StepAction::Failed("installed muse version does not support `muse usage`".into());
            }
            return StepAction::Command(Box::new(UsageCommandRequest {
                command: OneShot {
                    argv: vec![self.command.clone(), "usage".into(), "--json".into()],
                    env: self.env.clone(),
                    ..Default::default()
                },
                timeout: USAGE_TIMEOUT,
            }));
        }
        parse_muse_output(&stdout, &stderr, success)
    }
}

fn parse_muse_output(stdout: &str, stderr: &str, success: bool) -> StepAction {
    let lower = format!("{stdout}\n{stderr}").to_ascii_lowercase();
    if !success && (lower.contains("not logged in") || lower.contains("not signed in")) {
        return StepAction::SignedOut("not signed in");
    }
    let Ok(body) = serde_json::from_str::<Value>(stdout.trim()) else {
        return StepAction::Failed(if success {
            "unreadable muse usage output".into()
        } else {
            "muse usage failed".into()
        });
    };
    if body.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return StepAction::Failed("unsupported muse usage schema".into());
    }
    let Some(allowance) = body.get("allowance").filter(|v| v.is_object()) else {
        return StepAction::Failed("no muse usage allowance".into());
    };
    let mut windows = Vec::new();
    for (key, minutes) in [("window", 300u32), ("weekly", WEEK_MINUTES)] {
        if let Some(w) = allowance.get(key).filter(|v| v.is_object()) {
            if let Some(pct) = w.get("usedPercent").and_then(Value::as_f64) {
                let resets_at = w.get("resetsAtMs").and_then(Value::as_u64).filter(|&ms| ms > 0).map(|ms| ms / 1000);
                windows.push(UsageWindow { minutes, percent: pct.clamp(0.0, 100.0), resets_at, model: None });
            }
        }
    }
    if windows.is_empty() {
        return StepAction::Failed("no muse usage windows".into());
    }
    let plan = allowance.get("tier").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    StepAction::Done(UsageReport { windows, plan, ..UsageReport::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gates_on_help_and_parses_muse_usage_json() {
        let mut stepper = MuseStepper { command: "muse".into(), env: Vec::new(), checked_help: false };
        let StepAction::Command(help_cmd) = stepper.start() else { panic!("expected help command") };
        assert_eq!(help_cmd.command.argv, ["muse", "--help"]);

        let next = stepper.step(StepInput::Command {
            success: true,
            stdout: "Usage: muse [options]\n\nCommands:\n  login   Sign in\n  usage   Show usage\n".into(),
            stderr: String::new(),
        });
        let StepAction::Command(usage_cmd) = next else { panic!("expected usage command") };
        assert_eq!(usage_cmd.command.argv, ["muse", "usage", "--json"]);

        let done = stepper.step(StepInput::Command {
            success: true,
            stdout: r#"{"schemaVersion":1,"allowance":{"tier":"Pro","window":{"usedPercent":18.5,"resetsAtMs":1795010000000},"weekly":{"usedPercent":112,"resetsAtMs":1795500000000}}}"#.into(),
            stderr: String::new(),
        });
        let StepAction::Done(report) = done else { panic!("expected Done, got {done:?}") };
        assert_eq!(report.plan.as_deref(), Some("Pro"));
        assert_eq!(report.windows.len(), 2);
        assert_eq!(report.windows[0].percent, 18.5);
        assert_eq!(report.windows[1].percent, 100.0);
    }

    #[test]
    fn rejects_old_muse_without_usage_subcommand() {
        let mut stepper = MuseStepper { command: "muse".into(), env: Vec::new(), checked_help: false };
        let _ = stepper.start();
        let next = stepper.step(StepInput::Command {
            success: true,
            stdout: "Commands:\n  login   Sign in\n".into(),
            stderr: String::new(),
        });
        assert!(matches!(next, StepAction::Failed(_)));
    }
}
