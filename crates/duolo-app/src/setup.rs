//! One-click install, update and sign-in of agents (see `duolo_engine::start_setup`): the screen goes to the UI, and
//! the user can type in it (paste an authorization code). One runs at a time; when it ends a `setup-exit` event says
//! which run it was (the UI only takes the one it started), and the UI checks the environment again.
//!
//! Installing (docs/design/agent-auto-setup.md): an npm package whose Node the user doesn't have isn't run, and the
//! user is told which Node it needs; one that fails says why when its output shows it. Then another agent on this
//! computer may install it (`fix`), or the user can copy what happened to their own AI (`setup_ai_prompt`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use duolo_core::{t, tf, AgentKind, UserError};
use duolo_engine::install::{self, Cause, NodeNeed, Tool};
use duolo_engine::{
    helpers, npm_install_of, start_copy_update, start_fix, start_limit_reset, start_login_command, start_setup,
    Account, AccountSource, OutputSink, Registry, Session, SetupStep, Size,
};
use duolo_host::agent_path;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{AppState, OrInternal, Res};

/// The event a run ends with: `{ "run", "success", "cause"?, "detail"?, "helpers" }` (see [`Outcome`]).
const EXIT_EVENT: &str = "setup-exit";
/// The most of a run's output kept, to recognize why it failed and to tell an AI.
const KEEP_OUTPUT: usize = 64 * 1024;
/// Lines of output given to an AI.
const PROMPT_LINES: usize = 60;
/// And at most this many characters: an agent on this computer gets it on its command line, which Windows limits
/// (8191 characters through `cmd.exe`, which runs npm's `.cmd` shims).
const PROMPT_CHARS: usize = 4000;

/// The run going on, and its terminal once it has one (not while Node is checked).
type Running = Arc<Mutex<Option<(u64, Option<Session>)>>>;

/// The install or sign-in running, and which run it is (a newer run takes over; the older one's thread then gives up).
#[derive(Debug, Default)]
pub struct Setup {
    running: Running,
    next: AtomicU64,
    /// What the last install printed, by agent: told to the agent or AI that fixes it when it failed, or its command
    /// still can't be found.
    failed: Arc<Mutex<Option<(String, String)>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The run just started: its number, and signing in to a new account, that one's folder (the UI removes it when signing
/// in fails). `signs_in`: the account being signed in to ([`Account::id`]); the one new tasks use may change meanwhile.
#[derive(Debug, serde::Serialize)]
pub struct SetupRun {
    run: u64,
    account: Option<String>,
    #[serde(rename = "signsIn", skip_serializing_if = "Option::is_none")]
    signs_in: Option<String>,
}

/// How a run ended, for the UI.
#[derive(Debug, Default, Clone, serde::Serialize)]
struct Outcome {
    success: bool,
    /// Why it failed, when known: `nodeNeeded` and `toolTooOld` (checked before installing), `nodeMissing`,
    /// `nodeTooOld`, `permission`, `network`.
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<&'static str>,
    /// What goes with the cause: the Node, or the other command and its version, it needs.
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    /// Agents on this computer that could install it instead.
    helpers: Vec<String>,
}

impl Outcome {
    fn done(success: bool) -> Self {
        Self { success, ..Self::default() }
    }

    fn failed(cause: &'static str, detail: Option<String>) -> Self {
        Self { success: false, cause: Some(cause), detail, helpers: Vec::new() }
    }
}

/// The terminal's output: to the UI, and kept to read why it failed.
#[derive(Clone)]
struct Output {
    channel: Channel<InvokeResponseBody>,
    kept: Arc<Mutex<VecDeque<u8>>>,
    /// Anything shown yet.
    shown: Arc<AtomicBool>,
}

impl Output {
    /// Where a program started in a terminal of `size` writes. Windows' terminals (ConPTY) draw as if the screen
    /// were empty, from its top: what is shown already is scrolled up out of the way first, or the program would
    /// write over it.
    fn sink(&self, size: Size) -> OutputSink {
        if cfg!(windows) && self.shown.load(Ordering::Relaxed) {
            let clear = format!("{}\x1b[H", "\r\n".repeat(usize::from(size.rows)));
            let _ = self.channel.send(InvokeResponseBody::Raw(clear.into_bytes()));
        }
        let this = self.clone();
        Box::new(move |bytes: &[u8]| this.write(bytes))
    }

    fn write(&self, bytes: &[u8]) {
        self.shown.store(true, Ordering::Relaxed);
        let _ = self.channel.send(InvokeResponseBody::Raw(bytes.to_vec()));
        let mut kept = lock(&self.kept);
        kept.extend(bytes);
        let over = kept.len().saturating_sub(KEEP_OUTPUT);
        kept.drain(..over);
    }

    /// A line from Duolo itself, set apart from the command's own output.
    fn say(&self, text: &str) {
        self.write(format!("\r\n\x1b[36m==> {}\x1b[0m\r\n", text.replace('\n', "\r\n")).as_bytes());
    }

    fn text(&self) -> String {
        install::plain_text(lock(&self.kept).make_contiguous())
    }

    fn clear(&self) {
        lock(&self.kept).clear();
    }
}

/// Starts installing (`step` is `install`), updating (`update`) or signing in (`login`) `agent`, signing in the
/// way task `task`'s chat-mode writer offered (`chatLogin`, its method `method`), or having agent `helper` install it
/// (`fix`), or opening it to use a usage-limit reset (`limitReset`). One still running is ended first. Signing in and
/// resetting, `account` is the account (see `Account::id`), `new` a new one; none: the one new tasks use.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn setup_start(
    app: AppHandle,
    state: State<'_, AppState>,
    agent: String,
    step: String,
    account: Option<String>,
    task: Option<u64>,
    method: Option<String>,
    helper: Option<String>,
    rows: u16,
    cols: u16,
    on_data: Channel<InvokeResponseBody>,
) -> Res<SetupRun> {
    let step = match step.as_str() {
        "install" => SetupStep::Install,
        "update" => SetupStep::Update,
        "chatLogin" => SetupStep::ChatLogin,
        "fix" => SetupStep::Fix,
        "limitReset" => SetupStep::LimitReset,
        _ => SetupStep::Login,
    };
    let size = Size::new(rows.max(4), cols.max(20));
    let kind = AgentKind(agent);
    let (reader, chosen) = {
        let engine = state.engine();
        engine.available_agent(&kind)?;
        (engine.account_reader(&kind)?, engine.chosen_account_id(&kind))
    };
    let (account, added) = match account.as_deref() {
        None if step == SetupStep::Login => (Some(reader.selected(chosen).0), None),
        None => (None, None),
        Some("") => (Some(Account::default_account()), None),
        Some("new") => {
            let dir = state.engine().new_account_dir(&kind)?;
            let added = dir.display().to_string();
            (Some(Account { dir: Some(dir), source: AccountSource::Duolo }), Some(added))
        }
        Some(id) => (Some(reader.at(id).ok_or(UserError::AccountNotFound)?), None),
    };
    let chat_login = match (step, task, method) {
        (SetupStep::ChatLogin, Some(task), Some(method)) => {
            Some(state.engine().chat_login_command(duolo_core::TaskId(task), &method)?)
        }
        (SetupStep::ChatLogin, ..) => return Err(UserError::CommandNotFound { program: kind.0.clone() }.into()),
        _ => None,
    };
    let helper = match (step, helper) {
        (SetupStep::Fix, Some(helper)) => Some(AgentKind(helper)),
        (SetupStep::Fix, None) => return Err(UserError::CommandNotFound { program: kind.0.clone() }.into()),
        _ => None,
    };
    if step == SetupStep::LimitReset {
        let id = account.as_ref().map(Account::id).unwrap_or_default();
        duolo_host::accounts::limit_reset_opened(&state.host, &kind, &id);
    }
    let signs_in = account.as_ref().filter(|_| step == SetupStep::Login).map(Account::id);
    let setup = &state.setup;
    let id = setup.next.fetch_add(1, Ordering::Relaxed);
    if let Some((_, Some(mut old))) = lock(&setup.running).replace((id, None)) {
        old.stop();
    }
    let output = Output { channel: on_data, kept: Arc::default(), shown: Arc::default() };
    let run = Run { app: app.clone(), id, running: Arc::clone(&setup.running), output, size };
    let failed = Arc::clone(&setup.failed);
    std::thread::spawn(move || {
        let outcome = match (step, chat_login, helper) {
            (SetupStep::ChatLogin, Some(command), _) => {
                let agents = run.agents();
                start_login_command(&agents, command, run.size, run.output.sink(run.size))
                    .map_err(|e| e.to_string())
                    .and_then(|session| run.wait(session).ok_or_default())
            }
            (SetupStep::LimitReset, ..) => run.limit_reset(&kind, account.as_ref()),
            (SetupStep::Fix, _, Some(helper)) => run.fix(&kind, &helper, &failed),
            (SetupStep::Install | SetupStep::Update, ..) => run.install(&kind, step, account.as_ref(), &failed),
            _ => {
                let agents = run.agents();
                start_setup(
                    &agents,
                    &kind,
                    step,
                    account.as_ref(),
                    &run.user_env(&kind),
                    run.size,
                    run.output.sink(run.size),
                )
                .map_err(|e| e.to_string())
                .and_then(|session| run.wait(session).ok_or_default())
            }
        };
        let mut outcome = match outcome {
            Ok(outcome) => outcome,
            // Stopped, or a newer run took over: nobody waits for this one.
            Err(cancelled) if cancelled.is_empty() => return,
            Err(err) => {
                run.output.say(&err);
                Outcome::done(false)
            }
        };
        if !run.current() {
            return;
        }
        // Who else could install it, should it still be missing (the UI checks); only agents the user hasn't turned
        // off.
        if matches!(step, SetupStep::Install | SetupStep::Update | SetupStep::Fix) {
            let engine = run.app.state::<AppState>();
            let (agents, writer) = {
                let engine = engine.engine();
                (engine.available_agents(), engine.config().writer.clone())
            };
            outcome.helpers = helpers(&agents, &writer, &kind).into_iter().map(|k| k.0).collect();
        }
        // A newer run may have started meanwhile: its slot (and terminal) stays.
        {
            let mut running = lock(&run.running);
            if running.as_ref().is_none_or(|(id, _)| *id != run.id) {
                return;
            }
            running.take();
        }
        let mut event = serde_json::to_value(&outcome).unwrap_or_default();
        event["run"] = id.into();
        let _ = app.emit(EXIT_EVENT, event);
    });
    Ok(SetupRun { run: id, account: added, signs_in })
}

/// Turns "stopped" (None) into an empty error, which ends the run without telling the UI.
trait OrDefault {
    fn ok_or_default(self) -> Result<Outcome, String>;
}

impl OrDefault for Option<Outcome> {
    fn ok_or_default(self) -> Result<Outcome, String> {
        self.ok_or_else(String::new)
    }
}

/// One run of the setup window.
struct Run {
    app: AppHandle,
    id: u64,
    running: Running,
    output: Output,
    size: Size,
}

impl Run {
    fn agents(&self) -> Registry {
        self.app.state::<AppState>().engine().agents().clone()
    }

    fn current(&self) -> bool {
        lock(&self.running).as_ref().is_some_and(|(id, _)| *id == self.id)
    }

    /// Runs `session` until it exits: its outcome; None when it was stopped or replaced.
    fn wait(&self, session: Session) -> Option<Outcome> {
        {
            let mut running = lock(&self.running);
            match running.as_mut() {
                Some((id, slot)) if *id == self.id => *slot = Some(session),
                _ => {
                    let mut session = session;
                    session.stop();
                    return None;
                }
            }
        }
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let mut running = lock(&self.running);
            let Some((current, Some(session))) = running.as_mut() else { return None };
            if *current != self.id {
                return None;
            }
            if let Some(exit) = session.poll_exit() {
                *running = Some((self.id, None));
                return Some(Outcome::done(exit.success));
            }
        }
    }

    /// Installs or updates. An npm package is checked first: without the Node it needs, the user is told which one
    /// (Duolo installs none of its own, as Orca and T3 Code don't).
    fn install(
        &self,
        kind: &AgentKind,
        step: SetupStep,
        account: Option<&Account>,
        failed: &Mutex<Option<(String, String)>>,
    ) -> Result<Outcome, String> {
        let mut agents = self.agents();
        // An update that installs again needs the same Node.
        let installs = step == SetupStep::Install
            || (step == SetupStep::Update && agents.get(kind).is_ok_and(|p| p.updates_by_installing()));
        let name = agents.get(kind).map(|p| p.name().to_string()).unwrap_or_else(|_| kind.0.clone());
        let mut along = None;
        if installs && npm_install_of(&agents, kind).is_some() {
            self.output.say(&t("setup.checkingNode"));
            agents = install::matched(agents, kind);
            let mut tools = install::tools(&agents, kind);
            // As with Node below: the user may just have installed it.
            if tools.iter().any(|(_, tool)| *tool != Tool::Met) && agent_path::refresh_path() {
                tools = install::tools(&agents, kind);
            }
            if let Some((old, _)) = tools.iter().find(|(_, tool)| *tool == Tool::TooOld) {
                let need = format!("{} {}", old.command, old.minimum_version.as_deref().unwrap_or_default());
                let why = tf("setup.cause.toolTooOld", &[("agent", &name), ("need", &need)]);
                *lock(failed) = Some((kind.0.clone(), format!("{}\n{why}", self.output.text().trim_end())));
                return Ok(Outcome::failed("toolTooOld", Some(need)));
            }
            tools.retain(|(_, tool)| *tool == Tool::Missing);
            if !tools.is_empty() {
                let packages: Vec<&str> = tools.iter().map(|(need, _)| need.package.as_str()).collect();
                agents = install::with_packages(agents, kind, &packages);
                let commands: Vec<&str> = tools.iter().map(|(need, _)| need.command.as_str()).collect();
                along = Some(tf("setup.alsoInstalls", &[("agent", &name), ("tool", &commands.join(", "))]));
            }
        }
        if let (true, Some(npm)) = (installs, npm_install_of(&agents, kind)) {
            let ranges = install::node_ranges(&npm.packages);
            let mut have = install::user_node();
            // Told to install Node, the user may just have (nvm changes only the login shell's PATH): read it again.
            if !matches!(install::node_need(have.as_deref(), &ranges), NodeNeed::Met) && agent_path::refresh_path() {
                have = install::user_node();
            }
            let need = match install::node_need(have.as_deref(), &ranges) {
                NodeNeed::Met => None,
                NodeNeed::Missing { need } if need.is_empty() => {
                    Some((Outcome::failed("nodeMissing", None), t("setup.cause.nodeMissing")))
                }
                NodeNeed::Missing { need } | NodeNeed::TooOld { need, .. } => {
                    let why = tf("setup.cause.nodeNeeded", &[("agent", &name), ("need", &need)]);
                    Some((Outcome::failed("nodeNeeded", Some(need)), why))
                }
            };
            // What an AI is told is what the user sees: which Node it needs, not only that it was checked.
            if let Some((outcome, why)) = need {
                *lock(failed) = Some((kind.0.clone(), format!("{}\n{why}", self.output.text().trim_end())));
                return Ok(outcome);
            }
            if !self.current() {
                return Err(String::new());
            }
        }
        self.output.clear();
        if let Some(along) = along {
            self.output.say(&along);
        }
        let session =
            start_setup(&agents, kind, step, account, &self.user_env(kind), self.size, self.output.sink(self.size))
                .map_err(|e| e.to_string())?;
        let mut outcome = self.wait(session).ok_or_default()?;
        if outcome.success {
            agent_path::refresh_path();
            // The program may run from a copy of its own that the install left as it was.
            let copy = installs.then(|| start_copy_update(&agents, kind, self.size, self.output.sink(self.size)));
            if let Some(session) = copy.transpose().map_err(|e| e.to_string())?.flatten() {
                outcome = self.wait(session).ok_or_default()?;
            }
        }
        let printed = self.output.text();
        // Kept when it succeeds too: the command may still not be found, and what it printed says where it went.
        *lock(failed) = Some((kind.0.clone(), install::last_lines(&printed, PROMPT_LINES, PROMPT_CHARS)));
        // `curl … | sh` ends well when the download failed (the shell was given nothing to run): why, when it still
        // isn't found, or can't be run.
        if outcome.success && agents.get(kind).is_ok_and(duolo_engine::agent_usable_now) {
            return Ok(outcome);
        }
        let cause = install::diagnose(&printed).map(|cause| match cause {
            Cause::NodeMissing => "nodeMissing",
            Cause::NodeTooOld => "nodeTooOld",
            Cause::Permission => "permission",
            Cause::Network => "network",
        });
        Ok(cause.map_or(outcome, |cause| Outcome::failed(cause, None)))
    }

    fn user_env(&self, kind: &AgentKind) -> duolo_core::UserEnv {
        let file = self.app.state::<AppState>().paths().settings_file();
        duolo_core::Settings::load(&file).unwrap_or_default().env_for(&kind.0)
    }

    /// `kind` opens as `account`, with its command for using a usage-limit reset.
    fn limit_reset(&self, kind: &AgentKind, account: Option<&Account>) -> Result<Outcome, String> {
        let dir = self.app.state::<AppState>().paths().root().join("setup-help");
        let account = account.cloned().unwrap_or_else(Account::default_account);
        let sink = self.output.sink(self.size);
        let set = self.user_env(kind);
        let session = start_limit_reset(&self.agents(), kind, &account, &set, &dir, self.size, sink)
            .map_err(|e| format!("{e:#}"))?;
        self.wait(session).ok_or_default()
    }

    /// `helper` installs `kind`, told what failed; then what it installed is looked for.
    fn fix(
        &self,
        kind: &AgentKind,
        helper: &AgentKind,
        failed: &Mutex<Option<(String, String)>>,
    ) -> Result<Outcome, String> {
        let agents = self.agents();
        let prompt = fix_prompt(&agents, kind, failed);
        let dir = self.app.state::<AppState>().paths().root().join("setup-help");
        let session =
            start_fix(&agents, helper, &self.user_env(helper), &prompt, &dir, self.size, self.output.sink(self.size))
                .map_err(|e| e.to_string())?;
        let outcome = self.wait(session).ok_or_default()?;
        agent_path::refresh_path();
        Ok(outcome)
    }
}

/// What to tell an agent or AI so it can install `kind`: the command, what it printed when it failed, this computer.
fn fix_prompt(agents: &Registry, kind: &AgentKind, failed: &Mutex<Option<(String, String)>>) -> String {
    let plugin = agents.get(kind).ok();
    let name = plugin.as_ref().map_or_else(|| kind.0.clone(), |p| p.name().to_string());
    let command = plugin.as_ref().map_or_else(|| kind.0.clone(), |p| p.command().to_string());
    let install =
        plugin.as_ref().map(|p| p.install().to_string()).filter(|c| !c.is_empty()).unwrap_or_else(|| "-".into());
    let output = lock(failed).as_ref().filter(|(agent, _)| *agent == kind.0).map(|(_, o)| o.clone());
    let system = format!("{} {} ({})", platform_name(), std::env::consts::ARCH, std::env::consts::OS);
    let node = install::user_node().unwrap_or_else(|| "-".into());
    // Windows has no sudo or shell profile: what to ask before is its own there.
    tf(
        if cfg!(windows) { "setup.fixPromptWindows" } else { "setup.fixPrompt" },
        &[
            ("agent", &name),
            ("install", &install),
            ("command", &command),
            ("system", &system),
            ("node", &node),
            ("output", &output.unwrap_or_else(|| "-".into())),
        ],
    )
}

fn platform_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    }
}

/// What to paste into the user's own AI to install `agent` (the same as an agent on this computer is told).
#[tauri::command]
pub async fn setup_ai_prompt(state: State<'_, AppState>, agent: String) -> Res<String> {
    let agents = state.engine().agents().clone();
    let failed = Arc::clone(&state.setup.failed);
    tauri::async_runtime::spawn_blocking(move || fix_prompt(&agents, &AgentKind(agent), &failed)).await.or_internal()
}

/// Whether it is signed in now (the UI asks now and then while signing in): `account` as in [`setup_start`]. Null when
/// that can't be told.
#[tauri::command]
pub async fn setup_signed_in(state: State<'_, AppState>, agent: String, account: Option<String>) -> Res<Option<bool>> {
    let kind = AgentKind(agent);
    let (agents, reader, chosen, set) = {
        let engine = state.engine();
        let chosen = engine.chosen_account_id(&kind);
        (engine.agents().clone(), engine.account_reader(&kind)?, chosen, engine.user_env(&kind))
    };
    tauri::async_runtime::spawn_blocking(move || {
        let account = match account {
            None => reader.selected(chosen).0,
            Some(id) if id.is_empty() => Account::default_account(),
            Some(dir) => Account { dir: Some(dir.into()), source: AccountSource::Duolo },
        };
        duolo_engine::account_status(&agents, &kind, &account, &set).signed_in
    })
    .await
    .or_internal()
}

/// 用户在终端里输入的（粘贴授权码、按回车）。
#[tauri::command]
pub fn setup_write(state: State<'_, AppState>, data: String) -> Res<()> {
    if let Some((_, Some(session))) = lock(&state.setup.running).as_mut() {
        session.write(data.as_bytes())?;
    }
    Ok(())
}

#[tauri::command]
pub fn setup_resize(state: State<'_, AppState>, rows: u16, cols: u16) -> Res<()> {
    if let Some((_, Some(session))) = lock(&state.setup.running).as_mut() {
        session.resize(Size::new(rows.max(4), cols.max(20)))?;
    }
    Ok(())
}

/// Cancels: ends the whole process tree. While Node is checked, the run stops once that is done.
#[tauri::command]
pub fn setup_stop(state: State<'_, AppState>) {
    if let Some((_, Some(mut session))) = lock(&state.setup.running).take() {
        session.stop();
    }
}
