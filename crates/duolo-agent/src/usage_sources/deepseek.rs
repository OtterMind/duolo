//! DeepSeek prepaid balance via `GET https://api.deepseek.com/user/balance` with the key DeepSeek Harness uses:
//! `DEEPSEEK_API_KEY`, else the one saved in its own settings (`$DSH_HOME/.credentials.yaml`).

use std::path::PathBuf;

use super::*;

#[derive(Debug)]
pub(crate) struct DeepSeek;

const KEY: &str = "DEEPSEEK_API_KEY";
const DEEPSEEK_BALANCE: &str = "https://api.deepseek.com/user/balance";

impl UsageSource for DeepSeek {
    fn query(&self, at: &UsageLocation, _now: u64) -> Result<UsageQuery, NoQuery> {
        let home = || at.env_var("DSH_HOME").map(PathBuf::from);
        let key = at
            .env_var(KEY)
            .or_else(|| {
                let home = home().unwrap_or_else(|| duolo_core::process::home_dir().join(".dsh"));
                saved_key(&std::fs::read_to_string(home.join(".credentials.yaml")).ok()?)
            })
            .ok_or(NoQuery::SignedOut)?;
        Ok(UsageQuery {
            url: DEEPSEEK_BALANCE.to_string(),
            headers: vec![
                ("Authorization".into(), format!("Bearer {key}")),
                ("Accept".into(), "application/json".into()),
            ],
            email: None,
            plan: None,
            renews_at: None,
            renewable: false,
            parse: parse_deepseek,
        })
    }
}

/// The key in dsh's credentials file, which it writes one to a line under `refs:` (seen in 0.3.0-rc.2):
/// `  DEEPSEEK_API_KEY: sk-…`, maybe quoted.
fn saved_key(text: &str) -> Option<String> {
    let mut refs = text.lines().skip_while(|line| line.trim_end() != "refs:").skip(1);
    let found = refs
        .by_ref()
        .take_while(|line| line.trim().is_empty() || line.starts_with([' ', '\t']))
        .find_map(|line| line.trim().strip_prefix(KEY)?.strip_prefix(':'))?;
    let key = found.trim().trim_matches(['"', '\'']);
    (!key.is_empty()).then(|| key.to_string())
}

fn parse_deepseek(body: &Value) -> UsageReport {
    let Some(entries) = body.get("balance_infos").and_then(Value::as_array) else {
        return UsageReport::default();
    };
    let mut parsed: Vec<(String, f64)> = Vec::new();
    for entry in entries.iter().take(8) {
        let Some(currency) = entry.get("currency").and_then(Value::as_str).map(str::trim).filter(|c| c.len() == 3)
        else {
            continue;
        };
        let Some(total) = parse_decimal(entry.get("total_balance")) else { continue };
        let code = currency.to_ascii_uppercase();
        if !parsed.iter().any(|(c, _)| c == &code) {
            parsed.push((code, total));
        }
    }
    // Prefer USD, then CNY, then alphabetical order (matching Orca).
    parsed.sort_by(|(a, _), (b, _)| currency_rank(a).cmp(&currency_rank(b)).then_with(|| a.cmp(b)));
    let extra = parsed.into_iter().next().map(|(currency, balance)| Extra::Balance { currency, balance });
    UsageReport { extra, ..UsageReport::default() }
}

fn currency_rank(code: &str) -> u8 {
    match code {
        "USD" => 0,
        "CNY" => 1,
        _ => 2,
    }
}

fn parse_decimal(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_deepseek_balance_preferring_usd_then_cny() {
        let body = json!({
            "is_available": true,
            "balance_infos": [
                {"currency": "CNY", "total_balance": "42.50", "granted_balance": "0.00", "topped_up_balance": "42.50"},
                {"currency": "USD", "total_balance": "12.34", "granted_balance": "2.34", "topped_up_balance": "10.00"}
            ]
        });
        let report = parse_deepseek(&body);
        assert_eq!(report.extra, Some(Extra::Balance { currency: "USD".into(), balance: 12.34 }));

        let cny_only = json!({
            "is_available": true,
            "balance_infos": [{"currency": "CNY", "total_balance": "88.00"}]
        });
        assert_eq!(parse_deepseek(&cny_only).extra, Some(Extra::Balance { currency: "CNY".into(), balance: 88.0 }));
    }

    #[test]
    fn reads_the_key_saved_in_dsh() {
        let file = "version: 1\nrefs:\n  OTHER_KEY: x\n  DEEPSEEK_API_KEY: sk-saved\n";
        assert_eq!(saved_key(file).as_deref(), Some("sk-saved"));
        assert_eq!(saved_key("refs:\n  DEEPSEEK_API_KEY: \"sk-q\"\n").as_deref(), Some("sk-q"));
        assert_eq!(saved_key("refs:\n  A: b\nother:\n  DEEPSEEK_API_KEY: no\n"), None);
        assert_eq!(saved_key("version: 1\n"), None);
    }

    #[test]
    fn uses_configured_env_key() {
        let at = UsageLocation {
            explicit: None,
            default: PathBuf::from("/tmp"),
            command: "dsh-tui".into(),
            args: Vec::new(),
            added: false,
            env: vec![("DEEPSEEK_API_KEY".into(), "sk-test".into())],
            env_remove: Vec::new(),
            saved: Vec::new(),
        };
        let query = DeepSeek.query(&at, 0).unwrap();
        assert_eq!(query.url, DEEPSEEK_BALANCE);
        assert!(!format!("{query:?}").contains("sk-test"));
    }
}
