//! Codex 的 app-server（`codex app-server`，VS Code 插件用的同一套）：JSON-RPC。会话叫 thread，编号和
//! `codex resume` 用的一样；一轮（turn）用 `turn/start` 开始、`turn/completed` 通知结束；
//! 运行命令、改文件前的授权是它发来的请求。权限（什么时候问、沙箱）开会话和每一轮开始时都带上，中途换了下一轮生效。
//! 只认用得到的字段，不认识的通知忽略。
//!
//! Its questions to the user (`item/tool/requestUserInput`, from its request_user_input tool) are asked as a
//! form; the answers go back by question id.

use std::sync::Mutex;

use duolo_core::models::ModelInfo;
use duolo_core::{t, FormAnswer, Permission, Question, QuestionOption};
use serde_json::{json, Value};

use crate::conversation::Conversation;
use crate::rpc::{lock, wait, Failure, Incoming, RpcError};
use crate::{Driver, Entry, Link, ModelSelection, Outgoing, Spec, SETUP_TIMEOUT};

#[derive(Default)]
pub(crate) struct Codex {
    /// Only the driver thread accesses this state, never the reader or engine.
    models: Mutex<Models>,
    /// A new thread has no rollout until the first turn. Keep its id local until then.
    pending_thread: Mutex<Option<String>>,
}

#[derive(Default)]
struct Models {
    allow_unlisted: bool,
    offered: Vec<ModelInfo>,
    /// The thread's configured defaults: as it opened without an explicit model, or as its config says.
    defaults: ModelSelection,
    selected: ModelSelection,
}

impl Models {
    fn find(&self, id: Option<&str>) -> Option<&ModelInfo> {
        match id.or(self.defaults.model.as_deref()) {
            Some(id) => self.offered.iter().find(|m| m.id == id),
            None => self.offered.iter().find(|m| m.default),
        }
    }

    fn supports(&self, choice: &ModelSelection) -> bool {
        self.find(choice.model.as_deref()).is_some_and(|m| {
            choice.effort.as_ref().is_none_or(|effort| m.efforts.contains(effort))
                && (choice.fast.is_none() || m.fast_tier.is_some())
        })
    }

    fn select(&mut self, link: &Link, mut choice: ModelSelection, opening: bool) {
        if opening && choice.model.is_none() && choice.effort.is_none() && choice.fast.is_none() {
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
            let info = self.find(choice.model.as_deref());
            if !self.offered.is_empty() {
                choice.effort = choice.effort.filter(|level| info.is_some_and(|m| m.efforts.contains(level)));
            }
            // turn/start overrides persist across turns. Omitting either field would keep its old value.
            if choice.model.is_none() {
                choice.model = self.defaults.model.clone().or_else(|| info.map(|m| m.id.clone()));
                choice.effort = choice.effort.or_else(|| self.defaults.effort.clone());
            }
            choice.effort = choice.effort.or_else(|| info.and_then(|m| m.default_effort.clone()));
        }
        self.selected = choice;
    }

    /// `cwd`: the folder it runs in, for the project's own config.
    fn opened(&mut self, link: &Link, reply: &Value, cwd: &str) {
        let configured = if self.selected.model.is_none() {
            let text = |key: &str| reply[key].as_str().map(str::to_owned);
            Some((text("model"), text("reasoningEffort")))
        } else {
            // It runs on the model chosen: going back to the default later needs the configured one (a Codex
            // without `config/read` falls back to the catalog's).
            let read = json!({"cwd": cwd});
            let config = wait(&link.rpc.request("config/read", read), Some(SETUP_TIMEOUT)).ok();
            config.map(|c| c["config"].clone()).map(|c| {
                let text = |key: &str| c[key].as_str().map(str::to_owned);
                (text("model"), text("model_reasoning_effort"))
            })
        };
        if let Some((model, effort)) = configured {
            self.defaults.model = model;
            self.defaults.effort = effort;
        }
        self.defaults.fast = reply["serviceTier"].as_str().map(is_fast);
        link.inner().model_defaults = self.defaults.clone();
        // A configured or resumed model can differ from the catalog default.
        if !self.offered.is_empty() {
            let level = self.selected.effort.take();
            let info = self.find(self.selected.model.as_deref());
            self.selected.effort = level.filter(|e| info.is_some_and(|m| m.efforts.contains(e)));
        }
    }
}

impl Driver for Codex {
    fn incoming(&self, link: &Link, message: Incoming) {
        match message {
            Incoming::Notification { method, params } => {
                // 子 Agent 的会话不算在对话里。
                if let (Some(thread), Some(ours)) = (params["threadId"].as_str(), link.session()) {
                    if thread != ours {
                        return;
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
                        }
                        link.end_turn(result);
                    }
                    _ => link.conversation(|c| notified(c, &method, &params)),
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
        let init = json!({"clientInfo": {"name": "duolo", "title": "Duolo", "version": env!("CARGO_PKG_VERSION")}});
        wait(&link.rpc.request("initialize", init), Some(SETUP_TIMEOUT))?;
        link.rpc.notify("initialized", Value::Null);
        let mut models = lock(&self.models);
        models.allow_unlisted = spec.allow_unlisted_model;
        models.select(
            link,
            ModelSelection { model: spec.model.clone(), effort: spec.effort.clone(), fast: spec.fast },
            true,
        );
        let cwd = spec.cwd.display().to_string();
        let earlier = match &spec.session {
            Some(id) => Some(id.clone()),
            None if spec.resume_latest => {
                let list = json!({"cwd": cwd, "limit": 1, "sortKey": "updated_at"});
                let found = wait(&link.rpc.request("thread/list", list), Some(SETUP_TIMEOUT)).ok();
                found.and_then(|r| r["data"][0]["id"].as_str().map(str::to_string))
            }
            None => None,
        };
        let policy = |mut params: Value| {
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
        let mut empty = None;
        if let Some(id) = earlier {
            let resume = policy(json!({"threadId": id, "cwd": cwd}));
            match wait(&link.rpc.request("thread/resume", resume), Some(SETUP_TIMEOUT)) {
                Ok(resumed) if resumed["thread"]["id"].as_str() == Some(id.as_str()) => {
                    models.opened(link, &resumed, &cwd);
                    link.history(history(&resumed["thread"]));
                    link.set_session(&id);
                    return Ok(());
                }
                Err(Failure::Rejected(err))
                    if spec.recover_empty_session
                        && spec.session.as_ref() == Some(&id)
                        && err.code == -32600
                        && err.message == format!("no rollout found for thread id {id}") =>
                {
                    empty = Some(id);
                }
                _ => {}
            }
        }
        if spec.require_session && empty.is_none() {
            return Err(crate::not_picked_up());
        }
        let start = policy(json!({"cwd": cwd}));
        let started = wait(&link.rpc.request("thread/start", start), Some(SETUP_TIMEOUT))?;
        models.opened(link, &started, &cwd);
        let id = started["thread"]["id"]
            .as_str()
            .ok_or_else(|| Failure::Rejected(RpcError { code: 0, message: "no thread id".into() }))?;
        *lock(&self.pending_thread) = Some(id.to_owned());
        if let Some(old) = empty {
            link.inner().updates.push(crate::Update::EmptySession(old));
        }
        link.first_prompt(spec);
        Ok(())
    }

    fn prompt(&self, link: &Link, message: &Outgoing) -> Result<(), String> {
        if let Some(id) = lock(&self.pending_thread).take() {
            link.set_session(&id);
        }
        let mut start = json!({"threadId": link.session(), "input": input(message)});
        {
            let models = lock(&self.models);
            if let Some(model) = &models.selected.model {
                start["model"] = json!(model);
            }
            if let Some(effort) = &models.selected.effort {
                start["effort"] = json!(effort);
            }
            // Scope speed to each new turn. Clearing the override inherits the original thread tier.
            if let Some(fast) = models.selected.fast {
                let info = models.find(models.selected.model.as_deref());
                if let Some(tier) = info.and_then(|m| m.fast_tier.as_deref()) {
                    start["serviceTierForTurn"] = json!(if fast { tier } else { "default" });
                }
            }
        }
        if let Some((approval, sandbox, reviewer)) = policy(link.permission()) {
            start["approvalPolicy"] = json!(approval);
            start["sandboxPolicy"] = json!({"type": sandbox_policy(sandbox)});
            start["approvalsReviewer"] = json!(reviewer);
        }
        link.sent(message);
        match wait(&link.rpc.request("turn/start", start), Some(SETUP_TIMEOUT)) {
            Ok(started) => link.set_turn(started["turn"]["id"].as_str().map(str::to_string)),
            Err(Failure::Rejected(err)) => return Err(err.message),
            Err(_) => return Ok(()),
        }
        link.wait_turn()
    }

    fn set_model(&self, link: &Link, choice: ModelSelection) {
        lock(&self.models).select(link, choice, false);
    }

    fn list_models(&self, link: &Link, _spec: &Spec) -> Result<Vec<ModelInfo>, Failure> {
        let init = json!({"clientInfo": {"name": "duolo", "title": "Duolo", "version": env!("CARGO_PKG_VERSION")}});
        wait(&link.rpc.request("initialize", init), Some(SETUP_TIMEOUT))?;
        link.rpc.notify("initialized", Value::Null);
        models_of(link)
    }

    fn interrupt(&self, link: &Link) {
        if let (Some(thread), Some(turn)) = (link.session(), link.turn()) {
            drop(link.rpc.request("turn/interrupt", json!({"threadId": thread, "turnId": turn})));
        }
    }
}

fn is_fast(id: &str) -> bool {
    matches!(id, "priority" | "fast")
}

fn fast_tier(model: &Value) -> Option<String> {
    let tier = if let Some(tiers) = model["serviceTiers"].as_array() {
        tiers.iter().filter_map(|t| t["id"].as_str()).find(|id| is_fast(id))
    } else {
        model["additionalSpeedTiers"].as_array()?.iter().filter_map(Value::as_str).find(|id| is_fast(id))
    };
    tier.map(str::to_owned)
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
                default: m["isDefault"] == true,
                hidden: m["hidden"] == true,
                fast_tier: fast_tier(m),
                default_fast: m["defaultServiceTier"].as_str().is_some_and(is_fast),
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
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => c.think(),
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
                tool.status = status().into();
            }
        }),
        "fileChange" => c.tool(id, |tool| {
            tool.kind = "edit".into();
            tool.location = item["changes"][0]["path"].as_str().map(str::to_string);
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
                tool.status = status().into();
            }
        }),
        _ => {}
    }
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

    #[test]
    fn speed_tiers_are_discovered_independently_of_effort() {
        assert_eq!(fast_tier(&json!({"additionalSpeedTiers":["fast"]})).as_deref(), Some("fast"));
        assert_eq!(fast_tier(&json!({"serviceTiers":[], "additionalSpeedTiers":["fast"]})), None);
        assert_eq!(fast_tier(&json!({"serviceTiers":[{"id":"flex"}]})), None);
        let tiers = json!({"serviceTiers":[{"id":"flex"},{"id":"priority"}]});
        assert_eq!(fast_tier(&tiers).as_deref(), Some("priority"));
    }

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
        let entries = c.take();
        assert!(matches!(&entries[0], Entry::Agent(text) if text.contains("hello.txt")), "{entries:#?}");
        assert_eq!(
            entries[1..3],
            [
                Entry::Tool { tool: "Bash".into(), target: "printf %s hi > hello.txt".into() },
                Entry::Tool { tool: "Bash".into(), target: "ls".into() },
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
