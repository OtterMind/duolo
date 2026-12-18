use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use duolo_engine::Engine;

type BranchSuggesterFn = dyn Fn(&HostState, &str) -> Option<String> + Send + Sync;

#[derive(Default)]
struct BranchSuggester(OnceLock<Arc<BranchSuggesterFn>>);

impl std::fmt::Debug for BranchSuggester {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("BranchSuggester").field(&self.0.get().is_some()).finish()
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
    /// The quota its accounts have left: a host's agents use the accounts signed in on it.
    pub usage: duolo_engine::usage::UsageCache,
    /// The tokens its agents used, as read so far.
    pub tokens: duolo_engine::tokens::TokenLedger,
    /// The remote hosts this one runs (the desktop's WSL distros), set when they are started; never on a remote
    /// host itself.
    pub hosts: OnceLock<Arc<crate::hosts::Hosts>>,
    /// What this one keeps of its remote hosts for reminders, phones and plugins.
    pub remote: crate::remote::Remote,
    /// Optional user workspace folder (e.g. `/data/userA` on a multi-user server). Non-mandatory: defaults new
    /// folders, repository discovery and browsing here while still letting the user open other accessible paths.
    workspace: Option<PathBuf>,
    /// Per-host locale when running alongside other tenants in the same server process, so one user's language never
    /// overwrites another's.
    isolated_locale: Option<Mutex<&'static str>>,
    branch_suggester: BranchSuggester,
    changes: Arc<duolo_core::wake::Signal>,
}

impl HostState {
    pub fn new(engine: Engine) -> Self {
        let settings = duolo_core::Settings::load(&engine.paths().settings_file()).unwrap_or_default();
        Self::with_settings(engine, &settings)
    }

    pub fn with_settings(engine: Engine, settings: &duolo_core::Settings) -> Self {
        let changes = engine.changes();
        let tokens = duolo_engine::tokens::TokenLedger::new(engine.paths().token_usage_file());
        let remote = crate::remote::Remote::default();
        remote.raise_on_change(changes.clone());
        Self {
            changes,
            engine: Mutex::new(engine),
            projects_by_recent: AtomicBool::new(settings.projects_by_recent()),
            clone_cancel: AtomicBool::new(false),
            phone: Default::default(),
            usage: Default::default(),
            tokens,
            hosts: OnceLock::new(),
            remote,
            workspace: None,
            isolated_locale: None,
            branch_suggester: BranchSuggester::default(),
        }
    }

    /// Registers a headless branch-naming provider for `suggest_branch` RPC calls on `duolo serve`.
    pub fn set_branch_suggester(&self, f: impl Fn(&HostState, &str) -> Option<String> + Send + Sync + 'static) {
        let _ = self.branch_suggester.0.set(Arc::new(f));
    }

    /// Suggests a git branch name for `prompt` using this host's registered naming provider, if any.
    pub fn suggest_branch(&self, prompt: &str) -> Option<String> {
        self.branch_suggester.0.get().and_then(|f| f(self, prompt))
    }

    /// Sets this host's default user workspace directory (and syncs it to the underlying [`Engine`]).
    pub fn set_workspace(&mut self, workspace: impl Into<PathBuf>) {
        let dir = workspace.into();
        self.engine().set_projects_dir(dir.clone());
        self.workspace = Some(dir);
    }

    /// Configured user workspace directory, if any.
    pub fn workspace(&self) -> Option<&Path> {
        self.workspace.as_deref()
    }

    /// Default directory where new or cloned projects go for this host.
    pub fn projects_dir(&self) -> PathBuf {
        self.workspace.clone().unwrap_or_else(duolo_core::process::projects_dir)
    }

    /// Gives this host its own locale slot instead of mutating the process-wide locale (used by multi-user servers).
    pub fn isolate_locale(&mut self, initial: &str) {
        let resolved = duolo_core::i18n::match_locale([initial]);
        self.engine().set_reply_language(duolo_core::i18n::language_name(resolved));
        self.isolated_locale = Some(Mutex::new(resolved));
    }

    /// Sets the language for this host's messages and agent replies.
    pub fn set_locale(&self, locale: &str) {
        let resolved = match &self.isolated_locale {
            Some(slot) => {
                let code = duolo_core::i18n::match_locale([locale]);
                *slot.lock().unwrap_or_else(|p| p.into_inner()) = code;
                code
            }
            None => {
                duolo_core::i18n::set_locale(locale);
                duolo_core::i18n::locale()
            }
        };
        self.engine().set_reply_language(duolo_core::i18n::language_name(resolved));
    }

    /// Runs `f` with this host's isolated locale active on the current thread (or as-is for single-user hosts).
    pub fn with_locale<R>(&self, f: impl FnOnce() -> R) -> R {
        match &self.isolated_locale {
            Some(slot) => {
                let code = *slot.lock().unwrap_or_else(|p| p.into_inner());
                duolo_core::i18n::with_locale(code, f)
            }
            None => f(),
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

    #[track_caller]
    pub fn engine(&self) -> duolo_engine::held::Held<'_> {
        duolo_engine::held::lock(&self.engine)
    }

    pub fn snapshot(&self, engine: &mut Engine) -> crate::view::Snapshot {
        crate::view::snapshot(engine, self.projects_by_recent.load(Ordering::Relaxed))
    }
}
