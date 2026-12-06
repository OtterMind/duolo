use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use duolo_engine::Engine;

/// One host's running state: its engine and what its commands keep between calls.
#[derive(Debug)]
pub struct HostState {
    pub engine: Mutex<Engine>,
    /// The sidebar lists projects by when they last changed (Settings) rather than in the order they were dragged.
    pub projects_by_recent: AtomicBool,
    /// Cancels the clone in progress (the user clicked Cancel).
    pub clone_cancel: AtomicBool,
    /// What phones see of this host.
    pub phone: crate::phone::PhoneView,
    /// The quota its accounts have left: a host's agents use the accounts signed in on it.
    pub usage: duolo_engine::usage::UsageCache,
    /// The remote hosts this one runs (the desktop's WSL distros), set when they are started; never on a remote
    /// host itself.
    pub hosts: OnceLock<Arc<crate::hosts::Hosts>>,
    /// What this one keeps of its remote hosts for reminders, phones and plugins.
    pub remote: crate::remote::Remote,
}

impl HostState {
    pub fn new(engine: Engine) -> Self {
        let settings = duolo_core::Settings::load(&engine.paths().settings_file()).unwrap_or_default();
        Self::with_settings(engine, &settings)
    }

    pub(super) fn with_settings(engine: Engine, settings: &duolo_core::Settings) -> Self {
        Self {
            engine: Mutex::new(engine),
            projects_by_recent: AtomicBool::new(settings.projects_by_recent()),
            clone_cancel: AtomicBool::new(false),
            phone: Default::default(),
            usage: Default::default(),
            hosts: OnceLock::new(),
            remote: Default::default(),
        }
    }

    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn snapshot(&self, engine: &mut Engine) -> crate::view::Snapshot {
        crate::view::snapshot(engine, self.projects_by_recent.load(Ordering::Relaxed))
    }
}
