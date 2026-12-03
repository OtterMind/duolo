//! What the desktop app gives the host: the data plugins may read and the actions they may take. The same
//! shape as `duolo_link::Host` for the phone, so plugins see what the phone sees and run commands the same
//! way. Implementations take the engine lock only inside each call, briefly; the host never holds it.

use duolo_plugin_api::protocol::ActionStateParams;
use duolo_plugin_api::{Command, CommandResult, Overview, TaskEvent, TaskId};

pub trait Desk: Send + Sync + 'static {
    /// The same overview the phone gets.
    fn overview(&self) -> Overview;
    /// A task's events after number `after`.
    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent>;
    /// Runs a command. `id` makes it idempotent: a repeat with the same id is not run twice.
    fn execute(&self, id: &str, command: Command) -> CommandResult;
    /// A system notification; clicking it opens `task` when given.
    fn notify(&self, title: &str, body: &str, task: Option<TaskId>);
    /// A plugin updated the badge or busy state of one of its toolbar buttons (used from step 7 on).
    fn action_state(&self, _plugin: &str, _state: ActionStateParams) {}
    /// Node for JS plugins is being downloaded, or the download ended (see `Host::install_node`).
    fn node_progress(&self, _node: &crate::host::NodeInfo) {}
    /// The plugins were read again (installed, turned on or off, crashed too often): their toolbar buttons
    /// may have changed.
    fn plugins_changed(&self) {}
    /// The user's language, sent to plugins when they start.
    fn locale(&self) -> String {
        duolo_core::i18n::locale().to_string()
    }
}
