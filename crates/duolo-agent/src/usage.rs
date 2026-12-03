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
    pub parse: fn(&Value) -> UsageReport,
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

/// A compiled provider for an account usage source. Times are Unix seconds.
pub trait UsageSource: std::fmt::Debug + Send + Sync {
    /// Prepare a request outside the engine lock. Return None for missing or expired credentials.
    fn query(&self, at: &UsageLocation, now: u64) -> Option<UsageQuery>;
}
