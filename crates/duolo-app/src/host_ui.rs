//! Desktop implementation of the host UI callbacks. Snapshots drive Tauri events, tray status and idle-sleep
//! inhibition. Plugin callbacks feed native notifications, badges and the corresponding WebView events.

use duolo_core::{TaskEvent, TaskId};
use duolo_host::{live::StatesReport, plugins::UiEvent, reminders::Notice, view::Snapshot, Ui};
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager};

pub(crate) struct DesktopUi(pub AppHandle);

impl Ui for DesktopUi {
    fn snapshot(&self, snapshot: &Snapshot) {
        let _ = self.0.emit("snapshot", snapshot);
    }
    fn events(&self, events: &[TaskEvent]) {
        let _ = self.0.emit("task-events", events);
    }
    fn background_status(&self, snapshot: &Snapshot, remote: &[(String, StatesReport)], notices: &[Notice]) {
        let state = self.0.state::<crate::AppState>();
        state.alerts.show(&self.0, snapshot, remote, notices);
        let (running, needs_input) = remote
            .iter()
            .fold((snapshot.running, snapshot.needs_input), |(r, n), (_, s)| (r + s.running, n + s.needs_input));
        crate::background::refresh(&self.0, running, needs_input);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        state.awake.set(crate::awake::wanted(state.keep_awake.load(Ordering::Relaxed), snapshot, now));
    }
    fn notify(&self, title: &str, body: &str, task: Option<TaskId>) {
        crate::platform::notify(&self.0.config().identifier, task.map_or(0, |id| id.0), title, body);
    }
    fn open_url(&self, url: &str) -> Result<(), String> {
        crate::platform::open_url(url).map_err(|_| duolo_core::t("error.cantOpenUrl"))
    }
    fn badge(&self, plugin: &str, count: Option<u32>) {
        self.0.state::<crate::AppState>().alerts.set_badge(&self.0, plugin, count);
    }
    fn visible(&self) -> bool {
        self.0.state::<crate::AppState>().page_visible.load(Ordering::Relaxed)
    }
    fn plugin_event(&self, event: UiEvent) {
        let _ = match event {
            UiEvent::AccountsChanged(meter) => self.0.emit("account-plugins-changed", meter),
            UiEvent::AccountsSwitched => self.0.emit("accounts-switched", ()),
            UiEvent::TerminalOpened(task, agent) => self.0.emit("plugin-terminal-opened", (task, agent)),
            UiEvent::TaskActivity(task, plugin) => self.0.emit("plugin-task-activity", (task, plugin)),
            UiEvent::ActionState(action) => self.0.emit("plugin-action-state", action),
            UiEvent::UsageChanged => self.0.emit("reported-usage-changed", ()),
            UiEvent::PluginsChanged => self.0.emit("plugins-changed", ()),
        };
    }
    fn lan_updated(&self) {
        let _ = self.0.emit("lan-updated", ());
    }
}
