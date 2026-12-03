//! 账号的额度：当前 5 小时窗口、本周各用了多少（和 Agent 自己的 `/usage` 一样）。
//!
//! 每种 Agent 的写法实现 [`Source`]，插件的声明（`[account].usage`）按名字引用。做法都一样：读 Agent 自己存下的
//! 登录凭据（只读），拿 access token 问服务商查额度的接口（就是 Agent 自己查额度用的那个）。
//! **绝不刷新令牌**：刷新会换掉 refresh token，Agent 自己的登录就掉了；令牌过期了就不查，等 Agent 自己刷新。
//! 令牌只在内存里用，不写日志、不存文件，只发给查额度的接口。

use std::path::{Path, PathBuf};

use serde_json::Value;

/// 一个额度窗口。
#[derive(Debug, Clone, PartialEq)]
pub struct UsageWindow {
    /// 窗口多长：300 是 5 小时，10080 是一周。
    pub minutes: u32,
    /// 用了多少，0–100。
    pub percent: f64,
    /// 什么时候重新计算（Unix 秒），不知道时为 None（例如 5 小时窗口还没开始用）。
    pub resets_at: Option<u64>,
    /// 只算某个模型的窗口（接口给的模型名，例如 `Opus`）；None 是所有模型合起来的。
    pub model: Option<String>,
}

/// 订阅额度之外另外付费的用量。
#[derive(Debug, Clone, PartialEq)]
pub enum Extra {
    /// Claude 的超额用量：本月花了多少、上限多少（货币单位，已经换算成元 / 美元）。
    Spend { currency: String, spent: f64, limit: Option<f64> },
    /// Codex 买的 credits 余额。
    Credits { balance: f64, unlimited: bool },
}

/// 接口回答里读出来的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageReport {
    /// 按窗口从短到长，按模型的排在后面。
    pub windows: Vec<UsageWindow>,
    pub extra: Option<Extra>,
    /// 回答里给的套餐（比凭据里的新）。
    pub plan: Option<String>,
    /// Codex：还能用几次"额度重置"。
    pub reset_credits: Option<u32>,
}

/// 查一个账号的额度：一个 GET 请求和怎么读它的回答。
pub struct UsageQuery {
    pub url: &'static str,
    /// 带着令牌，不要打印。
    headers: Vec<(&'static str, String)>,
    /// 凭据里顺便读到的登录邮箱。
    pub email: Option<String>,
    /// 凭据里的套餐（`Max 20x`、`Pro`…）。
    pub plan: Option<String>,
    /// 订阅续到什么时候（Unix 秒），知道时才有。
    pub renews_at: Option<u64>,
    parse: fn(&Value) -> UsageReport,
}

impl UsageQuery {
    pub fn headers(&self) -> impl Iterator<Item = (&str, &str)> {
        self.headers.iter().map(|(k, v)| (*k, v.as_str()))
    }

    /// 读接口的回答；读不懂的窗口不要。
    pub fn parse(&self, body: &Value) -> UsageReport {
        (self.parse)(body)
    }
}

// 令牌不能出现在调试输出里。
impl std::fmt::Debug for UsageQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UsageQuery")
            .field("url", &self.url)
            .field("email", &self.email)
            .field("plan", &self.plan)
            .finish_non_exhaustive()
    }
}

/// 账号的文件夹在哪里。
#[derive(Debug, Clone)]
pub(crate) struct Where {
    /// 选账号的环境变量设成的文件夹（Duolo 里添加的、别的软件里的账号，或者用户自己设的）；没设时为 None。
    pub explicit: Option<PathBuf>,
    /// 没设环境变量时 Agent 用的文件夹（默认账号）。
    pub default: PathBuf,
}

impl Where {
    fn dir(&self) -> &Path {
        self.explicit.as_deref().unwrap_or(&self.default)
    }
}

/// 一种查额度的写法。`now` 是 Unix 秒。
pub(crate) trait Source: std::fmt::Debug + Send + Sync {
    /// 读凭据、拼出请求；没登录、令牌过期、不是订阅账号时为 None。可能要启动一个小命令（读钥匙串），要一小会儿。
    fn query(&self, at: &Where, now: u64) -> Option<UsageQuery>;
}

/// 按名字找写法。
pub(crate) fn source(name: &str) -> Option<&'static dyn Source> {
    match name {
        "claude" => Some(&ClaudeOauth),
        "codex" => Some(&ChatGpt),
        _ => None,
    }
}

/// 离过期不到这么多秒的令牌也不用：请求到了服务器可能已经过期。
const EXPIRY_MARGIN: u64 = 60;

/// Claude Code：订阅账号（OAuth 登录）的凭据。macOS 上在钥匙串里，其他系统（以及钥匙串里没有时）在
/// `<配置文件夹>/.credentials.json`，内容都是 `{"claudeAiOauth": {"accessToken", "expiresAt"(毫秒), …}}`。
/// 凭据里还有套餐（`subscriptionType`、`rateLimitTier`）。查额度用 `/usage` 的同一个接口，见 [`parse_claude`]。
#[derive(Debug)]
struct ClaudeOauth;

const CLAUDE_USAGE: &str = "https://api.anthropic.com/api/oauth/usage";

impl Source for ClaudeOauth {
    fn query(&self, at: &Where, now: u64) -> Option<UsageQuery> {
        let credentials = claude_credentials(at)?;
        let oauth = credentials.get("claudeAiOauth")?;
        let token = oauth.get("accessToken")?.as_str().filter(|t| !t.is_empty())?;
        let expires = oauth.get("expiresAt").and_then(Value::as_u64).map(|ms| ms / 1000);
        if expires.is_some_and(|at| at <= now + EXPIRY_MARGIN) {
            return None;
        }
        // 登录的邮箱在 `.claude.json` 里：设了配置文件夹时在它里面，默认账号的在家目录下。
        let profile = match &at.explicit {
            Some(dir) => dir.join(".claude.json"),
            None => duolo_core::process::home_dir().join(".claude.json"),
        };
        let email = read_json(&profile)
            .and_then(|v| v.pointer("/oauthAccount/emailAddress")?.as_str().map(str::to_string))
            .filter(|e| !e.is_empty());
        let text = |key: &str| oauth.get(key).and_then(Value::as_str).unwrap_or_default();
        Some(UsageQuery {
            url: CLAUDE_USAGE,
            headers: vec![("Authorization", format!("Bearer {token}")), ("anthropic-beta", "oauth-2025-04-20".into())],
            email,
            plan: claude_plan(text("subscriptionType"), text("rateLimitTier")),
            renews_at: None,
            parse: parse_claude,
        })
    }
}

fn claude_credentials(at: &Where) -> Option<Value> {
    #[cfg(target_os = "macos")]
    if let Some(found) = keychain(&claude_keychain_service(at.explicit.as_deref())) {
        return Some(found);
    }
    read_json(&at.dir().join(".credentials.json"))
}

/// Claude Code 在钥匙串里的服务名：默认账号是 `Claude Code-credentials`；设了 `CLAUDE_CONFIG_DIR` 时
/// 后面加上 `-` 和这个路径 SHA-256 的前 8 位十六进制（Claude Code 2.1 的规则）。只有 macOS 有钥匙串。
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

/// 读钥匙串里的一项（只读，用系统自带的 `security`，Claude Code 自己也是这么读的）。没有、读不了时为 None。
#[cfg(target_os = "macos")]
fn keychain(service: &str) -> Option<Value> {
    use duolo_core::process::{output_within, OneShot, Prompted};
    let argv = ["security", "find-generic-password", "-s", service, "-w"];
    let read = OneShot { argv: argv.iter().map(|s| s.to_string()).collect(), ..Default::default() };
    let (exit, out) = output_within(Prompted::new(&read, None)?, std::time::Duration::from_secs(5)).ok()?;
    exit.success().then(|| serde_json::from_str(out.trim()).ok()).flatten()
}

/// Claude 的套餐名：`rateLimitTier` 带着倍数（`default_claude_max_20x`），`subscriptionType` 是大类（`max`、`pro`）。
fn claude_plan(subscription: &str, tier: &str) -> Option<String> {
    for (mark, name) in [("max_20x", "Max 20x"), ("max_5x", "Max 5x")] {
        if tier.contains(mark) {
            return Some(name.into());
        }
    }
    plan_name(subscription)
}

/// 套餐的显示名：首字母大写（`pro` → `Pro`）。套餐名是产品名，不翻译。
fn plan_name(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let mut chars = raw.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

/// Claude 额度接口的回答：
/// - `five_hour`、`seven_day`：`utilization`（0–100）、`resets_at`（ISO 时间；5 小时窗口还没开始用时为 null）；
/// - 按模型的每周窗口：`seven_day_opus`、`seven_day_sonnet`，或者 `limits[]` 里 `kind = weekly_scoped` 的一项
///   （`percent`、`resets_at`、`scope.model.display_name`）；
/// - 超额用量：`spend`（`used` / `limit` 是 `{amount_minor, exponent, currency}`，`enabled`），旧的写法是 `extra_usage`
///   （`is_enabled`、`used_credits`、`monthly_limit`、`decimal_places`、`currency`）。没开的不显示。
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
    UsageReport { windows, extra: claude_spend(body), plan: None, reset_credits: None }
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

/// Codex：用 ChatGPT 登录时的凭据在 `<CODEX_HOME>/auth.json`（`tokens.access_token`、`tokens.account_id`）。
/// id_token 里有套餐（`chatgpt_plan_type`）和订阅续到什么时候（`chatgpt_subscription_active_until`）。
/// 查额度用它自己的 `/status` 用的接口，见 [`parse_chatgpt`]。
#[derive(Debug)]
struct ChatGpt;

const CHATGPT_USAGE: &str = "https://chatgpt.com/backend-api/wham/usage";

impl Source for ChatGpt {
    fn query(&self, at: &Where, now: u64) -> Option<UsageQuery> {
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

/// Codex 额度接口的回答：`rate_limit.primary_window` / `secondary_window` 各有 `used_percent`、
/// `limit_window_seconds`、`reset_at`（Unix 秒），有的套餐只有每周的窗口；`plan_type`；`credits`（`has_credits`、
/// `unlimited`、`balance` 是字符串）；`rate_limit_reset_credits.available_count`（还能用几次额度重置）。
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

/// JWT 中间一段（不验证签名，只看过期时间和邮箱）。
fn jwt_claims(token: &str) -> Option<Value> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// ISO 8601 时间（`2026-11-28T22:10:00.841270+00:00`）换成 Unix 秒。
fn parse_time(text: &str) -> Option<u64> {
    let time = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    u64::try_from(time.timestamp()).ok()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_795_000_000;

    fn place(dir: &Path) -> Where {
        Where { explicit: Some(dir.to_path_buf()), default: dir.join("unused") }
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
    fn reads_claude_usage() {
        // 真实回答的样子（2026-11，Claude Code 2.1 查的同一个接口），多余的字段省掉了。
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
            "按模型的窗口不重复"
        );
        assert_eq!(report.extra, None, "没开超额用量不显示");
        // 5 小时窗口还没开始用：没有重置时间；utilization 为 null 的窗口不要。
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
        // 旧的写法。
        let legacy = json!({"extra_usage": {"is_enabled": true, "used_credits": 250, "monthly_limit": 2000, "currency": "EUR", "decimal_places": 2}});
        assert_eq!(claude_spend(&legacy), Some(Extra::Spend { currency: "EUR".into(), spent: 2.5, limit: Some(20.0) }));
        let off = json!({"extra_usage": {"is_enabled": false, "used_credits": 250}});
        assert_eq!(claude_spend(&off), None);
    }

    #[test]
    fn claude_plan_names() {
        assert_eq!(claude_plan("max", "default_claude_max_20x").as_deref(), Some("Max 20x"));
        assert_eq!(claude_plan("max", "default_claude_max_5x").as_deref(), Some("Max 5x"));
        assert_eq!(claude_plan("pro", "default_claude_ai").as_deref(), Some("Pro"));
        assert_eq!(claude_plan("", ""), None);
    }

    #[test]
    fn reads_chatgpt_usage() {
        // 真实回答（codex-cli 0.169，Pro 套餐只有每周的窗口），去掉了账号信息。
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
        assert_eq!(report.extra, None, "没买过 credits 不显示");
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
    fn keychain_service_follows_claude_code() {
        assert_eq!(claude_keychain_service(None), "Claude Code-credentials");
        // sha256("/Users/me/.duolo/accounts/claude/1") 的前 8 位。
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
        // 没登录（macOS 上钥匙串里也不会有这个临时文件夹的那一项）。
        assert!(ClaudeOauth.query(&at, NOW).is_none());
        let write = |expires_ms: u64| {
            let creds = json!({"claudeAiOauth": {
                "accessToken": "tok", "refreshToken": "r", "expiresAt": expires_ms,
                "subscriptionType": "max", "rateLimitTier": "default_claude_max_20x"
            }});
            std::fs::write(dir.join(".credentials.json"), creds.to_string()).unwrap();
        };
        write((NOW + 3600) * 1000);
        std::fs::write(dir.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"me@example.com"}}"#).unwrap();
        let query = ClaudeOauth.query(&at, NOW).unwrap();
        assert_eq!(query.url, CLAUDE_USAGE);
        assert_eq!(query.email.as_deref(), Some("me@example.com"));
        assert_eq!(query.plan.as_deref(), Some("Max 20x"));
        let headers: Vec<_> = query.headers().collect();
        assert_eq!(headers, [("Authorization", "Bearer tok"), ("anthropic-beta", "oauth-2025-04-20")]);
        assert!(!format!("{query:?}").contains("tok"), "令牌不出现在调试输出里");
        // 过期了（或者马上过期）就不查，不去刷新。
        write((NOW + 10) * 1000);
        assert!(ClaudeOauth.query(&at, NOW).is_none());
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
        // 用 API key 登录的没有额度窗口。
        std::fs::write(dir.join("auth.json"), r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-x","tokens":null}"#)
            .unwrap();
        assert!(ChatGpt.query(&at, NOW).is_none());
    }
}
