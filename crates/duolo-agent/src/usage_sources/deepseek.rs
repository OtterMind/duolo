//! DeepSeek prepaid balance via `GET https://api.deepseek.com/user/balance` using `DEEPSEEK_API_KEY`.

use super::*;

#[derive(Debug)]
pub(crate) struct DeepSeek;

const DEEPSEEK_BALANCE: &str = "https://api.deepseek.com/user/balance";

impl UsageSource for DeepSeek {
    fn query(&self, at: &UsageLocation, _now: u64) -> Result<UsageQuery, NoQuery> {
        let key = at.env_var("DEEPSEEK_API_KEY").ok_or(NoQuery::SignedOut)?;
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
    use std::path::PathBuf;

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
    fn uses_configured_env_key() {
        let at = UsageLocation {
            explicit: None,
            default: PathBuf::from("/tmp"),
            command: "dsh-tui".into(),
            env: vec![("DEEPSEEK_API_KEY".into(), "sk-test".into())],
            ..Default::default()
        };
        let query = DeepSeek.query(&at, 0).unwrap();
        assert_eq!(query.url, DEEPSEEK_BALANCE);
        assert!(!format!("{query:?}").contains("sk-test"));
    }
}
