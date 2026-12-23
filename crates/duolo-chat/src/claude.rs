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

use duolo_core::models::ModelInfo;
use duolo_core::{t, FormAnswer, Permission, Question, QuestionOption};
use serde_json::{json, Value};

use crate::conversation::Conversation;
use crate::rpc::{wait, Failure, Incoming};
use crate::{Driver, Link, Outgoing, Spec, SETUP_TIMEOUT};

#[derive(Default)]
pub(crate) struct Claude {
    /// 用户打断了这一轮：结束时报的错不算错。
    interrupted: AtomicBool,
}

impl Driver for Claude {
    fn incoming(&self, link: &Link, message: Incoming) {
        match message {
            Incoming::Notification { method, params } => {
                // A child task cannot change the parent's session.
                if !params["parent_tool_use_id"].is_null() {
                    return;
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
                    "result" => link.end_turn(self.outcome(&params)),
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
        link.models(models(&init["models"]));
        if let Some(model) = &spec.model {
            // It refuses one it doesn't know, staying on the one it was on.
            let set = link.rpc.request("set_model", json!({"model": model}));
            if let Err(Failure::Rejected(_)) = wait(&set, Some(SETUP_TIMEOUT)) {
                link.model_refused(model);
            }
        }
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
        link.sent(message);
        link.rpc.send(json!({
            "type": "user",
            "message": {"role": "user", "content": content},
            "parent_tool_use_id": null,
            "session_id": link.session().unwrap_or_default(),
        }));
        link.wait_turn()
    }

    fn list_models(&self, link: &Link, _spec: &Spec) -> Result<Vec<ModelInfo>, Failure> {
        let init = wait(&link.rpc.request("initialize", json!({})), Some(SETUP_TIMEOUT))?;
        Ok(models(&init["models"]))
    }

    fn interrupt(&self, link: &Link) {
        self.interrupted.store(true, Ordering::Relaxed);
        // 不等回复：这一轮结束时会有 `result`。
        drop(link.rpc.request("interrupt", json!({})));
    }

    fn set_permission(&self, link: &Link, permission: Permission) {
        // 不等回复：它按顺序处理，后面发的话照新的来。设不上（例如公司的策略不许）时还有直接回答允许兜底。
        if let Some(mode) = mode(permission) {
            drop(link.rpc.request("set_permission_mode", json!({"mode": mode})));
        }
    }
}

/// The models `initialize` lists. Its `default` entry is left out (Duolo offers the default itself): the one it
/// stands for is marked instead.
fn models(list: &Value) -> Vec<ModelInfo> {
    let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
    let default = list.iter().find(|m| m["value"] == "default").and_then(|m| m["resolvedModel"].as_str());
    let mut marked = false;
    list.iter()
        .filter(|m| m["value"] != "default")
        .filter_map(|m| {
            let is_default = !marked && default.is_some() && m["resolvedModel"].as_str() == default;
            marked |= is_default;
            Some(ModelInfo {
                id: m["value"].as_str()?.to_string(),
                name: m["displayName"].as_str().unwrap_or_default().to_string(),
                description: m["description"].as_str().unwrap_or_default().to_string(),
                default: is_default,
                efforts: crate::efforts(&m["supportedEffortLevels"], Value::as_str),
                ..ModelInfo::default()
            })
        })
        .collect()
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

impl Claude {
    /// `result`：这一轮成功了没有。
    fn outcome(&self, result: &Value) -> Result<(), String> {
        if result["is_error"].as_bool() != Some(true) || self.interrupted.load(Ordering::Relaxed) {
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
                _ => {}
            }
        }
        "assistant" => {
            let id = message["message"]["id"].as_str();
            for block in message["message"]["content"].as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("text") => c.said(id, block["text"].as_str().unwrap_or_default()),
                    // What it tells the user between tool calls, as its terminal shows it (see the transcript's reader).
                    Some("thinking") if message["thinking_display"] == "updates" => {
                        let text = block["thinking"].as_str().unwrap_or_default().trim();
                        if !text.is_empty() {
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
                    c.tool(id, |tool| tool.status = if failed { "failed" } else { "completed" }.into());
                }
            }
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
        assert_eq!(
            entries[..2],
            [
                Entry::Tool { tool: "Write".into(), target: "hello.txt".into() },
                Entry::Tool { tool: "Bash".into(), target: "ls".into() },
            ]
        );
        assert!(
            matches!(&entries[2..], [Entry::Agent(text)] if text.contains("README.md")),
            "流式的片段和写完的消息只记一次：{entries:?}"
        );
        assert!(drafts.iter().any(|d| d.tool == Some(("Bash".into(), "ls".into()))), "在跑命令");
        assert!(drafts.iter().any(|d| !d.text.is_empty() && !d.text.contains("README.md")), "话是一点点写出来的");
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
