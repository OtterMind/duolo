//! 调度引擎：管理项目、任务、worktree 和 Agent 进程的生命周期。
//!
//! 引擎不依赖任何界面。现在由 TUI 直接持有；以后拆出守护进程 `duolod` 时，
//! 这里的公开方法就是守护进程对外提供的接口，终端、手机和网页客户端都通过它操作。

mod accounts;
pub mod acp_registry;
pub mod actions;
pub mod attachments;
pub mod automation;
pub mod changes;
mod chat;
mod chat_files;
#[cfg(test)]
mod conformance;
mod diffs;
mod early_exit;
mod edit_file;
pub use early_exit::EARLY_EXIT;
pub use events::read_since as events_since;
pub mod dispatch;
mod engine;
mod env;
mod events;
mod handoff;
pub mod held;
pub mod home;
pub mod hooks;
pub mod hosted;
pub mod install;
pub mod kept;
pub mod lan_triage;
mod live;
pub mod models;
mod notes;
pub mod ops;
mod orca;
pub mod patrol;
mod permissions;
mod prompt;
mod quota;
mod restart;
mod review;
pub mod review_watch;
mod reviewer;
mod scratch;
pub use scratch::QUICK_PROJECT;
mod release;
mod setup;
mod shells;
mod start_log;
mod status;
mod switch;
mod tools;
pub mod wake;
pub use tools::ProjectGrants;
mod task_status;
mod text_file;
mod updates;
pub mod usage;
mod waiting;

pub use accounts::{account_status, account_token, AccountList, AccountReader, AccountStatus};
pub use automation::AutomationDraft;
pub use changes::LineComment;
pub use duolo_agent::custom::{CustomAgent, NewAgent};
pub use duolo_agent::{tokens, Account, AccountSource, Extra, InstructionsVia, Plugin, Registry, UsageWindow};
pub use duolo_chat::{BackgroundTask, CommandInfo, ContextUse, Draft, Login, LoginCommand, ToolDetail, Waiting};
pub use duolo_git::DiffStat;
pub use duolo_pty::{terminal_directory, OutputSink, Session, Shown, Size, Watcher};
pub use engine::{project_repos, repo_name, repos_in, Closed, Closing, Engine, NewTask, OutsideStamp, TaskOptions};
pub use env::{agent_usable, agent_usable_now, check_environment, check_location, Check, CheckKind, ChosenAccounts};
pub use handoff::{LOG_LIMIT, LOG_MESSAGE_CHARS};
pub use live::{Digest, DigestPrompt, FreshSession, Switched};
pub use permissions::chat_permissions;
pub use quota::{Cause, LimitCheck, Next, QuotaWait, WaitCheck, WaitStep};
pub use restart::RestartMarks;
pub use setup::{
    helpers, npm_install_of, start_copy_update, start_fix, start_limit_reset, start_login_command, start_setup,
    SetupStep,
};
pub use status::{AgentStatus, Summary};
pub use updates::{agent_versions, duolo_update, AgentUpdates, Release, UpdateSchedule};
