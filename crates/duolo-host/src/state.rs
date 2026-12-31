use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use duolo_engine::Engine;

struct PackageRefresher(Arc<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for PackageRefresher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PackageRefresher")
    }
}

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
    /// Peer-to-peer LAN bot discovery, pairing, encrypted messaging, and file transfer.
    pub lan: Arc<crate::lan::LanHost>,
    /// The quota its accounts have left: a host's agents use the accounts signed in on it.
    pub usage: duolo_engine::usage::UsageCache,
    /// What the user saved for reading that quota (`crate::accounts::set_usage_keys`).
    pub usage_keys: crate::accounts::UsageKeyStore,
    /// The usage of the accounts an agent was opened for to use a reset, as it was then
    /// (`crate::accounts::limit_reset_opened`).
    pub(crate) resets: crate::accounts::OpenResets,
    /// The tokens its agents used, as read so far.
    pub tokens: duolo_engine::tokens::TokenLedger,
    /// The remote hosts this one runs (the desktop's WSL distros), set when they are started; never on a remote
    /// host itself.
    pub hosts: OnceLock<Arc<crate::hosts::Hosts>>,
    /// What this one keeps of its remote hosts for reminders, phones and plugins.
    pub remote: crate::remote::Remote,
    /// The built-in plugins, whose themes browsers get (`duolo serve --web`); set by the program that has them.
    pub builtins: OnceLock<&'static duolo_plugin_host::Builtins>,
    /// Refreshes the in-memory enabled-package snapshot outside the `Engine` lock (used by `duolo serve`).
    package_refresher: OnceLock<PackageRefresher>,
    /// Raised when something waits for `live::deliver_messages`.
    pub(crate) deliveries: duolo_core::wake::Signal,
    changes: Arc<duolo_core::wake::Signal>,
    paths: duolo_core::Paths,
}

impl HostState {
    pub fn new(engine: Engine) -> Self {
        let settings = duolo_core::Settings::load(&engine.paths().settings_file()).unwrap_or_default();
        Self::with_settings(engine, &settings)
    }

    pub fn with_settings(mut engine: Engine, settings: &duolo_core::Settings) -> Self {
        let changes = engine.changes();
        let tokens = duolo_engine::tokens::TokenLedger::new(engine.paths().token_usage_file());
        let remote = crate::remote::Remote::default();
        remote.raise_on_change(changes.clone());
        let phone = crate::phone::PhoneView::default();
        phone.raise_on_change(changes.clone());
        let usage_keys = crate::accounts::UsageKeyStore::default();
        let lan = Arc::new(crate::lan::LanHost::new(engine.paths().clone()));
        crate::lan::register_actions(&mut engine, Some(lan.clone()));
        Self {
            changes,
            deliveries: Default::default(),
            paths: engine.paths().clone(),
            engine: Mutex::new(engine),
            projects_by_recent: AtomicBool::new(settings.projects_by_recent()),
            clone_cancel: AtomicBool::new(false),
            phone,
            lan,
            usage: duolo_engine::usage::UsageCache::with_keys(Arc::new(usage_keys.clone())),
            usage_keys,
            resets: Default::default(),
            tokens,
            hosts: OnceLock::new(),
            remote,
            builtins: OnceLock::new(),
            package_refresher: OnceLock::new(),
        }
    }

    /// Registers a callback that refreshes the host's in-memory enabled-package snapshot outside the `Engine` lock.
    pub fn set_package_refresher(&self, refresher: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.package_refresher.set(PackageRefresher(refresher));
    }

    /// Refreshes the in-memory enabled-package snapshot without holding the `Engine` lock.
    pub fn refresh_packages(&self) {
        if let Some(refresher) = self.package_refresher.get() {
            (refresher.0)();
        }
    }

    /// Something this host shows may have changed: the snapshot loop looks now rather than at its idle pace (see
    /// `duolo_engine::Engine::changes`). For changes the engine can't see itself, such as a command just run.
    pub fn changed(&self) {
        self.changes.raise();
    }

    /// The engine's [`duolo_engine::Engine::changes`], at hand without its lock.
    pub fn changes(&self) -> &Arc<duolo_core::wake::Signal> {
        &self.changes
    }

    /// Where Duolo keeps its files; they stay the same while it runs, so without the engine's lock.
    pub fn paths(&self) -> &duolo_core::Paths {
        &self.paths
    }

    #[track_caller]
    pub fn engine(&self) -> duolo_engine::held::Held<'_> {
        duolo_engine::held::lock(&self.engine)
    }

    pub fn snapshot(&self, engine: &mut Engine) -> crate::view::Snapshot {
        crate::view::snapshot(engine, self.projects_by_recent.load(Ordering::Relaxed))
    }
}
