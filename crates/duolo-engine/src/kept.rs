//! Agents that go on while Duolo is closed (docs/design/agents-outlive-app.md): a holder (`duolo_pty::holder`) runs
//! the programs in terminals for this process, which leaves them there when it quits, and the next one picks them up.
//! Without a holder (when it didn't start) terminals are this process's own and end with it.
//!
//! What is slow (starting a holder, connecting to terminals) is done without the engine's lock.

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use duolo_agent::{Entry, Found};
use duolo_core::tools::{PORT_ENV, SESSION_ENV};
use duolo_core::{AgentKey, EventKind, Speaker, TaskEvent, TaskId, UserError};
use duolo_pty::holder::{Holder, Kept};
use duolo_pty::{Rules, Session, SessionSpec};
use serde::{Deserialize, Serialize};

use crate::held::lock;
use crate::live::StartPrompt;
use crate::Engine;

pub use duolo_pty::holder::{run as run_holder, HOLD_ARG};

/// What is recorded of an agent's conversation trails what it wrote by up to this long: that much from before Duolo
/// went is read again, and what was recorded is told apart ([`CatchUp`]).
const TRAILS: Duration = Duration::from_secs(15);
/// A transcript is read from up to this long before it is asked to (`Reader::new` in duolo-agent).
const MARGIN: Duration = Duration::from_secs(3);
/// How long an agent's first entries are compared with what was recorded.
const CATCH_UP: Duration = Duration::from_secs(60);
/// How long a holder that doesn't answer is asked again when its agents are to end.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
/// How often, at first and at most, one is asked again to pick its agents up.
const ASK_AGAIN: (Duration, Duration) = (Duration::from_millis(500), Duration::from_secs(60));

/// Goes with a terminal, for the Duolo that picks it up. Only added to: a later version reads it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Label {
    task: TaskId,
    agent: u32,
    /// The account it runs with.
    #[serde(default)]
    account: Option<String>,
    /// [`Engine::launch_env`]: where it keeps its data, and its token for the plugins' tools.
    #[serde(default)]
    env: Vec<(String, String)>,
}

impl Label {
    fn key(&self) -> AgentKey {
        AgentKey { task: self.task, agent: self.agent }
    }

    fn var(&self, name: &str) -> Option<&str> {
        self.env.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }
}

/// Agents left running that couldn't be picked up yet. A second one is not started at their work.
#[derive(Debug, Default)]
pub(crate) struct Unreached {
    agents: HashSet<AgentKey>,
    /// A holder doesn't answer: whose agents it has isn't known.
    silent: bool,
}

/// What was recorded of an agent shortly before Duolo went, not to be recorded again as its transcript is read from
/// about then.
#[derive(Debug)]
pub(crate) struct CatchUp {
    recorded: VecDeque<EventKind>,
    until: Instant,
}

impl CatchUp {
    fn new(events: Vec<TaskEvent>, agent: u32, since: SystemTime) -> Self {
        let since = since.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let recent = events.into_iter().filter(|e| u128::from(e.at) >= since).map(|e| e.kind);
        let recorded = recent.filter(|kind| match kind {
            EventKind::Message { agent: by, .. }
            | EventKind::Tool { agent: by, .. }
            | EventKind::Notice { agent: by, .. } => *by == agent,
            _ => false,
        });
        Self { recorded: recorded.collect(), until: Instant::now() + CATCH_UP }
    }

    pub(crate) fn is_over(&self) -> bool {
        self.recorded.is_empty() || Instant::now() > self.until
    }

    /// Whether what was `found` was recorded. They come in order: what was recorded before it is not expected any more.
    pub(crate) fn knows(&mut self, found: &Found) -> bool {
        if found.unread {
            self.recorded.clear();
            return false;
        }
        let entry = &found.entry;
        let same = |kind: &EventKind| match (kind, entry) {
            (EventKind::Message { speaker: Speaker::User, text, transform, .. }, Entry::User(said)) => {
                text == said || transform.as_ref().is_some_and(|t| t.sent == *said) || said.contains(text.as_str())
            }
            (EventKind::Message { speaker: Speaker::Agent, text, .. }, Entry::Agent(said)) => text == said,
            (EventKind::Notice { text, .. }, Entry::User(said)) => text == said,
            (EventKind::Tool { tool, target, .. }, Entry::Tool { tool: t, target: on }) => tool == t && target == on,
            _ => false,
        };
        let Some(at) = self.recorded.iter().position(same) else { return false };
        self.recorded.drain(..=at);
        true
    }
}

impl Engine {
    /// From now on the terminals started here are held by `holder`, and those that waited for it ([`expect_holder`]).
    /// Without one they are this process's own.
    fn set_holder(&mut self, holder: Option<Holder>) {
        if let (Some(expected), Some(holder)) = (&self.holder, &holder) {
            expected.arrived(holder);
        }
        self.holder = holder;
    }

    /// Terminals started now go on when Duolo quits.
    pub fn keeps_agents(&self) -> bool {
        self.holder.as_ref().is_some_and(|holder| !holder.is_gone())
    }

    /// Runs an agent's program in a terminal: the holder's, or without one this process's.
    pub(crate) fn start_session(&self, key: AgentKey, spec: SessionSpec) -> Result<Session> {
        if let Some(holder) = self.holder.as_ref().filter(|holder| !holder.is_gone()) {
            let account = self.accounts.used.get(&key).map(|account| account.id());
            let label = Label { task: key.task, agent: key.agent, account, env: spec.env.clone() };
            // The holder is asked on another thread: the lock doesn't wait for it.
            match Session::spawn_held(spec.clone(), holder, serde_json::to_value(label)?) {
                Err(err) if !matches!(err.downcast_ref(), Some(UserError::CommandNotFound { .. })) => {
                    eprintln!("task {} agent {}: not held: {err:#}", key.task, key.agent);
                    duolo_core::errors::failed("agent.hold", &err);
                }
                result => return result,
            }
        }
        Session::spawn(spec)
    }

    /// Runs those its holder didn't start in this process.
    pub(crate) fn start_not_held(&mut self) {
        let not_started = self.sessions.extract_if(|_, session| session.not_started()).collect::<Vec<_>>();
        for (key, session) in not_started {
            match session.start_here() {
                Ok(session) => {
                    self.sessions.insert(key, session);
                    self.new_session_id(key);
                }
                Err(err) => {
                    eprintln!("task {} agent {}: {err:#}", key.task, key.agent);
                    duolo_core::errors::failed("agent.pick_up", &err);
                }
            }
            self.changes.raise();
        }
    }

    /// Refuses to start an agent that may still run where an earlier Duolo left it.
    pub(crate) fn check_reached(&self, key: AgentKey) -> Result<()> {
        // One that never ran, in a task none ran in, isn't there.
        let ran = || self.state.task(key.task).is_some_and(|task| task.agents.iter().any(|agent| agent.launched));
        if self.unreached.agents.contains(&key) || (self.unreached.silent && ran()) {
            return Err(UserError::AgentOutOfReach.into());
        }
        Ok(())
    }

    /// Whether the agent goes on when Duolo quits.
    pub(crate) fn is_kept(&self, key: AgentKey) -> bool {
        self.sessions.get(&key).is_some_and(Session::is_held)
    }

    /// How many of [`Engine::live_agent_count`] go on when Duolo quits ([`Engine::take_leave`]).
    pub fn kept_agent_count(&mut self) -> usize {
        self.sessions.values_mut().filter_map(|s| (s.is_held() && s.poll_exit().is_none()).then_some(())).count()
    }

    /// Like [`Engine::take_shutdown`], but agents a holder keeps go on. The others end;
    /// [`Engine::prepare_restart`] before this has them resume at the next start.
    pub fn take_leave(&mut self) -> impl FnOnce() + Send + 'static + use<> {
        // First: messages waiting for them are kept while they are known to be there.
        self.save_waiting_messages();
        let kept: Vec<Session> = self.sessions.extract_if(|_, session| session.is_held()).map(|(_, s)| s).collect();
        let stop = self.take_shutdown_keeping_messages();
        move || {
            std::thread::scope(|scope| {
                for session in kept {
                    scope.spawn(move || session.leave());
                }
                scope.spawn(stop);
            });
        }
    }

    /// The tools' port the kept agents were told: their next Duolo listens there again.
    pub fn kept_tools_port(&self) -> Option<u16> {
        self.tools.kept_port
    }

    fn knows(&self, key: AgentKey) -> bool {
        !self.is_closing(key.task) && self.state.task(key.task).is_some_and(|t| t.agent(key.agent).is_some())
    }

    fn screen_rules(&self, key: AgentKey) -> Result<Rules> {
        let screen = self.plugin_of(key)?.screen();
        Ok(Rules { approval: screen.approval.clone(), busy: screen.busy.clone() })
    }

    /// The agent goes on here as if this process had started it.
    fn take_over(&mut self, label: Label, session: Session, left: SystemTime, catch_up: CatchUp) {
        let key = label.key();
        if self.check_staying().is_err() {
            return session.leave();
        }
        // Dropped, a session ends its program: never two agents at one task's work.
        if !self.knows(key) || self.sessions.contains_key(&key) || self.chats.contains_key(&key) {
            return drop(session);
        }
        if let Some(token) = label.var(SESSION_ENV) {
            self.tools.restore(key, token, label.var(PORT_ENV).and_then(|port| port.parse().ok()));
        }
        let kind = self.plugin_of(key).map(|plugin| plugin.kind()).ok();
        let account = kind.zip(label.account.as_deref()).and_then(|(kind, id)| self.account_at(&kind, id));
        if let Some(account) = account {
            self.accounts.used.insert(key, account);
        }
        self.sizes.insert(key, session.size());
        self.launch_env.insert(key, label.env);
        self.sessions.insert(key, session);
        self.restore_form(key);
        self.new_session_id(key);
        self.start_prompt_goes(key, StartPrompt::None);
        // It isn't started again.
        let marked = self.state.task(key.task).and_then(|t| t.agent(key.agent)).is_some_and(|a| a.resume_on_start);
        if marked {
            let cleared = self.update(|state| {
                if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                    agent.resume_on_start = false;
                }
                Ok(())
            });
            if let Err(err) = cleared {
                eprintln!("task {} agent {}: {err:#}", key.task, key.agent);
                duolo_core::errors::failed("agent.pick_up", &err);
            }
        }
        self.live.catch_up.insert(key, catch_up);
        self.watch_transcript_since(key, true, left.checked_sub(TRAILS), Some(left));
        self.changes.raise();
    }
}

/// Before anything starts an agent, when [`open_holder`] follows on another thread: agents started until that is done
/// wait for the holder, without the engine's lock. The window starts the agent on screen by itself, and would be
/// there first: that one would end with Duolo.
pub fn expect_holder(engine: &Mutex<Engine>) {
    lock(engine).set_holder(Some(Holder::expected()));
}

/// Has terminals started from now on held by a process that outlives this one: `program` is Duolo's own, `build` its
/// version. Takes a moment, once at startup.
pub fn open_holder(engine: &Mutex<Engine>, program: &Path, build: &str) {
    let (root, log) = {
        let engine = lock(engine);
        (engine.paths().root().to_path_buf(), engine.paths().logs().join("hold.log"))
    };
    let holder = Holder::open(&root, program, build, &log);
    if let Err(err) = &holder {
        eprintln!("agents end with Duolo: {err:#}");
        duolo_core::errors::failed("agent.hold", err);
    }
    lock(engine).set_holder(holder.ok());
}

/// Picks up the agents an earlier Duolo left running; how many. Those another one is connected to only when it is
/// being replaced by this one (`take`). Before anything starts an agent.
pub fn pick_up(engine: &Mutex<Engine>, take: bool) -> usize {
    let (root, events) = {
        let engine = lock(engine);
        (engine.paths().root().to_path_buf(), engine.paths().events())
    };
    let mut picked_up = 0;
    let mut gone = Vec::new();
    let mut unreached = HashSet::new();
    let (terminals, silent) = Kept::list(&root);
    // Another process may have changed a task's agents since: whose they are is asked of what is saved now.
    lock(engine).sync();
    for kept in terminals {
        // From a version that says it another way: not touched.
        let Ok(label) = serde_json::from_value::<Label>(kept.label().clone()) else { continue };
        let key = label.key();
        let (known, ours, rules, hook) = {
            let engine = lock(engine);
            let ours = engine.sessions.contains_key(&key);
            (engine.knows(key), ours, engine.screen_rules(key).unwrap_or_default(), engine.output_hook())
        };
        if kept.is_attached() && (ours || !take) {
            continue;
        }
        if !known {
            gone.push(kept);
            continue;
        }
        let left = kept.away_since().map_or_else(SystemTime::now, |at| UNIX_EPOCH + Duration::from_millis(at));
        let recorded = crate::events::read_since(&events, key.task, 0).unwrap_or_default();
        let catch_up = CatchUp::new(recorded, key.agent, left.checked_sub(TRAILS + MARGIN).unwrap_or(left));
        match Session::attach_held(&kept, rules, Some(hook)) {
            Ok(session) => {
                lock(engine).take_over(label, session, left, catch_up);
                picked_up += 1;
            }
            Err(err) => {
                eprintln!("task {} agent {}: cannot pick it up: {err:#}", key.task, key.agent);
                duolo_core::errors::failed("agent.pick_up", &err);
                unreached.insert(key);
            }
        }
    }
    lock(engine).unreached = Unreached { agents: unreached, silent };
    // Their tasks were closed or changed agents while Duolo was away.
    if !gone.is_empty() {
        std::thread::spawn(move || Kept::end(&gone));
    }
    picked_up
}

/// After [`pick_up`]: tries again until all are, or for `within`; whether there was anything to wait for. On a computer
/// that is busy (it just started) a holder may take a while to answer.
pub fn pick_up_rest(engine: &Mutex<Engine>, take: bool, within: Option<Duration>) -> bool {
    let started = Instant::now();
    let (mut wait, most) = ASK_AGAIN;
    let mut waited = false;
    loop {
        {
            let engine = lock(engine);
            let done = engine.unreached.agents.is_empty() && !engine.unreached.silent;
            if done || engine.check_staying().is_err() || within.is_some_and(|within| started.elapsed() >= within) {
                return waited;
            }
        }
        waited = true;
        std::thread::sleep(wait);
        wait = (wait * 2).min(most);
        pick_up(engine, take);
    }
}

/// Ends the agents of `task` a holder has, whichever Duolo started them, and waits until they are gone. Fails when that
/// can't be told: one may go on.
pub(crate) fn end_task(root: &Path, task: TaskId) -> Result<()> {
    end_where(root, ANSWERS_WITHIN, |label| label.task == task)
}

/// Ends every agent a holder has, without the engine: for when that doesn't answer.
pub fn end_all(root: &Path) {
    let _ = end_where(root, Duration::ZERO, |_| true);
}

/// Ends the agents a holder has whose task was closed or handed to another agent, for a process that changed that
/// while no Duolo is there to do it.
pub fn end_replaced(engine: &Mutex<Engine>) {
    let root = lock(engine).paths().root().to_path_buf();
    let mut terminals = Kept::all(&root);
    // Read after they were listed: a Duolo that runs saves a new agent before it starts it.
    let Some(state) = lock(engine).saved_state() else { return };
    let replaced = |label: Label| state.task(label.task).is_none_or(|t| t.agent(label.agent).is_none());
    terminals.retain(|kept| serde_json::from_value(kept.label().clone()).is_ok_and(replaced));
    Kept::end(&terminals);
}

fn end_where(root: &Path, within: Duration, matches: impl Fn(&Label) -> bool) -> Result<()> {
    let wanted = |kept: &Kept| serde_json::from_value(kept.label().clone()).is_ok_and(|label| matches(&label));
    let deadline = Instant::now() + within;
    loop {
        let (mut terminals, silent) = Kept::list(root);
        terminals.retain(wanted);
        let ended = Kept::end(&terminals);
        if ended && !silent {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(UserError::AgentOutOfReach.into());
        }
        std::thread::sleep(ASK_AGAIN.0);
    }
}

#[cfg(test)]
mod tests {
    use duolo_core::{AgentKind, Paths};

    use super::*;
    use crate::live::tests::engine;

    /// A holder in this process, for data folder `root`: it is there before the engine asks for one.
    fn run_holder(root: &Path) {
        let socket = duolo_pty::holder::new_socket(root).unwrap();
        let bound = socket.clone();
        std::thread::spawn(move || duolo_pty::holder::run(&bound, "test", None));
        wait_until("the holder", || duolo_pty::holder::listens(&socket));
    }

    #[track_caller]
    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !done() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn alive(pid: u32) -> bool {
        if cfg!(windows) {
            let filter = format!("PID eq {pid}");
            let table = std::process::Command::new("tasklist").args(["/NH", "/FO", "CSV", "/FI", &filter]).output();
            return String::from_utf8_lossy(&table.unwrap().stdout).contains(&format!("\"{pid}\""));
        }
        let table = std::process::Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
        let state = String::from_utf8_lossy(&table.stdout).trim().to_string();
        !state.is_empty() && !state.starts_with('Z')
    }

    fn said(engine: &Mutex<Engine>, task: TaskId) -> Vec<String> {
        let mut engine = lock(engine);
        engine.poll_events();
        let events = engine.events_since(task, 0).unwrap();
        let text = |e: TaskEvent| match e.kind {
            EventKind::Message { text, .. } => Some(text),
            _ => None,
        };
        events.into_iter().filter_map(text).collect()
    }

    fn open(engine: Engine) -> Mutex<Engine> {
        let engine = Mutex::new(engine);
        open_holder(&engine, Path::new("/nonexistent"), "test");
        assert!(lock(&engine).keeps_agents());
        engine
    }

    fn pid(engine: &Mutex<Engine>, key: AgentKey) -> u32 {
        wait_until("the program", || lock(engine).sessions[&key].pid().is_some());
        lock(engine).sessions[&key].pid().unwrap()
    }

    #[test]
    fn what_was_recorded_is_told_from_the_same_said_again() {
        let left = SystemTime::now();
        let event = |ago: u64, text: &str| TaskEvent {
            task: TaskId(1),
            at: (left - Duration::from_secs(ago)).duration_since(UNIX_EPOCH).unwrap().as_millis() as u64,
            kind: EventKind::Message {
                transform: None,
                images: Vec::new(),
                speaker: Speaker::User,
                agent: 0,
                text: text.into(),
            },
            seq: 0,
        };
        let said = |text: &str, unread| Found { entry: Entry::User(text.into()), unread };
        let new = |events| CatchUp::new(events, 0, left - TRAILS - MARGIN);
        assert!(!new(vec![event(25, "continue")]).knows(&said("continue", false)), "not read again");
        let mut catch_up = new(vec![event(16, "continue"), event(3, "go on")]);
        assert!(catch_up.knows(&said("continue", false)));
        assert!(!catch_up.knows(&said("continue", false)), "said twice");
        assert!(!catch_up.knows(&said("go on", true)), "said since");
        assert!(catch_up.is_over());
    }

    #[cfg(unix)]
    #[test]
    fn nothing_starts_where_an_agent_may_still_run() {
        let (_dir, mut engine, project) = engine("exec sleep 300");
        let tasks = [(); 2].map(|()| engine.create_task(&project, "Export orders").unwrap());
        let [ran, never] = tasks.map(|task| engine.writer_key(task).unwrap());
        engine.start_agent(ran).unwrap();
        engine.stop_agent(ran);
        let socket = duolo_pty::holder::new_socket(engine.paths().root()).unwrap();
        // Says nothing, until dropped.
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let engine = Mutex::new(engine);
        assert_eq!(pick_up(&engine, true), 0);
        let refused = |err: anyhow::Error| matches!(err.downcast_ref(), Some(UserError::AgentOutOfReach));
        assert!(refused(lock(&engine).start_agent(ran).unwrap_err()));
        lock(&engine).start_agent(never).unwrap();
        // One marked to go on after a restart waits for its turn.
        let mark = |state: &mut duolo_core::State| {
            state.task_mut(ran.task).unwrap().agent_mut(ran.agent).unwrap().resume_on_start = true;
            Ok(())
        };
        lock(&engine).update(mark).unwrap();
        assert!(crate::ops::resume_after_restart(&engine).is_empty());
        let root = lock(&engine).paths().root().to_path_buf();
        let asked = Instant::now();
        assert!(refused(end_where(&root, Duration::from_secs(1), |_| true).unwrap_err()));
        assert!(asked.elapsed() < Duration::from_secs(8));
        drop(listener);
        assert!(pick_up_rest(&engine, true, Some(Duration::from_secs(10))));
        assert_eq!(crate::ops::resume_after_restart(&engine), [ran]);
        lock(&engine).shutdown();
    }

    #[test]
    fn an_agent_started_before_the_holder_is_there_is_held_too() {
        let (_dir, mut engine, project) = engine("exec sleep 300");
        let tasks = [(); 2].map(|()| engine.create_task(&project, "Export orders").unwrap());
        let [early, later] = tasks.map(|task| engine.writer_key(task).unwrap());
        let root = engine.paths().root().to_path_buf();
        let engine = Mutex::new(engine);
        expect_holder(&engine);
        // As `ops::start_agent` does before the lock.
        duolo_core::process::find_before_start("sh");
        let slow = crate::held::slow_calls();
        let asked = Instant::now();
        lock(&engine).start_agent(early).unwrap();
        assert!(asked.elapsed() < Duration::from_secs(5), "nothing waits for the holder under the lock");
        assert_eq!(crate::held::slow_calls(), slow);
        std::thread::sleep(Duration::from_millis(300));
        assert!(lock(&engine).sessions[&early].pid().is_none(), "it waits");

        run_holder(&root);
        open_holder(&engine, Path::new("/nonexistent"), "test");
        pid(&engine, early);
        lock(&engine).start_agent(later).unwrap();
        pid(&engine, later);
        assert_eq!(lock(&engine).kept_agent_count(), 2);
        assert_eq!(Kept::all(&root).len(), 2);
        lock(&engine).shutdown();
    }

    #[test]
    fn an_agent_that_waited_for_a_holder_that_cannot_start_runs_without() {
        let (_dir, mut engine, project) = engine("exec sleep 300");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        let engine = Mutex::new(engine);
        expect_holder(&engine);
        lock(&engine).start_agent(key).unwrap();
        open_holder(&engine, Path::new("/nonexistent"), "test");
        assert!(!lock(&engine).keeps_agents());
        wait_until("it runs here", || {
            let mut engine = lock(&engine);
            engine.poll_events();
            engine.start_not_held();
            engine.sessions.get(&key).is_some_and(|session| session.pid().is_some())
        });
        assert_eq!(lock(&engine).kept_agent_count(), 0);
        lock(&engine).shutdown();
    }

    #[test]
    fn what_another_duolo_just_started_is_not_taken_for_replaced() {
        let (_dir, mut engine, project) = engine("exec sleep 300");
        engine.create_task(&project, "Export orders").unwrap();
        run_holder(engine.paths().root());
        let cli = Mutex::new(Engine::open(engine.paths().clone()).unwrap());
        let desktop = open(engine);
        let key = {
            let mut desktop = lock(&desktop);
            let task = desktop.create_task(&project, "Import orders").unwrap();
            let key = desktop.writer_key(task).unwrap();
            desktop.start_agent(key).unwrap();
            key
        };
        let started = pid(&desktop, key);
        assert!(lock(&cli).state().task(key.task).is_none(), "it hasn't heard of the task");
        end_replaced(&cli);
        assert!(alive(started));
        lock(&desktop).shutdown();
    }

    #[test]
    fn an_agent_goes_on_without_duolo_and_the_next_one_knows_what_it_said() {
        // Records its session as Claude Code does: one line at once, one when `go` is there.
        let script = r#"while [ $# -gt 0 ] && [ "$1" != --session-id ]; do shift; done
            for up in .. ../.. ../../.. ../../../..; do
                [ -d "$up/user-home" ] && SESSIONS=$(echo "$up"/user-home/.claude/projects/*)
            done
            file="$SESSIONS/$2.jsonl"
            say() { printf '{"type":"assistant","timestamp":"%s","message":{"content":[{"type":"text","text":"%s"}]}}\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$1" >> "$file"; }
            say before; while [ ! -e "$SESSIONS/go" ]; do sleep 0.05; done; say meanwhile; exec sleep 300"#;
        let (dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        let folder = duolo_core::paths::real(engine.state.task(task).unwrap().folder()).unwrap();
        let folder: String =
            folder.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let user_home = dir.path().join("user-home");
        let sessions = user_home.join(".claude/projects").join(folder);
        std::fs::create_dir_all(&sessions).unwrap();
        engine.enable_agent_tools(4567);
        let paths: Paths = engine.paths().clone();
        run_holder(paths.root());

        let first = open(engine);
        let slow = crate::held::slow_calls();
        crate::ops::start_agent(&first, key).unwrap();
        assert_eq!(crate::held::slow_calls(), slow);
        wait_until("what it said", || said(&first, task) == ["before"]);
        let before = pid(&first, key);
        let token = lock(&first).launch_env[&key].iter().find(|(n, _)| n == SESSION_ENV).unwrap().1.clone();
        assert_eq!(lock(&first).kept_agent_count(), 1);
        assert_eq!(lock(&first).working_count(), 0);
        assert_eq!(lock(&first).prepare_restart().unwrap(), 0, "nothing to resume: it goes on");
        let form = r#"{"id":"t1","tool":"AskUserQuestion","questions":[{"question":"Pick a size"}],"manual":false}"#;
        lock(&first).live.forms.insert(key, serde_json::from_str(form).unwrap());
        lock(&first).poll_events();
        let leave = lock(&first).take_leave();
        leave();
        drop(first);
        assert!(alive(before));
        std::fs::write(sessions.join("go"), "").unwrap();
        std::thread::sleep(Duration::from_millis(300));

        let mut engine = Engine::open(paths).unwrap();
        engine.set_agent_home(user_home);
        let second = open(engine);
        let slow = crate::held::slow_calls();
        assert_eq!(pick_up(&second, true), 1);
        assert_eq!(crate::held::slow_calls(), slow);
        assert_eq!(pid(&second, key), before);
        assert!(lock(&second).live.forms.contains_key(&key), "what it asked");
        assert_eq!(lock(&second).kept_tools_port(), Some(4567));
        assert_eq!(lock(&second).tool_task(&token).unwrap(), task);
        wait_until("what it said meanwhile", || said(&second, task).len() > 1);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(said(&second, task), ["before", "meanwhile"], "each once");

        let stop = lock(&second).take_shutdown();
        stop();
        assert!(!alive(before), "stopping everything ends it");
    }

    /// Duolo may end before the holder has it, and then it doesn't go on.
    #[test]
    fn one_still_being_started_is_marked_to_resume_until_it_is_picked_up() {
        let (dir, mut engine, project) = engine("exec sleep 300");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        let paths = engine.paths().clone();
        let first = Mutex::new(engine);
        expect_holder(&first);
        lock(&first).start_agent(key).unwrap();
        assert_eq!(lock(&first).prepare_restart().unwrap(), 1);
        let agent = lock(&first).state().task(task).unwrap().agents[0].clone();
        assert!(agent.resume_on_start && agent.resume_note.is_none(), "it was not in the middle of anything");

        // It got there after all.
        run_holder(paths.root());
        open_holder(&first, Path::new("unused"), "test");
        let started = pid(&first, key);
        let leave = lock(&first).take_leave();
        leave();
        drop(first);
        let mut engine = Engine::open(paths).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let second = open(engine);
        assert_eq!(pick_up(&second, true), 1);
        assert_eq!(pid(&second, key), started);
        assert!(!lock(&second).state().task(task).unwrap().agents[0].resume_on_start);
        assert!(lock(&second).resume_after_restart().is_empty(), "never two of it");
        let stop = lock(&second).take_shutdown();
        stop();
    }

    #[test]
    fn a_task_closed_or_handed_over_meanwhile_ends_its_agent() {
        let (_dir, mut engine, project) = engine("exec sleep 300");
        let paths = engine.paths().clone();
        // The agent one is handed to must be installed: Codex isn't everywhere the tests run.
        let config = paths.root().join("config.toml");
        let agents = std::fs::read_to_string(&config).unwrap() + "\n[agents.codex]\ncommand = \"sh\"\n";
        std::fs::write(&config, agents).unwrap();
        run_holder(paths.root());
        let tasks = [(); 3].map(|()| engine.create_task(&project, "Export orders").unwrap());
        let keys = tasks.map(|task| engine.writer_key(task).unwrap());
        let first = open(engine);
        let pids = keys.map(|key| {
            lock(&first).start_agent(key).unwrap();
            pid(&first, key)
        });
        let leave = lock(&first).take_leave();
        leave();
        drop(first);

        // The command line, with no Duolo open.
        let cli = Mutex::new(Engine::open(paths.clone()).unwrap());
        crate::ops::close_task(&cli, tasks[0]).unwrap();
        assert!(!alive(pids[0]), "before its folder is saved and deleted");
        lock(&cli).switch_writer(tasks[1], AgentKind("codex".into())).unwrap();
        assert!(alive(pids[1]));
        end_replaced(&cli);
        assert!(!alive(pids[1]) && alive(pids[2]));

        // Gone from the list by the time Duolo opens again.
        lock(&cli)
            .update(|state| {
                state.tasks.retain(|t| t.id != tasks[2]);
                Ok(())
            })
            .unwrap();
        let next = open(Engine::open(paths).unwrap());
        assert_eq!(pick_up(&next, true), 0);
        wait_until("the last one ends", || !alive(pids[2]));
    }
}
