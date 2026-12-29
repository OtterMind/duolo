//! Claude Code 的 stream-json（Agent SDK 用的同一套）：启动参数是
//! `-p --input-format stream-json --output-format stream-json --verbose --include-partial-messages
//! --permission-prompt-tool stdio`。你说的话是一条 `user` 消息，一轮以 `result` 结束；
//! 请求授权是 `can_use_tool` 这个 control 请求。接回会话靠启动参数（`--resume`），以前的对话不重放：
//! 在终端里时已经从会话记录里记下了。权限用 `set_permission_mode` 这个 control 请求设（开始时和中途换的时候）。
//! 只认用得到的字段，不认识的消息忽略。
//!
//! Its questions to the user (AskUserQuestion) come as `can_use_tool` too, also when nothing needs leave (it
//! marks them `requires_user_interaction`): they are asked as a form, and the answers go back in the tool's
//! input (`updatedInput.answers`, by question), which is how the Agent SDK answers them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use duolo_core::models::{set_default, ModelInfo};
use duolo_core::{t, FormAnswer, Permission, Question, QuestionOption};
use serde_json::{json, Value};

use crate::conversation::Conversation;
use crate::detail::FilePatch;
use crate::rpc::{lock, wait, Failure, Incoming};
use crate::{
    starts_with_command, Asked, BackgroundTask, CommandInfo, Driver, Inner, Link, ModelSelection, Outgoing, Spec,
    SETUP_TIMEOUT,
};

/// Answered at once, by a refusal from versions that don't know it: one that says nothing doesn't hold the chat up.
const SETTINGS_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct Claude {
    /// 用户打断了这一轮：结束时报的错不算错。
    interrupted: AtomicBool,
    /// This Claude Code says what becomes of each message (`command_lifecycle`, by the `uuid` it was sent with):
    /// queued, started, completed or cancelled. Older ones don't, so nothing is handed to them mid-turn.
    receipts: AtomicBool,
    /// The message the user's turn is about, and whether it has read it.
    asked: Mutex<(String, bool)>,
    /// The model of the last reply: its context window is told with the turn's result.
    model: Mutex<String>,
    /// What it runs on, asked again as each turn ends: `/model` and `/effort` change it within the session.
    settings: Asked,
}

impl Driver for Claude {
    fn incoming(&self, link: &Link, message: Incoming) {
        match message {
            Incoming::Notification { method, params } => {
                // A child task cannot change the parent's session.
                if let Some(parent) = params["parent_tool_use_id"].as_str() {
                    return link.conversation(|c| subagent(c, parent, &method, &params));
                }
                // A turn of its own begins with an `init` as well, seconds before it says anything.
                if matches!(method.as_str(), "assistant" | "stream_event")
                    || (method == "system" && params["subtype"] == "init")
                {
                    link.goes_on();
                }
                if method == "assistant" {
                    self.count(link, &params["message"]);
                }
                // What is left after summing up; without it, the count stays until the next reply.
                if let Some(tokens) = params["compact_metadata"]["post_tokens"].as_u64() {
                    link.context(tokens, None);
                }
                // Permission changes emit system/status with an id even before the first
                // message. Claude has no conversation to resume until a turn starts.
                let in_turn = match method.as_str() {
                    "system" => params["subtype"] == "init",
                    "user" | "assistant" | "stream_event" => true,
                    "result" => params["is_error"] == false,
                    _ => false,
                };
                if let Some(id) = params["session_id"].as_str().filter(|_| in_turn) {
                    link.set_session(id);
                }
                // 出错的回复带着错误类型（`rate_limit`、`authentication_failed`……）。
                if let Some(error) = params["error"].as_str().filter(|_| method == "assistant") {
                    link.failed(error);
                }
                match method.as_str() {
                    // A message it has not read when the turn ends starts the next turn by itself.
                    "result" => self.ended(link, &params),
                    "system" => link.conversation(|c| background(c, &params)),
                    "command_lifecycle" => self.receipt(link, &params),
                    _ => link.conversation(|c| said(c, &method, &params)),
                }
            }
            Incoming::Request { id, method, params } if method == "can_use_tool" => {
                let what = link.conversation(|c| permission(c, &params));
                let input = params["input"].clone();
                let deny =
                    json!({"behavior": "deny", "message": "The user doesn't want to proceed with this tool use."});
                let mut cancel = deny.clone();
                cancel["interrupt"] = json!(true);
                if let Some(questions) = (params["tool_name"] == "AskUserQuestion").then(|| questions(&input)).flatten()
                {
                    let reply = {
                        let questions = questions.clone();
                        move |answers: &[FormAnswer]| {
                            let mut input = input.clone();
                            input["answers"] = form_answers(&questions, answers);
                            json!({"behavior": "allow", "updatedInput": input})
                        }
                    };
                    return link.ask_form(id, what, questions, reply, cancel);
                }
                let allow = json!({"behavior": "allow", "updatedInput": input});
                let mut options = vec![(t("chat.allow"), allow.clone())];
                if params["permission_suggestions"].as_array().is_some_and(|s| !s.is_empty()) {
                    let mut always = allow;
                    always["updatedPermissions"] = params["permission_suggestions"].clone();
                    options.push((t("chat.allowAlways"), always));
                }
                let deny =
                    json!({"behavior": "deny", "message": "The user doesn't want to proceed with this tool use."});
                options.push((t("chat.deny"), deny));
                link.ask(id, what, options, cancel, Some(0));
            }
            Incoming::Request { id, .. } => link.rpc.respond_error(id, 0, "not supported"),
        }
    }

    fn look_up_in_use(&self, link: &Link) {
        if let Ok(Some(settings)) = self.settings.answer() {
            let in_use = applied_in(&settings);
            if in_use.model.is_some() {
                link.inner().in_use = in_use;
            }
        }
    }

    fn open(&self, link: &Link, spec: &Spec) -> Result<(), Failure> {
        // The earlier session is picked up by the start arguments: without them this process never got it.
        let continues = match &spec.session {
            // Only arguments that carry the id pick that session up (`--continue` would take the latest).
            Some(_) => spec.resume_session_args.iter().any(|a| a.contains("{session}")),
            // As started this time: without `resume_latest` the latest one was not asked for.
            None => spec.resume_latest && !spec.resume_args.is_empty(),
        };
        if spec.require_session && !continues {
            return Err(crate::not_picked_up());
        }
        let init = wait(&link.rpc.request("initialize", json!({})), Some(SETUP_TIMEOUT))?;
        // Before a model is chosen below: what it runs on without one.
        let mut in_use = applied(link);
        // A level given for this task (a start argument) is not its default.
        let effort = in_use.effort.clone().filter(|_| spec.effort.is_none());
        let offered = models(&init["models"], &ModelSelection { model: in_use.model.clone(), effort: effort.clone() });
        link.inner().model_defaults =
            ModelSelection { model: offered.iter().find(|m| m.default).map(|m| m.id.clone()), effort };
        link.models(offered);
        link.commands(commands(&init["commands"]));
        if let Some(model) = &spec.model {
            // It refuses one it doesn't know, staying on the one it was on.
            let set = link.rpc.request("set_model", json!({"model": model}));
            if let Err(Failure::Rejected(_)) = wait(&set, Some(SETUP_TIMEOUT)) {
                link.model_refused(model);
            }
            in_use = applied(link);
        }
        link.inner().in_use = in_use;
        // The permission as it is now: the user may have changed it while it started (then that change was sent
        // too, and this one must not undo it). Sent again if it changes in between.
        loop {
            let permission = link.permission();
            self.set_permission(link, permission);
            if link.permission() == permission {
                break;
            }
        }
        match &spec.session {
            // 接回的会话：启动参数里已经带上了。
            Some(id) => link.set_session(id),
            // 接着最近的一次：编号等它说了才知道。
            None if spec.resume_latest => {}
            None => link.first_prompt(spec),
        }
        Ok(())
    }

    fn prompt(&self, link: &Link, message: &Outgoing) -> Result<(), String> {
        self.interrupted.store(false, Ordering::Relaxed);
        let content = content(message)?;
        let id = uuid::Uuid::new_v4().to_string();
        *lock(&self.asked) = (id.clone(), false);
        let session = link.session();
        if self.receipts.load(Ordering::Relaxed)
            && link.sent_behind_own_turn(&id, message, || say(link, content.clone(), &id, session))
        {
            return link.wait_turn(self);
        }
        link.sent(message);
        // It can't go back to before a session's first message.
        if link.session().is_some() {
            link.place(&id);
        }
        say(link, content, &id, link.session());
        link.wait_turn(self)
    }

    fn steers(&self, _inner: &Inner, message: &Outgoing) -> bool {
        self.receipts.load(Ordering::Relaxed) && !starts_with_command(message)
    }

    fn steer(&self, link: &Link, message: &Outgoing, id: &str) -> bool {
        // Made up first: reading big images takes a while.
        let Ok(content) = content(message) else { return false };
        let session = link.session();
        link.hand_over(id, || say(link, content, id, session));
        true
    }

    fn recalls(&self) -> bool {
        true
    }

    fn recall(&self, link: &Link, id: &str) {
        // Answered by the message's `cancelled` receipt, or its `started` one when it was too late.
        drop(link.rpc.request("cancel_async_message", json!({"message_uuid": id})));
    }

    fn list_models(&self, link: &Link, _spec: &Spec) -> Result<Vec<ModelInfo>, Failure> {
        let init = wait(&link.rpc.request("initialize", json!({})), Some(SETUP_TIMEOUT))?;
        Ok(models(&init["models"], &applied(link)))
    }

    fn interrupt(&self, link: &Link) {
        self.interrupted.store(true, Ordering::Relaxed);
        // 不等回复：这一轮结束时会有 `result`。
        drop(link.rpc.request("interrupt", json!({})));
    }

    fn goes_back(&self) -> bool {
        true
    }

    fn rewind(&self, link: &Link, place: &str) -> Result<(), String> {
        let asked = link.rpc.request("rewind_conversation", json!({"target_message_uuid": place}));
        match wait(&asked, Some(SETUP_TIMEOUT)) {
            Ok(done) if done["rewound"] == true => Ok(()),
            Ok(refused) => Err(refused["error"].as_str().unwrap_or_default().to_string()),
            Err(Failure::Rejected(err)) => Err(err.message),
            Err(_) => Err(String::new()),
        }
    }

    fn stop_background(&self, link: &Link, id: &str) {
        // Told by `task_notification` once it did.
        drop(link.rpc.request("stop_task", json!({"task_id": id})));
    }

    fn set_permission(&self, link: &Link, permission: Permission) {
        // 不等回复：它按顺序处理，后面发的话照新的来。设不上（例如公司的策略不许）时还有直接回答允许兜底。
        if let Some(mode) = mode(permission) {
            drop(link.rpc.request("set_permission_mode", json!({"mode": mode})));
        }
    }
}

/// The commands and skills `initialize` lists.
fn commands(list: &Value) -> Vec<CommandInfo> {
    let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .filter_map(|c| {
            Some(CommandInfo {
                name: format!("/{}", c["name"].as_str().filter(|n| !n.is_empty())?),
                description: c["description"].as_str().unwrap_or_default().to_string(),
                hint: c["argumentHint"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

/// The model and level it runs on now, as its settings files, variables and arguments add up (`get_settings`). Empty
/// from versions that don't tell.
fn applied(link: &Link) -> ModelSelection {
    applied_in(&wait(&link.rpc.request("get_settings", json!({})), Some(SETTINGS_TIMEOUT)).unwrap_or_default())
}

/// The same from the answer to `get_settings`.
fn applied_in(settings: &Value) -> ModelSelection {
    let text = |key: &str| settings["applied"][key].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    ModelSelection { model: text("model"), effort: text("effort") }
}

/// The models `initialize` lists, the one it uses when none is chosen marked. That is the one `applied` names: the
/// list's own `default` entry is only what Claude Code recommends, whatever the user set. It counts when nothing was
/// applied, and is left out (Duolo offers the default itself).
fn models(list: &Value, applied: &ModelSelection) -> Vec<ModelInfo> {
    let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
    let recommended = list.iter().find(|m| m["value"] == "default").and_then(|m| m["resolvedModel"].as_str());
    let mut models: Vec<ModelInfo> = list
        .iter()
        .filter(|m| m["value"] != "default")
        .filter_map(|m| {
            Some(ModelInfo {
                id: m["value"].as_str()?.to_string(),
                name: m["displayName"].as_str().unwrap_or_default().to_string(),
                description: m["description"].as_str().unwrap_or_default().to_string(),
                resolved: m["resolvedModel"].as_str().map(str::to_string),
                efforts: crate::efforts(&m["supportedEffortLevels"], Value::as_str),
                ..ModelInfo::default()
            })
        })
        .collect();
    match (applied.model.as_deref(), recommended) {
        (Some(model), _) => set_default(&mut models, model, applied.effort.as_deref()),
        // An older version, that doesn't tell: only when it is one of those listed.
        (None, Some(model)) if models.iter().any(|m| m.id == model || m.resolved.as_deref() == Some(model)) => {
            set_default(&mut models, model, applied.effort.as_deref());
        }
        _ => {}
    }
    models
}

/// What the user says: images first, as the Messages API suggests; an empty text block is refused.
fn content(message: &Outgoing) -> Result<Vec<Value>, String> {
    let images = message
        .inline_images()?
        .into_iter()
        .map(|(mime, data)| json!({"type": "image", "source": {"type": "base64", "media_type": mime, "data": data}}));
    let text = Some(message.text.trim()).filter(|t| !t.is_empty()).map(|text| json!({"type": "text", "text": text}));
    Ok(images.chain(text).collect())
}

/// 权限在 Claude Code 里叫什么；按它自己的设置时不设。
fn mode(permission: Permission) -> Option<&'static str> {
    match permission {
        Permission::Own => None,
        Permission::Ask => Some("default"),
        Permission::Edits => Some("acceptEdits"),
        Permission::Auto => Some("auto"),
        Permission::Full => Some("bypassPermissions"),
    }
}

/// Writes one message of the user's to `session`.
fn say(link: &Link, content: Vec<Value>, uuid: &str, session: Option<String>) {
    link.rpc.send(json!({
        "type": "user",
        "uuid": uuid,
        "message": {"role": "user", "content": content},
        "parent_tool_use_id": null,
        "session_id": session.unwrap_or_default(),
    }));
}

impl Claude {
    fn receipt(&self, link: &Link, receipt: &Value) {
        if !self.receipts.swap(true, Ordering::Relaxed) {
            // Messages may be waiting to be handed over.
            link.shared.wake.notify_all();
        }
        let Some(id) = receipt["command_uuid"].as_str() else { return };
        {
            let mut asked = lock(&self.asked);
            asked.1 |= asked.0 == id && matches!(receipt["state"].as_str(), Some("started" | "completed"));
        }
        match receipt["state"].as_str() {
            // Read within a turn it took by itself: that one is the user's now.
            Some("started" | "completed") => {
                if link.taken(id, true) {
                    lock(&self.asked).1 = true;
                }
            }
            Some("cancelled") => link.returned(id),
            _ => {}
        }
    }

    /// A turn ended. One it took by itself (something it left in the background ended) is not the end of the user's,
    /// sent meanwhile, unless it read that message within it.
    fn ended(&self, link: &Link, result: &Value) {
        self.settings.ask(link.rpc.request("get_settings", json!({})));
        let window = |usage: &Value| usage["contextWindow"].as_u64();
        let usage = &result["modelUsage"];
        let model = lock(&self.model).clone();
        let most = || usage.as_object().into_iter().flat_map(|m| m.values()).filter_map(window).max();
        if let Some(window) = window(&usage[&model]).or_else(most) {
            link.context_window(window);
        }
        let outcome = self.outcome(result);
        let own = result["origin"]["kind"] == "task-notification";
        if own && !lock(&self.asked).1 {
            return link.end_own_turn();
        }
        lock(&self.asked).1 = false;
        link.inner().on_its_own = false;
        if !link.inner().working {
            return link.end_own_turn();
        }
        link.end_turn_unless_handed(outcome);
    }

    /// What its context holds after `reply`.
    fn count(&self, link: &Link, reply: &Value) {
        let usage = &reply["usage"];
        let parts = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens", "output_tokens"];
        let tokens = parts.iter().filter_map(|part| usage[part].as_u64()).sum();
        link.context(tokens, None);
        if let Some(model) = reply["model"].as_str().filter(|_| tokens > 0) {
            *lock(&self.model) = model.to_string();
        }
    }

    /// Whether the turn that ended with `result` went well. An interruption counts for one turn: the agent may go on
    /// with the next message by itself.
    fn outcome(&self, result: &Value) -> Result<(), String> {
        let interrupted = self.interrupted.swap(false, Ordering::Relaxed);
        if result["is_error"].as_bool() != Some(true) || interrupted {
            return Ok(());
        }
        let errors: Vec<&str> = result["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let reason = result["result"].as_str().map(str::to_string).filter(|r| !r.is_empty());
        Err(reason
            .or_else(|| (!errors.is_empty()).then(|| errors.join("\n")))
            .unwrap_or_else(|| result["subtype"].as_str().unwrap_or("error").to_string()))
    }
}

/// 一条消息：流式的片段（`stream_event`）、写完的消息（`assistant`）、工具的结果（`user`）。
fn said(c: &mut Conversation, kind: &str, message: &Value) {
    match kind {
        "stream_event" => {
            let event = &message["event"];
            let id = message["api_message_id"].as_str();
            match event["type"].as_str() {
                Some("content_block_start") => {
                    let block = &event["content_block"];
                    match block["type"].as_str() {
                        Some("thinking" | "redacted_thinking") => c.think(),
                        Some("tool_use") => tool_use(c, block),
                        _ => {}
                    }
                }
                Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                    c.text(false, id, event["delta"]["text"].as_str().unwrap_or_default());
                }
                Some("content_block_delta") if event["delta"]["type"] == "thinking_delta" => {
                    c.thinks(event["delta"]["thinking"].as_str().unwrap_or_default());
                }
                _ => {}
            }
        }
        "assistant" => {
            let id = message["message"]["id"].as_str();
            for block in message["message"]["content"].as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("text") => c.said(id, block["text"].as_str().unwrap_or_default()),
                    // What it tells the user between tool calls, as its terminal shows it (see the transcript's reader).
                    // With a model that returns its reasoning (Claude Code 2.1.358), the same text also came as
                    // streamed thinking first: it is that Thought already, and saying it would show it twice.
                    Some("thinking") if message["thinking_display"] == "updates" => {
                        let text = block["thinking"].as_str().unwrap_or_default().trim();
                        if !text.is_empty() && !c.thinking_is(text) {
                            c.said(id, text);
                        }
                    }
                    Some("tool_use") => tool_use(c, block),
                    _ => {}
                }
            }
        }
        "user" => {
            for block in message["message"]["content"].as_array().into_iter().flatten() {
                if let (Some("tool_result"), Some(id)) = (block["type"].as_str(), block["tool_use_id"].as_str()) {
                    let failed = block["is_error"].as_bool() == Some(true);
                    c.tool(id, |tool| {
                        // A subagent's report without what Claude Code wraps around it for the model.
                        let said = Some(&message["tool_use_result"]).filter(|r| r["agentId"].is_string());
                        let report = said.map(|r| words(&r["content"])).filter(|text| !text.is_empty());
                        tool.output = report.unwrap_or_else(|| words(&block["content"]));
                        if !failed {
                            tool.files = changed(&message["tool_use_result"]);
                        }
                        tool.status = if failed { "failed" } else { "completed" }.into();
                    });
                }
            }
        }
        _ => {}
    }
}

/// The text of a tool's result: a string, or blocks of them.
fn words(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// What a tool changed, as its result says. Not said for a new file, nor by an older Claude Code: then it is what it
/// was asked to change.
fn changed(result: &Value) -> Vec<FilePatch> {
    let hunks = result["structuredPatch"].as_array().map(Vec::as_slice).unwrap_or_default();
    let Some(path) = result["filePath"].as_str().filter(|_| !hunks.is_empty()) else { return Vec::new() };
    let hunk = |h: &Value| {
        let at = |key: &str| h[key].as_u64().unwrap_or_default();
        let lines = h["lines"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let head = format!("@@ -{},{} +{},{} @@", at("oldStart"), at("oldLines"), at("newStart"), at("newLines"));
        std::iter::once(head).chain(lines.map(str::to_string)).map(|line| line + "\n").collect::<String>()
    };
    vec![FilePatch { path: path.to_string(), patch: hunks.iter().map(hunk).collect() }]
}

/// What a subagent started by the call `parent` says and does.
fn subagent(c: &mut Conversation, parent: &str, kind: &str, message: &Value) {
    if kind != "assistant" {
        return;
    }
    for block in message["message"]["content"].as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => c.subagent(parent, "", block["text"].as_str().unwrap_or_default()),
            Some("tool_use") => {
                let target = crate::conversation::target_of(&block["input"]).unwrap_or_default();
                c.subagent(parent, block["name"].as_str().unwrap_or("Tool"), &target);
            }
            _ => {}
        }
    }
}

/// `system` messages: the subagents and commands running beside the turn, and the conversation being summed up.
fn background(c: &mut Conversation, message: &Value) {
    let id = message["task_id"].as_str().unwrap_or_default();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    match message["subtype"].as_str().unwrap_or_default() {
        "compact_boundary" => c.compacted(),
        "task_started" => {
            let task = BackgroundTask {
                id: id.to_string(),
                name: text(&message["description"]),
                command: message["task_type"] == "local_bash",
                started_at: crate::now_millis(),
                stoppable: true,
                ..BackgroundTask::default()
            };
            c.background(message["tool_use_id"].as_str().unwrap_or_default(), task);
        }
        "task_progress" => {
            let tools = message["usage"]["tool_uses"].as_u64().and_then(|n| u32::try_from(n).ok());
            c.background_goes_on(id, message["description"].as_str().unwrap_or_default(), tools);
        }
        "task_notification" => {
            c.background_ended(id, message["status"] == "failed", message["summary"].as_str().unwrap_or_default());
        }
        _ => {}
    }
}

/// 开始用一个工具：名字就是会话记录里的名字（Read、Edit、Bash…）。参数写完时才有。
fn tool_use(c: &mut Conversation, block: &Value) {
    let Some(id) = block["id"].as_str() else { return };
    c.tool(id, |tool| {
        if let Some(name) = block["name"].as_str() {
            tool.title = name.to_string();
        }
        if block["input"].as_object().is_some_and(|input| !input.is_empty()) {
            tool.input = block["input"].clone();
        }
    });
}

/// AskUserQuestion's questions: each with its options, maybe several to pick. The user may always answer in
/// their own words (its own screen offers that too). None when there are none.
fn questions(input: &Value) -> Option<Vec<Question>> {
    let questions: Vec<Question> = input["questions"]
        .as_array()?
        .iter()
        .filter_map(|q| {
            let options = q["options"].as_array().map(Vec::as_slice).unwrap_or_default();
            Some(Question {
                header: q["header"].as_str().unwrap_or_default().to_string(),
                question: q["question"].as_str()?.to_string(),
                options: options
                    .iter()
                    .filter_map(|o| {
                        let label = o["label"].as_str()?.to_string();
                        // It often repeats the label as its description.
                        let description = o["description"].as_str().filter(|d| *d != label).unwrap_or_default();
                        Some(QuestionOption { label, description: description.to_string() })
                    })
                    .collect(),
                multi: q["multiSelect"] == true,
                other: true,
                text_input: None,
                secret: false,
            })
        })
        .collect();
    (!questions.is_empty()).then_some(questions)
}

/// The answers as AskUserQuestion takes them: by question, the picked options' labels and the user's own words,
/// separated by commas.
fn form_answers(questions: &[Question], answers: &[FormAnswer]) -> Value {
    let by_question = questions.iter().zip(answers).map(|(q, a)| {
        let picked = a.picked.iter().filter_map(|&i| q.options.get(i)).map(|o| o.label.trim());
        let text = a.text.trim();
        let said: Vec<&str> = picked.chain((!text.is_empty()).then_some(text)).collect();
        (q.question.clone(), Value::String(said.join(", ")))
    });
    Value::Object(by_question.collect())
}

/// 请求授权的那个工具：用什么、对什么。
fn permission(c: &mut Conversation, request: &Value) -> (String, String) {
    let id = request["tool_use_id"].as_str().unwrap_or("permission");
    tool_use(c, &json!({"id": id, "name": request["tool_name"], "input": request["input"]}));
    c.describe_tool(id).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::Entry;

    const CLAUDE: &str = include_str!("../tests/fixtures/claude-2.1.311.txt");

    #[test]
    fn images_go_inline_before_the_text() {
        let message = crate::with_png(" Why is this red? ");
        let sent = content(&message).unwrap();
        assert_eq!(sent[0]["source"], json!({"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}));
        assert_eq!(sent[1], json!({"type": "text", "text": "Why is this red?"}));
        // Only images: no empty text block, which is refused.
        assert_eq!(content(&Outgoing { text: String::new(), ..message.clone() }).unwrap().len(), 1);
        // An image that can't be read: not sent without it.
        std::fs::remove_file(&message.images[0].path).unwrap();
        assert!(content(&message).is_err());
    }

    #[test]
    fn real_session_becomes_a_conversation() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        let mut drafts = Vec::new();
        for line in CLAUDE.lines().filter_map(|l| l.strip_prefix("<< ")) {
            let message: Value = serde_json::from_str(line).unwrap();
            if message["type"] == "control_request" {
                assert_eq!(permission(&mut c, &message["request"]), ("Write".into(), "hello.txt".into()));
            } else if message["parent_tool_use_id"].is_null() {
                said(&mut c, message["type"].as_str().unwrap(), &message);
            }
            drafts.push(c.draft());
        }
        c.finish_turn();
        let entries = c.take();
        let [write, bash] = [0, 1].map(|i| match &entries[i] {
            Entry::Tool { tool, target, detail } => (tool.as_str(), target.as_str(), detail.as_deref().unwrap()),
            other => panic!("{other:?}"),
        });
        assert_eq!((write.0, write.1), ("Write", "hello.txt"));
        assert_eq!(write.2.files, [FilePatch { path: "hello.txt".into(), patch: "+hi\n".into() }]);
        assert_eq!((bash.0, bash.1), ("Bash", "ls"));
        assert_eq!((bash.2.input.as_str(), bash.2.output.as_str()), ("ls", "hello.txt\nREADME.md"));
        assert!(
            matches!(&entries[2..], [Entry::Agent(text)] if text.contains("README.md")),
            "流式的片段和写完的消息只记一次：{entries:?}"
        );
        assert!(drafts.iter().any(|d| d.tool == Some(("Bash".into(), "ls".into()))), "在跑命令");
        assert!(drafts.iter().any(|d| !d.text.is_empty() && !d.text.contains("README.md")), "话是一点点写出来的");
    }

    /// As it came (Claude Code 2.1.357): the model reads the report inside a frame, the user without it.
    #[test]
    fn a_subagents_report_comes_without_its_frame() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        let call = json!({"type": "tool_use", "id": "t1", "name": "Agent", "input": {"prompt": "Run ls"}});
        said(&mut c, "assistant", &json!({"message": {"id": "m1", "content": [call]}}));
        let framed =
            "[Subagent hand-back] The report follows:\n  Two files.\nagentId: a0f8\n<usage>tool_uses: 1</usage>";
        let result = json!({"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": framed}]});
        let report = json!({"agentId": "a0f8", "content": [{"type": "text", "text": "Two files."}]});
        said(&mut c, "user", &json!({"message": {"content": [result]}, "tool_use_result": report}));
        c.finish_turn();
        let entries = c.take();
        assert!(
            matches!(&entries[0], Entry::Tool { detail: Some(detail), .. } if detail.output == "Two files."),
            "{entries:?}"
        );
    }

    /// What it says between tool calls may come as a thinking block shown as "updates"; its thinking is not shown.
    #[test]
    fn updates_are_part_of_the_conversation() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        for (display, text) in [("updates", ""), ("updates", "Reading the config next.\n\n"), ("summarized", "Hm")] {
            let message = json!({"type": "assistant", "thinking_display": display,
                "message": {"id": "m1", "content": [{"type": "thinking", "thinking": text}]}});
            said(&mut c, "assistant", &message);
        }
        c.finish_turn();
        assert_eq!(c.take(), [Entry::Agent("Reading the config next.".into())]);
    }

    /// Claude Code 2.1.358 with a model that returns its reasoning streams the thinking as `thinking_delta` and
    /// sends the same text again in the `assistant` message, still marked `thinking_display: "updates"`. It is one
    /// Thought, not a Thought and a message.
    #[test]
    fn streamed_thinking_is_not_said_again_as_an_update() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        let start = json!({"type": "content_block_start", "content_block": {"type": "thinking"}});
        said(&mut c, "stream_event", &json!({"type": "stream_event", "event": start}));
        for chunk in ["The user ", "wants two words."] {
            let delta = json!({"type": "thinking_delta", "thinking": chunk});
            let event = json!({"type": "content_block_delta", "delta": delta});
            said(&mut c, "stream_event", &json!({"type": "stream_event", "event": event}));
        }
        let message = json!({"type": "assistant", "thinking_display": "updates",
            "message": {"id": "m1", "content": [{"type": "thinking", "thinking": "The user wants two words."}]}});
        said(&mut c, "assistant", &message);
        said(&mut c, "assistant", &json!({"message": {"id": "m1", "content": [{"type": "text", "text": "正常"}]}}));
        c.finish_turn();
        assert_eq!(c.take(), [Entry::Thought("The user wants two words.".into()), Entry::Agent("正常".into())]);
    }

    /// As it asked (Claude Code 2.1.345, stream-json): the answers go back in the tool's input, by question.
    #[test]
    fn ask_user_question_is_a_form() {
        let input = json!({"questions": [
            {"question": "Which colors do you like?", "header": "Colors", "multiSelect": true,
             "options": [{"label": "Red", "description": "Red"}, {"label": "Green", "description": "Leaves"}]},
            {"question": "Deploy now?", "header": "Deploy", "multiSelect": false,
             "options": [{"label": "Yes", "description": "Ship it"}, {"label": "No", "description": "Wait"}]},
        ]});
        let asked = questions(&input).unwrap();
        assert_eq!(asked[0].options[0], QuestionOption { label: "Red".into(), description: String::new() });
        assert_eq!(asked[0].options[1].description, "Leaves");
        assert!(asked[0].multi && !asked[1].multi && asked[1].other);
        let answers = [
            FormAnswer { picked: vec![0, 1], text: String::new() },
            FormAnswer { picked: Vec::new(), text: " After lunch ".into() },
        ];
        assert_eq!(
            form_answers(&asked, &answers),
            json!({"Which colors do you like?": "Red, Green", "Deploy now?": "After lunch"})
        );
        assert_eq!(questions(&json!({"questions": []})), None);
    }

    #[test]
    fn errors_say_why_unless_interrupted() {
        let claude = Claude::default();
        let failed = json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "errors": ["API Error: 529"]});
        assert_eq!(claude.outcome(&failed), Err("API Error: 529".into()));
        assert_eq!(claude.outcome(&json!({"is_error": false, "result": "fine"})), Ok(()));
        claude.interrupted.store(true, Ordering::Relaxed);
        assert_eq!(claude.outcome(&failed), Ok(()), "用户打断的不算错");
    }
}
