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
    /// 什么时候重新计算（Unix 秒），不知道时为 None。
    pub resets_at: Option<u64>,
}

/// 查一个账号的额度：一个 GET 请求和怎么读它的回答。
pub struct UsageQuery {
    pub url: &'static str,
    /// 带着令牌，不要打印。
    headers: Vec<(&'static str, String)>,
    /// 凭据里顺便读到的登录邮箱。
    pub email: Option<String>,
    parse: fn(&Value) -> Vec<UsageWindow>,
}

impl UsageQuery {
    pub fn headers(&self) -> impl Iterator<Item = (&str, &str)> {
        self.headers.iter().map(|(k, v)| (*k, v.as_str()))
    }

    /// 读接口的回答，按窗口从短到长；读不懂的窗口不要。
    pub fn parse(&self, body: &Value) -> Vec<UsageWindow> {
        (self.parse)(body)
    }
}

// 令牌不能出现在调试输出里。
impl std::fmt::Debug for UsageQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UsageQuery").field("url", &self.url).field("email", &self.email).finish_non_exhaustive()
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
/// 查额度用 `/usage` 的同一个接口，回答里 `five_hour`、`seven_day` 各有 `utilization`（0–100）和 `resets_at`。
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
        Some(UsageQuery {
            url: CLAUDE_USAGE,
            headers: vec![("Authorization", format!("Bearer {token}")), ("anthropic-beta", "oauth-2025-04-20".into())],
            email,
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

fn parse_claude(body: &Value) -> Vec<UsageWindow> {
    [("five_hour", 300), ("seven_day", 7 * 24 * 60)]
        .into_iter()
        .filter_map(|(key, minutes)| {
            let window = body.get(key)?;
            let percent = window.get("utilization")?.as_f64()?;
            let resets_at = window.get("resets_at").and_then(Value::as_str).and_then(parse_time);
            Some(UsageWindow { minutes, percent: percent.clamp(0.0, 100.0), resets_at })
        })
        .collect()
}

/// Codex：用 ChatGPT 登录时的凭据在 `<CODEX_HOME>/auth.json`（`tokens.access_token`、`tokens.account_id`）。
/// 查额度用它自己的 `/status` 用的接口，回答里 `rate_limit.primary_window` / `secondary_window` 各有
/// `used_percent`、`limit_window_seconds`、`reset_at`（Unix 秒）。有的套餐只有每周的窗口。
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
        let email = tokens
            .get("id_token")
            .and_then(Value::as_str)
            .and_then(jwt_claims)
            .and_then(|c| c.get("email")?.as_str().map(str::to_string))
            .filter(|e| !e.is_empty());
        Some(UsageQuery { url: CHATGPT_USAGE, headers, email, parse: parse_chatgpt })
    }
}

fn parse_chatgpt(body: &Value) -> Vec<UsageWindow> {
    let Some(limits) = body.get("rate_limit") else { return Vec::new() };
    let mut windows: Vec<UsageWindow> = ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|key| {
            let window = limits.get(key)?;
            let percent = window.get("used_percent")?.as_f64()?;
            let seconds = window.get("limit_window_seconds")?.as_u64().filter(|s| *s >= 60)?;
            Some(UsageWindow {
                minutes: u32::try_from(seconds / 60).ok()?,
                percent: percent.clamp(0.0, 100.0),
                resets_at: window.get("reset_at").and_then(Value::as_u64),
            })
        })
        .collect();
    windows.sort_by_key(|w| w.minutes);
    windows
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

    #[test]
    fn reads_claude_usage() {
        // 真实回答的样子（2026-11，Claude Code 2.1.311 查的同一个接口），多余的字段省掉了一些。
        let body = json!({
            "five_hour": {"utilization": 26.0, "resets_at": "2026-11-28T22:10:00.841270+00:00", "limit_dollars": null},
            "seven_day": {"utilization": 40.0, "resets_at": "2026-12-01T12:00:00.841289+00:00"},
            "seven_day_opus": null,
            "seven_day_sonnet": null,
            "extra_usage": {"is_enabled": false, "utilization": null},
            "limits": [{"kind": "session", "percent": 26, "resets_at": "2026-11-28T22:10:00.841270+00:00"}]
        });
        assert_eq!(
            parse_claude(&body),
            [
                UsageWindow { minutes: 300, percent: 26.0, resets_at: Some(1_795_903_800) },
                UsageWindow { minutes: 10080, percent: 40.0, resets_at: Some(1_796_126_400) },
            ]
        );
        // 没有某个窗口、utilization 为 null 时不要它。
        let partial =
            json!({"five_hour": {"utilization": null, "resets_at": null}, "seven_day": {"utilization": 120.5}});
        assert_eq!(parse_claude(&partial), [UsageWindow { minutes: 10080, percent: 100.0, resets_at: None }]);
        assert!(parse_claude(&json!({"error": {"type": "authentication_error"}})).is_empty());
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
            "credits": {"has_credits": false}
        });
        assert_eq!(parse_chatgpt(&weekly), [UsageWindow { minutes: 10080, percent: 6.0, resets_at: Some(1796225375) }]);
        let both = json!({"rate_limit": {
            "primary_window": {"used_percent": 12.5, "limit_window_seconds": 604800, "reset_at": 1796225375},
            "secondary_window": {"used_percent": 81, "limit_window_seconds": 18000, "reset_at": 1795003600}
        }});
        let minutes: Vec<u32> = parse_chatgpt(&both).iter().map(|w| w.minutes).collect();
        assert_eq!(minutes, [300, 10080]);
        assert!(parse_chatgpt(&json!({"detail": "Unauthorized"})).is_empty());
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
            let creds = json!({"claudeAiOauth": {"accessToken": "tok", "refreshToken": "r", "expiresAt": expires_ms}});
            std::fs::write(dir.join(".credentials.json"), creds.to_string()).unwrap();
        };
        write((NOW + 3600) * 1000);
        std::fs::write(dir.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"me@example.com"}}"#).unwrap();
        let query = ClaudeOauth.query(&at, NOW).unwrap();
        assert_eq!(query.url, CLAUDE_USAGE);
        assert_eq!(query.email.as_deref(), Some("me@example.com"));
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
                    "id_token": jwt(&json!({"email": "me@example.com"})),
                    "account_id": "acc-1"
                }
            });
            std::fs::write(dir.join("auth.json"), auth.to_string()).unwrap();
        };
        write(NOW + 3600);
        let query = ChatGpt.query(&at, NOW).unwrap();
        assert_eq!(query.email.as_deref(), Some("me@example.com"));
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
