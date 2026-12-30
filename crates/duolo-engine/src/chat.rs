//! 聊天模式下运行的 Agent（见 `duolo-chat`）：启动、把对话记成事件、在终端和聊天之间切换。
//!
//! 和终端里是同一次会话：会话编号一样，切换时结束现在的进程，换个方式接着这次会话启动。
//! 对话直接来自协议，不读会话记录；你说的话由发送时记下。

use std::collections::HashMap;

use anyhow::{Context, Result};
use duolo_chat::{Chat, Draft, Entry, Protocol, Spec, Update};
use duolo_core::{AgentKey, AgentKind, AgentRole, EventKind, Settings, Speaker, Surface, TaskId, UserError};

use crate::chat_files::Point;
use crate::engine::Engine;
use crate::handoff::FRESH_INTRO;

impl Engine {
    /// 这个 Agent 要在聊天模式下运行：选了聊天、是写代码的、插件支持。插件不再支持时照旧在终端里运行。
    pub(crate) fn runs_in_chat(&self, key: AgentKey) -> bool {
        // Its chat goes on also when its plugin is gone meanwhile (removed in Settings).
        if self.chats.contains_key(&key) {
            return true;
        }
        let Some(agent) = self.state.task(key.task).and_then(|t| t.agent(key.agent)) else { return false };
        // One running in the terminal stays there, also when its program is gone meanwhile (being updated).
        let in_terminal = || self.sessions.get(&key).is_some_and(|s| s.exited_after().is_none());
        let chat = agent.surface == Surface::Chat || (self.chat_only(&agent.kind) && !in_terminal());
        chat && agent.role == AgentRole::Writer && self.plugin_of(key).is_ok_and(|p| p.chat().is_some())
    }

    /// This kind of agent runs only in chat mode: it has no terminal interface.
    pub fn chat_only(&self, kind: &AgentKind) -> bool {
        self.agents.get(kind).is_ok_and(|p| p.chat_only())
    }

    /// 这种 Agent 能不能在聊天模式下运行。
    pub fn supports_chat(&self, kind: &AgentKind) -> bool {
        self.agents.get(kind).is_ok_and(|p| p.chat().is_some())
    }

    /// How a new writer runs, in `task` when it is there already: in the terminal when it is wanted in chat mode and
    /// the release that runs there has none.
    pub(crate) fn surface_for(&self, task: Option<TaskId>, kind: &AgentKind, wanted: Surface) -> Surface {
        let chats = match task {
            Some(task) => self.plugin_in(task, kind).is_ok_and(|p| p.chat().is_some()),
            None => self.supports_chat(kind),
        };
        match wanted {
            _ if self.chat_only(kind) => Surface::Chat,
            Surface::Chat if chats => Surface::Chat,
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
            self.ready_folder(key)?;
        }
        self.remember_surface(surface);
        if self.surface_of(key) == surface {
            return self.start_agent(key);
        }
        let anew = self.never_got_going(key);
        self.update(|state| {
            if let Some(agent) = state.task_mut(task).and_then(|t| t.agent_mut(key.agent)) {
                agent.surface = surface;
                if anew {
                    agent.launched = false;
                    agent.session = None;
                }
            }
            Ok(())
        })?;
        self.relaunch(key)
    }

    /// Whether the writer can move to `surface` now; its kind.
    fn check_surface(&mut self, task: TaskId, surface: Surface) -> Result<AgentKind> {
        let key = self.writer_key(task)?;
        let kind = self.state.task(task).and_then(|t| t.agent(key.agent)).map(|a| a.kind.clone()).context("agent")?;
        if surface == Surface::Chat && !self.plugin_in(task, &kind).is_ok_and(|p| p.chat().is_some()) {
            return Err(UserError::ChatUnsupported.into());
        }
        if surface == Surface::Terminal && self.chat_only(&kind) {
            // It has a terminal interface, which isn't installed here: says which program is missing.
            if let Some(plugin) = self.agents.get(&kind).ok().filter(|p| p.chats_alone()) {
                return Err(UserError::CommandNotFound { program: plugin.command().into() }.into());
            }
            return Err(UserError::ChatOnly.into());
        }
        // A conversation its chat mode cannot pick up stays where it is, instead of the task starting over in a
        // new session; the user decides (a new task runs in chat mode).
        let agent = self.state.task(task).and_then(|t| t.agent(key.agent));
        let started = agent.is_some_and(|a| a.launched);
        let continues = self.agents.get(&kind).is_ok_and(|p| p.chat_continues_terminal());
        let moving = surface == Surface::Chat
            && self.surface_of(key) == Surface::Terminal
            && started
            && !self.never_got_going(key);
        if moving && !continues {
            return Err(UserError::ChatCannotContinue.into());
        }
        // Back in the terminal it would start over too, when it can't take the session up there.
        let leaving = surface == Surface::Terminal && self.surface_of(key) == Surface::Chat && started;
        let session = agent.and_then(|a| a.session.as_deref());
        if leaving && !self.agents.get(&kind).is_ok_and(|p| p.can_resume(session)) {
            return Err(UserError::TerminalCannotContinue.into());
        }
        // Its session is found a moment after the start (goose's session list): until then chat mode could not
        // pick the conversation up and would start over, so it stays in the terminal. An agent whose session is
        // never known in the terminal is still handed over (chat mode takes the latest one of the folder) when its
        // terminal can take the latest one back too.
        // As launched this time: a version that refused the session id option was started without one, and
        // then only its records or session list can tell.
        let learns = self.agents.get(&kind).is_ok_and(|p| {
            p.finds_session()
                || (p.assigns_session() && !p.session_id_option().is_some_and(|o| self.refuses(Some(&kind), o)))
        });
        if moving && agent.is_some_and(|a| a.session.is_none()) {
            // Another agent of its kind in this folder: the latest session there may be its.
            if crate::live::shares_folder(&self.state, key) {
                return Err(UserError::SessionUnknown.into());
            }
            // Stopped before its session was found: waiting would not help.
            if learns {
                let running = self.sessions.get_mut(&key).is_some_and(|s| s.poll_exit().is_none());
                return Err(if running { UserError::SessionNotKnownYet } else { UserError::SessionUnknown }.into());
            }
            // Chat mode would take the latest session of the folder; when that isn't it, the terminal could not
            // take the conversation back either (it resumes only by id), so it stays there.
            if !self.agents.get(&kind).is_ok_and(|p| p.can_resume(None)) {
                return Err(UserError::ChatCannotContinue.into());
            }
        }
        Ok(kind)
    }

    /// 结束现在的进程，接着同一次会话重新启动（换了运行方式、换了权限）。
    pub(crate) fn relaunch(&mut self, key: AgentKey) -> Result<()> {
        // 丢掉就会在后台结束；还没发出去的话交给新的进程。
        self.available_agent(&self.plugin_of(key)?.kind())?;
        self.ready_folder(key)?;
        // Queued again before the start (kept also when it fails: they go when it is started again), so the start
        // sees what still waits: a prompt it gives again replaces its copy, findings on one that waits stay with it.
        // Either way: its turn may be cut short, or go on, while the queue is taken.
        let waiting = self.chats.get(&key).is_some_and(Chat::is_cut_short);
        let cut = self.preserve_unsent(key) || waiting;
        self.sessions.remove(&key);
        self.chats.remove(&key);
        // A turn cut short by a lost connection goes on in the new process, before anything else.
        if cut {
            self.queue_first(key, duolo_core::t("chat.connectionLost"));
        }
        self.forget_runtime(key);
        self.keep_session.insert(key);
        self.start_agent(key)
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
    /// Continuing an earlier conversation (from the terminal, or after a restart), chat mode picks up only that
    /// one: when it cannot, the chat stops with that reason instead of starting over in a new session and sending
    /// the task again. The conversation is still there for the terminal, which resumes it by its id.
    pub(crate) fn spawn_chat(
        &mut self,
        key: AgentKey,
        fresh: bool,
        change: &crate::accounts::SessionChange,
    ) -> Result<()> {
        let task = self.state.task(key.task).ok_or(UserError::TaskNotFound)?;
        let mut agent = task.agent(key.agent).context("agent not found")?.clone();
        change.apply(&mut agent);
        let authenticate = self.authenticate.remove(&key);
        let plugin = self.plugin_of(key)?;
        let mut launch = plugin.chat().ok_or(UserError::ChatUnsupported)?;
        let text = self.instructions(task.id).filter(|_| agent.role == AgentRole::Writer);
        let by_file = text.as_deref().and_then(|text| self.write_instructions(key, plugin, true, &[], text));
        let trying = by_file.as_ref().and(plugin.instructions_file_option()).map(str::to_string);
        let instructions =
            by_file.or_else(|| text.as_deref().map(|text| plugin.chat_instructions_args(text))).unwrap_or_default();
        let session_meta = text.as_deref().and_then(|text| plugin.chat_instructions_meta(text));
        let brief = self.prepare_bot_instructions(key, plugin, true, text.as_deref(), !instructions.is_empty())?;
        let rebrief = Self::with_bot_brief(brief, None);
        launch.args.extend(instructions);
        let protocol = Protocol::from_name(&launch.protocol).ok_or(UserError::ChatUnsupported)?;
        if protocol != Protocol::Acp {
            launch.args.extend(self.tool_args(key, plugin));
        }
        let prefs = self.launch_prefs(key);
        let hooks = if plugin.chat_hooks() { self.prepare_hooks(key, plugin) } else { None };
        let mut env: Vec<_> = [("DUOLO_TASK_ID".to_string(), task.id.to_string())]
            .into_iter()
            .chain(self.cli_path_var(&launch.program))
            .chain(
                hooks.map(|_| (duolo_core::hook::HOOK_DIR_ENV.to_string(), self.hook_dir(key).display().to_string())),
            )
            .chain(launch.env)
            .collect();
        plugin.run_as(&self.used_account(key), &prefs.env).launch(&mut launch.args, &mut env);
        // The first message, sent only in a new session.
        let prompt = agent.prompt.clone().or_else(|| Self::has_request(task).then(|| task.prompt.clone()));
        // Older versions saved ids from startup notifications, before a conversation
        // existed. Only discard one if both the transcript and the current turn history are empty.
        let empty_session = !fresh
            && !agent.imported
            && agent.launched
            && prompt.is_none()
            && agent.resume_note.is_none()
            && agent.session.as_deref().is_some_and(|id| {
                let home = self.live.home.with_vars(env.iter().cloned());
                plugin.session_file_missing(task.folder(), &home, id)
            })
            && self.chat_never_started(key.task);
        let resumed = !fresh && agent.launched && !empty_session;
        let chosen = self.chosen_model(key);
        // The agent's own default needs no check against what it lists.
        let default = if chosen.is_none() && resumed { self.default_to_name(key, true) } else { None };
        let effort = self.chosen_effort(key);
        if let Some(level) = &effort {
            launch.args.extend(plugin.effort_args(level, &launch.args, true));
        }
        let mut spec = Spec {
            tool_bridge: None,
            protocol,
            program: launch.program,
            args: launch.args,
            resume_session_args: launch.resume_session_args,
            resume_args: launch.resume_args,
            env,
            env_remove: self.agents.env_remove(),
            cwd: task.folder().to_path_buf(),
            session: agent.session.clone().filter(|_| resumed),
            // A session started in the terminal whose id is not known: the latest one of the folder, unless another
            // task works there (then it is not picked up, see `require_session`).
            resume_latest: resumed && agent.session.is_none() && !crate::live::shares_folder(&self.state, key),
            require_session: resumed,
            session_meta,
            instructions: text.filter(|_| plugin.instructions_in_session()),
            prompt: if resumed { prompt.clone() } else { Self::with_bot_brief(brief, prompt.clone()) },
            images: if resumed || prompt.is_none() { Vec::new() } else { self.request_images(key)? },
            prompt_delivery: None,
            permission: prefs.permission,
            changes: Some(self.changes()),
            authenticate,
            acp_model_list: None,
            allow_unlisted_model: default.is_some()
                || self.accounts.used.get(&key).is_some_and(|account| !plugin.strict_models(account, &prefs.env)),
            model: chosen.or(default),
            effort,
            connection_errors: plugin.chat_connection_errors().to_vec(),
            limit_messages: plugin.chat_limit_messages().to_vec(),
            // Tests look at what happens meanwhile.
            continue_after: if cfg!(test) {
                vec![std::time::Duration::from_secs(60)]
            } else {
                duolo_chat::CONTINUE_AFTER.to_vec()
            },
            keep_files: files_go_back(task).then_some(files_before),
        };
        let session_env = self.tool_session(key);
        if protocol == Protocol::Acp && !session_env.is_empty() {
            let mut plugins = self.tool_plugins();
            plugins.push(duolo_core::tools::CONTEXT_SERVER.into());
            spec.tool_bridge = self.hook_program.clone().map(|program| (program, plugins));
        }
        spec.env.extend(session_env);
        self.launch_env.insert(key, spec.env.clone());
        self.trust_folder(key);
        // The first message is followed from the start: its findings wait for the chat to say it went. Under the
        // number an earlier start gave it, if any: findings handed over already ride on it.
        let first = !resumed && prompt.is_some();
        spec.prompt_delivery = match self.live.start_prompt.get(&key).copied() {
            Some(id) if first => Some(id),
            _ if first => Some(self.new_delivery()),
            _ => None,
        };
        let delivery = spec.prompt_delivery;
        self.try_options(key, trying.into_iter().collect());
        self.watch_for_cmd(key, &spec.program, &spec.args, resumed);
        self.log_start(key, &spec.program, &spec.args, resumed);
        // A session picked up again is given the handover note instead (see `chat_ready`), followed the same way.
        let note = resumed && agent.resume_note.is_some();
        let chat = Chat::spawn_with_context(spec, self.context_delivery(key))?;
        match delivery {
            Some(id) => {
                self.live.start_prompt.insert(key, id);
                self.start_prompt_goes(key, crate::live::StartPrompt::Later(crate::live::FindingsDelivery::InChat));
            }
            None if note => {
                self.start_prompt_goes(key, crate::live::StartPrompt::Later(crate::live::FindingsDelivery::InChat));
            }
            None => {
                self.start_prompt_goes(key, crate::live::StartPrompt::None);
            }
        }
        self.sessions.remove(&key);
        self.live.watchers.remove(&key);
        self.forget_runtime(key);
        if let Some(prompt) = prompt.filter(|_| !resumed) {
            // The chat says what it sent, with the images (`Update::Sent`).
            self.drop_queued(key, &prompt);
        }
        if !resumed {
            self.drop_queued(key, &duolo_core::t("chat.connectionLost"));
        }
        // An earlier process's copy of the first message, still waiting here: the chat sends it again itself.
        if let Some(id) = delivery {
            self.drop_delivery(key, id);
        }
        self.chats.insert(key, chat);
        self.changes.raise();
        // Kept until the chat is ready, as the first message after the session's own note.
        if let Some(brief) = rebrief.filter(|_| resumed) {
            self.queue_first(key, brief);
        }
        // A new session: it is the agent's once the chat has made it (see `chat_session`), so a first start that fails
        // is started over, not resumed.
        let clear = !resumed && (agent.launched || agent.session.is_some() || agent.resume_note.is_some());
        if clear || change.account.is_some() || change.leave {
            self.update(|state| {
                if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                    change.apply(agent);
                    if clear {
                        agent.launched = false;
                        agent.session = None;
                        agent.resume_note = None;
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(crate) fn chat_never_started(&self, task: TaskId) -> bool {
        let Ok(events) = self.live.log.since(task, 0) else { return false };
        matches!(
            events.iter().rev().map(|e| &e.kind).find(|kind| !matches!(kind, EventKind::Status { .. })),
            Some(EventKind::TaskCreated { .. } | EventKind::ConversationStarted)
        )
    }

    /// A chat that has picked its session up (or made a new one): the handover note and the messages kept until now
    /// go to it, before any new one. Until then they stay here, for a chat that fails to start would lose them
    /// (they go to the terminal when the user switches back). False when they could not go yet.
    pub(crate) fn chat_ready(&mut self, key: AgentKey) -> bool {
        if self.chats.get(&key).is_none_or(Chat::is_closed) {
            return false;
        }
        let Some(agent) = self.state.task(key.task).and_then(|t| t.agent(key.agent)).cloned() else { return false };
        let note = agent.resume_note.clone().filter(|_| agent.launched);
        // Taken off first: when that cannot be saved it is not sent now, rather than sent again on the next try.
        if note.is_some() {
            let saved = self.update(|state| {
                if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                    agent.resume_note = None;
                }
                Ok(())
            });
            if saved.is_err() {
                return false;
            }
        }
        if !self.chats.contains_key(&key) {
            return false;
        }
        let mut queued = self.live.pending.remove(&key).unwrap_or_default();
        for message in &mut queued {
            // By its number the user can still take it back (see `Engine::waiting_messages`).
            message.delivery.get_or_insert_with(|| self.new_delivery());
        }
        let deliveries: Vec<Option<u64>> = queued.iter().map(|m| m.delivery).collect();
        // The note is the start's prompt of a session picked up again (see `spawn_chat`): the chat says it went.
        let delivery = self.live.start_prompt.get(&key).copied();
        let note = note.map(|text| duolo_chat::Outgoing { delivery, ..duolo_chat::Outgoing::from(text) });
        if let Some(chat) = self.chats.get(&key) {
            for message in note.into_iter().chain(queued) {
                chat.send(message);
            }
        }
        for delivery in deliveries {
            self.mark_findings_in_flight(key, delivery, crate::live::FindingsDelivery::InChat);
        }
        true
    }

    /// The chat sent message `delivery`: the findings riding on it are sent, and a start prompt is no longer waiting.
    fn chat_delivered(&mut self, key: AgentKey, delivery: Option<u64>) {
        if delivery.is_some() && self.live.start_prompt.get(&key).copied() == delivery {
            self.live.start_prompt.remove(&key);
        }
        self.confirm_findings(key, delivery);
    }

    /// The session the chat made or picked up: from now on the agent has one to resume, both saved at once (an
    /// agent that exits right after would otherwise be started over with the task sent again).
    fn chat_session(&mut self, key: AgentKey, id: String) {
        let agent = self.state.task(key.task).and_then(|t| t.agent(key.agent));
        if agent.is_some_and(|a| a.launched && a.session.as_deref() == Some(id.as_str())) {
            return;
        }
        let _ = self.update(|state| {
            if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                agent.session = Some(id.clone());
                agent.launched = true;
            }
            Ok(())
        });
        self.share_sessions(key.task);
    }

    /// 聊天模式下的 Agent 说的话、用的工具记成事件，记下会话编号。
    pub(crate) fn poll_chats(&mut self) {
        let mut ready = Vec::new();
        for (key, chat) in self.chats.iter_mut() {
            if !chat.is_closed()
                && !matches!(chat.status(), duolo_chat::Status::Starting | duolo_chat::Status::Exited { .. })
            {
                ready.push(*key);
            }
        }
        for key in ready {
            let agent = self.state.task(key.task).and_then(|t| t.agent(key.agent));
            if self.live.pending.contains_key(&key) || agent.is_some_and(|a| a.launched && a.resume_note.is_some()) {
                self.chat_ready(key);
            }
        }
        let found: Vec<(AgentKey, Vec<Update>)> =
            self.chats.iter().map(|(key, chat)| (*key, chat.take_updates())).filter(|(_, u)| !u.is_empty()).collect();
        for (key, updates) in found {
            // It called a tool: the model answered. Its words don't tell, they may be the error. Before the rest, which
            // may say that the sign-in expired since.
            if updates.iter().any(|u| matches!(u, Update::Entry(Entry::Tool { .. }))) {
                self.sign_in_works(key);
            }
            self.chat_updates(key, updates);
        }
    }

    /// What `key`'s chat said and sent that was not read yet, read now: before the chat is dropped or replaced, so a
    /// message it already sent is known as sent. Only that: a failure (a usage limit restarting the agent) or its
    /// models mean nothing for a chat being torn down, and acting on them midway would start another.
    pub(crate) fn drain_chat(&mut self, key: AgentKey) {
        let updates = self.chats.get(&key).map(Chat::take_updates).unwrap_or_default();
        let said: Vec<Update> = updates
            .into_iter()
            .filter(|u| {
                matches!(
                    u,
                    Update::Session(_)
                        | Update::Sent { .. }
                        | Update::Withdrawn(_)
                        | Update::History(_)
                        | Update::Entry(_)
                        | Update::Detail(_)
                        | Update::Place { .. }
                        | Update::CutShort(_)
                )
            })
            .collect();
        if !said.is_empty() {
            self.chat_updates(key, said);
        }
    }

    /// `key`'s chat is being dropped or replaced: a turn cut short by a lost connection won't go on in it. Said, or the
    /// work would look finished. After its queue is taken ([`Chat::take_cut`]). Whether there was one.
    pub(crate) fn say_cut_short(&mut self, key: AgentKey) -> bool {
        let Some(text) = self.chats.get(&key).and_then(Chat::take_cut) else { return false };
        self.record(key.task, EventKind::AgentError { agent: key.agent, text });
        true
    }

    fn chat_updates(&mut self, key: AgentKey, updates: Vec<Update>) {
        // The turn ran out of usage (said by `agent_failed`): its failure isn't said again as an error.
        let mut limited = false;
        for update in updates {
            match update {
                Update::Session(id) => self.chat_session(key, id),
                Update::Sent { text, delivery, .. } if self.take_notice(key.task, &text) => {
                    self.chat_delivered(key, delivery);
                    self.record(key.task, EventKind::Notice { agent: key.agent, text });
                }
                Update::Sent { text, images, delivery } => {
                    self.chat_delivered(key, delivery);
                    let kind =
                        EventKind::Message { transform: None, images, speaker: Speaker::User, agent: key.agent, text };
                    match self.record(key.task, kind) {
                        Some(seq) => self.live.last_sent.insert(key, seq),
                        // Its number is not known yet: there is no going back to it.
                        None => self.live.last_sent.remove(&key),
                    };
                }
                Update::Place { place, files } => self.keep_point(key, place, files),
                Update::History(entries) => self.record_history(key, entries),
                Update::Entry(entry) => {
                    if let Entry::Tool { detail: Some(detail), .. } = &entry {
                        crate::chat_files::save_call(&self.paths, key.task, detail);
                    }
                    self.record(key.task, event_of(key, entry));
                }
                Update::Detail(detail) => crate::chat_files::save_call(&self.paths, key.task, &detail),
                Update::Failed(error) => limited |= self.agent_failed(key, &error, ""),
                Update::Answered => self.sign_in_works(key),
                // Running out of usage is said by switching accounts or waiting (`agent_failed`), not again as an error:
                // switched at once (above), or reported while it already waits.
                Update::TurnFailed(text) if !limited && !self.accounts.limits.busy(key) => {
                    self.record(key.task, EventKind::AgentError { agent: key.agent, text });
                }
                Update::TurnFailed(_) => {}
                Update::CutShort(text) => {
                    self.record(key.task, EventKind::AgentError { agent: key.agent, text });
                }
                Update::Withdrawn(message) => self.will_not_go(key, &[message]),
                Update::Models(models) => self.chat_models(key, models),
                Update::ModelRefused(model) => self.model_unavailable(key, model),
            }
        }
    }

    /// 接回会话时重放的以前的对话：已经记过的（在终端里读会话记录记下的、这次之前在聊天模式下记的）跳过，
    /// 没记过的补上。
    fn record_history(&mut self, key: AgentKey, entries: Vec<Entry>) {
        let mut known: HashMap<EventKind, usize> = HashMap::new();
        for mut event in self.live.log.since(key.task, 0).unwrap_or_default() {
            // What Duolo told the bot comes back as the user's words.
            if let EventKind::Notice { agent, text } = event.kind {
                event.kind =
                    EventKind::Message { transform: None, images: Vec::new(), speaker: Speaker::User, agent, text };
            }
            if let EventKind::Message { text, transform, images, .. } = &mut event.kind {
                if let Some(audit) = transform.take() {
                    *text = audit.sent;
                }
                // Replayed without them.
                images.clear();
            }
            if let EventKind::Tool { call, .. } = &mut event.kind {
                *call = None;
            }
            *known.entry(event.kind).or_default() += 1;
        }
        for entry in entries {
            let detail = match &entry {
                Entry::Tool { detail, .. } => detail.clone(),
                _ => None,
            };
            let mut kind = event_of(key, entry);
            let mut call = None;
            if let EventKind::Tool { call: known, .. } = &mut kind {
                call = known.take();
            }
            if let EventKind::Message { speaker: Speaker::User, text, .. } = &mut kind {
                match crate::handoff::user_words(text) {
                    Some(words) => *text = words.to_string(),
                    None => continue,
                }
            }
            match known.get_mut(&kind) {
                Some(n) if *n > 0 => *n -= 1,
                _ => {
                    if let EventKind::Tool { call: unknown, .. } = &mut kind {
                        *unknown = call;
                    }
                    if let Some(detail) = detail {
                        crate::chat_files::save_call(&self.paths, key.task, &detail);
                    }
                    self.record(key.task, kind);
                }
            }
        }
    }

    /// The message `key`'s chat was just sent is a `place` to go back to. Without `files` kept before it went
    /// ([`files_before`]), as they are now has to do: the agent has only begun to read it.
    fn keep_point(&mut self, key: AgentKey, place: String, files: Option<String>) {
        let Some(seq) = self.live.last_sent.get(&key).copied() else { return };
        let Some(task) = self.state.task(key.task) else { return };
        let session = task.agent(key.agent).and_then(|a| a.session.clone()).unwrap_or_default();
        let point = Point { seq, agent: key.agent, session, place, files };
        crate::chat_files::save_point(&self.paths, key.task, &point);
        if point.files.is_some() || !files_go_back(task) {
            return;
        }
        let (paths, folder) = (self.paths.clone(), task.folder().to_path_buf());
        std::thread::spawn(move || {
            // Without git, or a commit to start from, there is no going back for the files.
            if let files @ Some(_) = files_before(&folder) {
                crate::chat_files::save_point(&paths, key.task, &Point { seq, files, ..Point::default() });
            }
        });
    }

    /// How full the agent's context is, in chat mode, once it said so.
    pub fn chat_context(&self, key: AgentKey) -> Option<duolo_chat::ContextUse> {
        self.chats.get(&key).and_then(Chat::context)
    }

    /// The subagents and commands the agent runs in the background, in chat mode.
    pub fn chat_background(&self, key: AgentKey) -> Vec<duolo_chat::BackgroundTask> {
        self.chats.get(&key).map(Chat::background).unwrap_or_default()
    }

    /// Stops one of them. False when it is not running any more.
    pub fn stop_background(&self, key: AgentKey, id: &str) -> bool {
        self.chats.get(&key).is_some_and(|chat| chat.stop_background(id))
    }

    /// Moves the user's waiting message `id` before the one numbered `before`, or behind all. False when either
    /// doesn't wait here any more.
    pub fn move_waiting(&mut self, key: AgentKey, id: u64, before: Option<u64>) -> bool {
        let moved = match self.live.pending.get_mut(&key) {
            Some(queue) if queue.iter().any(|m| m.delivery == Some(id)) => duolo_chat::move_message(queue, id, before),
            _ => self.chats.get(&key).is_some_and(|chat| chat.move_waiting(id, before)),
        };
        if moved {
            self.changes.raise();
        }
        moved
    }

    /// 正在写的话、在想、在用的工具；不在聊天模式下运行时为 None。
    pub fn chat_draft(&self, key: AgentKey) -> Option<Draft> {
        self.chats.get(&key).map(Chat::draft)
    }

    /// Chat mode was refused until the user signs in: the ways the agent offers.
    pub fn chat_logins(&self, key: AgentKey) -> Vec<duolo_chat::Login> {
        self.chats.get(&key).map(Chat::logins).unwrap_or_default()
    }

    /// The writer's sign-in method `method`, one it offered when it refused to work.
    fn offered_login(&self, task: TaskId, method: &str) -> Result<duolo_chat::Login> {
        let key = self.writer_key(task)?;
        let found = self.chat_logins(key).into_iter().find(|l| l.id == method);
        Ok(found.ok_or(UserError::AgentNotRunning)?)
    }

    /// Signs the writer in the way it offered. One the agent carries out itself (ACP's `authenticate`, often in the
    /// browser) it is asked for; one run in a terminal (`chat_login_command`) was done before this. A chat refused a
    /// turn signs in on the process it has, which keeps its session (`Chat::sign_in`); otherwise it starts again on
    /// the same session, signing in first.
    pub fn chat_sign_in(&mut self, task: TaskId, method: &str) -> Result<()> {
        let login = self.offered_login(task, method)?;
        let key = self.writer_key(task)?;
        let by_agent = login.terminal.is_none().then_some(method);
        if self.chats.get_mut(&key).is_some_and(|chat| chat.sign_in(by_agent)) {
            self.changes.raise();
            return Ok(());
        }
        if let Some(method) = by_agent {
            self.authenticate.insert(key, method.to_string());
        }
        self.relaunch(key)
    }

    /// The command a sign-in method runs in a terminal, with the variables the writer's chat mode starts with.
    pub fn chat_login_command(&self, task: TaskId, method: &str) -> Result<duolo_chat::LoginCommand> {
        let mut command = self.offered_login(task, method)?.terminal.ok_or(UserError::AgentNotRunning)?;
        let key = self.writer_key(task)?;
        let started = self.launch_env.get(&key).cloned().unwrap_or_default();
        command.env = started.into_iter().chain(command.env).collect();
        Ok(command)
    }

    /// Why chat mode stopped or a turn failed (mostly in the agent's own words).
    pub fn chat_error(&mut self, key: AgentKey) -> Option<String> {
        // With no terminal to continue the earlier session in, a new conversation is the only way on.
        let kind = self.state.task(key.task).and_then(|t| t.agent(key.agent)).map(|a| a.kind.clone());
        if self.chat_session_lost(key) && kind.is_some_and(|kind| self.chat_only(&kind)) {
            return Some(duolo_core::t("chat.sessionNotPickedUpChatOnly"));
        }
        self.chats.get_mut(&key).and_then(Chat::error)
    }

    /// Chat mode stopped because it could not pick the earlier session up, and started no other
    /// ([`Engine::chat_new_session`] does when the user says so).
    pub fn chat_session_lost(&self, key: AgentKey) -> bool {
        self.chats.get(&key).is_some_and(Chat::session_lost)
    }

    /// The user's "New conversation", once the writer's chat could not pick its earlier session up: a new session
    /// told the task and the conversation so far, to go on from where the work is rather than start over.
    pub fn chat_new_session(&mut self, task: TaskId) -> Result<()> {
        let key = self.writer_key(task)?;
        if !self.chat_session_lost(key) {
            return Err(UserError::TaskChanged.into());
        }
        // Duolo Bot starts a new conversation its own way, from its notes rather than a handoff of this one.
        if self.state.bot == Some(task) {
            // Sent while it tried to pick the session up: they go to the new conversation.
            // Not the old session's request to read its instructions: the new one starts with its own.
            let waiting = self.live.pending.remove(&key).map(crate::dispatch::without_bot_brief);
            self.new_bot_conversation()?;
            if let Some(waiting) = waiting.filter(|w| !w.is_empty()) {
                self.live.pending.insert(key, waiting);
            }
            return self.start_agent(key);
        }
        let t = self.state.task(task).ok_or(UserError::TaskNotFound)?;
        // What the user asked for when switching back to this agent, not said yet: it goes with the new session.
        let agent = t.agent(key.agent).ok_or(UserError::AgentNotRunning)?;
        let request = agent.resume_note.as_deref().and_then(crate::handoff::passed_request).unwrap_or_default();
        let intro = format!(
            "{FRESH_INTRO}. An earlier session worked on it in this folder; it could not be picked up, so you \
get this handoff instead."
        );
        let handoff = self.handoff_text(t, &intro).map(|text| self.deliver_handoff(task, text));
        let handoff = crate::switch::with_request(handoff, request);
        self.update(|state| {
            let agent = state.task_mut(task).and_then(|t| t.agent_mut(key.agent)).ok_or(UserError::AgentNotRunning)?;
            agent.launched = false;
            agent.session = None;
            agent.resume_note = None;
            agent.prompt = handoff;
            Ok(())
        })?;
        self.relaunch(key)
    }

    /// 换了进程：上一个进程的状态、提示不算数了。
    fn forget_runtime(&mut self, key: AgentKey) {
        self.resuming.remove(&key);
        self.session_ids.remove(&key);
        self.unsettle(key);
        self.live.prompt.remove(&key);
        self.forget_sent_images(key);
    }
}

/// Whether the task's files can go back with its chat. Not in a folder of the user's, where others may work too.
fn files_go_back(task: &duolo_core::Task) -> bool {
    !task.in_place && task.checkouts().len() == 1
}

/// A commit of the files as they are in `folder`.
fn files_before(folder: &std::path::Path) -> Option<String> {
    duolo_git::snapshot_commit(folder, "Duolo: before a message").ok()
}

/// Most files an event names of those one call changed.
const FILES: usize = 200;

fn event_of(key: AgentKey, entry: Entry) -> EventKind {
    match entry {
        Entry::User(text) => {
            EventKind::Message { transform: None, images: Vec::new(), speaker: Speaker::User, agent: key.agent, text }
        }
        Entry::Agent(text) => {
            EventKind::Message { transform: None, images: Vec::new(), speaker: Speaker::Agent, agent: key.agent, text }
        }
        Entry::Tool { tool, target, detail } => {
            let call = detail.map(|detail| {
                let mut files = detail.changed_files();
                let sum =
                    |lines: fn(&duolo_core::ChangedFile) -> u32| files.iter().map(lines).fold(0, u32::saturating_add);
                let (insertions, deletions) = (sum(|f| f.insertions), sum(|f| f.deletions));
                if files.len() < 2 {
                    files.clear();
                }
                // Events are read in whole and go to the phones: the totals above still count them all.
                files.truncate(FILES);
                duolo_core::ToolCall { id: detail.id, failed: detail.failed, insertions, deletions, files }
            });
            EventKind::Tool { agent: key.agent, tool, target, call }
        }
        Entry::Thought(text) => EventKind::Thought { agent: key.agent, text },
        Entry::Compacted => EventKind::Compacted { agent: key.agent },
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
        engine_with_protocol(fixture, "acp", "")
    }

    fn engine_with_protocol(
        fixture: &str,
        protocol: &str,
        transcript: &str,
    ) -> (tempfile::TempDir, Engine, duolo_core::ProjectId) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "--template=", "-b", "main"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let plugin = dir.path().join("home/agents/fake");
        std::fs::create_dir_all(&plugin).unwrap();
        let exe = std::env::current_exe().unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../duolo-chat/tests/fixtures").join(fixture);
        let manifest = format!(
            "schema = 1\nid = \"fake\"\nname = \"Fake\"\ncommand = {:?}\n\
             [chat]\nprotocol = {protocol:?}\nargs = [\"chat::tests::fake_agent\", \"--exact\", \"--nocapture\", \"--test-threads=1\"]\n\
             env = {{ {} = {:?} }}\n{transcript}",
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

    /// Really reviews a small bug with an installed agent, and prints the conclusion. Uses its quota:
    /// `DUOLO_REVIEWER=<id> cargo test -p duolo-engine a_real_agent_reviews -- --ignored --nocapture`
    #[test]
    #[ignore = "needs an installed, signed-in agent"]
    fn a_real_agent_reviews() {
        let kind = AgentKind(std::env::var("DUOLO_REVIEWER").expect("DUOLO_REVIEWER=<agent id>"));
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "--template=", "-b", "main"]);
        let file = "total.py";
        std::fs::write(
            repo.join(file),
            "def average(prices):\n    return sum(prices) / len(prices) if prices else 0\n",
        )
        .unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]);
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[agents.claude]\ncommand = \"cat\"\nargs = []\n").unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let project = engine.add_project(&repo).unwrap();
        let task = engine.create_task(&project, "Simplify average()").unwrap();
        let worktree = engine.state().task(task).unwrap().worktree.clone();
        let changed = "def average(prices):\n    return sum(prices) / len(prices)\n";
        std::fs::write(worktree.join(file), changed).unwrap();
        engine.set_reviewer(task, kind).unwrap();
        engine.start_review(task).unwrap();
        let deadline = Instant::now() + Duration::from_secs(600);
        while engine.poll_reviews().is_empty() {
            assert!(Instant::now() < deadline, "the review did not finish: {:#?}", engine.review_progress(task));
            std::thread::sleep(Duration::from_millis(500));
        }
        let review = engine.state().task(task).unwrap().review.clone().unwrap();
        println!("{}", review.output);
        assert!(review.ok);
        assert_eq!(std::fs::read_to_string(worktree.join(file)).unwrap(), changed, "the task's file is untouched");
        assert!(!review.findings.is_empty(), "it should see the division by zero");
    }

    #[test]
    fn a_saved_startup_id_without_a_transcript_recovers_only_an_empty_chat() {
        let (dir, mut engine, project) =
            engine_with_protocol("claude-empty.txt", "claude", "[transcript]\nformat = \"claude\"\nhome = \".fake\"\n");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.chat_session(key, "startup".into());
        for status in ["idle", "failed"] {
            engine.record(task, EventKind::Status { agent: key.agent, status: status.into() });
        }
        drop(engine);
        let reopen = || {
            let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
            engine.set_agent_home(dir.path().join("user-home"));
            engine
        };
        let mut engine = reopen();
        engine.start_agent(key).unwrap();
        let writer = engine.state().task(task).unwrap().agent(key.agent).unwrap();
        assert!(!writer.launched && writer.session.is_none());
        engine.queue_message(key, "Hello");
        let engine = Mutex::new(engine);
        let events = wait_for(&engine, "first reply", |e| message(e, Speaker::Agent, "Hi"));
        assert!(message(&events, Speaker::User, "Hello"));
        engine.lock().unwrap().shutdown();
        drop(engine);

        // Even with no transcript, an exchange recorded by Duolo must not be discarded.
        let mut engine = reopen();
        engine.start_agent(key).unwrap();
        let writer = engine.state().task(task).unwrap().agent(key.agent).unwrap();
        assert_eq!(writer.session.as_deref(), Some("empty"));
        assert!(!engine.chat_never_started(task));
        engine.record(task, EventKind::ConversationStarted);
        assert!(engine.chat_never_started(task));
        engine.shutdown();
    }

    /// Signed in again outside Duolo, an account is known to work once a turn got through, also one of words only.
    #[test]
    fn a_turn_that_got_through_says_that_its_account_is_signed_in() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let codex = AgentKind("codex".into());
        engine.set_auto_switch_account(true).unwrap();
        let opts = crate::TaskOptions { writer: Some(codex.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let first = duolo_agent::Account::default_account().id();
        engine.new_account_dir(&codex).unwrap();
        assert!(engine.signed_out(&codex, &first).is_some());
        assert!(engine.accounts.limits.is_out(&codex, &first));
        engine.chat_updates(key, vec![Update::Entry(Entry::Agent("Please sign in".into()))]);
        assert!(engine.accounts.limits.is_out(&codex, &first), "its words don't tell");
        engine.use_account(key, duolo_agent::Account::default_account());
        engine.chat_updates(key, vec![Update::Answered]);
        assert!(!engine.accounts.limits.is_out(&codex, &first));
    }

    #[test]
    #[ignore = "run as the child terminal in queued_context_follows_the_receiving_process"]
    fn idle_terminal_fixture() {
        println!("\x1b[?2004h");
        std::thread::sleep(Duration::from_secs(30));
    }

    #[test]
    fn queued_context_follows_the_receiving_process() {
        for switch_to_terminal in [false, true] {
            let (_dir, mut engine, project) = engine_with_protocol(
                "permission.txt",
                "acp",
                r#"[start]
args = ["chat::tests::idle_terminal_fixture", "--exact", "--ignored", "--nocapture"]
# Takes the chat's session up (as one more name for the test to run, which none has).
resume_session_args = ["{session}"]
[keys]
submit_delay_ms = 400
"#,
            );
            engine.enable_agent_tools(8123);
            let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
            let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
            let key = engine.writer_key(task).unwrap();
            engine.set_surface(task, Surface::Chat).unwrap();
            let engine = Mutex::new(engine);
            let events = wait_for(&engine, "the first question", |events| {
                events.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. }))
            });
            let data = serde_json::json!({"label":"Report","data":{"value":"private sample".repeat(256)}});
            crate::ops::send_chat_context(&engine, key, "Compare", vec![data.clone()], &[]).unwrap();
            let session = |e: &Engine| {
                e.launch_env[&key].iter().find(|(k, _)| k == duolo_core::tools::SESSION_ENV).unwrap().1.clone()
            };
            let (old, text) = {
                let mut e = engine.lock().unwrap();
                let old = session(&e);
                let text = if switch_to_terminal {
                    e.set_surface(task, Surface::Terminal).unwrap();
                    assert_ne!(session(&e), old);
                    e.queued_texts(key).unwrap().into_iter().find(|s| s.contains("Compare")).unwrap()
                } else {
                    let chat = &e.chats[&key];
                    let queued = chat.take_queued().pop().unwrap();
                    let text = queued.text.clone();
                    chat.send(queued);
                    text
                };
                (old, text)
            };
            assert!(!text.contains("private sample"));
            let payload: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
            let token = payload["duoloContext"][0]["data"]["reference"].as_str().unwrap();
            let current = session(&engine.lock().unwrap());
            assert!(engine.lock().unwrap().resolve_context(&current, token).is_err());
            if !switch_to_terminal {
                let seq = events.iter().find(|e| matches!(e.kind, EventKind::Prompt { .. })).unwrap().seq;
                assert!(crate::ops::execute(&engine, Command::Answer { task, option: 0, prompt: Some(seq) }).ok);
            }
            wait_for(&engine, "delivery of the queued message", |events| message(events, Speaker::User, &text));
            let mut e = engine.into_inner().unwrap();
            assert_eq!(e.resolve_context(&current, token).unwrap(), data);
            if switch_to_terminal {
                assert!(e.resolve_context(&old, token).is_err());
                // The terminal has the paste but Enter is still due. A second handover keeps the snapshot.
                let unsent = e.take_unsent(key);
                assert_eq!(unsent.len(), 1);
                assert_eq!(unsent[0].text, text);
                assert_eq!(*unsent[0].references[0].value, data);
            }
            e.tool_session(key);
            assert!(e.resolve_context(&current, token).is_err());
            assert!(e.check_chat_session(key, &current).is_err());
            e.shutdown();
        }
    }

    #[test]
    fn pi_dialog_is_answered_from_a_phone_once() {
        let (_dir, mut engine, project) = engine_with_protocol("pi-rpc.txt", "pi", "");
        let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "Choose", &opts).unwrap();
        engine.set_surface(task, Surface::Chat).unwrap();
        let engine = Mutex::new(engine);
        wait_for(&engine, "the dialog", |events| events.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. })));
        let prompt = engine.lock().unwrap().digest(task).prompt.unwrap();
        assert_eq!(prompt.questions[0].question, "Pick a color");
        let send = |seq| {
            crate::ops::execute(
                &engine,
                Command::AnswerForm {
                    task,
                    prompt: seq,
                    answers: vec![duolo_core::FormAnswer { picked: vec![1], ..Default::default() }],
                },
            )
        };
        assert!(!send(prompt.seq + 1).ok);
        assert!(send(prompt.seq).ok);
        assert!(!send(prompt.seq).ok);
        wait_for(&engine, "the reply", |events| message(events, Speaker::Agent, "Picked Blue."));
        // The next turn is refused: its reason is recorded where phones see it, and is the last thing said.
        let key = engine.lock().unwrap().writer_key(task).unwrap();
        engine.lock().unwrap().queue_message(key, "Again");
        let failed = |events: &[duolo_core::TaskEvent]| {
            events.iter().any(|e| e.kind == EventKind::AgentError { agent: key.agent, text: "Offline".into() })
        };
        wait_for(&engine, "the error", failed);
        assert_eq!(engine.lock().unwrap().digest(task).last, "Offline");
        engine.into_inner().unwrap().shutdown();
    }

    /// Replaced or ended while its turn, cut short by a lost connection, waits to go on: the task says so, and a new
    /// process for the same session goes on.
    #[test]
    fn a_turn_cut_short_is_said_and_goes_on_in_the_next_process() {
        let errors = "connection_errors = [\"Error: RetriableError: [unavailable]\"]\n";
        let (_dir, mut engine, project) = engine_with_protocol("lost-connection.txt", "acp", errors);
        let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let mut tasks = Vec::new();
        for title in ["Replaced", "Ended", "Closed", "Stopped", "Stopped and ended"] {
            let task = engine.create_task_with(&project, title, &opts).unwrap();
            engine.set_surface(task, Surface::Chat).unwrap();
            tasks.push(engine.writer_key(task).unwrap());
        }
        let engine = Mutex::new(engine);
        let cut = |key: &AgentKey| engine.lock().unwrap().chats.get(key).is_some_and(Chat::is_cut_short);
        wait_for(&engine, "the lost connections", |_| tasks.iter().all(cut));
        let mut engine = engine.into_inner().unwrap();
        let said = |engine: &Engine, key: AgentKey| {
            let text = "Error: RetriableError: [unavailable] PING timed out".to_string();
            let error = EventKind::AgentError { agent: key.agent, text };
            engine.live.log.since(key.task, 0).unwrap().iter().filter(|e| e.kind == error).count()
        };
        assert_eq!(said(&engine, tasks[0]), 0, "not while it waits");
        engine.live.pending.entry(tasks[0]).or_default().push("Then run the tests".into());
        engine.relaunch(tasks[0]).unwrap();
        assert_eq!(said(&engine, tasks[0]), 1);
        let go_on = duolo_core::t("chat.connectionLost");
        assert_eq!(engine.queued_texts(tasks[0]).unwrap(), [go_on.as_str(), "Then run the tests"]);
        assert_eq!(engine.queued_messages(tasks[0]), 1, "Duolo's own isn't shown as the user's");
        // A new session was not cut short.
        engine.spawn(tasks[0], true).unwrap();
        assert_eq!(engine.queued_texts(tasks[0]).unwrap(), ["Then run the tests"]);
        // Given up just before, and not read yet.
        for key in &tasks[3..] {
            engine.chats[key].cancel(|_| true);
            let deadline = Instant::now() + Duration::from_secs(20);
            while engine.chats[key].is_cut_short() {
                assert!(Instant::now() < deadline, "still waits to go on");
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(said(&engine, *key), 0);
        }
        engine.relaunch(tasks[3]).unwrap();
        assert_eq!(said(&engine, tasks[3]), 1);
        assert_eq!(engine.queued_texts(tasks[3]), None, "the user stopped it");
        // Closing it may fail, and the task stays.
        let closing = engine.begin_close(tasks[2].task).unwrap();
        assert_eq!(said(&engine, tasks[2]), 1);
        drop(closing);
        engine.shutdown();
        assert_eq!(said(&engine, tasks[1]), 1);
        assert_eq!(said(&engine, tasks[4]), 1);
    }

    /// Claude's AskUserQuestion in chat mode: asked as a form, answered all at once; an answer by an option (from
    /// a client that knows no forms) or one that doesn't fit is refused.
    #[test]
    fn a_form_is_answered_all_at_once() {
        let (_dir, mut engine, project) = engine_with_protocol("claude-ask.txt", "claude", "");
        let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "Pick colors", &opts).unwrap();
        engine.set_surface(task, Surface::Chat).unwrap();
        let engine = Mutex::new(engine);
        let events = wait_for(&engine, "the form", |e| e.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. })));
        let (seq, question, options, questions) = events
            .iter()
            .find_map(|e| match &e.kind {
                EventKind::Prompt { question, options, questions, .. } => {
                    Some((e.seq, question.clone(), options.clone(), questions.clone()))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(question, "Which colors do you like?");
        assert!(options.is_empty(), "no options: a client that knows no forms can't answer it");
        assert_eq!(questions.len(), 1);
        assert!(questions[0].multi);
        assert_eq!(questions[0].options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["Red", "Green", "Blue"]);

        let by_option = crate::ops::execute(&engine, Command::Answer { task, option: 0, prompt: Some(seq) });
        assert_eq!(by_option.error.as_deref(), Some("promptChanged"));
        let answer = |picked: Vec<usize>| duolo_core::FormAnswer { picked, text: String::new() };
        for answers in [vec![answer(vec![5])], vec![answer(Vec::new())], vec![answer(vec![0]), answer(vec![1])]] {
            let wrong = crate::ops::execute(&engine, Command::AnswerForm { task, prompt: seq, answers });
            assert_eq!(wrong.error.as_deref(), Some("promptChanged"), "doesn't fit");
        }
        let stale = Command::AnswerForm { task, prompt: seq + 100, answers: vec![answer(vec![0])] };
        assert_eq!(crate::ops::execute(&engine, stale).error.as_deref(), Some("promptChanged"));
        let answered = Command::AnswerForm { task, prompt: seq, answers: vec![answer(vec![0, 2])] };
        let answered = crate::ops::execute(&engine, answered);
        assert!(answered.ok, "{answered:?}");
        wait_for(&engine, "the reply", |e| message(e, Speaker::Agent, "You like Red, Blue."));
        engine.into_inner().unwrap().shutdown();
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
        let launched = engine.lock().unwrap().state().task(task).unwrap().agent(key.agent).unwrap().launched;
        assert!(launched, "saved with its session");

        // 手机发来的消息也走同一条路，带着图片；没收到的图片不发。
        let paths = engine.lock().unwrap().paths().clone();
        let image = crate::attachments::save_image(&paths, b"GIF89a\x01\x00\x01\x00").unwrap();
        let mut missing = image.clone();
        missing.id = "0000000000000000".into();
        let refused =
            crate::ops::execute(&engine, Command::SendMessage { task, text: "x".into(), images: vec![missing] });
        assert_eq!(refused.error.as_deref(), Some("imageUnavailable"));
        let images = vec![image.clone()];
        let sent = crate::ops::execute(&engine, Command::SendMessage { task, text: "again".into(), images });
        assert!(sent.ok, "{sent:?}");
        let events = wait_for(&engine, "the second turn", |e| {
            message(e, Speaker::User, "again") && message(e, Speaker::Agent, "Second turn.")
        });
        let said = events.iter().find_map(|e| match &e.kind {
            EventKind::Message { speaker: Speaker::User, text, images, .. } if text == "again" => Some(images.clone()),
            _ => None,
        });
        assert_eq!(said, Some(vec![image]), "the event keeps the images");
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

    /// Messages kept while the chat started go before one sent after it is ready, also when it is sent before
    /// Duolo next looks at the chat.
    #[test]
    fn messages_kept_while_starting_go_first() {
        let (_dir, mut engine, project) = engine("three-turns.txt");
        let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.set_surface(task, Surface::Chat).unwrap();
        let engine = Mutex::new(engine);
        wait_for(&engine, "the first turn", |e| message(e, Speaker::Agent, "One."));
        {
            let mut engine = engine.lock().unwrap();
            engine.live.pending.insert(key, vec!["kept".into()]);
            engine.submit(key, "sent").unwrap();
        }
        let events = wait_for(&engine, "both turns", |e| message(e, Speaker::Agent, "Three."));
        let said: Vec<&str> = events
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::Message { speaker: Speaker::User, text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(said, ["kept", "sent"]);
        engine.into_inner().unwrap().shutdown();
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
        assert_eq!(err.downcast_ref(), Some(&UserError::SessionUnknown), "stopped before it was found");
        engine.start_agent(key).unwrap();
        let err = engine.set_surface(task, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::SessionNotKnownYet), "found in a moment");
        assert_eq!(engine.surface_of(key), Surface::Terminal);
        mark(&mut engine, Some("20261206_8"));
        engine.set_surface(task, Surface::Chat).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Chat);
        engine.shutdown();
    }

    /// Duolo picks the session id, but this version refused the option and runs without one, and the agent has
    /// no records or session list: the id will never be known, so the switch is not held back waiting for it
    /// (chat mode takes the latest session of the folder, as for agents that never tell, the terminal too).
    #[test]
    fn a_session_that_will_never_be_known_does_not_hold_the_switch() {
        let (dir, engine, project) = engine("permission.txt");
        drop(engine);
        let plugin = dir.path().join("home/agents/named");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = \"named\"\nname = \"Named\"\ncommand = \"sh\"\n\
                        [start]\nargs = [\"-c\", \"cat\"]\nsession_id_args = [\"--session-id\", \"{session}\"]\n\
                        resume_args = [\"--continue\"]\n\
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
        assert_eq!(err.downcast_ref(), Some(&UserError::SessionUnknown), "it stopped before it was known");
        engine.refused_options.entry(kind).or_default().insert("--session-id".into());
        // Another task in the same folder: the latest session there may be its.
        let other = engine.create_task_with(&project, "y", &opts).unwrap();
        let worktree = engine.state().task(task).unwrap().worktree.clone();
        engine
            .update(|state| {
                state.task_mut(other).unwrap().worktree = worktree.clone();
                Ok(())
            })
            .unwrap();
        let err = engine.set_surface(task, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::SessionUnknown));
        engine
            .update(|state| {
                state.tasks.retain(|t| t.id != other);
                Ok(())
            })
            .unwrap();
        // A reviewer of its kind in the same task: the latest session may be the reviewer's.
        let set_reviewer = |engine: &mut Engine, on: bool| {
            engine
                .update(|state| {
                    let t = state.task_mut(task).unwrap();
                    if on {
                        let mut reviewer = t.agent(key.agent).unwrap().clone();
                        reviewer.id += 100;
                        reviewer.role = AgentRole::Reviewer;
                        t.agents.push(reviewer);
                    } else {
                        t.agents.retain(|a| a.role != AgentRole::Reviewer);
                    }
                    Ok(())
                })
                .unwrap();
        };
        set_reviewer(&mut engine, true);
        let err = engine.set_surface(task, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::SessionUnknown));
        set_reviewer(&mut engine, false);
        engine.set_surface(task, Surface::Chat).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Chat);
        engine.shutdown();
    }

    /// An agent whose terminal session is never known and whose terminal resumes only by id (Cursor CLI): chat mode
    /// would have to guess the latest session of the folder, and when that failed the terminal could not take the
    /// conversation back. A conversation begun there stays there, refused before the terminal stops.
    #[test]
    fn a_terminal_that_resumes_only_by_id_keeps_a_conversation_it_never_named() {
        let (dir, engine, project) = engine("permission.txt");
        drop(engine);
        let plugin = dir.path().join("home/agents/byid");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = \"byid\"\nname = \"By id\"\ncommand = \"sh\"\n\
                        [start]\nargs = [\"-c\", \"cat\"]\nresume_session_args = [\"--resume\", \"{session}\"]\n\
                        [chat]\nprotocol = \"acp\"\nargs = []\n";
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let opts = crate::TaskOptions { writer: Some(AgentKind("byid".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine
            .update(|state| {
                state.task_mut(task).unwrap().agent_mut(key.agent).unwrap().launched = true;
                Ok(())
            })
            .unwrap();
        let err = engine.set_surface(task, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::ChatCannotContinue));
        assert_eq!(engine.surface_of(key), Surface::Terminal);
        // Its id known (from chat mode before), the terminal can take it back: it moves.
        engine
            .update(|state| {
                state.task_mut(task).unwrap().agent_mut(key.agent).unwrap().session = Some("s-1".into());
                Ok(())
            })
            .unwrap();
        assert!(engine.check_surface(task, Surface::Chat).is_ok());
        engine.shutdown();
    }

    /// A conversation from the terminal that chat mode cannot load: the chat stops instead of starting over in a
    /// new session with the task sent again, and the session stays the task's, for the terminal to resume.
    #[cfg(unix)]
    #[test]
    fn a_conversation_chat_cannot_load_is_not_started_over() {
        let (dir, engine, project) = engine("permission.txt");
        drop(engine);
        let plugin = dir.path().join("home/agents/moving");
        std::fs::create_dir_all(&plugin).unwrap();
        let exe = std::env::current_exe().unwrap().display().to_string();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../duolo-chat/tests/fixtures/load-fails-no-resume.txt");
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
        engine.set_surface(task, Surface::Chat).unwrap();
        engine.queue_message(key, "also add a header");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !matches!(engine.chats.get_mut(&key).unwrap().status(), duolo_chat::Status::Exited { .. }) {
            assert!(std::time::Instant::now() < deadline, "the chat did not stop");
            engine.poll_events();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let session = engine.state().task(task).unwrap().agent(key.agent).unwrap().session.clone();
        assert_eq!(session.as_deref(), Some("s-1"), "no new session");
        // The task, which the terminal never took (it did not settle), and the message: kept for the terminal.
        let kept = engine.live.pending.get(&key).cloned().unwrap_or_default();
        assert_eq!(kept, ["Export orders", "also add a header"]);
        engine.shutdown();
    }

    /// A session picked up again tells no default: the one going back to is named from the list.
    #[test]
    fn a_chat_picked_up_again_goes_back_to_the_default_model() {
        let (_dir, mut engine, project) = engine_with_protocol("models-acp-effort.txt", "acp", "only = true\n");
        let kind = AgentKind("fake".into());
        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine
            .update(|state| {
                let task = state.task_mut(task).unwrap();
                task.model =
                    Some(duolo_core::TaskModel { agent: kind.clone(), id: "think".into(), effort: None, since: 0 });
                let agent = task.agent_mut(key.agent).unwrap();
                (agent.launched, agent.session) = (true, Some("s-1".into()));
                Ok(())
            })
            .unwrap();
        engine.start_agent(key).unwrap();
        let wait = |engine: &mut Engine, model: &str| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while engine.model_in_use(key).map(|(id, _)| id).as_deref() != Some(model) {
                assert!(Instant::now() < deadline, "{:?}", engine.model_in_use(key));
                engine.poll_events();
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        wait(&mut engine, "think");
        let err = engine.set_task_model(key, None, None, false).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::ModelDefaultUnknown), "it would stay on its model");
        assert_eq!(engine.chosen_model(key).as_deref(), Some("think"));

        let mut plain = duolo_core::models::ModelInfo::new("plain");
        plain.default = true;
        engine.chat_models(key, vec![plain, duolo_core::models::ModelInfo::new("think")]);
        engine.set_task_model(key, None, None, false).unwrap();
        wait(&mut engine, "plain");
        assert_eq!(engine.chosen_model(key), None);
        engine.shutdown();
    }

    /// An agent that runs only in chat and cannot pick its earlier session up (after a restart): it says so without
    /// pointing to a terminal it doesn't have, and a new conversation is the user's to start, told the task and the
    /// conversation so far instead of being sent the task as new.
    #[test]
    fn a_chat_only_agent_that_lost_its_session_starts_a_new_one_when_asked() {
        let (_dir, mut engine, project) = engine_with_protocol("load-fails-no-resume.txt", "acp", "only = true\n");
        let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        assert!(engine.chat_new_session(task).is_err(), "nothing lost yet");
        engine
            .update(|state| {
                let agent = state.task_mut(task).unwrap().agent_mut(key.agent).unwrap();
                (agent.launched, agent.session) = (true, Some("s-1".into()));
                Ok(())
            })
            .unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !engine.chat_session_lost(key) {
            assert!(Instant::now() < deadline, "the chat did not stop");
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(engine.chat_error(key), Some(duolo_core::t("chat.sessionNotPickedUpChatOnly")));
        // Switched back to it with a request that it was to hear on picking its session up.
        let note = format!("You are back on this task.{}add a header", crate::handoff::REQUEST_INTRO);
        engine
            .update(|state| {
                state.task_mut(task).unwrap().agent_mut(key.agent).unwrap().resume_note = Some(note);
                Ok(())
            })
            .unwrap();
        engine.chat_new_session(task).unwrap();
        let agent = engine.state().task(task).unwrap().agent(key.agent).unwrap();
        assert!(!agent.launched && agent.session.is_none());
        let prompt = agent.prompt.clone().unwrap_or_default();
        assert!(prompt.starts_with(crate::handoff::FRESH_INTRO) && prompt.contains("Export orders"), "{prompt}");
        assert!(prompt.ends_with(&format!("{}add a header", crate::handoff::REQUEST_INTRO)), "{prompt}");
        assert!(engine.chats.contains_key(&key) && !engine.chat_session_lost(key), "started again, on a new session");
        engine.shutdown();
    }

    /// Switched back to a chat agent whose session is picked up again, with findings to fix as its request: they ride
    /// on the handover note, so a chat that cannot pick the session up has not sent them (they can go again).
    #[test]
    fn findings_on_a_resumed_chats_note_wait_for_the_chat() {
        let (_dir, mut engine, project) = engine_with_protocol("load-fails-no-resume.txt", "acp", "only = true\n");
        let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        let note = format!("You are back on this task.{}fix charges twice", crate::handoff::REQUEST_INTRO);
        engine
            .update(|state| {
                let t = state.task_mut(task).unwrap();
                t.push_review(duolo_core::Review::new(1, true, output.into()));
                let agent = t.agent_mut(key.agent).unwrap();
                (agent.launched, agent.session, agent.resume_note) = (true, Some("s-1".into()), Some(note));
                Ok(())
            })
            .unwrap();
        engine.start_agent(key).unwrap();
        engine.track_or_mark_findings(key, task, 1, &[1], "fix charges twice", true).unwrap();
        let sent = |engine: &Engine| engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at;
        assert!(sent(&engine).is_none(), "not sent before the chat says so");
        assert!(engine.is_finding_queued(task, 1, 1));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !engine.chat_session_lost(key) {
            assert!(Instant::now() < deadline, "the chat did not stop");
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        engine.poll_events();
        assert!(sent(&engine).is_none(), "the session was not picked up: the note did not go");
        assert!(!engine.is_finding_queued(task, 1, 1), "can be handed back again");
        engine.shutdown();
    }

    /// Findings sent to a blank task whose writer was never started become its first message: they ride on it, so a
    /// chat that fails its handshake has not sent them.
    #[test]
    fn findings_that_start_a_blank_task_wait_for_its_chat() {
        let (_dir, mut engine, project) = engine_with_protocol("handshake-only.txt", "acp", "only = true\n");
        let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        engine.send_findings_message(task, 1, &[1], "fix charges twice", "fix charges twice").unwrap();
        let sent = |engine: &Engine| engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at;
        assert!(engine.chats.contains_key(&key), "started in chat");
        assert!(sent(&engine).is_none(), "not sent before the chat says so");
        assert!(engine.is_finding_queued(task, 1, 1));
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.is_finding_queued(task, 1, 1) {
            assert!(Instant::now() < deadline, "still waiting");
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(sent(&engine).is_none(), "the handshake failed: the first message did not go");
        engine.shutdown();
    }

    /// An agent whose protocol doesn't say that usage ran out says so with its hooks, which are read in chat mode as well
    /// (`[chat].hooks`): only that, the conversation comes over the protocol.
    #[test]
    fn a_hook_says_in_chat_mode_that_usage_ran_out() {
        let more = "hooks = true\n[account]\nlimit_errors = [\"rate_limit\"]\n\
                    [hooks]\nformat = \"claude\"\nargs = [\"--settings\", \"{settings}\"]\n\
                    events = { StopFailure = \"1.0.0\", SessionStart = \"1.0.0\" }\n";
        let (dir, mut engine, project) = engine_with_protocol("permission.txt", "acp", more);
        engine.set_hook_program(dir.path().join("hook"));
        let exe = std::env::current_exe().unwrap().display().to_string();
        duolo_core::process::remember(&exe, &["--version".to_string()], "1.0.0");
        engine.set_auto_switch_account(false).unwrap();
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert!(engine.chats.contains_key(&key));
        assert!(engine.launch_env[&key].iter().any(|(name, _)| name == duolo_core::hook::HOOK_DIR_ENV));
        let events = [
            r#"{"hook_event_name":"SessionStart","session_id":"not-this-one"}"#,
            r#"{"hook_event_name":"StopFailure","error":"rate_limit"}"#,
        ];
        for (n, event) in events.iter().enumerate() {
            std::fs::write(engine.hook_dir(key).join(format!("{n}.json")), event).unwrap();
        }
        engine.poll_events();
        assert!(engine.quota_wait(task).is_some());
        let session = engine.state().task(task).unwrap().agent(key.agent).unwrap().session.clone();
        assert_ne!(session.as_deref(), Some("not-this-one"));
        engine.shutdown();
    }

    /// Devin's error has no kind of its own: the words in it say that usage ran out. The same words from the model are
    /// just what it writes.
    #[test]
    fn a_refused_message_says_that_usage_ran_out_and_the_models_words_do_not() {
        let more = "limit_messages = [\"usage quota has been exhausted\"]\n";
        let (_dir, mut engine, project) = engine_with_protocol("usage-ran-out.txt", "acp", more);
        engine.set_auto_switch_account(false).unwrap();
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let engine = Mutex::new(engine);
        wait_for(&engine, "the first turn", |all| {
            message(all, Speaker::Agent, "Your weekly usage quota has been exhausted, says the test.")
        });
        assert!(engine.lock().unwrap().quota_wait(task).is_none(), "the model wrote it");
        engine.lock().unwrap().queue_message(key, "Go on");
        let left = |e: &TaskEvent| matches!(e.kind, EventKind::NoAccountLeft { .. });
        wait_for(&engine, "usage to run out", |all| all.iter().any(left));
        assert!(engine.lock().unwrap().quota_wait(task).is_some());
        engine.into_inner().unwrap().shutdown();
    }

    /// Duolo Bot whose session can't be picked up: a new conversation starts its own way (its notes, the end of
    /// this conversation in a file), not with a handoff of everything it was ever told.
    #[test]
    fn duolo_bot_that_lost_its_session_starts_a_new_conversation() {
        let (dir, mut engine, _project) = engine_with_protocol("load-fails-no-resume.txt", "acp", "only = true\n");
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let key = engine.writer_key(bot).unwrap();
        engine
            .update(|state| {
                let agent = state.task_mut(bot).unwrap().agent_mut(key.agent).unwrap();
                agent.kind = AgentKind("fake".into());
                (agent.launched, agent.session) = (true, Some("s-1".into()));
                Ok(())
            })
            .unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !engine.chat_session_lost(key) {
            assert!(Instant::now() < deadline, "the chat did not stop");
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        // Sent while it tried to pick the session up: for the new conversation.
        engine.live.pending.insert(key, vec!["kept".into()]);
        engine.chat_new_session(bot).unwrap();
        assert_eq!(engine.live.pending.get(&key).map(Vec::len), Some(1), "the message waiting is kept");
        let agent = engine.state().task(bot).unwrap().agent(key.agent).unwrap();
        assert!(agent.prompt.is_none(), "no handoff: {:?}", agent.prompt);
        let events = engine.live.log.since(bot, 0).unwrap();
        assert!(events.iter().any(|e| e.kind == EventKind::ConversationStarted));
        assert!(engine.chats.contains_key(&key), "started again");
        engine.shutdown();
    }

    /// The first chat of a task fails to make its session (signed out): it has none to resume, so after the
    /// user signs in it starts a new one with the task, instead of failing to resume one that never was.
    #[test]
    fn a_first_chat_that_fails_is_not_taken_as_started() {
        let (_dir, mut engine, project) = engine_with_protocol("handshake-only.txt", "acp", "only = true\n");
        engine.set_default_surface(Surface::Chat);
        let opts = crate::TaskOptions { writer: Some(AgentKind("fake".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert!(engine.chats.contains_key(&key));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(engine.chats.get_mut(&key).unwrap().status(), duolo_chat::Status::Exited { .. }) {
            assert!(Instant::now() < deadline, "the chat did not stop");
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        engine.poll_events();
        assert!(!engine.state().task(task).unwrap().agent(key.agent).unwrap().launched);
        // Kept here, and shown in the chat; interrupting loses nothing the user wrote. They can take it back.
        engine.queue_message(key, "also add a header");
        engine.interrupt(task).unwrap();
        let waiting = engine.waiting_messages(key);
        assert_eq!(waiting.iter().map(|w| w.message.text.as_str()).collect::<Vec<_>>(), ["also add a header"]);
        assert!(waiting[0].message.held, "it does not go by itself once the chat is ready");
        // The chat is gone: said, rather than nothing happening.
        let err = engine.send_waiting_now(key, waiting[0].message.delivery.unwrap()).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(duolo_core::UserError::AgentNotRunning)), "{err:#}");
        assert!(matches!(
            engine.withdraw_message(key, waiting[0].message.delivery.unwrap()),
            Some(duolo_chat::Withdrawal::Done(_))
        ));
        assert!(engine.waiting_messages(key).is_empty() && !engine.live.pending.contains_key(&key));
        engine.shutdown();
    }

    #[test]
    fn only_agents_with_chat_can_switch() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions { writer: Some(AgentKind("aider".into())), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let err = engine.set_surface(task, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::ChatUnsupported));
        assert!(engine.supports_chat(&AgentKind("fake".into())));
        assert!(!engine.supports_chat(&AgentKind("aider".into())));
        assert!(engine.supports_chat(&AgentKind("pi".into())));
    }

    #[test]
    fn a_refusal_for_signing_in_offers_its_ways() {
        let (_dir, mut engine, project) = engine("pi-acp-0.0.36-signed-out.txt");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "hi", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while engine.chat_logins(key).is_empty() {
            assert!(Instant::now() < deadline, "no ways to sign in: {:?}", engine.chat_error(key));
            std::thread::sleep(Duration::from_millis(50));
        }
        let command = engine.chat_login_command(task, "pi_terminal_login").unwrap();
        assert_eq!(command.program, std::env::current_exe().unwrap().display().to_string());
        assert_eq!(command.args.last().map(String::as_str), Some("--terminal-login"));
        assert!(command.env.iter().any(|(k, _)| k == duolo_chat::testing::FIXTURE_ENV), "as its chat starts");
        // Only what it offered.
        assert!(engine.chat_login_command(task, "other").is_err());
        assert!(engine.chat_sign_in(task, "other").is_err());
        // Signed in in the terminal: its chat starts again, without asking the agent to sign in.
        engine.chat_sign_in(task, "pi_terminal_login").unwrap();
        assert!(!engine.authenticate.contains_key(&key));
        engine.shutdown();
    }

    /// A turn refused for want of signing in, by an agent that can't open its session again: signing in keeps the
    /// process and its session, and the next message gets its answer there.
    #[test]
    fn signing_in_after_a_refused_turn_keeps_the_session() {
        let (_dir, mut engine, project) = engine("login-refused-turn-no-resume.txt");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "one", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while engine.chat_logins(key).is_empty() {
            assert!(Instant::now() < deadline, "not refused: {:?}", engine.chat_error(key));
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        let started = engine.chats[&key].started();
        engine.chat_sign_in(task, "device-pairing").unwrap();
        assert_eq!(engine.chats[&key].started(), started, "the same process");
        assert!(engine.chat_logins(key).is_empty() && !engine.authenticate.contains_key(&key));
        engine.queue_message(key, "two");
        let engine = Mutex::new(engine);
        wait_for(&engine, "the answer", |events| message(events, Speaker::Agent, "Hello."));
        engine.into_inner().unwrap().shutdown();
    }

    #[test]
    fn an_agent_with_only_chat_runs_in_chat_and_stays_there() {
        let (_dir, mut engine, project) = engine_with_protocol("permission.txt", "acp", "only = true\n");
        let fake = AgentKind("fake".into());
        assert!(engine.chat_only(&fake));
        let terminal =
            crate::TaskOptions { writer: Some(fake.clone()), surface: Some(Surface::Terminal), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &terminal).unwrap();
        let key = engine.writer_key(task).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Chat, "it has no terminal to run in");
        assert!(engine.runs_in_chat(key));
        let err = engine.set_surface(task, Surface::Terminal).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::ChatOnly));
        assert_eq!(engine.default_surface(), Surface::Terminal, "what it has to do is not taken as a choice");
        engine.shutdown();
    }

    /// Its terminal interface isn't installed, its program for chat mode is: it chats, and moving to the terminal names
    /// what is missing. Telling so looks for nothing under the lock once its programs were looked for.
    #[test]
    fn an_agent_whose_chat_program_alone_is_installed_runs_in_chat() {
        let exe = format!("{:?}", std::env::current_exe().unwrap().display().to_string());
        let lone = format!("command = {exe}\nalone = true\n");
        let (dir, engine, project) = engine_with_protocol("permission.txt", "acp", &lone);
        let fake = AgentKind("fake".into());
        assert!(!engine.chat_only(&fake), "both are there");
        drop(engine);
        let file = dir.path().join("home/agents/fake/agent.toml");
        let manifest = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, manifest.replacen(&exe, "\"duolo-no-such-terminal\"", 1)).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let opts =
            crate::TaskOptions { writer: Some(fake.clone()), surface: Some(Surface::Terminal), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        // Tests adding places to look in forget what was found: the best of a few tries.
        let looks = || {
            engine.agents().look_up_commands();
            let before = crate::held::slow_calls();
            assert!(engine.chat_only(&fake) && engine.runs_in_chat(key));
            crate::held::slow_calls() - before
        };
        assert_eq!((0..20).map(|_| looks()).min(), Some(0));
        let err = engine.set_surface(task, Surface::Terminal).unwrap_err();
        let missing = UserError::CommandNotFound { program: "duolo-no-such-terminal".into() };
        assert_eq!(err.downcast_ref(), Some(&missing));
        engine.start_agent(key).unwrap();
        assert!(engine.chats.contains_key(&key), "started in chat");
        engine.shutdown();
    }

    /// Its terminal interface goes while it runs (npm puts a new version in its place): the task stays in the terminal
    /// it runs in, and only what starts next runs in chat.
    #[cfg(unix)]
    #[test]
    fn a_running_terminal_stays_one_when_its_program_goes() {
        let exe = format!("{:?}", std::env::current_exe().unwrap().display().to_string());
        let lone = format!("command = {exe}\nalone = true\n");
        let (dir, engine, project) = engine_with_protocol("permission.txt", "acp", &lone);
        drop(engine);
        let tui = dir.path().join("fake-tui");
        crate::engine::tests::write_script(&tui, "#!/bin/sh\nexec sleep 60\n");
        let file = dir.path().join("home/agents/fake/agent.toml");
        let manifest = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, manifest.replacen(&exe, &format!("{:?}", tui.display().to_string()), 1)).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let fake = AgentKind("fake".into());
        let opts =
            crate::TaskOptions { writer: Some(fake.clone()), surface: Some(Surface::Terminal), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Terminal);
        std::fs::remove_file(&tui).unwrap();
        engine.agents().look_up_commands();
        assert!(engine.chat_only(&fake), "what starts now can only chat");
        assert_eq!(engine.surface_of(key), Surface::Terminal);
        engine.stop_agent(key);
        assert_eq!(engine.surface_of(key), Surface::Chat);
        engine.shutdown();
    }

    /// Its terminal interface was gone when last looked for (npm was updating it) and is back: starting looks again.
    #[cfg(unix)]
    #[test]
    fn a_terminal_program_back_again_is_used() {
        let exe = format!("{:?}", std::env::current_exe().unwrap().display().to_string());
        let (dir, engine, project) =
            engine_with_protocol("permission.txt", "acp", &format!("command = {exe}\nalone = true\n"));
        drop(engine);
        let tui = dir.path().join("fake-tui");
        let put = || {
            // Without an answer to `--version` each question would take its whole time limit.
            let script = "#!/bin/sh\n[ \"$1\" = --version ] && exec echo 1.0.0\nexec sleep 60\n";
            crate::engine::tests::write_script(&tui, script);
        };
        let file = dir.path().join("home/agents/fake/agent.toml");
        let manifest = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, manifest.replacen(&exe, &format!("{:?}", tui.display().to_string()), 1)).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let fake = AgentKind("fake".into());
        put();
        let opts =
            crate::TaskOptions { writer: Some(fake.clone()), surface: Some(Surface::Terminal), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        std::fs::remove_file(&tui).unwrap();
        engine.agents().look_up_commands();
        assert!(engine.chat_only(&fake));
        put();
        let engine = Mutex::new(engine);
        crate::ops::start_agent(&engine, key).unwrap();
        assert_eq!(engine.lock().unwrap().surface_of(key), Surface::Terminal);
        engine.into_inner().unwrap().shutdown();
    }

    /// Reviewers run in the terminal: one that only chats here is refused, not left in the task unable to start.
    #[test]
    fn a_reviewer_needs_the_terminal_interface() {
        let exe = format!("{:?}", std::env::current_exe().unwrap().display().to_string());
        let lone = format!("command = {exe}\nalone = true\n[start]\nreview_args = [\"--read-only\"]\n");
        let (dir, engine, project) = engine_with_protocol("permission.txt", "acp", &lone);
        drop(engine);
        let file = dir.path().join("home/agents/fake/agent.toml");
        let manifest = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, manifest.replacen(&exe, "\"duolo-no-such-terminal\"", 1)).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let fake = AgentKind("fake".into());
        assert!(engine.agents().get(&fake).unwrap().is_installed(), "offered in the picker");
        let opts = crate::TaskOptions { writer: Some(fake.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let err = engine.start_reviewer_with(task, fake).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::ReviewNotConfigured));
        let reviewers =
            engine.state().task(task).unwrap().agents.iter().filter(|a| a.role == AgentRole::Reviewer).count();
        engine.shutdown();
        assert_eq!(reviewers, 0, "a reviewer that can't start was left in the task");
    }

    /// An agent added in Settings that talks ACP through the fake agent; with a terminal command too when `terminal`.
    fn add_fake_agent(engine: &mut Engine, name: &str, terminal: bool) -> AgentKind {
        let exe = std::env::current_exe().unwrap().display().to_string();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../duolo-chat/tests/fixtures/permission.txt");
        let agent = duolo_agent::custom::NewAgent {
            name: name.into(),
            terminal: terminal.then(|| vec!["sh".into()]),
            acp: Some(
                [&exe, "chat::tests::fake_agent", "--exact", "--nocapture", "--test-threads=1"]
                    .map(String::from)
                    .into(),
            ),
            acp_env: [(duolo_chat::testing::FIXTURE_ENV.into(), fixture.display().to_string())].into(),
            ..Default::default()
        };
        engine.add_new_agent(&agent, None).unwrap()
    }

    #[test]
    fn a_chat_goes_on_in_chat_when_its_agent_is_removed() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let kind = add_fake_agent(&mut engine, "Mine", false);
        let opts = crate::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        engine.remove_agent(&kind).unwrap();
        assert!(engine.agents().get(&kind).is_err());
        assert_eq!(engine.surface_of(key), Surface::Chat, "its chat still runs");
        engine.shutdown();
    }

    /// An agent added in Settings with both a terminal and chat mode: a conversation begun in its terminal stays
    /// there (its sessions are unknown to Duolo), refused before the terminal stops, not after.
    #[test]
    fn a_terminal_conversation_of_an_added_agent_stays_in_the_terminal() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let kind = add_fake_agent(&mut engine, "Both", true);
        let opts = crate::TaskOptions { writer: Some(kind), surface: Some(Surface::Terminal), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine
            .update(|state| {
                state.task_mut(task).unwrap().agent_mut(key.agent).unwrap().launched = true;
                Ok(())
            })
            .unwrap();
        let err = engine.set_surface(task, Surface::Chat).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::ChatCannotContinue));
        assert_eq!(engine.surface_of(key), Surface::Terminal);
        engine.shutdown();
    }

    #[test]
    fn a_chat_stays_when_its_terminal_cannot_take_the_conversation_up() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let kind = add_fake_agent(&mut engine, "Both", true);
        let opts = crate::TaskOptions { writer: Some(kind), surface: Some(Surface::Chat), ..Default::default() };
        let task = engine.create_task_with(&project, "x", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !engine.state().task(task).unwrap().agent(key.agent).unwrap().launched {
            assert!(Instant::now() < deadline, "no session: {:?}", engine.chat_error(key));
            engine.poll_chats();
            std::thread::sleep(Duration::from_millis(20));
        }
        let err = engine.set_surface(task, Surface::Terminal).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::TerminalCannotContinue));
        assert_eq!(engine.surface_of(key), Surface::Chat);
        engine.shutdown();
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
        // Terminal-only agents still start in the terminal.
        let terminal = crate::TaskOptions { writer: Some(AgentKind("aider".into())), ..Default::default() };
        let third = engine.create_task_with(&project, "z", &terminal).unwrap();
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
            EventKind::Message {
                transform: None,
                images: Vec::new(),
                speaker: Speaker::User,
                agent: key.agent,
                text: "hi".into(),
            },
        );
        let history = vec![
            Entry::User("hi".into()),
            Entry::Agent("hello".into()),
            Entry::Tool { tool: "Read".into(), target: "a.ts".into(), detail: None },
        ];
        engine.record_history(key, history.clone());
        engine.record_history(key, history);
        let events = engine.events_since(task, 0).unwrap();
        let messages =
            events.iter().filter(|e| matches!(e.kind, EventKind::Message { .. } | EventKind::Tool { .. })).count();
        assert_eq!(messages, 3, "终端里记过的、上次接回时补过的都不再记");
        // What Duolo told the bot, replayed as the user's words, stays a notice.
        engine.record(task, EventKind::Notice { agent: key.agent, text: "#94 stopped".into() });
        let before = engine.events_since(task, 0).unwrap().len();
        engine.record_history(key, vec![Entry::User("#94 stopped".into())]);
        assert_eq!(engine.events_since(task, 0).unwrap().len(), before);
    }

    #[test]
    fn switching_a_busy_chat_hands_over_its_queued_messages() {
        let dir = tempfile::tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../duolo-chat/tests/fixtures");
        for (id, fixture) in [("fake", "permission.txt"), ("fake2", "three-turns.txt")] {
            let plugin = dir.path().join("home/agents").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            let manifest = format!(
                "schema = 1\nid = {id:?}\nname = {id:?}\ncommand = {:?}\n\
                 [start]\ninstructions_file = \"AGENTS.md\"\n\
                 [chat]\nprotocol = \"acp\"\nargs = [\"chat::tests::fake_agent\", \"--exact\", \"--nocapture\", \"--test-threads=1\"]\n\
                 env = {{ {} = {:?} }}\n",
                exe.display().to_string(),
                duolo_chat::testing::FIXTURE_ENV,
                fixtures.join(fixture).display().to_string(),
            );
            std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        }
        crate::engine::tests::own_permissions(&dir.path().join("home"));
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let bot = engine.open_bot_in(dir.path()).unwrap();
        engine.set_bot_agent(AgentKind("fake".into())).unwrap();
        let old = engine.writer_key(bot).unwrap();
        engine.start_agent(old).unwrap();
        engine.submit(old, "Run the tests").unwrap();

        let engine = Mutex::new(engine);
        wait_for(&engine, "the old chat to be busy on its turn", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. }))
        });

        let next = {
            let mut e = engine.lock().unwrap();
            e.submit(old, "And the import").unwrap();
            assert!(!e.live.pending.contains_key(&old), "queued inside Chat, not live.pending");
            e.set_bot_agent(AgentKind("fake2".into())).unwrap();
            e.writer_key(bot).unwrap()
        };
        assert_ne!(next, old);

        let events = wait_for(&engine, "the new chat to answer the handed-over message", |events| {
            events.iter().any(|e| {
                matches!(&e.kind, EventKind::Message { speaker: Speaker::Agent, agent, text, .. }
                    if *agent == next.agent && text == "One.")
            })
        });
        let sent = events
            .iter()
            .filter(|e| {
                matches!(&e.kind, EventKind::Message { speaker: Speaker::User, agent, text, .. }
                    if *agent == next.agent && text == "And the import")
            })
            .count();
        assert_eq!(sent, 1, "the queued message reaches the new chat exactly once: {events:#?}");
        engine.lock().unwrap().shutdown();
    }

    #[test]
    fn switching_a_busy_chat_to_a_paste_terminal_sends_the_handoff_first() {
        let (dir, engine, project) = engine("permission.txt");
        let exe = std::env::current_exe().unwrap();
        let paste_plugin = dir.path().join("home/agents/paste");
        std::fs::create_dir_all(&paste_plugin).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"paste\"\nname = \"Paste\"\ncommand = {:?}\n\
             [start]\nprompt = \"paste\"\n\
             args = [\"chat::tests::idle_terminal_fixture\", \"--exact\", \"--ignored\", \"--nocapture\"]\n",
            exe.display().to_string(),
        );
        std::fs::write(paste_plugin.join("agent.toml"), manifest).unwrap();
        // Reload registry so the new plugin is visible.
        drop(engine);
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));

        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let old = engine.writer_key(task).unwrap();
        engine.start_agent(old).unwrap();

        let engine = Mutex::new(engine);
        wait_for(&engine, "the old chat to be busy on its turn", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. }))
        });

        let mut engine = engine.into_inner().unwrap();
        engine.submit(old, "And the import").unwrap();
        assert!(!engine.live.pending.contains_key(&old), "queued inside Chat, not live.pending");
        let next = engine.switch_writer(task, AgentKind("paste".into())).unwrap();
        let queued = engine.queued_texts(next).expect("handoff and follow-up queued");
        assert_eq!(queued.len(), 2, "{queued:#?}");
        assert!(queued[0].contains("Run the tests"), "handoff goes first: {queued:#?}");
        assert_eq!(queued[1], "And the import", "queued follow-up goes after the handoff: {queued:#?}");
        engine.shutdown();
    }

    /// Findings handed to a chat fixer ride on its first message from the start: one whose handshake fails never
    /// sent it, so they are not marked sent and can be handed back again.
    #[test]
    fn findings_handed_to_a_chat_fixer_that_never_opens_are_not_sent() {
        let (dir, engine, project) = engine("permission.txt");
        let exe = std::env::current_exe().unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../duolo-chat/tests/fixtures/handshake-only.txt");
        let plugin = dir.path().join("home/agents/fake2");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"fake2\"\nname = \"Fake2\"\ncommand = {:?}\n\
             [chat]\nprotocol = \"acp\"\nargs = [\"chat::tests::fake_agent\", \"--exact\", \"--nocapture\", \"--test-threads=1\"]\n\
             env = {{ {} = {:?} }}\n",
            exe.display().to_string(),
            duolo_chat::testing::FIXTURE_ENV,
            fixture.display().to_string(),
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        drop(engine);
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        let engine = Mutex::new(engine);
        crate::ops::send_findings(&engine, None, task, 1, None, Some(&AgentKind("fake2".into()))).unwrap();
        let sent = |engine: &Engine| engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at;
        {
            let engine = engine.lock().unwrap();
            let fixer = engine.writer_key(task).unwrap();
            assert!(engine.chats.contains_key(&fixer), "the fixer runs in chat");
            assert!(sent(&engine).is_none(), "not sent before the chat sends its first message");
            assert!(engine.is_finding_queued(task, 1, 1));
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let mut e = engine.lock().unwrap();
            e.poll_events();
            let fixer = e.writer_key(task).unwrap();
            if e.chats.get_mut(&fixer).is_some_and(|c| matches!(c.status(), duolo_chat::Status::Exited { .. })) {
                break;
            }
            drop(e);
            assert!(Instant::now() < deadline, "the fixer's chat to fail its handshake");
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut engine = engine.into_inner().unwrap();
        engine.poll_events();
        assert!(sent(&engine).is_none(), "its first message never went");
        assert!(!engine.is_finding_queued(task, 1, 1), "an exited chat sends nothing more: not left waiting");
        assert!(engine.findings_to_send(task, 1, None).is_ok(), "can be handed back again");
        engine.shutdown();
    }

    /// A chat fixer replaced while still opening (relaunched, restarted): its findings stay with the first message,
    /// which the new process sends under the same number.
    #[test]
    fn findings_on_a_chat_fixers_first_message_survive_its_replacement() {
        let (dir, engine, project) = engine("permission.txt");
        let exe = std::env::current_exe().unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../duolo-chat/tests/fixtures/handshake-only.txt");
        let plugin = dir.path().join("home/agents/fake2");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"fake2\"\nname = \"Fake2\"\ncommand = {:?}\n\
             [chat]\nprotocol = \"acp\"\nargs = [\"chat::tests::fake_agent\", \"--exact\", \"--nocapture\", \"--test-threads=1\"]\n\
             env = {{ {} = {:?} }}\n",
            exe.display().to_string(),
            duolo_chat::testing::FIXTURE_ENV,
            fixture.display().to_string(),
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        drop(engine);
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        let engine = Mutex::new(engine);
        crate::ops::send_findings(&engine, None, task, 1, None, Some(&AgentKind("fake2".into()))).unwrap();
        let mut engine = engine.into_inner().unwrap();
        let fixer = engine.writer_key(task).unwrap();
        let first = engine.live.start_prompt.get(&fixer).copied();
        assert!(first.is_some());
        engine.spawn(fixer, false).unwrap();
        assert!(engine.is_finding_queued(task, 1, 1), "still riding on the first message");
        assert_eq!(engine.live.start_prompt.get(&fixer).copied(), first, "sent again under the same number");
        let riding = &engine.live.pending_findings[&fixer];
        assert!(riding
            .iter()
            .all(|pf| Some(pf.delivery) == first && pf.state == crate::live::FindingsDelivery::InChat));
        engine.shutdown();
    }

    /// Stopping a chat: what it said it sent (read before it goes) counts as sent; a findings message it never said
    /// it sent (taken to run, then failing before it went) did not go, and can be handed back again.
    #[test]
    fn stopping_a_chat_sends_only_what_it_said_it_sent() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        engine.start_agent(key).unwrap();
        let delivery = engine.new_delivery();
        let running = crate::live::PendingFindings {
            round: 1,
            items: vec![1],
            delivery,
            state: crate::live::FindingsDelivery::InChat,
        };
        engine.live.pending_findings.insert(key, vec![running]);
        engine.stop_agent(key);
        assert!(!engine.is_finding_queued(task, 1, 1));
        let sent = engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at;
        assert!(sent.is_none(), "never said to be sent");
        engine.shutdown();
    }

    /// What waits when Duolo quits waits at the next start, held: nothing goes before the user says so.
    #[test]
    fn waiting_messages_survive_a_restart() {
        let restarted = |dir: &tempfile::TempDir| Mutex::new(Engine::open(Paths::at(dir.path().join("home"))).unwrap());
        let (dir, engine, task, key) = at_work_with_a_message_waiting();
        crate::ops::send_message(&engine, task, "Then add the index").unwrap();
        {
            let mut engine = engine.lock().unwrap();
            engine.keep_waiting_messages();
            engine.poll_events();
            engine.shutdown();
            // Ending the agents must not empty the file.
            engine.poll_events();
        }
        drop(engine);

        let engine = restarted(&dir);
        assert!(words(&engine, key).is_empty(), "a process that doesn't run the agents leaves them alone");
        engine.lock().unwrap().keep_waiting_messages();
        let held = [("Drop the table".to_string(), true), ("Then add the index".to_string(), true)];
        assert_eq!(words(&engine, key), held);
        // Taken back by the user: gone from the file too.
        {
            let mut engine = engine.lock().unwrap();
            let id = engine.waiting_messages(key)[0].message.delivery.unwrap();
            engine.withdraw_message(key, id).unwrap();
            engine.poll_events();
            engine.shutdown();
        }
        drop(engine);
        let engine = restarted(&dir);
        engine.lock().unwrap().keep_waiting_messages();
        assert_eq!(words(&engine, key), held[1..]);
    }

    /// The user puts what waits in another order, before the chat is there and in it.
    #[test]
    fn waiting_messages_can_change_places() {
        let (_dir, engine, task, key) = stopped_with_a_message_held();
        let mut engine = engine.into_inner().unwrap();
        for text in ["Second", "Third"] {
            let delivery = Some(engine.new_delivery());
            let message = duolo_chat::Outgoing { delivery, held: true, ..text.into() };
            engine.chats.get(&key).unwrap().send(message);
        }
        let texts = |engine: &Engine| -> Vec<(String, u64)> {
            let waiting = engine.waiting_messages(key).into_iter();
            waiting.map(|w| (w.message.text, w.message.delivery.unwrap())).collect()
        };
        let [first, second, third] = &texts(&engine)[..] else { panic!("three wait") };
        assert!(engine.move_waiting(key, third.1, Some(first.1)));
        let order: Vec<String> = texts(&engine).into_iter().map(|t| t.0).collect();
        assert_eq!(order, ["Third", "Drop the table", "Second"]);
        assert!(engine.move_waiting(key, third.1, None));
        assert_eq!(texts(&engine), [first.clone(), second.clone(), third.clone()]);
        assert!(!engine.move_waiting(key, 9_999, None) && !engine.move_waiting(key, first.1, Some(9_999)));
        assert_eq!(task, key.task);
        engine.shutdown();
    }

    /// Back to before a message: the agent, the conversation and, when asked, the files.
    #[test]
    fn a_chat_goes_back_to_before_a_message() {
        let (_dir, mut engine, project) = engine_with_protocol("claude-rewind.txt", "claude", "");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Add a page", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let page = engine.state().task(task).unwrap().worktree.join("page.txt");
        let engine = Mutex::new(engine);
        let said = |text: &'static str| move |events: &[TaskEvent]| message(events, Speaker::Agent, text);
        let settled = || {
            let until = Instant::now() + Duration::from_secs(10);
            while engine.lock().unwrap().agent_status(key) != crate::AgentStatus::Idle && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_for(&engine, "the first turn", said("Added."));
        settled();
        std::fs::write(&page, "plain").unwrap();
        crate::ops::send_message(&engine, task, "Make it blue").unwrap();
        wait_for(&engine, "the second turn", said("It is blue."));
        settled();
        // The first message can't be gone back to before; the files are saved a moment after the message went.
        let until = Instant::now() + Duration::from_secs(10);
        let points = loop {
            let points = crate::ops::rewind_points(&engine, key);
            if points.iter().any(|p| p.files) || Instant::now() > until {
                break points;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let [point] = points[..] else { panic!("{points:?}") };
        assert!(point.files);
        std::fs::write(&page, "blue").unwrap();
        std::fs::write(page.with_file_name("extra.txt"), "x").unwrap();

        assert!(crate::ops::rewind_chat(&engine, key, point.seq + 100, true).is_err());
        crate::ops::rewind_chat(&engine, key, point.seq, true).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(&page).unwrap(), "plain");
        assert!(!page.with_file_name("extra.txt").exists());
        let events = engine.lock().unwrap().events_since(task, 0).unwrap();
        let saved = events.iter().find_map(|e| match &e.kind {
            EventKind::Rewound { to, saved, .. } if *to == point.seq => saved.clone(),
            _ => None,
        });
        assert!(duolo_git::has_commit(page.parent().unwrap(), &saved.expect("the files as they were are kept")));
        let left = duolo_core::without_rewound(events);
        assert!(message(&left, Speaker::Agent, "Added.") && !message(&left, Speaker::Agent, "It is blue."));
        assert!(crate::ops::rewind_points(&engine, key).is_empty(), "that message is gone");

        crate::ops::send_message(&engine, task, "Make it green").unwrap();
        wait_for(&engine, "going on from there", said("It is green."));
        engine.lock().unwrap().shutdown();
    }

    /// Codex goes back in a copy of its session: the messages before can still be gone back to. And files that can't
    /// go back don't undo that the conversation did.
    #[cfg(unix)]
    #[test]
    fn a_chat_goes_back_twice_and_says_when_the_files_did_not() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, mut engine, project) = engine_with_protocol("codex-rewind.txt", "codex", "");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "First", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let folder = engine.state().task(task).unwrap().worktree.clone();
        let engine = Mutex::new(engine);
        let until = |what: &str, done: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < end, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let points = || crate::ops::rewind_points(&engine, key);
        let kept = |n: usize| {
            until("the points and an idle agent", &|| {
                engine.lock().unwrap().agent_status(key) == crate::AgentStatus::Idle
                    && points().iter().filter(|p| p.files).count() == n
            });
        };
        wait_for(&engine, "the first turn", |events| message(events, Speaker::Agent, "One."));
        kept(0);
        crate::ops::send_message(&engine, task, "Second").unwrap();
        wait_for(&engine, "the second turn", |events| message(events, Speaker::Agent, "Two."));
        kept(1);
        std::fs::write(folder.join("page.txt"), "two").unwrap();
        crate::ops::send_message(&engine, task, "Third").unwrap();
        wait_for(&engine, "the third turn", |events| message(events, Speaker::Agent, "Three."));
        kept(2);

        let [second, third] = points()[..] else { panic!("{:?}", points()) };
        crate::ops::rewind_chat(&engine, key, third.seq, false).unwrap().unwrap();
        assert_eq!(points(), [second], "still there in the copy");

        let mode = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
        mode(0o555);
        let files = crate::ops::rewind_chat(&engine, key, second.seq, true);
        mode(0o755);
        let problem = files.unwrap().unwrap_err();
        assert!(matches!(problem.downcast_ref(), Some(UserError::RewindFilesFailed { .. })), "{problem:#}");
        assert!(folder.join("page.txt").exists());
        let left = duolo_core::without_rewound(engine.lock().unwrap().events_since(task, 0).unwrap());
        assert!(message(&left, Speaker::Agent, "One.") && !message(&left, Speaker::Agent, "Two."));
        engine.lock().unwrap().shutdown();
    }

    /// An agent that exits while review findings ride on another message: what the user wrote still waits.
    #[test]
    fn an_exited_chat_keeps_the_users_messages() {
        let (_dir, engine, _task, key) = at_work_with_a_message_waiting();
        let before = words(&engine, key);
        let mut engine = engine.into_inner().unwrap();
        let delivery = engine.new_delivery();
        let riding = crate::live::PendingFindings {
            round: 1,
            items: vec![1],
            delivery,
            state: crate::live::FindingsDelivery::InChat,
        };
        engine.live.pending_findings.insert(key, vec![riding]);
        engine.chats.get_mut(&key).unwrap().stop();
        let until = Instant::now() + Duration::from_secs(10);
        while engine.live.pending_findings.contains_key(&key) && Instant::now() < until {
            engine.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!engine.live.pending_findings.contains_key(&key), "handed back again from the review");
        let engine = Mutex::new(engine);
        assert_eq!(words(&engine, key), before);
        engine.lock().unwrap().shutdown();
    }

    /// A chat replaced while still starting: findings whose message waits in Duolo's queue keep waiting with it.
    #[test]
    fn findings_queued_for_a_starting_chat_survive_its_replacement() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let delivery = engine.new_delivery();
        let queued = crate::live::PendingFindings {
            round: 1,
            items: vec![1],
            delivery,
            state: crate::live::FindingsDelivery::Queued,
        };
        engine.live.pending_findings.insert(key, vec![queued]);
        let message = duolo_chat::Outgoing { delivery: Some(delivery), ..duolo_chat::Outgoing::from("fix") };
        engine.live.pending.entry(key).or_default().push(message);
        engine.carry_chat_queue(key);
        assert!(engine.is_finding_queued(task, 1, 1), "still riding on the queued message");
        engine.shutdown();
    }

    /// Findings handed back to a busy chat wait until `Update::Sent` before being marked sent; interrupting the chat
    /// drops the queued message and returns the findings to unsent.
    #[test]
    fn busy_chat_finding_cancelled_on_interrupt_returns_to_unsent() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        engine.start_agent(key).unwrap();

        let engine = Mutex::new(engine);
        wait_for(&engine, "the chat to be busy on its turn", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. }))
        });

        crate::ops::send_findings(&engine, None, task, 1, None, None).unwrap();
        {
            let engine = engine.lock().unwrap();
            assert!(engine.is_finding_queued(task, 1, 1), "queued inside busy chat");
            assert!(
                engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_none(),
                "not marked sent until Update::Sent"
            );
        }

        engine.lock().unwrap().interrupt(task).unwrap();
        {
            let mut engine = engine.lock().unwrap();
            assert!(!engine.is_finding_queued(task, 1, 1));
            assert!(engine.state().task(task).unwrap().review.as_ref().unwrap().findings[0].sent_at.is_none());
            assert!(engine.findings_to_send(task, 1, None).is_ok(), "can be sent again after interrupt");
            engine.shutdown();
        }
    }

    /// What the user writes while the agent works is shown as waiting, survives a stop, and goes when they say so.
    #[test]
    fn stopping_a_chat_keeps_what_the_user_wrote_meanwhile() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let engine = Mutex::new(engine);
        wait_for(&engine, "the chat to be busy on its turn", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. }))
        });
        let waiting = |held: bool| {
            let engine = engine.lock().unwrap();
            let waiting = engine.waiting_messages(key);
            assert!(waiting.iter().all(|w| w.message.held == held && w.removable), "{waiting:?}");
            waiting.into_iter().map(|w| (w.message.text, w.message.delivery.unwrap())).collect::<Vec<_>>()
        };
        for text in ["Lint instead", "Never mind"] {
            crate::ops::send_message(&engine, task, text).unwrap();
        }
        let sent = waiting(false);
        assert_eq!(sent.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["Lint instead", "Never mind"]);

        engine.lock().unwrap().interrupt(task).unwrap();
        assert_eq!(waiting(true), sent);
        assert!(crate::ops::withdraw_message(&engine, key, sent[1].1));
        assert!(!crate::ops::withdraw_message(&engine, key, sent[1].1), "gone already");
        assert_eq!(waiting(true), sent[..1]);

        // A new process takes it over held, and the terminal wouldn't type it either.
        {
            let mut engine = engine.lock().unwrap();
            engine.preserve_unsent(key);
            assert!(engine.queued_held(key) && !engine.has_pending(key));
            assert!(engine.chat_ready(key));
        }
        assert_eq!(waiting(true), sent[..1]);

        engine.lock().unwrap().send_waiting_now(key, sent[0].1).unwrap();
        wait_for(&engine, "the message", |events| {
            events.iter().any(|e| matches!(&e.kind, EventKind::Message { speaker: Speaker::User, text, .. } if text == "Lint instead"))
        });
        assert!(waiting(false).is_empty());
        engine.lock().unwrap().shutdown();
    }

    /// A chat at work on its first turn, with "Drop the table" from the user not read.
    fn at_work_with_a_message_waiting() -> (tempfile::TempDir, Mutex<Engine>, TaskId, AgentKey) {
        let (dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let engine = Mutex::new(engine);
        wait_for(&engine, "the chat to be busy on its turn", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. }))
        });
        crate::ops::send_message(&engine, task, "Drop the table").unwrap();
        (dir, engine, task, key)
    }

    /// The same, stopped by the user at this computer.
    fn stopped_with_a_message_held() -> (tempfile::TempDir, Mutex<Engine>, TaskId, AgentKey) {
        let started = at_work_with_a_message_waiting();
        started.1.lock().unwrap().interrupt(started.2).unwrap();
        started
    }

    fn words(engine: &Mutex<Engine>, key: AgentKey) -> Vec<(String, bool)> {
        let waiting = engine.lock().unwrap().waiting_messages(key);
        waiting.into_iter().map(|w| (w.message.text, w.message.held)).collect()
    }

    /// Only the user, where they see what is held, lets it go: not a phone, Duolo itself or another agent.
    #[test]
    fn only_the_user_at_this_computer_lets_held_messages_go() {
        let said = |text: &'static str| move |events: &[TaskEvent]| message(events, Speaker::User, text);
        let send = |task, text: &str| Command::SendMessage { task, text: text.into(), images: vec![] };
        let (_dir, engine, task, key) = stopped_with_a_message_held();
        assert!(crate::ops::execute_from(&engine, Some("c-1"), send(task, "Only add the index")).ok);
        wait_for(&engine, "the phone's message", said("Only add the index"));
        assert_eq!(words(&engine, key), [("Drop the table".to_string(), true)]);
        engine.lock().unwrap().shutdown();

        let (_dir, engine, task, key) = stopped_with_a_message_held();
        engine.lock().unwrap().send_message(task, "From another task").unwrap();
        wait_for(&engine, "the other task's message", said("From another task"));
        assert_eq!(words(&engine, key), [("Drop the table".to_string(), true)]);
        engine.lock().unwrap().shutdown();

        let (_dir, engine, task, key) = stopped_with_a_message_held();
        assert!(crate::ops::execute(&engine, send(task, "Go on")).ok);
        wait_for(&engine, "the held message first", said("Drop the table"));
        assert!(words(&engine, key).iter().all(|(text, held)| text == "Go on" && !held));
        engine.lock().unwrap().shutdown();
    }

    /// A phone that shows what waits keeps it when it stops the agent, takes it back or has it read now.
    #[test]
    fn a_phone_that_shows_what_waits_can_do_the_same() {
        let run = |engine: &Mutex<Engine>, command| {
            assert!(crate::ops::execute_from(engine, Some("c-1"), command).ok);
        };
        let id = |engine: &Mutex<Engine>, key| {
            let waiting = engine.lock().unwrap().waiting_messages(key);
            waiting[0].message.delivery.unwrap()
        };
        let (_dir, engine, task, key) = at_work_with_a_message_waiting();
        run(&engine, Command::Interrupt { task, keep: true });
        assert_eq!(words(&engine, key), [("Drop the table".to_string(), true)]);
        run(&engine, Command::WithdrawMessage { task, message: id(&engine, key) });
        assert!(words(&engine, key).is_empty());
        engine.lock().unwrap().shutdown();

        let (_dir, engine, task, key) = stopped_with_a_message_held();
        run(&engine, Command::SendMessageNow { task, message: id(&engine, key) });
        wait_for(&engine, "the held message", |events| message(events, Speaker::User, "Drop the table"));
        engine.lock().unwrap().shutdown();
    }

    /// A phone of an older version doesn't show what waits: its stop drops it, but not what the user held here.
    #[test]
    fn a_stop_from_a_phone_leaves_nothing_waiting_unseen() {
        let stop = |engine: &Mutex<Engine>, task| {
            assert!(crate::ops::execute_from(engine, Some("c-1"), Command::Interrupt { task, keep: false }).ok);
        };
        let (_dir, engine, task, key) = at_work_with_a_message_waiting();
        assert_eq!(words(&engine, key), [("Drop the table".to_string(), false)]);
        stop(&engine, task);
        assert!(words(&engine, key).is_empty());
        engine.lock().unwrap().shutdown();

        let (_dir, engine, task, key) = stopped_with_a_message_held();
        stop(&engine, task);
        assert_eq!(words(&engine, key), [("Drop the table".to_string(), true)]);
        engine.lock().unwrap().shutdown();
    }

    /// The user sees, and edits, what they wrote: not what a prompt hook made of it.
    #[test]
    fn a_waiting_message_shows_the_users_own_words() {
        let (_dir, engine, _task, key) = stopped_with_a_message_held();
        let long =
            duolo_core::PromptTransform { sent: "Fix the login, step by step".into(), plugins: vec!["p".into()] };
        let mut guard = engine.lock().unwrap();
        guard
            .send_transformed(key, "fix login", Some(long), |engine, sent| {
                let held = duolo_chat::Outgoing { held: true, ..sent.into() };
                engine.submit(key, held)
            })
            .unwrap();
        drop(guard);
        assert_eq!(words(&engine, key)[1], ("fix login".to_string(), true));
        engine.lock().unwrap().shutdown();
    }

    /// A chat replaced by a new process while findings wait in its queue: they go to the new one, still waiting to be
    /// delivered, not stranded on the old queue.
    #[test]
    fn findings_waiting_in_a_replaced_chat_go_to_the_new_one() {
        check_finding_handoff(|engine, key| engine.spawn(key, false).unwrap());
    }

    #[test]
    fn restarting_now_keeps_chat_findings_tracked() {
        check_finding_handoff(|engine, key| engine.restart_now(key).unwrap());
    }

    #[test]
    fn restarting_after_a_limit_keeps_chat_findings_tracked() {
        check_finding_handoff(|engine, key| {
            engine.restart_after_limit(key, "", crate::Cause::RanOut, crate::Account::default_account());
        });
    }

    fn check_finding_handoff(restart: impl FnOnce(&mut Engine, AgentKey)) {
        let (_dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "Run the tests", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        let output = "[ISSUES 1] one\n1. [P0] a.rs:1 — charges twice";
        engine
            .update(|state| {
                state.task_mut(task).unwrap().push_review(duolo_core::Review::new(1, true, output.into()));
                Ok(())
            })
            .unwrap();
        engine.start_agent(key).unwrap();
        let engine = Mutex::new(engine);
        wait_for(&engine, "the chat to be busy on its turn", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. }))
        });
        crate::ops::send_findings(&engine, None, task, 1, None, None).unwrap();
        let mut engine = engine.into_inner().unwrap();
        assert!(engine.is_finding_queued(task, 1, 1));
        restart(&mut engine, key);
        engine.poll_events();
        assert!(engine.is_finding_queued(task, 1, 1), "still waiting for the new process");
        let carried = engine.live.pending.get(&key).is_some_and(|q| q.iter().any(|m| m.text.contains("charges twice")))
            || engine.chats.get(&key).is_some_and(|c| c.take_queued().iter().any(|m| m.text.contains("charges twice")));
        assert!(carried, "the message went to the new process");
        engine.shutdown();
    }

    #[test]
    fn restarting_a_chat_preserves_messages_queued_inside_it() {
        let (_dir, mut engine, project) = engine("permission.txt");
        let opts = crate::TaskOptions {
            writer: Some(AgentKind("fake".into())),
            surface: Some(Surface::Chat),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "y", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while engine.chats.get(&key).and_then(duolo_chat::Chat::ask).is_none() {
            assert!(Instant::now() < deadline, "chat never reached ask: {:?}", engine.chat_error(key));
            engine.poll_chats();
            std::thread::sleep(Duration::from_millis(20));
        }
        // The chat is mid-turn waiting for a permission answer, so a new message stays queued inside `Chat`.
        engine.chats.get(&key).unwrap().send("keep after restart");
        engine.restart_now(key).unwrap();
        let carried: Vec<String> = engine.take_unsent(key).into_iter().map(|m| m.text).collect();
        assert!(carried.iter().any(|m| m == "keep after restart"), "missing queued message after restart: {carried:?}");
        engine.shutdown();
    }
}
