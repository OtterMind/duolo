//! Account usage reports and the interface implemented by native usage providers.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

/// One quota window.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageWindow {
    /// Window length in minutes: 300 is 5 hours, 10080 is one week, 43200 is 30 days.
    pub minutes: u32,
    /// Usage percentage, 0-100.
    pub percent: f64,
    /// When the window resets (Unix seconds), or None when unknown (e.g. a 5-hour window not yet started).
    pub resets_at: Option<u64>,
    /// Model or pool scope reported by the provider (e.g. `Opus`, `Gemini Models`); None for account-wide limits.
    pub model: Option<String>,
}

/// Usage paid for beyond the subscription plan, or a prepaid balance.
#[derive(Debug, Clone, PartialEq)]
pub enum Extra {
    /// Monthly extra spend beyond plan allowance (converted to major currency units).
    Spend { currency: String, spent: f64, limit: Option<f64> },
    /// Purchased credits balance.
    Credits { balance: f64, unlimited: bool },
    /// Prepaid monetary balance (e.g. DeepSeek API balance).
    Balance { currency: String, balance: f64 },
}

/// Parsed account usage report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageReport {
    /// Ordered from shortest to longest window, with per-model windows after account-wide ones.
    pub windows: Vec<UsageWindow>,
    pub extra: Option<Extra>,
    /// Plan name reported by the provider (fresher than credentials).
    pub plan: Option<String>,
    /// Account email or login discovered from the response when not already known from credentials.
    pub email: Option<String>,
    /// Available usage-limit reset credits. None when it isn't known, not when there are none.
    pub reset_credits: Option<u32>,
}

/// A single GET request and parser for checking account usage.
pub struct UsageQuery {
    pub url: String,
    /// Carries tokens: never printed in Debug output.
    pub headers: Vec<(String, String)>,
    /// Account email or login read from credentials.
    pub email: Option<String>,
    /// Subscription plan from credentials (`Max 20x`, `Pro`, ...).
    pub plan: Option<String>,
    /// Subscription renewal timestamp (Unix seconds), when known.
    pub renews_at: Option<u64>,
    /// The agent holds what renews the token: if refused, it is renewed the next time the agent runs with this account,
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
        self.headers.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Parse the response body; unrecognized windows are omitted.
    pub fn parse(&self, body: &Value) -> UsageReport {
        (self.parse)(body)
    }
}

// Tokens must never appear in debug output.
impl std::fmt::Debug for UsageQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UsageQuery")
            .field("url", &self.url)
            .field("email", &self.email)
            .field("plan", &self.plan)
            .finish_non_exhaustive()
    }
}

/// HTTP method for a [`UsageHttpRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
}

/// An HTTP step executed by the engine for a [`UsageStepper`].
pub struct UsageHttpRequest {
    pub method: HttpMethod,
    pub url: String,
    /// May carry tokens or cookies: never printed in Debug output.
    pub headers: Vec<(String, String)>,
    /// Optional request body; never printed in Debug output.
    pub body: Option<String>,
    pub content_type: Option<&'static str>,
    pub timeout: Duration,
}

impl std::fmt::Debug for UsageHttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UsageHttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// A local CLI command step executed by the engine for a [`UsageStepper`].
#[derive(Debug, Clone)]
pub struct UsageCommandRequest {
    pub command: duolo_core::process::OneShot,
    pub timeout: Duration,
}

/// Result of executing one [`UsageHttpRequest`] or [`UsageCommandRequest`].
#[derive(Debug, Clone)]
pub enum StepInput {
    Http { status: u16, body: String, retry_after: Option<String> },
    HttpError(String),
    Command { success: bool, stdout: String, stderr: String },
    CommandError(String),
}

/// Next action returned by a [`UsageStepper`].
#[derive(Debug)]
pub enum StepAction {
    Http(UsageHttpRequest),
    Command(Box<UsageCommandRequest>),
    Done(UsageReport),
    SignedOut(&'static str),
    Expired(&'static str),
    RateLimited { retry_after: Option<String>, why: String },
    Failed(String),
}

/// Multi-step usage fetch state machine, driven outside the engine lock.
pub trait UsageStepper: std::fmt::Debug + Send {
    fn start(&mut self) -> StepAction;
    fn step(&mut self, input: StepInput) -> StepAction;
}

/// How a usage source fetches its report.
#[derive(Debug)]
pub enum UsagePlan {
    /// Single GET request.
    Http(UsageQuery),
    /// Multi-step HTTP and/or CLI command sequence.
    Steps { email: Option<String>, plan: Option<String>, renews_at: Option<u64>, stepper: Box<dyn UsageStepper> },
}

/// Account paths and runtime context used by the active provider.
#[derive(Debug, Clone)]
pub struct UsageLocation {
    /// An explicitly selected account directory.
    pub explicit: Option<PathBuf>,
    /// It is an account added next to the default one, not the default one in a folder the user's variable names.
    pub added: bool,
    /// Default agent directory when an explicit account is absent.
    pub default: PathBuf,
    /// Agent CLI command name (e.g. `agy`, `grok`, `muse`).
    pub command: String,
    /// Arguments that go right after it to run as the account ([`crate::Plugin::account_args`]).
    pub args: Vec<String>,
    /// Environment variables configured for this agent (start env + user settings).
    pub env: Vec<(String, String)>,
    /// Environment variables stripped before spawning child processes.
    pub env_remove: Vec<String>,
    /// What the user saved for reading this account's usage (`[account].usage_keys`), by variable. Only for asking the
    /// provider: not in `env`, which commands are run with.
    pub saved: Vec<(String, String)>,
}

impl UsageLocation {
    pub fn dir(&self) -> &Path {
        self.explicit.as_deref().unwrap_or(&self.default)
    }

    /// What the user saved in Settings under this variable's name.
    pub fn saved(&self, name: &str) -> Option<String> {
        self.saved.iter().find(|(k, _)| k == name).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty())
    }

    /// Look up what the user saved in Settings, then an environment variable in the agent's configured env, then the
    /// host process env.
    pub fn env_var(&self, name: &str) -> Option<String> {
        if let Some(saved) = self.saved(name) {
            return Some(saved);
        }
        let windows = cfg!(windows);
        let found = self
            .env
            .iter()
            .rev()
            .find(|(k, _)| if windows { k.eq_ignore_ascii_case(name) } else { k == name })
            .map(|(_, v)| v.clone())
            .or_else(|| duolo_core::process::var_os(name).and_then(|v| v.into_string().ok()));
        found.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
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
    /// Prepare a simple GET request outside the engine lock; default returns `SignedOut` for stepper-only sources.
    fn query(&self, _at: &UsageLocation, _now: u64) -> Result<UsageQuery, NoQuery> {
        Err(NoQuery::SignedOut)
    }

    /// Prepare a full fetch plan (simple GET, CLI command, or multi-step HTTP sequence).
    fn plan(&self, at: &UsageLocation, now: u64) -> Result<UsagePlan, NoQuery> {
        self.query(at, now).map(UsagePlan::Http)
    }

    /// Whether the provider has usage-limit resets to spend ([`UsageSource::reset`]).
    fn offers_reset(&self) -> bool {
        false
    }

    /// Prepare spending one usage-limit reset; `request` names this one, so trying it again doesn't spend a second.
    /// None where the provider has none, or for missing or expired credentials.
    fn reset(&self, _at: &UsageLocation, _now: u64, _request: &str) -> Option<ResetQuery> {
        None
    }

    /// Whether `window` limits turns on `model`, for a provider whose windows are each for some of its models. Yes when
    /// it can't be told.
    fn limits(&self, _window: &UsageWindow, _model: &str) -> bool {
        true
    }

    /// Who is signed in, read from the account's files without asking the provider (no token in it): two folders
    /// signed in to the same login are one account, with one quota. None when signed out or it can't be told.
    fn login(&self, _at: &UsageLocation) -> Option<String> {
        None
    }
}
