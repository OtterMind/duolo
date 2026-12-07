//! 聊天模式下运行的 Agent（见 `duolo-chat`）：启动、把对话记成事件、在终端和聊天之间切换。
//!
//! 和终端里是同一次会话：会话编号一样，切换时结束现在的进程，换个方式接着这次会话启动。
//! 对话直接来自协议，不读会话记录；你说的话由发送时记下。

use std::collections::HashMap;

use anyhow::{Context, Result};
use duolo_chat::{Chat, Draft, Entry, Protocol, Spec, Update};
use duolo_core::{AgentKey, AgentKind, AgentRole, EventKind, Settings, Speaker, Surface, TaskId, UserError};

use crate::engine::Engine;

impl Engine {
    /// 这个 Agent 要在聊天模式下运行：选了聊天、是写代码的、插件支持。插件不再支持时照旧在终端里运行。
    pub(crate) fn runs_in_chat(&self, key: AgentKey) -> bool {
        let Some(agent) = self.state.task(key.task).and_then(|t| t.agent(key.agent)) else { return false };
        agent.surface == Surface::Chat && agent.role == AgentRole::Writer && self.supports_chat(&agent.kind)
    }

    /// 这种 Agent 能不能在聊天模式下运行。
    pub fn supports_chat(&self, kind: &AgentKind) -> bool {
        self.agents.get(kind).is_ok_and(|p| p.chat().is_some())
    }

    /// 新的写代码的 Agent 用什么方式运行：想要聊天但它不支持时用终端。
    pub(crate) fn surface_for(&self, kind: &AgentKind, wanted: Surface) -> Surface {
        match wanted {
            Surface::Chat if self.supports_chat(kind) => Surface::Chat,
            _ => Surface::Terminal,
        }
    }

    /// 写代码的 Agent 现在用什么方式运行。
    pub fn surface_of(&self, key: AgentKey) -> Surface {
        if self.runs_in_chat(key) {
            Surface::Chat
        } else {
            Surface::Terminal
        }
    }

    /// 换个方式运行写代码的 Agent：结束现在的进程，接着同一次会话在新的方式下启动。记下这次的选择，新任务照着用。
    pub fn set_surface(&mut self, task: TaskId, surface: Surface) -> Result<()> {
        let key = self.writer_key(task)?;
        let kind = self.check_surface(task, surface)?;
        if self.surface_of(key) != surface {
            self.available_agent(&kind)?;
        }
        self.remember_surface(surface);
        if self.surface_of(key) == surface {
            return self.start_agent(key);
        }
        self.update(|state| {
            if let Some(agent) = state.task_mut(task).and_then(|t| t.agent_mut(key.agent)) {
                agent.surface = surface;
            }
            Ok(())
        })?;
        self.relaunch(key)
    }

    /// Whether the writer can move to `surface` now; its kind.
    fn check_surface(&mut self, task: TaskId, surface: Surface) -> Result<AgentKind> {
        let key = self.writer_key(task)?;
        let kind = self.state.task(task).and_then(|t| t.agent(key.agent)).map(|a| a.kind.clone()).context("agent")?;
        if surface == Surface::Chat && !self.supports_chat(&kind) {
            return Err(UserError::ChatUnsupported.into());
        }
        // A conversation its chat mode cannot pick up stays where it is, instead of the task starting over in a
        // new session; the user decides (a new task runs in chat mode).
        let agent = self.state.task(task).and_then(|t| t.agent(key.agent));
        let started = agent.is_some_and(|a| a.launched);
        let continues = self.agents.get(&kind).is_ok_and(|p| p.chat_continues_terminal());
        let moving = surface == Surface::Chat && self.surface_of(key) == Surface::Terminal && started;
        if moving && !continues {
            return Err(UserError::ChatCannotContinue.into());
        }
        // Its session is found a moment after the start (goose's session list): until then chat mode could not
        // pick the conversation up and would start over, so it stays in the terminal. An agent whose session is
        // never known in the terminal is still handed over (chat mode takes the latest one of the folder).
        // As launched this time: a version that refused the session id option was started without one, and
        // then only its records or session list can tell.
        let learns = self.agents.get(&kind).is_ok_and(|p| {
            p.finds_session()
                || (p.assigns_session() && !p.session_id_option().is_some_and(|o| self.refuses(Some(&kind), o)))
        });
        if moving && learns && agent.is_some_and(|a| a.session.is_none()) {
            return Err(UserError::SessionNotKnownYet.into());
        }
        Ok(kind)
    }

    /// 结束现在的进程，接着同一次会话重新启动（换了运行方式、换了权限）。
    pub(crate) fn relaunch(&mut self, key: AgentKey) -> Result<()> {
        // 丢掉就会在后台结束；还没发出去的话交给新的进程。
        self.available_agent(&self.plugin_of(key)?.kind())?;
        let queued = self.live.pending.remove(&key);
        self.sessions.remove(&key);
        self.chats.remove(&key);
        self.forget_runtime(key);
        self.start_agent(key)?;
        for text in queued.into_iter().flatten() {
            self.queue_message(key, text);
        }
        Ok(())
    }

    /// 记下用户选的运行方式，新任务照着用。
    pub(crate) fn remember_surface(&mut self, surface: Surface) {
        let file = self.paths.settings_file();
        if let Ok(mut settings) = Settings::load(&file) {
            settings.surface = Some(surface);
            let _ = settings.save(&file);
        }
        self.last_surface = Some(surface);
    }

    /// 设置里选的新任务默认运行方式。
    pub fn set_default_surface(&mut self, surface: Surface) {
        self.remember_surface(surface);
    }

    /// 新任务默认用什么方式运行（上次选的）。
    pub fn default_surface(&self) -> Surface {
        self.last_surface.unwrap_or_default()
    }

    /// 在聊天模式下启动。`fresh` 为真时不接回会话。
    pub(crate) fn spawn_chat(&mut self, key: AgentKey, fresh: bool) -> Result<()> {
        let (spec, resumed) = self.chat_spec(key, fresh)?;
        let chat = Chat::spawn(spec)?;
        self.install_chat(key, chat, resumed)
    }

    /// How chat mode is started for `key` (and whether it continues its earlier conversation). Trusts the task's
    /// folder and keeps the environment, as a launch does.
    fn chat_spec(&mut self, key: AgentKey, fresh: bool) -> Result<(Spec, bool)> {
        self.use_account(key);
        let task = self.state.task(key.task).ok_or(UserError::TaskNotFound)?;
        let agent = task.agent(key.agent).context("agent not found")?.clone();
        let plugin = self.agents.get(&agent.kind)?;
        let mut launch = plugin.chat().ok_or(UserError::ChatUnsupported)?;
        if let Some(text) = self.instructions(task.id).filter(|_| agent.role == AgentRole::Writer) {
            launch.args.extend(plugin.chat_instructions_args(&text));
        }
        launch.args.extend(self.tool_args(key, plugin));
        let resumed = !fresh && agent.launched;
        // 第一句话只在新开会话时发；接不回原来的会话时也要用，所以总是带上。
        let prompt = agent.prompt.clone().or_else(|| Some(task.prompt.clone()).filter(|p| !p.is_empty()));
        let protocol = Protocol::from_name(&launch.protocol).ok_or(UserError::ChatUnsupported)?;
        let prefs = self.launch_prefs(key);
        let mut spec = Spec {
            protocol,
            program: launch.program,
            args: launch.args,
            resume_session_args: launch.resume_session_args,
            resume_args: launch.resume_args,
            env: [("DUOLO_TASK_ID".to_string(), task.id.to_string())]
                .into_iter()
                .chain(self.cli_path_var())
                .chain(launch.env)
                .chain(prefs.env)
                .chain(self.account_vars(key))
                .collect(),
            env_remove: self.agents.env_remove(),
            cwd: task.worktree.clone(),
            session: agent.session.clone().filter(|_| resumed),
            // 在终端里开过、还没认出编号的会话：接回这个目录里最近的一次。
            resume_latest: resumed && agent.session.is_none(),
            require_session: false,
            prompt,
            permission: prefs.permission,
        };
        spec.env.extend(self.tool_session(key));
        self.launch_env.insert(key, spec.env.clone());
        self.trust_folder(key);
        Ok((spec, resumed))
    }

    /// Makes `chat` the agent's process in place of its terminal (which ends), with the messages that waited.
    fn install_chat(&mut self, key: AgentKey, chat: Chat, resumed: bool) -> Result<()> {
        let task = self.state.task(key.task).ok_or(UserError::TaskNotFound)?;
        let agent = task.agent(key.agent).context("agent not found")?.clone();
        let prompt = agent.prompt.clone().or_else(|| Some(task.prompt.clone()).filter(|p| !p.is_empty()));
        self.sessions.remove(&key);
        self.live.watchers.remove(&key);
        self.forget_runtime(key);
        if let Some(prompt) = prompt.filter(|_| !resumed) {
            self.drop_queued(key, &prompt);
        }
        let queued = self.live.pending.remove(&key).unwrap_or_default();
        if let Some(note) = agent.resume_note.clone().filter(|_| resumed) {
            chat.send(&note);
        }
        for text in queued {
            chat.send(&text);
        }
        self.chats.insert(key, chat);
        if !agent.launched || agent.resume_note.is_some() || !resumed {
            self.update(|state| {
                if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                    agent.launched = true;
                    agent.resume_note = None;
                    if !resumed {
                        agent.session = None;
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Moving a conversation that is going on in the terminal to chat mode: the chat must continue that very
    /// session, so it is prepared here, started and checked outside the engine's lock
    /// ([`crate::ops::set_surface`]), and only then takes over ([`Engine::finish_hand_over`]). None when there
    /// is no such conversation to move ([`Engine::set_surface`] does it all).
    pub(crate) fn prepare_hand_over(&mut self, task: TaskId, surface: Surface) -> Result<Option<(AgentKey, Spec)>> {
        let key = self.writer_key(task)?;
        let started = self.state.task(task).and_then(|t| t.agent(key.agent)).is_some_and(|a| a.launched);
        let running = self.sessions.get_mut(&key).is_some_and(|s| s.poll_exit().is_none());
        if surface != Surface::Chat || self.surface_of(key) != Surface::Terminal || !started || !running {
            return Ok(None);
        }
        self.check_surface(task, surface)?;
        let (mut spec, _) = self.chat_spec(key, false)?;
        spec.require_session = true;
        Ok(Some((key, spec)))
    }

    /// The chat started by [`Engine::prepare_hand_over`] picked the conversation up: it replaces the terminal.
    pub(crate) fn finish_hand_over(&mut self, key: AgentKey, chat: Chat) -> Result<()> {
        self.remember_surface(Surface::Chat);
        self.update(|state| {
            if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                agent.surface = Surface::Chat;
            }
            Ok(())
        })?;
        self.install_chat(key, chat, true)
    }

    /// 聊天模式下的 Agent 说的话、用的工具记成事件，记下会话编号。
    pub(crate) fn poll_chats(&mut self) {
        let found: Vec<(AgentKey, Vec<Update>)> =
            self.chats.iter().map(|(key, chat)| (*key, chat.take_updates())).filter(|(_, u)| !u.is_empty()).collect();
        for (key, updates) in found {
            for update in updates {
                match update {
                    Update::Session(id) => self.set_session(key, id),
                    Update::History(entries) => self.record_history(key, entries),
                    Update::Entry(entry) => {
                        self.record(key.task, event_of(key, entry));
                    }
                    Update::Failed(error) => self.agent_failed(key, &error),
                }
            }
        }
    }

    /// 接回会话时重放的以前的对话：已经记过的（在终端里读会话记录记下的、这次之前在聊天模式下记的）跳过，
    /// 没记过的补上。
    fn record_history(&mut self, key: AgentKey, entries: Vec<Entry>) {
        let mut known: HashMap<EventKind, usize> = HashMap::new();
        for mut event in self.live.log.since(key.task, 0).unwrap_or_default() {
            if let EventKind::Message { text, transform, .. } = &mut event.kind {
                if let Some(audit) = transform.take() {
                    *text = audit.sent;
                }
            }
            *known.entry(event.kind).or_default() += 1;
        }
        for entry in entries {
            let mut kind = event_of(key, entry);
            if let EventKind::Message { speaker: Speaker::User, text, .. } = &mut kind {
                match crate::handoff::user_words(text) {
                    Some(words) => *text = words.to_string(),
                    None => continue,
                }
            }
            match known.get_mut(&kind) {
                Some(n) if *n > 0 => *n -= 1,
                _ => {
                    self.record(key.task, kind);
                }
            }
        }
    }

    /// 正在写的话、在想、在用的工具；不在聊天模式下运行时为 None。
    pub fn chat_draft(&self, key: AgentKey) -> Option<Draft> {
        self.chats.get(&key).map(Chat::draft)
    }

    /// 聊天模式下出错的原因（Agent 自己说的）。
    pub fn chat_error(&mut self, key: AgentKey) -> Option<String> {
        self.chats.get_mut(&key).and_then(Chat::error)
    }

    /// 换了进程：上一个进程的状态、提示不算数了。
    fn forget_runtime(&mut self, key: AgentKey) {
        self.resuming.remove(&key);
        self.session_ids.remove(&key);
        self.unsettle(key);
        self.live.prompt.remove(&key);
    }
}

fn event_of(key: AgentKey, entry: Entry) -> EventKind {
    match entry {
        Entry::User(text) => EventKind::Message { transform: None, speaker: Speaker::User, agent: key.agent, text },
        Entry::Agent(text) => EventKind::Message { transform: None, speaker: Speaker::Agent, agent: key.agent, text },
        Entry::Tool { tool, target } => EventKind::Tool { agent: key.agent, tool, target },
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use duolo_core::{Command, Paths, TaskEvent};

    use super::*;

    /// 被当成假 Agent 运行时，照着录下来的收发回答（见 `duolo_chat::testing`）；平时什么也不做。
    #[test]
    fn fake_agent() {
        duolo_chat::testing::serve_if_asked();
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// 一个仓库，加一个支持聊天模式的插件 `fake`：命令是这个测试程序自己，照着 `fixture` 回答。
    fn engine(fixture: &str) -> (tempfile::TempDir, Engine, duolo_core::ProjectId) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let plugin = dir.path().join("home/agents/fake");
        std::fs::create_dir_all(&plugin).unwrap();
        let exe = std::env::current_exe().unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../duolo-chat/tests/fixtures").join(fixture);
        let manifest = format!(
            "schema = 1\nid = \"fake\"\nname = \"Fake\"\ncommand = {:?}\n\
             [chat]\nprotocol = \"acp\"\nargs = [\"chat::tests::fake_agent\", \"--exact\", \"--nocapture\", \"--test-threads=1\"]\n\
             env = {{ {} = {:?} }}\n",
            exe.display().to_string(),
            duolo_chat::testing::FIXTURE_ENV,
            fixture.display().to_string(),
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        crate::engine::tests::own_permissions(&dir.path().join("home"));
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let project = engine.add_project(&repo).unwrap();
        (dir, engine, project)
    }

    fn wait_for(engine: &Mutex<Engine>, what: &str, mut done: impl FnMut(&[TaskEvent]) -> bool) -> Vec<TaskEvent> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut all = Vec::new();
        loop {
            all.extend(engine.lock().unwrap().poll_events());
            if done(&all) {
                return all;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}: {all:#?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn message(events: &[TaskEvent], speaker: Speaker, text: &str) -> bool {
        events
            .iter()
            .any(|e| matches!(&e.kind, EventKind::Message { speaker: s, text: t, .. } if *s == speaker && t == text))
    }

    #[test]
    fn chat_mode_end_to_end() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let fake = AgentKind("fake".into());
        let task = engine.create_task_with(
            &project,
            "Run the tests",
            &crate::TaskOptions { writer: Some(fake.clone()), ..Default::default() },
        );
        let task = task.unwrap();
        let key = engine.writer_key(task).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Terminal, "没选过时在终端里");
        engine.set_surface(task, Surface::Chat).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Chat);
        assert!(engine.session(key).is_none(), "不开终端");
        let engine = Mutex::new(engine);

        // 第一句话是需求；它要跑命令，先问。
        let events =
            wait_for(&engine, "the question", |e| e.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. })));
        assert!(message(&events, Speaker::User, "Run the tests"));
        let (seq, prompt) = events
            .iter()
            .find_map(|e| match &e.kind {
                EventKind::Prompt { question, detail, options, .. } => {
                    Some((e.seq, (question.clone(), detail.clone(), options.clone())))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(prompt, ("Bash".into(), "pnpm test".into(), vec!["Allow once".to_string(), "Reject".to_string()]));
        assert_eq!(engine.lock().unwrap().agent_status(key), crate::AgentStatus::NeedsInput);
        let stale = crate::ops::execute(&engine, Command::Answer { task, option: 0, prompt: Some(seq + 100) });
        assert_eq!(stale.error.as_deref(), Some("promptChanged"), "不是在问的那条不答");
        let answered = crate::ops::execute(&engine, Command::Answer { task, option: 0, prompt: Some(seq) });
        assert!(answered.ok, "{answered:?}");

        let events = wait_for(&engine, "the reply", |e| message(e, Speaker::Agent, "You chose once."));
        assert!(events.iter().any(
            |e| matches!(&e.kind, EventKind::Tool { tool, target, .. } if tool == "Bash" && target == "pnpm test")
        ));
        let session = |engine: &Mutex<Engine>| {
            engine.lock().unwrap().state().task(task).unwrap().agent(key.agent).unwrap().session.clone()
        };
        assert_eq!(session(&engine).as_deref(), Some("s-1"), "记下会话编号，下次接回");

        // 手机发来的消息也走同一条路。
        let sent = crate::ops::execute(&engine, Command::SendMessage { task, text: "again".into() });
        assert!(sent.ok, "{sent:?}");
        wait_for(&engine, "the second turn", |e| {
            message(e, Speaker::User, "again") && message(e, Speaker::Agent, "Second turn.")
        });
        let status = wait_for(&engine, "idle", |e| {
            e.iter().any(|e| matches!(&e.kind, EventKind::Status { status, .. } if status == "idle"))
        });
        assert!(!status.is_empty());

        let mut engine = engine.into_inner().unwrap();
        assert_eq!(engine.live_agent_count(), 1, "idle chat still needs quit confirmation");
        engine.shutdown();
        assert_eq!(engine.live_agent_count(), 0);
        assert!(!engine.has_live_sessions());
    }

    /// An agent whose chat mode cannot pick up its terminal sessions: a started conversation stays in the
    /// terminal (no new session, no task sent again); one not started yet can move.
    #[test]
    fn a_terminal_conversation_chat_cannot_continue_stays() {
        let (dir, engine, project) = engine("permission.txt");
        drop(engine);
        let plugin = dir.path().join("home/agents/named");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = \"named\"\nname = \"Named\"\ncommand = \"sh\"\n\
                        [start]\nargs = [\"-c\", \"cat\"]\n\
                        [chat]\nprotocol = \"acp\"\nargs = []\ncontinues_terminal = false\n";
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let opts = crate::TaskOptions { writer: Some(AgentKind("named".into())), ..Default::default() };
        let fresh = engine.create_task_with(&project, "x", &opts).unwrap();
        let started = engine.create_task_with(&project, "y", &opts).unwrap();
        let key = engine.writer_key(started).unwrap();
        engine
            .update(|state| {
                state.task_mut(started).unwrap().agent_mut(key.agent).unwrap().launched = true;
                Ok(())
            })
            .unwrap();
        let err = engine.set_surface(started, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::ChatCannotContinue));
        assert_eq!(engine.surface_of(key), Surface::Terminal);
        assert!(engine.set_surface(fresh, Surface::Chat).is_ok(), "nothing to continue yet");
        engine.shutdown();
    }

    /// goose: the session of a conversation in the terminal is found a moment after the start. Before that,
    /// switching to chat would start over (a new session, the task sent again), so it stays in the terminal;
    /// once it is known, it moves.
    #[test]
    fn a_conversation_moves_to_chat_once_its_session_is_known() {
        let (dir, engine, project) = engine("permission.txt");
        drop(engine);
        let plugin = dir.path().join("home/agents/listed");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = \"listed\"\nname = \"Listed\"\ncommand = \"sh\"\n\
                        [start]\nargs = [\"-c\", \"cat\"]\nresume_session_args = [\"--resume\", \"{session}\"]\n\
                        [session_list]\nargs = [\"list\"]\nid = \"id\"\ndirectory = \"dir\"\ncreated = \"at\"\n\
                        [chat]\nprotocol = \"acp\"\nargs = []\n";
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let opts = crate::TaskOptions { writer: Some(AgentKind("listed".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let mark = |engine: &mut Engine, session: Option<&str>| {
            let session = session.map(str::to_string);
            engine
                .update(|state| {
                    let agent = state.task_mut(task).unwrap().agent_mut(key.agent).unwrap();
                    agent.launched = true;
                    agent.session = session;
                    Ok(())
                })
                .unwrap();
        };
        mark(&mut engine, None);
        let err = engine.set_surface(task, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::SessionNotKnownYet));
        assert_eq!(engine.surface_of(key), Surface::Terminal);
        mark(&mut engine, Some("20261206_8"));
        engine.set_surface(task, Surface::Chat).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Chat);
        engine.shutdown();
    }

    /// Duolo picks the session id, but this version refused the option and runs without one, and the agent has
    /// no records or session list: the id will never be known, so the switch is not held back waiting for it
    /// (chat mode takes the latest session of the folder, as for agents that never tell).
    #[test]
    fn a_session_that_will_never_be_known_does_not_hold_the_switch() {
        let (dir, engine, project) = engine("permission.txt");
        drop(engine);
        let plugin = dir.path().join("home/agents/named");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = \"named\"\nname = \"Named\"\ncommand = \"sh\"\n\
                        [start]\nargs = [\"-c\", \"cat\"]\nsession_id_args = [\"--session-id\", \"{session}\"]\n\
                        [chat]\nprotocol = \"acp\"\nargs = []\n";
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let kind = AgentKind("named".into());
        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine
            .update(|state| {
                state.task_mut(task).unwrap().agent_mut(key.agent).unwrap().launched = true;
                Ok(())
            })
            .unwrap();
        let err = engine.set_surface(task, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::SessionNotKnownYet), "it will be known");
        engine.refused_options.entry(kind).or_default().insert("--session-id".into());
        engine.set_surface(task, Surface::Chat).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Chat);
        engine.shutdown();
    }

    /// A conversation going on in the terminal moves to chat mode only when chat mode picks that session up.
    /// When it will not load, the terminal keeps running, nothing new is started and nothing is sent again;
    /// when it does, the chat takes over and the terminal ends.
    #[cfg(unix)]
    #[test]
    fn a_terminal_conversation_moves_only_when_chat_picks_it_up() {
        for (fixture, moves) in [("load-fails-no-resume.txt", false), ("load-fails-resume-works.txt", true)] {
            let (dir, engine, project) = engine("permission.txt");
            drop(engine);
            let plugin = dir.path().join("home/agents/moving");
            std::fs::create_dir_all(&plugin).unwrap();
            let exe = std::env::current_exe().unwrap().display().to_string();
            let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../duolo-chat/tests/fixtures").join(fixture);
            let chat = format!("exec {exe:?} chat::tests::fake_agent --exact --nocapture --test-threads=1");
            let manifest = format!(
                "schema = 1\nid = \"moving\"\nname = \"Moving\"\ncommand = \"sh\"\n\
                 [start]\nargs = [\"-c\", \"cat\"]\nprompt = \"paste\"\n\
                 resume_session_args = [\"--resume\", \"{{session}}\"]\n\
                 [chat]\nprotocol = \"acp\"\nargs = [\"-c\", {chat:?}]\nenv = {{ {} = {:?} }}\n",
                duolo_chat::testing::FIXTURE_ENV,
                fixture.display().to_string(),
            );
            std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
            let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
            engine.set_agent_home(dir.path().join("user-home"));
            let opts = crate::TaskOptions { writer: Some(AgentKind("moving".into())), ..Default::default() };
            let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
            let key = engine.writer_key(task).unwrap();
            engine.start_agent(key).unwrap();
            engine
                .update(|state| {
                    state.task_mut(task).unwrap().agent_mut(key.agent).unwrap().session = Some("s-1".into());
                    Ok(())
                })
                .unwrap();
            let engine = Mutex::new(engine);
            let result = crate::ops::set_surface(&engine, task, Surface::Chat);
            let mut engine = engine.into_inner().unwrap();
            if moves {
                result.unwrap();
                assert_eq!(engine.surface_of(key), Surface::Chat);
                assert!(engine.session(key).is_none(), "the terminal ended");
            } else {
                let err = result.unwrap_err();
                assert_eq!(err.downcast_ref(), Some(&UserError::ChatCannotContinue));
                assert_eq!(engine.surface_of(key), Surface::Terminal);
                assert!(engine.is_running(key), "the terminal still runs");
                assert!(!engine.chats.contains_key(&key));
                let session = engine.state().task(task).unwrap().agent(key.agent).unwrap().session.clone();
                assert_eq!(session.as_deref(), Some("s-1"), "no new session");
            }
            engine.shutdown();
        }
    }

    #[test]
    fn only_agents_with_chat_can_switch() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions { writer: Some(AgentKind("pi".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let err = engine.set_surface(task, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::ChatUnsupported));
        assert!(engine.supports_chat(&AgentKind("fake".into())));
        assert!(!engine.supports_chat(&AgentKind("pi".into())));
    }

    #[test]
    fn new_task_runs_where_chosen_and_remembers_it() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let fake = Some(AgentKind("fake".into()));
        let chat = crate::TaskOptions { writer: fake.clone(), surface: Some(Surface::Chat), ..Default::default() };
        let first = engine.create_task_with(&project, "x", &chat).unwrap();
        assert_eq!(engine.surface_of(engine.writer_key(first).unwrap()), Surface::Chat);
        assert_eq!(engine.default_surface(), Surface::Chat, "选了的下次照着用");
        let again = crate::TaskOptions { writer: fake, ..Default::default() };
        let second = engine.create_task_with(&project, "y", &again).unwrap();
        assert_eq!(engine.surface_of(engine.writer_key(second).unwrap()), Surface::Chat);
        // 不支持聊天的照旧在终端里运行。
        let pi = crate::TaskOptions { writer: Some(AgentKind("pi".into())), ..Default::default() };
        let third = engine.create_task_with(&project, "z", &pi).unwrap();
        assert_eq!(engine.surface_of(engine.writer_key(third).unwrap()), Surface::Terminal);
    }

    #[test]
    fn replayed_history_is_recorded_once() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.record(
            task,
            EventKind::Message { transform: None, speaker: Speaker::User, agent: key.agent, text: "hi".into() },
        );
        let history = vec![
            Entry::User("hi".into()),
            Entry::Agent("hello".into()),
            Entry::Tool { tool: "Read".into(), target: "a.ts".into() },
        ];
        engine.record_history(key, history.clone());
        engine.record_history(key, history);
        let events = engine.events_since(task, 0).unwrap();
        let messages =
            events.iter().filter(|e| matches!(e.kind, EventKind::Message { .. } | EventKind::Tool { .. })).count();
        assert_eq!(messages, 3, "终端里记过的、上次接回时补过的都不再记");
    }
}
