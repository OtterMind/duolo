//! 调度引擎：管理项目、任务、worktree 和 Agent 进程的生命周期。
//!
//! 引擎不依赖任何界面。现在由 TUI 直接持有；以后拆出守护进程 `duolod` 时，
//! 这里的公开方法就是守护进程对外提供的接口，终端、手机和网页客户端都通过它操作。

mod accounts;
pub mod actions;
pub mod attachments;
pub mod automation;
pub mod changes;
mod chat;
#[cfg(test)]
mod conformance;
mod diffs;
mod early_exit;
pub use early_exit::EARLY_EXIT;
pub use events::read_since as events_since;
pub mod dispatch;
mod engine;
mod env;
mod events;
mod handoff;
pub mod home;
pub mod hooks;
mod live;
pub mod ops;
pub mod patrol;
mod permissions;
mod prompt;
mod quota_wait;
mod restart;
mod review;
mod setup;
mod shells;
mod status;
mod switch;
mod tools;
pub mod wake;
pub use tools::ProjectGrants;
mod task_status;
mod updates;
pub mod usage;

pub use accounts::{account_status, account_token, AccountStatus};
pub use automation::AutomationDraft;
pub use changes::LineComment;
pub use duolo_agent::{Account, AccountSource, Extra, Plugin, Registry, UsageWindow};
pub use duolo_chat::Draft;
pub use duolo_git::DiffStat;
pub use duolo_pty::{Session, Size};
pub use engine::{repos_in, Closed, Closing, Engine, NewTask, TaskOptions};
pub use env::{check_environment, Check, CheckKind};
pub use handoff::{LOG_LIMIT, LOG_MESSAGE_CHARS};
pub use live::{Digest, FreshSession, Switched};
pub use permissions::chat_permissions;
pub use quota_wait::QuotaWait;
pub use restart::RestartMarks;
pub use setup::{signed_in, start_setup, SetupStep};
pub use status::{AgentStatus, Summary};
pub use updates::{agent_versions, duolo_update, Release, UpdateSchedule};
