//! Duolo 的领域模型、配置和本地持久化。
//!
//! 这个 crate 不依赖终端、进程或 UI，只描述"有哪些项目、任务和 Agent"以及它们如何保存。
//! 调度引擎、TUI，以及以后的守护进程和手机端协议都建立在这里的类型之上。

pub mod account;
pub mod config;
pub mod dispatch;
pub mod error;
pub mod errors;
pub mod event;
pub mod file_lock;
pub mod forge;
pub mod github;
pub mod gitlab;
pub mod hook;
pub mod i18n;
pub mod keep;
pub mod log;
pub mod model;
pub mod models;
pub mod paths;
pub mod pending;
#[cfg(unix)]
pub mod private_dir;
pub mod process;
pub mod proctree;
pub mod redact;
pub mod reports;
pub mod settings;
pub mod storage;
pub mod store;
pub mod system;
pub mod text;
pub mod tokens;
pub mod tools;
pub mod wake;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod win_registry;
pub mod wire;

pub use account::Account;
pub use config::{AgentOverride, Config, VoiceConfig};
pub use dispatch::{
    ActionOutcome, ActionStatus, Autonomy, BotAsk, BotWake, PatrolReport, PatrolState, Plan, PlanAction,
    PlanAutomation, PlanId, PlanItem, PlanStatus, Risk,
};
pub use error::UserError;
pub use event::{
    screen_key, without_rewound, ChangedFile, Command, CommandResult, EventKind, FindingRevision, FormAnswer,
    HandoffMode, HandoffSeen, Image, PromptTransform, Question, QuestionOption, Speaker, TaskEvent, TextInput,
    ToolCall,
};
pub use file_lock::FileLock;
pub use i18n::{t, tf};
pub use model::{
    AgentKey, AgentKind, AgentRole, AgentSpec, Automation, AutomationId, AutomationRun, Checkout, CheckoutRef,
    Decision, Departure, Finding, FindingReply, IssueRef, Permission, Project, ProjectId, QueuedAnswer, Review,
    ReviewSeen, ReviewWatch, RunOutcome, RunResult, RunStatus, RunTrigger, Severity, State, Surface, Task, TaskAccount,
    TaskId, TaskModel, Verdict,
};
pub use paths::Paths;
pub use settings::{OnQuit, Settings, TaskToolbar, UserEnv};
pub use store::{Loaded, Stamp, Store};

/// The build this program is: the release version when the release workflow sets `DUOLO_VERSION` (the tag, such as
/// `v1.2.3`), without the `v`. Anything that tells or compares Duolo's version uses this: `CARGO_PKG_VERSION` is a
/// placeholder that stays the same in every release.
pub fn build() -> &'static str {
    let version = option_env!("DUOLO_VERSION").filter(|v| !v.is_empty()).unwrap_or(env!("CARGO_PKG_VERSION"));
    version.strip_prefix('v').unwrap_or(version)
}
