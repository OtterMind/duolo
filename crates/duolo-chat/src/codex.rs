//! Codex 的 app-server（`codex app-server`，VS Code 插件用的同一套）：JSON-RPC。会话叫 thread，编号和
//! `codex resume` 用的一样；一轮（turn）用 `turn/start` 开始、`turn/completed` 通知结束；
//! 运行命令、改文件前的授权是它发来的请求。权限（什么时候问、沙箱）开会话和每一轮开始时都带上，中途换了下一轮生效。
//! 只认用得到的字段，不认识的通知忽略。
//!
//! Its questions to the user (`item/tool/requestUserInput`, from its request_user_input tool) are asked as a
//! form; the answers go back by question id.

use std::collections::HashMap;
use std::sync::Mutex;

use duolo_core::models::{set_default, ModelInfo};
use duolo_core::{t, FormAnswer, Permission, Question, QuestionOption};
use serde_json::{json, Value};

use crate::conversation::Conversation;
use crate::detail::{self, FilePatch};
use crate::rpc::{lock, wait, Failure, Incoming, RpcError};
use crate::{
    starts_with_command, Asked, BackgroundTask, CommandInfo, Driver, Entry, Inner, Link, ModelSelection, Outgoing,
    Spec, SETUP_TIMEOUT,
};

/// The one command of its own terminal the app-server can carry out.
const COMPACT: &str = "/compact";

#[derive(Default)]
pub(crate) struct Codex {
    /// Only the driver thread accesses this state, never the reader or engine.
    models: Mutex<Models>,
    turn: Mutex<Turn>,
    /// `skills/list`.
    skills: Asked,
    last_turn: Mutex<Option<String>>,
    /// [`Spec::instructions`], for a thread forked later.
    instructions: Mutex<Option<String>>,
    /// The other threads heard of: subagents, once a call of ours says that it started them ([`Codex::spawned`]).
    subagents: Mutex<HashMap<String, Subagent>>,
}

/// A thread other than the conversation's. It may start, and even end, before the call that started it names it.
#[derive(Default)]
struct Subagent {
    /// The turn it is on, by which it is stopped.
    turn: Option<String>,
    /// A call of ours started it: it shows as running in the background.
    ours: bool,
    /// Its turn ended: whether it failed.
    ended: Option<bool>,
}

/// The running turn, as it was started.
#[derive(Default)]
struct Turn {
    /// The id its message was sent with, until Codex records that message under it (see [`Codex::steers`]).
    client_id: String,
    /// This Codex records messages under the ids they were sent with. Older ones don't.
    receipts: bool,
    permission: Permission,
}

#[derive(Default)]
struct Models {
    allow_unlisted: bool,
    offered: Vec<ModelInfo>,
    /// The thread's configured defaults: as it opened without an explicit model, or as its config says.
    defaults: ModelSelection,
    selected: ModelSelection,
    /// The folder the thread runs in, for the project's own config.
    cwd: String,
}

/// The model and level the user's config says, with that of the project in `cwd`. Empty from a Codex without
/// `config/read`, or with neither set.
fn configured(link: &Link, cwd: Option<&str>) -> ModelSelection {
    let read = cwd.map_or_else(|| json!({}), |cwd| json!({"cwd": cwd}));
    let reply = wait(&link.rpc.request("config/read", read), Some(SETUP_TIMEOUT)).unwrap_or_default();
    let text = |key: &str| reply["config"][key].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    ModelSelection { model: text("model"), effort: text("model_reasoning_effort") }
}

impl Models {
    fn find(&self, id: Option<&str>) -> Option<&ModelInfo> {
        match id.or(self.defaults.model.as_deref()) {
            Some(id) => self.offered.iter().find(|m| m.id == id),
            None => self.offered.iter().find(|m| m.default),
        }
    }

    fn supports(&self, choice: &ModelSelection) -> bool {
        self.find(choice.model.as_deref())
            .is_some_and(|m| choice.effort.as_ref().is_none_or(|effort| m.efforts.contains(effort)))
    }

    fn select(&mut self, link: &Link, mut choice: ModelSelection, opening: bool) {
        if opening && choice.model.is_none() && choice.effort.is_none() {
            return;
        }
        // The menu may have refreshed since this session opened. Recheck an unfamiliar choice.
        if !self.supports(&choice) {
            if let Ok(offered) = models_of(link) {
                if !offered.is_empty() {
                    link.models(offered.clone());
                    self.offered = offered;
                }
            }
        }
        // The server accepts even a nonexistent model. Only a complete, authoritative list rules it out.
        if let Some(id) = &choice.model {
            if !self.allow_unlisted && !self.offered.is_empty() && self.find(Some(id)).is_none() {
                // Said as running on the default model (`ModelUnavailable`), mid-session too.
                link.model_refused(id);
                choice = ModelSelection::default();
            }
        }
        if !opening {
            if !self.offered.is_empty() && !self.supports(&choice) {
                choice.effort = None;
            }
            // A level in the config is for any model that has it, as when Codex is started with another one.
            if choice.model.is_some() && choice.effort.is_none() {
                choice.effort = configured(link, Some(&self.cwd)).effort;
                if !self.supports(&choice) {
                    choice.effort = None;
                }
            }
            let info = self.find(choice.model.as_deref());
            // turn/start overrides persist across turns. Omitting either field would keep its old value.
            if choice.model.is_none() {
                choice.model = self.defaults.model.clone().or_else(|| info.map(|m| m.id.clone()));
                choice.effort = choice.effort.or_else(|| self.defaults.effort.clone());
            }
            choice.effort = choice.effort.or_else(|| info.and_then(|m| m.default_effort.clone()));
            link.inner().in_use = choice.clone();
        }
        self.selected = choice;
    }

    fn opened(&mut self, link: &Link, reply: &Value) {
        let text = |key: &str| reply[key].as_str().map(str::to_owned);
        let running = ModelSelection { model: text("model"), effort: text("reasoningEffort") };
        let defaults = if self.selected.model.is_none() {
            running.clone()
        } else {
            // It runs on the model chosen: going back to the default later needs the configured one (a Codex
            // without `config/read` falls back to the catalog's).
            configured(link, Some(&self.cwd))
        };
        self.defaults = defaults;
        link.inner().model_defaults = self.defaults.clone();
        // A configured or resumed model can differ from the catalog default.
        if !self.offered.is_empty() && !self.supports(&self.selected) {
            self.selected.effort = None;
        }
        // A level chosen goes with each turn; what the thread opened with is told without it.
        let effort = self.selected.effort.clone().or(running.effort);
        link.inner().in_use = ModelSelection { model: running.model, effort };
    }
}

impl Driver for Codex {
    fn incoming(&self, link: &Link, message: Incoming) {
        match message {
            Incoming::Notification { method, params } => {
                // A subagent's thread is not part of the conversation; what it does shows with the call that started it.
                if let (Some(thread), Some(ours)) = (params["threadId"].as_str(), link.session()) {
                    if thread != ours {
                        return self.subagent(link, thread, &method, &params);
                    }
                }
                match method.as_str() {
                    "turn/started" => link.set_turn(params["turn"]["id"].as_str().map(str::to_string)),
                    "turn/completed" => {
                        let turn = &params["turn"];
                        let result = match turn["status"].as_str() {
                            Some("failed") => Err(turn["error"]["message"].as_str().unwrap_or("failed").to_string()),
                            _ => Ok(()),
                        };
                        // 错误类型：`"usageLimitExceeded"`，或者带详情的 `{"usageLimitExceeded": {…}}`。
                        let info = &turn["error"]["codexErrorInfo"];
                        let kind = info
                            .as_str()
                            .or_else(|| info.as_object().and_then(|o| o.keys().next()).map(String::as_str));
                        if let Some(kind) = kind {
                            link.failed(kind);
                        } else if turn["status"] == "completed" {
                            link.answered();
                        }
                        link.end_turn(result);
                    }
                    "thread/tokenUsage/updated" => {
                        let usage = &params["tokenUsage"];
                        let tokens = usage["last"]["totalTokens"].as_u64().unwrap_or_default();
                        link.context(tokens, usage["modelContextWindow"].as_u64());
                    }
                    "item/started" | "item/completed" if params["item"]["type"] == "userMessage" => {
                        self.recorded(link, &params["item"]);
                    }
                    _ => {
                        link.conversation(|c| notified(c, &method, &params));
                        self.spawned(link, &params["item"]);
                    }
                }
            }
            Incoming::Request { id, method, params } if method == "item/tool/requestUserInput" => {
                let Some((ids, questions)) = user_input(&params) else {
                    return link.rpc.respond_error(id, -32602, "no questions");
                };
                let what = (questions[0].header.clone(), String::new());
                let reply = {
                    let questions = questions.clone();
                    move |answers: &[FormAnswer]| json!({"answers": user_input_answers(&ids, &questions, answers)})
                };
                // Interrupted: no answers; the turn is being stopped anyway.
                link.ask_form(id, what, questions, reply, json!({"answers": {}}));
            }
            Incoming::Request { id, method, params } => {
                let what = match method.as_str() {
                    "item/commandExecution/requestApproval" => link.conversation(|c| {
                        let item = params["itemId"].as_str().unwrap_or("approval");
                        c.tool(item, |tool| {
                            tool.kind = "execute".into();
                            tool.input = json!({"command": command_of(&params)});
                        });
                        c.describe_tool(item).unwrap_or_default()
                    }),
                    "item/fileChange/requestApproval" => link.conversation(|c| {
                        let item = params["itemId"].as_str().unwrap_or_default();
                        c.describe_tool(item).unwrap_or_else(|| ("Edit".into(), String::new()))
                    }),
                    _ => return link.rpc.respond_error(id, -32601, "method not supported"),
                };
                let options = vec![
                    (t("chat.allow"), json!({"decision": "accept"})),
                    (t("chat.allowSession"), json!({"decision": "acceptForSession"})),
                    (t("chat.deny"), json!({"decision": "decline"})),
                ];
                link.ask(id, what, options, json!({"decision": "cancel"}), Some(0));
            }
        }
    }

    fn open(&self, link: &Link, spec: &Spec) -> Result<(), Failure> {
        let init = json!({"clientInfo": {"name": "duolo", "title": "Duolo", "version": duolo_core::build()}});
        wait(&link.rpc.request("initialize", init), Some(SETUP_TIMEOUT))?;
        link.rpc.notify("initialized", Value::Null);
        let mut models = lock(&self.models);
        models.allow_unlisted = spec.allow_unlisted_model;
        models.select(link, ModelSelection { model: spec.model.clone(), effort: spec.effort.clone() }, true);
        let cwd = spec.cwd.display().to_string();
        models.cwd.clone_from(&cwd);
        let earlier = match &spec.session {
            Some(id) => Some(id.clone()),
            None if spec.resume_latest => {
                let list = json!({"cwd": cwd, "limit": 1, "sortKey": "updated_at"});
                let found = wait(&link.rpc.request("thread/list", list), Some(SETUP_TIMEOUT)).ok();
                found.and_then(|r| r["data"][0]["id"].as_str().map(str::to_string))
            }
            None => None,
        };
        lock(&self.instructions).clone_from(&spec.instructions);
        let policy = |mut params: Value| {
            if let Some(text) = &spec.instructions {
                params["developerInstructions"] = json!(text);
            }
            if let Some(model) = &models.selected.model {
                params["model"] = json!(model);
            }
            if let Some((approval, sandbox, reviewer)) = policy(link.permission()) {
                params["approvalPolicy"] = json!(approval);
                params["sandbox"] = json!(sandbox);
                params["approvalsReviewer"] = json!(reviewer);
            }
            params
        };
        if let Some(id) = earlier {
            let resume = policy(json!({"threadId": id, "cwd": cwd}));
            let resumed = wait(&link.rpc.request("thread/resume", resume), Some(SETUP_TIMEOUT)).ok();
            // Only that thread counts as picked up: an answer without its id does not say which one it took.
            if let Some(resumed) = resumed.filter(|r| r["thread"]["id"].as_str() == Some(id.as_str())) {
                models.opened(link, &resumed);
                link.history(history(&resumed["thread"]));
                let turns = resumed["thread"]["turns"].as_array();
                *lock(&self.last_turn) = turns.and_then(|t| t.last()?["id"].as_str()).map(str::to_string);
                link.set_session(&id);
                return Ok(());
            }
        }
        if spec.require_session {
            return Err(crate::not_picked_up());
        }
        let start = policy(json!({"cwd": cwd}));
        let started = wait(&link.rpc.request("thread/start", start), Some(SETUP_TIMEOUT))?;
        models.opened(link, &started);
        let id = started["thread"]["id"]
            .as_str()
            .ok_or_else(|| Failure::Rejected(RpcError { code: 0, message: "no thread id".into() }))?;
        link.set_session(id);
        link.first_prompt(spec);
        Ok(())
    }

    fn prompt(&self, link: &Link, message: &Outgoing) -> Result<(), String> {
        if message.text.trim() == COMPACT && message.images.is_empty() {
            link.sent(message);
            // It runs as a turn of its own.
            return match wait(
                &link.rpc.request("thread/compact/start", json!({"threadId": link.session()})),
                Some(SETUP_TIMEOUT),
            ) {
                Err(Failure::Rejected(err)) => Err(err.message),
                Err(_) => Ok(()),
                Ok(_) => link.wait_turn(self),
            };
        }
        let client_id = uuid::Uuid::new_v4().to_string();
        let mut start = json!({"threadId": link.session(), "input": input(message), "clientUserMessageId": client_id});
        {
            let models = lock(&self.models);
            if let Some(model) = &models.selected.model {
                start["model"] = json!(model);
            }
            if let Some(effort) = &models.selected.effort {
                start["effort"] = json!(effort);
            }
        }
        let permission = link.permission();
        *lock(&self.turn) = Turn { client_id, receipts: false, permission };
        if let Some((approval, sandbox, reviewer)) = policy(permission) {
            start["approvalPolicy"] = json!(approval);
            start["sandboxPolicy"] = json!({"type": sandbox_policy(sandbox)});
            start["approvalsReviewer"] = json!(reviewer);
        }
        link.sent(message);
        match wait(&link.rpc.request("turn/start", start), Some(SETUP_TIMEOUT)) {
            Ok(started) => {
                let turn = started["turn"]["id"].as_str().map(str::to_string);
                // Going back to before this message is keeping the turns up to the last one.
                let before = std::mem::replace(&mut *lock(&self.last_turn), turn.clone());
                if let Some(before) = before {
                    link.place(&before);
                }
                link.set_turn(turn);
            }
            Err(Failure::Rejected(err)) => return Err(err.message),
            Err(_) => return Ok(()),
        }
        link.wait_turn(self)
    }

    fn steers(&self, inner: &Inner, message: &Outgoing) -> bool {
        let turn = lock(&self.turn);
        // A permission picked meanwhile, commands and skills (`$name`) only count at the start of a turn.
        turn.receipts
            && inner.turn.is_some()
            && inner.permission == turn.permission
            && !starts_with_command(message)
            && !names_skill(&message.text)
    }

    fn steer(&self, link: &Link, message: &Outgoing, id: &str) -> bool {
        let steer = json!({
            "threadId": link.session(),
            "expectedTurnId": link.turn(),
            "input": input(message),
            "clientUserMessageId": id,
        });
        let Some(reply) = link.hand_over(id, || link.rpc.request("turn/steer", steer)) else { return true };
        // Accepted is not read: interrupting the turn drops it. Codex records it once it has ([`Codex::recorded`]);
        // one still not recorded when the turn ends goes as the next message. An answer that never comes says
        // nothing either way, so that is left to the record too.
        !matches!(wait(&reply, Some(SETUP_TIMEOUT)), Err(Failure::Rejected(_)))
    }

    fn set_model(&self, link: &Link, choice: ModelSelection) {
        lock(&self.models).select(link, choice, false);
    }

    fn list_models(&self, link: &Link, _spec: &Spec) -> Result<Vec<ModelInfo>, Failure> {
        let init = json!({"clientInfo": {"name": "duolo", "title": "Duolo", "version": duolo_core::build()}});
        wait(&link.rpc.request("initialize", init), Some(SETUP_TIMEOUT))?;
        link.rpc.notify("initialized", Value::Null);
        let mut models = models_of(link)?;
        // `isDefault` is what Codex recommends. A task starts on what the user's config says (one without
        // `config/read` doesn't tell).
        let configured = configured(link, None);
        // The level is for any model that has it.
        if let Some(effort) = &configured.effort {
            for m in models.iter_mut().filter(|m| m.efforts.contains(effort)) {
                m.default_effort = Some(effort.clone());
            }
        }
        let recommended = models.iter().find(|m| m.default).map(|m| m.id.clone());
        if let Some(model) = configured.model.or(recommended) {
            set_default(&mut models, &model, configured.effort.as_deref());
        }
        Ok(models)
    }

    fn look_up_commands(&self, link: &Link) -> bool {
        // Without folders it looks in the session's own.
        match self.skills.once(|| link.rpc.request("skills/list", json!({}))) {
            Err(()) => return true,
            Ok(Some(listed)) => link.commands(commands(&listed)),
            // An older one can't list them.
            Ok(None) if link.inner().commands.is_empty() => link.commands(commands(&Value::Null)),
            Ok(None) => {}
        }
        false
    }

    fn goes_back(&self) -> bool {
        true
    }

    fn rewind(&self, link: &Link, place: &str) -> Result<(), String> {
        // The thread stays as it is; the conversation goes on in a copy that ends there.
        let mut fork = json!({"threadId": link.session(), "lastTurnId": place, "excludeTurns": true});
        if let Some(text) = &*lock(&self.instructions) {
            fork["developerInstructions"] = json!(text);
        }
        match wait(&link.rpc.request("thread/fork", fork), Some(SETUP_TIMEOUT)) {
            Ok(forked) => {
                let id = forked["thread"]["id"].as_str().ok_or_else(String::new)?;
                *lock(&self.last_turn) = Some(place.to_string());
                link.set_session(id);
                Ok(())
            }
            Err(Failure::Rejected(err)) => Err(err.message),
            Err(_) => Err(String::new()),
        }
    }

    fn stop_background(&self, link: &Link, id: &str) {
        if let Some(turn) = lock(&self.subagents).get(id).and_then(|s| s.turn.clone()) {
            drop(link.rpc.request("turn/interrupt", json!({"threadId": id, "turnId": turn})));
        }
    }

    fn interrupt(&self, link: &Link) {
        if let (Some(thread), Some(turn)) = (link.session(), link.turn()) {
            drop(link.rpc.request("turn/interrupt", json!({"threadId": thread, "turnId": turn})));
        }
    }
}

/// Its own commands Duolo can carry out, and the skills `skills/list` tells.
fn commands(listed: &Value) -> Vec<CommandInfo> {
    let compact = CommandInfo { name: COMPACT.into(), description: t("chat.compactHint"), ..CommandInfo::default() };
    let skills = listed["data"].as_array().into_iter().flatten().flat_map(|e| e["skills"].as_array()).flatten();
    let skills = skills.filter(|s| s["enabled"] != false).filter_map(|s| {
        let said = [&s["interface"]["shortDescription"], &s["shortDescription"], &s["description"]];
        Some(CommandInfo {
            name: format!("${}", s["name"].as_str()?),
            description: said.iter().find_map(|d| d.as_str()).unwrap_or_default().to_string(),
            ..CommandInfo::default()
        })
    });
    let mut commands: Vec<CommandInfo> = std::iter::once(compact).chain(skills).collect();
    commands.dedup_by(|a, b| a.name == b.name);
    commands
}

impl Codex {
    /// `thread` is another one than the conversation's: a subagent's, when a call of ours started it.
    fn subagent(&self, link: &Link, thread: &str, method: &str, params: &Value) {
        let item = &params["item"];
        match method {
            "turn/started" => {
                let mut subagents = lock(&self.subagents);
                let subagent = subagents.entry(thread.to_string()).or_default();
                subagent.turn = params["turn"]["id"].as_str().map(str::to_string);
                if subagent.ours && subagent.turn.is_some() {
                    drop(subagents);
                    link.conversation(|c| c.background_stoppable(thread));
                }
            }
            "turn/completed" => {
                let failed = params["turn"]["status"] == "failed";
                let mut subagents = lock(&self.subagents);
                let subagent = subagents.entry(thread.to_string()).or_default();
                (subagent.turn, subagent.ended) = (None, Some(failed));
                drop(subagents);
                link.conversation(|c| c.background_ended(thread, failed, ""));
            }
            "item/started" => link.conversation(|c| match item["type"].as_str() {
                Some("commandExecution") => c.subagent(thread, "Bash", &command_of(item)),
                Some("fileChange") => {
                    c.subagent(thread, "Edit", item["changes"][0]["path"].as_str().unwrap_or_default());
                }
                Some("webSearch") => c.subagent(thread, "Search", item["query"].as_str().unwrap_or_default()),
                Some("mcpToolCall" | "dynamicToolCall") => {
                    c.subagent(thread, item["tool"].as_str().unwrap_or("Tool"), "");
                }
                _ => {}
            }),
            "item/completed" if item["type"] == "agentMessage" => {
                link.conversation(|c| c.subagent(thread, "", item["text"].as_str().unwrap_or_default()));
            }
            _ => {}
        }
    }

    /// A call that starts subagents, each in a thread of its own.
    fn spawned(&self, link: &Link, item: &Value) {
        if item["type"] != "collabAgentToolCall" || item["tool"] != "spawnAgent" {
            return;
        }
        for thread in item["receiverThreadIds"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let (stoppable, ended) = {
                let mut subagents = lock(&self.subagents);
                let subagent = subagents.entry(thread.to_string()).or_default();
                // The call names it again when it ends.
                if std::mem::replace(&mut subagent.ours, true) {
                    continue;
                }
                (subagent.turn.is_some(), subagent.ended)
            };
            let task = BackgroundTask {
                id: thread.to_string(),
                name: item["prompt"].as_str().unwrap_or_default().lines().next().unwrap_or_default().to_string(),
                started_at: crate::now_millis(),
                stoppable,
                ..BackgroundTask::default()
            };
            let call = item["id"].as_str().unwrap_or_default();
            link.conversation(|c| {
                c.background_as(call, thread, task);
                if let Some(failed) = ended {
                    c.background_ended(thread, failed, "");
                }
            });
        }
    }

    /// Codex recorded a message of the user's: it has read it.
    fn recorded(&self, link: &Link, item: &Value) {
        let Some(id) = item["clientId"].as_str() else { return };
        let mut turn = lock(&self.turn);
        if turn.client_id == id && !turn.receipts {
            turn.receipts = true;
            drop(turn);
            // Messages may be waiting to be handed over.
            link.shared.wake.notify_all();
            return;
        }
        drop(turn);
        link.taken(id, false);
    }
}

/// Whether a word of `text` names a skill (`$name`).
fn names_skill(text: &str) -> bool {
    text.split_whitespace().any(|w| w.strip_prefix('$').is_some_and(|name| name.starts_with(char::is_alphabetic)))
}

/// The models it offers (`model/list`), every page of them.
fn models_of(link: &Link) -> Result<Vec<ModelInfo>, Failure> {
    let mut models = Vec::new();
    let mut cursor = Value::Null;
    // A few pages at most: a cursor that never ends must not keep the session from opening.
    for _ in 0..10 {
        // The picker hides some valid ids. Validation also needs those on every page.
        let mut params = json!({"includeHidden": true});
        if !cursor.is_null() {
            params["cursor"] = cursor;
        }
        let page = wait(&link.rpc.request("model/list", params), Some(SETUP_TIMEOUT))?;
        // Never mistake a truncated or malformed listing for an authoritative one.
        let Some(data) = page["data"].as_array() else { return Ok(Vec::new()) };
        for m in data {
            let Some(id) = m["id"].as_str().or_else(|| m["model"].as_str()).filter(|s| !s.is_empty()) else {
                return Ok(Vec::new());
            };
            models.push(ModelInfo {
                id: id.to_string(),
                name: m["displayName"].as_str().unwrap_or_default().to_string(),
                description: m["description"].as_str().unwrap_or_default().to_string(),
                resolved: None,
                default: m["isDefault"] == true,
                hidden: m["hidden"] == true,
                efforts: crate::efforts(&m["supportedReasoningEfforts"], |entry| entry["reasoningEffort"].as_str()),
                default_effort: m["defaultReasoningEffort"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
            });
        }
        cursor = page["nextCursor"].clone();
        if cursor.is_null() {
            return Ok(models);
        }
        if !cursor.is_string() {
            break;
        }
    }
    Ok(Vec::new())
}

/// What the user says; Codex reads the images from their files.
fn input(message: &Outgoing) -> Vec<Value> {
    let images = message.images.iter().map(|a| json!({"type": "localImage", "path": a.path}));
    let text = Some(message.text.trim())
        .filter(|t| !t.is_empty())
        .map(|text| json!({"type": "text", "text": text, "text_elements": []}));
    text.into_iter().chain(images).collect()
}

/// 权限在 app-server 里怎么说：什么时候问、沙箱、谁来批准；按它自己的设置时都不带。
fn policy(permission: Permission) -> Option<(&'static str, &'static str, &'static str)> {
    match permission {
        Permission::Own => None,
        Permission::Ask => Some(("on-request", "read-only", "user")),
        Permission::Edits => Some(("on-request", "workspace-write", "user")),
        Permission::Auto => Some(("on-request", "workspace-write", "auto_review")),
        Permission::Full => Some(("never", "danger-full-access", "user")),
    }
}

/// `turn/start` 里的沙箱是另一种写法。
fn sandbox_policy(mode: &str) -> &'static str {
    match mode {
        "read-only" => "readOnly",
        "workspace-write" => "workspaceWrite",
        _ => "dangerFullAccess",
    }
}

/// 一条通知：一段话写了一点、在想、一项（话、命令、改文件…）开始或结束。
fn notified(c: &mut Conversation, method: &str, params: &Value) {
    match method {
        "item/agentMessage/delta" => {
            c.text(false, params["itemId"].as_str(), params["delta"].as_str().unwrap_or_default());
        }
        "item/reasoning/summaryPartAdded" => c.thinks("\n\n"),
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            c.thinks(params["delta"].as_str().unwrap_or_default());
        }
        "item/started" => item(c, &params["item"], false),
        "item/completed" => item(c, &params["item"], true),
        _ => {}
    }
}

/// 一项开始（`done` 为假）或结束。
fn item(c: &mut Conversation, item: &Value, done: bool) {
    let id = item["id"].as_str().unwrap_or_default();
    let status = || match item["status"].as_str() {
        Some("failed" | "declined") => "failed",
        _ => "completed",
    };
    match item["type"].as_str().unwrap_or_default() {
        "agentMessage" if done => c.said(Some(id), item["text"].as_str().unwrap_or_default()),
        "reasoning" if !done => c.think(),
        "commandExecution" => c.tool(id, |tool| {
            tool.kind = "execute".into();
            tool.input = json!({"command": command_of(item)});
            if done {
                tool.output = item["aggregatedOutput"].as_str().unwrap_or_default().to_string();
                tool.status = status().into();
            }
        }),
        "fileChange" => c.tool(id, |tool| {
            tool.kind = "edit".into();
            tool.location = item["changes"][0]["path"].as_str().map(str::to_string);
            tool.files = item["changes"].as_array().into_iter().flatten().filter_map(changed).collect();
            if done {
                tool.status = status().into();
            }
        }),
        "webSearch" => c.tool(id, |tool| {
            tool.kind = "search".into();
            tool.input = json!({"query": item["query"]});
            if done {
                tool.status = "completed".into();
            }
        }),
        "mcpToolCall" | "dynamicToolCall" => c.tool(id, |tool| {
            tool.title = item["tool"].as_str().unwrap_or("tool").to_string();
            tool.input = item["arguments"].clone();
            if done {
                let content = [&item["result"]["content"], &item["contentItems"]];
                let texts = content.iter().filter_map(|c| c.as_array()).flatten().filter_map(|c| c["text"].as_str());
                tool.output = texts.chain(item["error"]["message"].as_str()).collect::<Vec<_>>().join("\n");
                tool.status = status().into();
            }
        }),
        "collabAgentToolCall" => c.tool(id, |tool| {
            tool.title = "Agent".into();
            tool.kind = "think".into();
            tool.input = json!({"prompt": item["prompt"]});
            if done {
                tool.status = status().into();
            }
        }),
        "contextCompaction" if done => c.compacted(),
        _ => {}
    }
}

/// One file of a `fileChange`: a new or deleted one comes whole, not as a diff.
fn changed(change: &Value) -> Option<FilePatch> {
    let diff = change["diff"].as_str().unwrap_or_default();
    let patch = match change["kind"]["type"].as_str() {
        Some("add") if !diff.starts_with("@@") => detail::whole('+', diff),
        Some("delete") if !diff.starts_with("@@") => detail::whole('-', diff),
        _ => diff.to_string(),
    };
    Some(FilePatch { path: change["path"].as_str()?.to_string(), patch })
}

/// 要运行的命令：它自己拆出来的那条；拆不出来时去掉外面包的 `zsh -lc "…"`。
fn command_of(v: &Value) -> String {
    if let [action] = v["commandActions"].as_array().map(Vec::as_slice).unwrap_or_default() {
        if let Some(command) = action["command"].as_str().filter(|c| !c.is_empty()) {
            return command.to_string();
        }
    }
    let command = v["command"].as_str().unwrap_or_default();
    let inner = [" -lc ", " -c "].iter().find_map(|flag| {
        let (shell, rest) = command.split_once(flag)?;
        shell.ends_with("sh").then_some(rest)
    });
    match inner {
        Some(rest) => rest.trim().trim_matches(|c| c == '"' || c == '\'').to_string(),
        None => command.to_string(),
    }
}

/// 接回的会话里以前说过的话。工具调用不算：在终端里记下的名字和这里的不一样，没法去重。
fn history(thread: &Value) -> Vec<Entry> {
    let items = thread["turns"].as_array().into_iter().flatten().flat_map(|turn| turn["items"].as_array()).flatten();
    items
        .filter_map(|item| {
            let entry = match item["type"].as_str()? {
                "userMessage" => {
                    let parts = item["content"].as_array()?.iter().filter_map(|p| p["text"].as_str());
                    Entry::User(parts.collect::<Vec<_>>().join("\n").trim().to_string())
                }
                "agentMessage" => Entry::Agent(item["text"].as_str()?.trim().to_string()),
                _ => return None,
            };
            match &entry {
                Entry::User(s) | Entry::Agent(s) if s.is_empty() => None,
                _ => Some(entry),
            }
        })
        .collect()
}

/// request_user_input's questions and their ids. One without options is answered in the user's own words; a
/// secret one too, not shown as it is typed. None when there are none.
fn user_input(params: &Value) -> Option<(Vec<String>, Vec<Question>)> {
    let (ids, questions): (Vec<String>, Vec<Question>) = params["questions"]
        .as_array()?
        .iter()
        .filter_map(|q| {
            let options = q["options"].as_array().map(Vec::as_slice).unwrap_or_default();
            let question = Question {
                header: q["header"].as_str().unwrap_or_default().to_string(),
                question: q["question"].as_str()?.to_string(),
                options: options
                    .iter()
                    .filter_map(|o| {
                        let label = o["label"].as_str()?.to_string();
                        Some(QuestionOption {
                            label,
                            description: o["description"].as_str().unwrap_or_default().into(),
                        })
                    })
                    .collect(),
                multi: false,
                other: q["isOther"] == true,
                text_input: None,
                secret: q["isSecret"] == true,
            };
            Some((q["id"].as_str()?.to_string(), question))
        })
        .unzip();
    (!questions.is_empty()).then_some((ids, questions))
}

/// The answers as request_user_input takes them: by question id, the picked option's label and the user's words.
fn user_input_answers(ids: &[String], questions: &[Question], answers: &[FormAnswer]) -> Value {
    let by_id = ids.iter().zip(questions).zip(answers).map(|((id, q), a)| {
        let picked = a.picked.iter().filter_map(|&i| q.options.get(i)).map(|o| o.label.clone());
        let text = Some(a.text.trim().to_string()).filter(|t| !t.is_empty());
        let said: Vec<String> = picked.chain(text).collect();
        (id.clone(), json!({"answers": said}))
    });
    Value::Object(by_id.collect())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const CODEX: &str = include_str!("../tests/fixtures/codex-0.169.1.txt");

    fn messages() -> Vec<Value> {
        CODEX.lines().filter_map(|l| l.strip_prefix("<< ")).map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// As in its app-server schema (codex-cli 0.177.3, `generate-json-schema`): answers by question id.
    #[test]
    fn request_user_input_is_a_form() {
        let params = json!({"threadId": "t", "turnId": "u", "itemId": "i", "isBlocking": true, "questions": [
            {"id": "db", "header": "Database", "question": "Which database?", "isOther": true,
             "options": [{"label": "Postgres", "description": "Relational"}, {"label": "SQLite", "description": ""}]},
            {"id": "key", "header": "Key", "question": "API key?", "isSecret": true, "options": null},
        ]});
        let (ids, questions) = user_input(&params).unwrap();
        assert_eq!(ids, ["db", "key"]);
        assert!(questions[0].other && !questions[0].multi && questions[1].secret && questions[1].options.is_empty());
        let answers = [
            FormAnswer { picked: vec![1], text: String::new() },
            FormAnswer { picked: Vec::new(), text: "sk-1".into() },
        ];
        assert!(answers.iter().zip(&questions).all(|(a, q)| a.fits(q)));
        assert_eq!(
            user_input_answers(&ids, &questions, &answers),
            json!({"db": {"answers": ["SQLite"]}, "key": {"answers": ["sk-1"]}})
        );
        assert_eq!(user_input(&json!({"questions": []})), None);
    }

    /// A subagent's own notices and the call that names it come in any order: it can be stopped once its turn is
    /// known, and one that has ended isn't listed.
    #[test]
    fn subagents_may_start_before_the_call_that_names_them() {
        let (out, lines) = std::sync::mpsc::channel();
        let link = Link {
            deliver: Box::new(|_| {}),
            shared: std::sync::Arc::default(),
            rpc: crate::rpc::Rpc::new(out, crate::Protocol::Codex.framing()),
        };
        link.set_session("main");
        let codex = Codex::default();
        let notice = |method: &str, params: Value| {
            codex.incoming(&link, Incoming::Notification { method: method.into(), params })
        };
        let turn = |thread: &str, method: &str| {
            notice(
                method,
                json!({"threadId": thread, "turn": {"id": format!("{thread}-turn"), "status": "completed"}}),
            );
        };
        let spawn = |method: &str, threads: &[&str]| {
            let item = json!({"type": "collabAgentToolCall", "tool": "spawnAgent", "id": "call", "prompt": "Look",
                "receiverThreadIds": threads});
            notice(method, json!({"threadId": "main", "item": item}));
        };
        let running = || link.inner().conversation.running();

        turn("early", "turn/started");
        turn("gone", "turn/started");
        turn("gone", "turn/completed");
        spawn("item/started", &["early", "gone", "late"]);
        let shown: Vec<_> = running().into_iter().map(|t| (t.id, t.stoppable)).collect();
        assert_eq!(shown, [("early".into(), true), ("late".into(), false)]);
        codex.stop_background(&link, "early");
        assert!(lines.try_iter().any(|line| line.contains("turn/interrupt") && line.contains("early-turn")));
        turn("late", "turn/started");
        assert!(running()[1].stoppable);
        turn("late", "turn/completed");
        turn("early", "turn/completed");
        spawn("item/completed", &["early", "gone", "late"]);
        assert!(running().is_empty(), "named again, but over");
    }

    #[test]
    fn images_go_by_their_files() {
        let message = crate::with_png("Why is this red?");
        let input = input(&message);
        assert_eq!(input[0]["text"], "Why is this red?");
        assert_eq!(input[1], json!({"type": "localImage", "path": message.images[0].path}));
    }

    #[test]
    fn real_session_becomes_a_conversation() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        let mut drafts = Vec::new();
        for message in messages().iter().take_while(|m| m["method"] != "turn/completed") {
            if let Some(method) = message["method"].as_str() {
                notified(&mut c, method, &message["params"]);
            }
            drafts.push(c.draft());
        }
        c.finish_turn();
        let mut entries = c.take();
        let details: Vec<_> = entries
            .iter_mut()
            .filter_map(|e| match e {
                Entry::Tool { detail, .. } => detail.take(),
                _ => None,
            })
            .collect();
        assert!(details[1].output.contains("README.md"), "{details:?}");
        assert!(matches!(&entries[0], Entry::Agent(text) if text.contains("hello.txt")), "{entries:#?}");
        assert_eq!(
            entries[1..3],
            [
                Entry::Tool { tool: "Bash".into(), target: "printf %s hi > hello.txt".into(), detail: None },
                Entry::Tool { tool: "Bash".into(), target: "ls".into(), detail: None },
            ]
        );
        assert!(matches!(&entries[3..], [Entry::Agent(text)] if text.contains("README.md")), "{entries:#?}");
        assert!(drafts.iter().any(|d| d.tool.as_ref().is_some_and(|(t, _)| t == "Bash")), "在跑命令");
    }

    #[test]
    fn resumed_thread_brings_its_history() {
        let resumed = messages().into_iter().find(|m| m["result"]["thread"]["turns"][0].is_object()).unwrap();
        let history = history(&resumed["result"]["thread"]);
        assert!(matches!(&history[0], Entry::User(text) if text.starts_with("Create a file hello.txt")), "{history:?}");
        assert!(matches!(history.last(), Some(Entry::Agent(text)) if text.contains("README.md")), "{history:?}");
    }

    #[test]
    fn commands_lose_their_shell_wrapper() {
        assert_eq!(command_of(&json!({"command": "/bin/zsh -lc \"cargo test\""})), "cargo test");
        assert_eq!(command_of(&json!({"command": "ls -la"})), "ls -la");
        let parsed = json!({"command": "/bin/zsh -lc ls", "commandActions": [{"type": "listFiles", "command": "ls"}]});
        assert_eq!(command_of(&parsed), "ls");
    }
}
