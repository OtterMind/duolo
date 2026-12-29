//! Mistral Vibe (`vibe`) monthly budget via `GET https://api.mistral.ai/v1/billing/budget`, the endpoint its own footer
//! reads (as Orca does), with the API key it uses: `MISTRAL_API_KEY`, else the `.env` in its home.
//!
//! A key or browser sign-in kept in the system's credential store is not read: on macOS those items trust only Vibe's
//! Python, so each read would ask the user for their password.

use std::path::PathBuf;

use super::*;

#[derive(Debug)]
pub(crate) struct MistralVibe;

const BUDGET: &str = "https://api.mistral.ai/v1/billing/budget";
const KEY: &str = "MISTRAL_API_KEY";
const MONTH_MINUTES: u32 = 30 * 24 * 60;

impl UsageSource for MistralVibe {
    fn query(&self, at: &UsageLocation, _now: u64) -> Result<UsageQuery, NoQuery> {
        let home = at
            .explicit
            .clone()
            .or_else(|| at.env_var("VIBE_HOME").map(PathBuf::from))
            .unwrap_or_else(|| duolo_core::process::home_dir().join(".vibe"));
        let key = at
            .env_var(KEY)
            .or_else(|| dotenv_key(&std::fs::read_to_string(home.join(".env")).ok()?))
            .ok_or(NoQuery::SignedOut)?;
        Ok(UsageQuery {
            url: BUDGET.to_string(),
            headers: vec![
                ("Authorization".into(), format!("Bearer {key}")),
                ("Accept".into(), "application/json".into()),
            ],
            email: None,
            plan: None,
            renews_at: None,
            renewable: false,
            parse: parse_budget,
        })
    }
}

/// The key in a `.env` file: `KEY=value`, maybe quoted, maybe after `export`. The last one counts.
fn dotenv_key(text: &str) -> Option<String> {
    let found = text.lines().rev().find_map(|line| {
        let line = line.trim();
        let (name, value) = line.strip_prefix("export ").unwrap_or(line).split_once('=')?;
        (name.trim() == KEY).then_some(value.trim())
    })?;
    let quoted = ['"', '\''].into_iter().find_map(|q| found.strip_prefix(q)?.split_once(q).map(|(value, _)| value));
    let value = quoted.unwrap_or_else(|| found.split(" #").next().unwrap_or_default()).trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// No budget, or one of zero, is a plan without Vibe usage: nothing to show.
fn parse_budget(body: &Value) -> UsageReport {
    let window = body.get("vibe_budget").and_then(|budget| {
        budget.get("initial_budget").and_then(Value::as_f64).filter(|initial| *initial > 0.0)?;
        let percent = budget.get("usage_percentage").and_then(Value::as_f64)?;
        Some(UsageWindow {
            minutes: MONTH_MINUTES,
            percent: percent.clamp(0.0, 100.0),
            resets_at: budget.get("reset_at").and_then(Value::as_str).and_then(parse_time),
            model: None,
        })
    });
    UsageReport { windows: window.into_iter().collect(), ..UsageReport::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_the_monthly_budget() {
        let body = json!({
            "vibe_budget": {"usage_percentage": 37.5, "initial_budget": 100.0, "reset_at": "2027-01-01T00:00:00Z"}
        });
        let report = parse_budget(&body);
        assert_eq!(report.windows.len(), 1);
        assert_eq!((report.windows[0].minutes, report.windows[0].percent), (43200, 37.5));
        assert_eq!(report.windows[0].resets_at, Some(1_798_761_600));
        for none in [
            json!({}),
            json!({"vibe_budget": null}),
            json!({"vibe_budget": {"usage_percentage": 0, "initial_budget": 0}}),
        ] {
            assert!(parse_budget(&none).windows.is_empty());
        }
    }

    #[test]
    fn reads_the_key_from_vibes_env_file() {
        assert_eq!(dotenv_key("A=1\nexport MISTRAL_API_KEY=\"k-1\" # mine\n").as_deref(), Some("k-1"));
        assert_eq!(dotenv_key("MISTRAL_API_KEY=k-2 # mine").as_deref(), Some("k-2"));
        assert_eq!(dotenv_key("#MISTRAL_API_KEY=old\nMISTRAL_API_KEY=''\n"), None);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "MISTRAL_API_KEY=k-3\n").unwrap();
        let at = UsageLocation {
            explicit: Some(dir.path().to_path_buf()),
            default: PathBuf::new(),
            command: "vibe".into(),
            args: Vec::new(),
            added: false,
            // A key in the developer's own environment would win over the file.
            env: vec![(KEY.into(), "k-env".into())],
            env_remove: Vec::new(),
            saved: Vec::new(),
        };
        let query = MistralVibe.query(&at, 0).unwrap();
        assert_eq!(query.headers().next(), Some(("Authorization", "Bearer k-env")));
        assert!(!format!("{query:?}").contains("k-env"));
    }
}
