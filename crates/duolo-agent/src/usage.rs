//! Account usage reports and the interface implemented by native usage providers.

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
    pub headers: Vec<(&'static str, String)>,
    /// 凭据里顺便读到的登录邮箱。
    pub email: Option<String>,
    /// 凭据里的套餐（`Max 20x`、`Pro`…）。
    pub plan: Option<String>,
    /// 订阅续到什么时候（Unix 秒），知道时才有。
    pub renews_at: Option<u64>,
    /// The agent holds what renews the token: refused, it is renewed the next time the agent runs with this account,
    /// rather than signed out.
    pub renewable: bool,
    pub parse: fn(&Value) -> UsageReport,
}

/// Why there is no request to send for an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoQuery {
    /// No credentials, or none that can be renewed: sign in again.
    SignedOut,
    /// The token has expired and the agent renews it the next time it runs with this account. Nobody else does: a
    /// renewal spends the old refresh token, so renewing it here could sign out the agent using it.
    Expired,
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

/// Account paths used by the active provider.
#[derive(Debug, Clone)]
pub struct UsageLocation {
    /// An explicitly selected account directory.
    pub explicit: Option<PathBuf>,
    /// Default agent directory when an explicit account is absent.
    pub default: PathBuf,
}

impl UsageLocation {
    pub fn dir(&self) -> &Path {
        self.explicit.as_deref().unwrap_or(&self.default)
    }
}

/// Spending one of an account's usage-limit resets ([`UsageReport::reset_credits`]): a POST and how to read its answer.
pub struct ResetQuery {
    pub url: &'static str,
    /// With the token: never printed.
    pub headers: Vec<(&'static str, String)>,
    pub body: Value,
    pub parse: fn(&Value) -> Option<ResetOutcome>,
}

impl std::fmt::Debug for ResetQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetQuery").field("url", &self.url).finish_non_exhaustive()
    }
}

/// What spending a reset did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetOutcome {
    /// The used-up windows start over (how many).
    Reset { windows: u32 },
    /// Nothing is used up now: no reset was spent.
    NothingToReset,
    /// None left.
    NoCredit,
}

/// A compiled provider for an account usage source. Times are Unix seconds.
pub trait UsageSource: std::fmt::Debug + Send + Sync {
    /// Prepare a request outside the engine lock; why not, for missing or expired credentials.
    fn query(&self, at: &UsageLocation, now: u64) -> Result<UsageQuery, NoQuery>;

    /// Whether the provider has usage-limit resets to spend ([`UsageSource::reset`]).
    fn offers_reset(&self) -> bool {
        false
    }

    /// Prepare spending one usage-limit reset; `request` names this one, so trying it again doesn't spend a second.
    /// None where the provider has none, or for missing or expired credentials.
    fn reset(&self, _at: &UsageLocation, _now: u64, _request: &str) -> Option<ResetQuery> {
        None
    }

    /// Who is signed in, read from the account's files without asking the provider (no token in it): two folders
    /// signed in to the same login are one account, with one quota. None when signed out or it can't be told.
    fn login(&self, _at: &UsageLocation) -> Option<String> {
        None
    }
}
