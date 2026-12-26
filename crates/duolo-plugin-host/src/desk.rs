//! What the desktop app gives the host: the data plugins may read and the actions they may take. The same
//! shape as `duolo_link::Host` for the phone, so plugins see what the phone sees and run commands the same
//! way. Implementations take the engine lock only inside each call, briefly; the host never holds it.

use duolo_plugin_api::protocol::{
    ActionStateParams, GrantInheritParams, GrantSetParams, ProjectGrants, TaskNoticeParams,
};
use duolo_plugin_api::{Command, CommandResult, Overview, TaskEvent, TaskId};

pub trait Desk: Send + Sync + 'static {
    /// The same overview the phone gets.
    fn overview(&self) -> Overview;
    /// A task's events after number `after`.
    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent>;
    /// Runs a command. `id` makes it idempotent: a repeat with the same id is not run twice.
    fn execute(&self, id: &str, command: Command) -> CommandResult;
    /// Opens a terminal for the plugin in the task's terminal panel. Where there is none (the command line),
    /// it can't.
    fn open_terminal(&self, _plugin: &str, _task: TaskId) -> Result<u32, String> {
        Err("no terminal panel here".into())
    }
    fn write_terminal(&self, _plugin: &str, _task: TaskId, _terminal: u32, _text: &str) -> Result<(), String> {
        Err("no terminal panel here".into())
    }
    /// A system notification; clicking it opens `task` when given.
    fn notify(&self, title: &str, body: &str, task: Option<TaskId>);
    /// A plugin updated the badge or busy state of one of its toolbar buttons (used from step 7 on).
    fn action_state(&self, _plugin: &str, _state: ActionStateParams) {}
    /// Node for JS plugins is being downloaded, or the download ended (see `Host::install_node`).
    fn node_progress(&self, _node: &crate::host::NodeInfo) {}
    /// The plugins were read again (installed, turned on or off, crashed too often): their toolbar buttons
    /// may have changed.
    fn plugins_changed(&self) {}
    fn usage_changed(&self) {}
    /// A plugin reminds the user of a task (`notify/task`); the desktop app picks the channels.
    fn task_notice(&self, _plugin: &str, _notice: TaskNoticeParams) {}
    /// The number a plugin puts on Duolo's icon; `None` clears it (the plugin stopped).
    fn badge(&self, _plugin: &str, _count: Option<u32>) {}
    /// Opens a web page (`https://`, already checked) in the user's browser, for a click in a plugin's window.
    /// The error is in the user's language.
    fn open_url(&self, _url: &str) -> Result<(), String> {
        Err(duolo_core::t("error.cantOpenUrl"))
    }
    /// Asks the user's quick AI agent a one-off question (`agent/ask`). Takes seconds; never called with a
    /// lock held.
    fn ask_agent(&self, _prompt: &str) -> Result<String, String> {
        Err("no agent to ask".into())
    }
    /// One of the task methods of the built-in panels (`protocol::method::TASK_CALLS`: changes, diffs, review,
    /// shells), already allowed by the capability check. Errors keep their `UserError` so the UI can say what
    /// happened.
    fn task_call(&self, method: &str, _params: serde_json::Value) -> anyhow::Result<serde_json::Value> {
        anyhow::bail!("{method} is not available here")
    }
    /// Every account's quota as last read (`usage/accounts`).
    fn usage_accounts(&self) -> Vec<duolo_plugin_api::protocol::UsageAccount> {
        Vec::new()
    }
    /// A project's grants of `plugin`'s resources (`grants/get`).
    fn plugin_grants(&self, plugin: &str, _project: &str) -> anyhow::Result<ProjectGrants> {
        anyhow::bail!("{plugin}: grants are not available here")
    }
    /// `grants/set`, the level already checked against the plugin's manifest.
    fn set_plugin_grant(&self, plugin: &str, _grant: GrantSetParams) -> anyhow::Result<()> {
        anyhow::bail!("{plugin}: grants are not available here")
    }
    /// `grants/inherit`.
    fn inherit_plugin_grant(&self, plugin: &str, _grant: GrantInheritParams) -> anyhow::Result<()> {
        anyhow::bail!("{plugin}: grants are not available here")
    }
    /// The projects in Duolo's saved state, as `{"projects": [{"id": …}]}` (`legacy/state`, built-in plugins only).
    fn legacy_state(&self) -> serde_json::Value {
        serde_json::Value::Null
    }
    /// The user's language, sent to plugins when they start.
    fn locale(&self) -> String {
        duolo_core::i18n::locale().to_string()
    }
}
