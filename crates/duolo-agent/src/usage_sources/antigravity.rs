//! Antigravity (`agy`) account quota via `agy usage --output-format json` (for `agy >= 1.5.22`) or
//! `agy -p /usage --output-format json --print-timeout 20s` (for `1.1.11 <= agy < 1.5.22`).
//! Always probes `agy --version` (and `--help` if version is unreadable) before running usage so
//! older builds never execute `usage` as a billable model prompt.

use std::time::Duration;

use duolo_core::process::OneShot;

use super::*;

#[derive(Debug)]
pub(crate) struct Antigravity;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(25);
const WEEK_MINUTES: u32 = 7 * 24 * 60;

impl UsageSource for Antigravity {
    fn plan(&self, at: &UsageLocation, _now: u64) -> Result<UsagePlan, NoQuery> {
        let mut env = at.env.clone();
        // agy 1.4.2+ checks for "true" (not "1") to suppress background auto-updates during probes.
        env.push(("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into()));
        let command = if at.command.is_empty() { "agy".to_string() } else { at.command.clone() };
        let stepper = AntigravityStepper { command, args: at.args.clone(), env, stage: Stage::Version };
        Ok(UsagePlan::Steps { email: None, plan: None, renews_at: None, stepper: Box::new(stepper) })
    }

    fn limits(&self, window: &UsageWindow, model: &str) -> bool {
        limits_model(window, model)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Version,
    Help,
    Usage,
}

#[derive(Debug)]
struct AntigravityStepper {
    command: String,
    /// Those that run it as the account.
    args: Vec<String>,
    env: Vec<(String, String)>,
    stage: Stage,
}

impl AntigravityStepper {
    fn argv(&self, rest: &[&str]) -> Vec<String> {
        let rest = rest.iter().map(|arg| arg.to_string());
        std::iter::once(self.command.clone()).chain(self.args.iter().cloned()).chain(rest).collect()
    }

    fn probe_cmd(&self, flag: &str) -> UsageCommandRequest {
        UsageCommandRequest {
            command: OneShot { argv: self.argv(&[flag]), env: self.env.clone(), ..Default::default() },
            timeout: PROBE_TIMEOUT,
        }
    }

    fn usage_cmd(&self, legacy: bool) -> UsageCommandRequest {
        let argv = if legacy {
            self.argv(&["-p", "/usage", "--output-format", "json", "--print-timeout", "20s"])
        } else {
            self.argv(&["usage", "--output-format", "json"])
        };
        UsageCommandRequest {
            command: OneShot { argv, env: self.env.clone(), ..Default::default() },
            timeout: COMMAND_TIMEOUT,
        }
    }
}

impl UsageStepper for AntigravityStepper {
    fn start(&mut self) -> StepAction {
        StepAction::Command(Box::new(self.probe_cmd("--version")))
    }

    fn step(&mut self, input: StepInput) -> StepAction {
        let (success, stdout, stderr) = match input {
            StepInput::Command { success, stdout, stderr } => (success, stdout, stderr),
            StepInput::CommandError(err) => return StepAction::Failed(err),
            _ => return StepAction::Failed("unexpected step input".into()),
        };

        match self.stage {
            Stage::Version => {
                if !success {
                    return StepAction::Failed("agy --version exited with an error".into());
                }
                if let Some(version) = parse_semver(&stdout).or_else(|| parse_semver(&stderr)) {
                    if version >= (1, 5, 22) {
                        self.stage = Stage::Usage;
                        return StepAction::Command(Box::new(self.usage_cmd(false)));
                    }
                    if version >= (1, 1, 11) {
                        self.stage = Stage::Usage;
                        return StepAction::Command(Box::new(self.usage_cmd(true)));
                    }
                    return StepAction::Failed("installed agy version is too old for usage queries".into());
                }
                self.stage = Stage::Help;
                StepAction::Command(Box::new(self.probe_cmd("--help")))
            }
            Stage::Help => {
                let combined = format!("{stdout}\n{stderr}");
                if !help_lists_subcommand(&combined, "usage") {
                    return StepAction::Failed("installed agy version does not support `agy usage`".into());
                }
                self.stage = Stage::Usage;
                StepAction::Command(Box::new(self.usage_cmd(false)))
            }
            Stage::Usage => classify_antigravity_output(&stdout, &stderr, success)
                .unwrap_or_else(|| StepAction::Failed("unreadable antigravity usage output".into())),
        }
    }
}

fn parse_semver(text: &str) -> Option<(u32, u32, u32)> {
    for raw in text.split(|c: char| c.is_whitespace() || c == '/') {
        let trimmed = raw
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-' && c != '+')
            .trim_start_matches(['v', 'V']);
        let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
        let mut parts = core.split('.');
        let (Some(a), Some(b), Some(c), None) = (
            parts.next().and_then(|s| s.parse::<u32>().ok()),
            parts.next().and_then(|s| s.parse::<u32>().ok()),
            parts.next().and_then(|s| s.parse::<u32>().ok()),
            parts.next(),
        ) else {
            continue;
        };
        return Some((a, b, c));
    }
    None
}

/// Parse stdout/stderr of `agy usage --output-format json` (JSONL lines).
fn classify_antigravity_output(stdout: &str, stderr: &str, success: bool) -> Option<StepAction> {
    let combined = format!("{stdout}\n{stderr}");
    let lower = combined.to_ascii_lowercase();
    if lower.contains("authentication required") || lower.contains("please sign in to view account usage") {
        return Some(StepAction::SignedOut("not signed in"));
    }

    let mut error_action: Option<StepAction> = None;
    for line in combined.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix("AGY_ERROR:") {
            if let Ok(err) = serde_json::from_str::<Value>(rest.trim()) {
                let code = err.get("code").and_then(Value::as_u64);
                let status = err.get("status").and_then(Value::as_str).unwrap_or_default();
                if code == Some(401) || status == "UNAUTHENTICATED" {
                    return Some(StepAction::SignedOut("unauthenticated"));
                }
                if code == Some(403) || status == "PERMISSION_DENIED" {
                    return Some(StepAction::Failed("permission denied".into()));
                }
                if code == Some(429) || status == "RESOURCE_EXHAUSTED" {
                    return Some(StepAction::RateLimited { retry_after: None, why: "antigravity rate limited".into() });
                }
                let msg = err.get("message").and_then(Value::as_str).unwrap_or("antigravity error");
                error_action = Some(StepAction::Failed(msg.to_string()));
            }
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        // Guard against any unexpected execution that triggered a billable model turn.
        if value.get("num_turns").and_then(Value::as_u64).unwrap_or(0) > 0
            || value.get("conversation_id").and_then(Value::as_str).is_some_and(|s| !s.is_empty())
        {
            return Some(StepAction::Failed("usage command triggered a model turn".into()));
        }
        if value.get("status").and_then(Value::as_str) == Some("ERROR") {
            let msg = value.get("error").and_then(Value::as_str).unwrap_or("antigravity error");
            if msg.to_ascii_lowercase().contains("sign in") || msg.to_ascii_lowercase().contains("auth") {
                return Some(StepAction::SignedOut("not signed in"));
            }
            error_action = Some(StepAction::Failed(msg.to_string()));
            continue;
        }
        if value.pointer("/command/name").and_then(Value::as_str) == Some("usage") {
            let report = parse_antigravity_usage(&value["command"]["data"]);
            if report.windows.is_empty() {
                return Some(StepAction::Failed("no quota summary available".into()));
            }
            return Some(StepAction::Done(report));
        }
    }

    if let Some(action) = error_action {
        return Some(action);
    }
    if lower.contains("no quota summary is available") {
        return Some(StepAction::Failed("no quota summary available".into()));
    }
    if !success {
        return Some(StepAction::Failed("agy usage exited with an error".into()));
    }
    None
}

/// Its windows are per group of models, named `Gemini` and `Claude & GPT`; the model by its id (`gemini-4-neon-high`).
fn limits_model(window: &UsageWindow, model: &str) -> bool {
    let Some(group) = window.model.as_deref().filter(|_| !model.is_empty()) else { return true };
    group.to_lowercase().contains("gemini") == model.to_lowercase().starts_with("gemini")
}

fn parse_antigravity_usage(data: &Value) -> UsageReport {
    let mut windows = Vec::new();
    for group in data.get("groups").and_then(Value::as_array).into_iter().flatten() {
        let group_name = group.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let enabled: Vec<&Value> = group
            .get("buckets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|b| b.get("disabled").and_then(Value::as_bool) != Some(true))
            .collect();
        for bucket in &enabled {
            let Some(remaining) = bucket.get("remaining_fraction").and_then(Value::as_f64) else { continue };
            let minutes = match bucket.get("window").and_then(Value::as_str) {
                Some("5h") => 300,
                Some("weekly") => WEEK_MINUTES,
                _ => continue,
            };
            let percent = ((1.0 - remaining) * 100.0).clamp(0.0, 100.0);
            let resets_at = bucket.get("reset_time").and_then(Value::as_str).and_then(parse_time).filter(|&t| t > 0);
            // Count how many enabled buckets in this group share the same window length.
            let same_window = enabled
                .iter()
                .filter(|b| b.get("window").and_then(Value::as_str) == bucket.get("window").and_then(Value::as_str))
                .count();
            let model = match (group_name, same_window > 1, bucket.get("name").and_then(Value::as_str)) {
                (Some(g), true, Some(b)) if !b.trim().is_empty() => {
                    Some(format!("{g} · {}", strip_direction_suffix(b)))
                }
                (Some(g), _, _) => Some(short_group_name(g).to_string()),
                (None, _, Some(b)) if !b.trim().is_empty() => Some(strip_direction_suffix(b).to_string()),
                _ => None,
            };
            windows.push(UsageWindow { minutes, percent, resets_at, model });
        }
    }
    windows.sort_by_key(|w| w.minutes);
    UsageReport { windows, ..UsageReport::default() }
}

fn short_group_name(name: &str) -> &str {
    match name {
        "Gemini Models" => "Gemini",
        "Claude and GPT models" | "Claude and GPT Models" => "Claude & GPT",
        other => other,
    }
}

fn strip_direction_suffix(name: &str) -> &str {
    let trimmed = name.trim();
    for suffix in [" Remaining", " remaining", " Used", " used"] {
        if let Some(prefix) = trimmed.strip_suffix(suffix) {
            return prefix.trim();
        }
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stepper(args: &[&str]) -> AntigravityStepper {
        let args = args.iter().map(|a| a.to_string()).collect();
        AntigravityStepper { command: "agy".into(), args, env: Vec::new(), stage: Stage::Version }
    }

    #[test]
    fn a_window_limits_the_models_of_its_group() {
        let window = |model: Option<&str>| UsageWindow {
            minutes: 300,
            percent: 100.0,
            resets_at: None,
            model: model.map(String::from),
        };
        let limits = |group: Option<&str>, model: &str| limits_model(&window(group), model);
        assert!(limits(Some("Gemini"), "gemini-4-neon-high"));
        assert!(!limits(Some("Gemini"), "claude-sonnet-5-5"));
        assert!(limits(Some("Claude & GPT"), "claude-sonnet-5-5"));
        assert!(!limits(Some("Claude & GPT"), "gemini-4-neon-high"));
        assert!(limits(None, "gemini-4-neon-high") && limits(Some("Gemini"), ""), "not told: it may");
    }

    #[test]
    fn an_account_in_a_folder_is_asked_with_its_option_first() {
        let mut of_account = stepper(&["--gemini_dir", "/a"]);
        let StepAction::Command(first) = of_account.start() else { panic!("runs a command") };
        assert_eq!(first.command.argv, ["agy", "--gemini_dir", "/a", "--version"]);
        let version = StepInput::Command { success: true, stdout: "1.6.3\n".into(), stderr: String::new() };
        let StepAction::Command(usage) = of_account.step(version) else { panic!("asks its usage") };
        assert_eq!(usage.command.argv, ["agy", "--gemini_dir", "/a", "usage", "--output-format", "json"]);
    }

    #[test]
    fn parses_agy_usage_json() {
        let line = json!({
            "conversation_id": "",
            "status": "SUCCESS",
            "num_turns": 0,
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.93, "reset_time": "2026-12-24T15:08:30Z"},
                                {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.73, "reset_time": "2026-12-17T20:08:30Z"},
                                {"id": "disabled", "window": "5h", "remaining_fraction": 0.1, "disabled": true}
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 1.0},
                                {"id": "3p-5h", "window": "5h", "remaining_fraction": 1.0}
                            ]
                        }
                    ]
                }
            }
        });
        let action = classify_antigravity_output(&line.to_string(), "", true).unwrap();
        let StepAction::Done(report) = action else { panic!("expected Done, got {action:?}") };
        assert_eq!(report.windows.len(), 4);
        assert_eq!(report.windows[0].minutes, 300);
        assert_eq!(report.windows[0].model.as_deref(), Some("Gemini"));
        assert!((report.windows[0].percent - 27.0).abs() < 0.01);
        assert!(report.windows[0].resets_at.is_some());
        assert_eq!(report.windows[1].minutes, 300);
        assert_eq!(report.windows[1].model.as_deref(), Some("Claude & GPT"));
        assert_eq!(report.windows[1].percent, 0.0);
        assert_eq!(report.windows[2].minutes, 10080);
        assert_eq!(report.windows[2].model.as_deref(), Some("Gemini"));
        assert!((report.windows[2].percent - 7.0).abs() < 0.01);
    }

    #[test]
    fn detects_signed_out_on_stderr_and_model_turn_guard() {
        assert!(matches!(
            classify_antigravity_output("", "Authentication required. Please visit the URL", false),
            Some(StepAction::SignedOut(_))
        ));
        assert!(matches!(
            classify_antigravity_output("", r#"AGY_ERROR:{"code":401,"status":"UNAUTHENTICATED"}"#, false),
            Some(StepAction::SignedOut(_))
        ));
        assert!(matches!(
            classify_antigravity_output(r#"{"status":"SUCCESS","num_turns":1,"conversation_id":"abc"}"#, "", true),
            Some(StepAction::Failed(_))
        ));
    }

    #[test]
    fn gates_usage_invocation_on_version_and_help() {
        // Modern agy (>= 1.5.22) uses `agy usage --output-format json`.
        let mut modern = stepper(&[]);
        let StepAction::Command(probe) = modern.start() else { panic!("expected --version probe") };
        assert_eq!(probe.command.argv, ["agy", "--version"]);
        let next = modern.step(StepInput::Command { success: true, stdout: "1.5.32\n".into(), stderr: String::new() });
        let StepAction::Command(cmd) = next else { panic!("expected usage command, got {next:?}") };
        assert_eq!(cmd.command.argv, ["agy", "usage", "--output-format", "json"]);

        // 1.1.11..1.5.21 uses `agy -p /usage`.
        let mut mid = stepper(&[]);
        let _ = mid.start();
        let next = mid.step(StepInput::Command { success: true, stdout: "1.5.16\n".into(), stderr: String::new() });
        let StepAction::Command(cmd) = next else { panic!("expected legacy print usage, got {next:?}") };
        assert_eq!(cmd.command.argv[1..3], ["-p", "/usage"]);

        // Older than 1.1.11 refuses without invoking a prompt.
        let mut old = stepper(&[]);
        let _ = old.start();
        let next = old.step(StepInput::Command { success: true, stdout: "1.0.9\n".into(), stderr: String::new() });
        assert!(matches!(next, StepAction::Failed(_)));

        // Unparseable version on a dev build checks `--help` (written to stderr by real agy) before running `usage`.
        let mut dev_with_usage = stepper(&[]);
        let _ = dev_with_usage.start();
        let next =
            dev_with_usage.step(StepInput::Command { success: true, stdout: "dev\n".into(), stderr: String::new() });
        let StepAction::Command(help) = next else { panic!("expected --help probe") };
        assert_eq!(help.command.argv, ["agy", "--help"]);
        let allowed = dev_with_usage.step(StepInput::Command {
            success: true,
            stdout: String::new(),
            stderr: "Usage of agy:\n  --model  Model\n\nAvailable subcommands:\n  login  Sign in\n  usage  Show account quota usage\n".into(),
        });
        let StepAction::Command(cmd) = allowed else { panic!("expected usage command, got {allowed:?}") };
        assert_eq!(cmd.command.argv, ["agy", "usage", "--output-format", "json"]);

        // Unparseable version without `usage` in `--help` refuses cleanly.
        let mut unknown = stepper(&[]);
        let _ = unknown.start();
        let _ = unknown.step(StepInput::Command { success: true, stdout: "dev\n".into(), stderr: String::new() });
        let refused = unknown.step(StepInput::Command {
            success: true,
            stdout: "Available subcommands:\n  login  Sign in\n".into(),
            stderr: String::new(),
        });
        assert!(matches!(refused, StepAction::Failed(_)));

        // Non-zero `--version` never misparses a version number from error output.
        let mut broken = stepper(&[]);
        let _ = broken.start();
        let failed = broken.step(StepInput::Command {
            success: false,
            stdout: String::new(),
            stderr: "dyld: binary requires macOS 14.0.0\n".into(),
        });
        assert!(matches!(failed, StepAction::Failed(_)));

        assert_eq!(parse_semver("1.5.22-rc.1"), Some((1, 5, 22)));
        assert_eq!(parse_semver("agy/v1.5.32"), Some((1, 5, 32)));
        assert_eq!(parse_semver("127.0.0.1"), None);
    }
}
