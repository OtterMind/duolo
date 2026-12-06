use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard};

use duolo_engine::Engine;

/// One host's running state: its engine and what its commands keep between calls.
#[derive(Debug)]
pub struct HostState {
    pub engine: Mutex<Engine>,
    /// Cancels the clone in progress (the user clicked Cancel).
    pub clone_cancel: AtomicBool,
    /// What phones see of this host.
    pub phone: crate::phone::PhoneView,
    /// The quota its accounts have left: a host's agents use the accounts signed in on it.
    pub usage: duolo_engine::usage::UsageCache,
}

impl HostState {
    pub fn new(engine: Engine) -> Self {
        Self {
            engine: Mutex::new(engine),
            clone_cancel: AtomicBool::new(false),
            phone: Default::default(),
            usage: Default::default(),
        }
    }

    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(|p| p.into_inner())
    }
}
