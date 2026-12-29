//! ACP（Agent Client Protocol，<https://agentclientprotocol.com>）：JSON-RPC，OpenCode、Grok、Antigravity 等都支持。
//! 只认用得到的字段，不认识的更新忽略：Agent 升级加了新的更新类型也不会出错。
//! 权限的模式各家叫法不一样，不设；选了都不问时，问能不能做直接回答允许。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use duolo_core::models::ModelInfo;
use serde_json::{json, Value};

use crate::conversation::{tool_name, Conversation};
use crate::detail::{self, FilePatch};
use crate::rpc::{wait, Failure, Incoming, RpcError};
use crate::{CommandInfo, Driver, Link, Login, LoginCommand, ModelSelection, Outgoing, Spec, SETUP_TIMEOUT};

/// ACP's error for "sign in first" (`auth_required`).
const AUTH_REQUIRED: i64 = -32000;
/// Signing in may wait for the user in the browser.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub(crate) struct Acp {
    /// The agent takes images in prompts (`promptCapabilities.image`); otherwise it gets their paths.
    images: AtomicBool,
    /// How it signs in (`authMethods` of `initialize`), offered when it asks for that.
    logins: Mutex<Vec<Login>>,
    /// It can open an earlier session again (`loadSession`, or `session/resume`).
    picks_up: AtomicBool,
}

/// It refused for want of signing in.
fn wants_login(failure: &Failure) -> bool {
    matches!(failure, Failure::Rejected(err) if err.code == AUTH_REQUIRED)
}

impl Acp {
    /// It refused: when for want of signing in, the user is offered its ways to.
    fn refused(&self, link: &Link, failure: &Failure) {
        let logins = self.logins.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if wants_login(failure) && !logins.is_empty() {
            link.needs_login(&logins);
        }
    }
}

/// The agent's ways to sign in. One run in a terminal is its own command with more arguments (`type: "terminal"`,
/// the ACP terminal-auth proposal), or one it names (`_meta["terminal-auth"]`, as Copilot does).
fn logins(methods: &Value, spec: &Spec) -> Vec<Login> {
    let env = |v: &Value| {
        let pairs = v.as_object().into_iter().flatten();
        pairs.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect::<Vec<_>>()
    };
    let words = |v: &Value| v.as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)).collect();
    let terminal = |m: &Value| {
        let named = &m["_meta"]["terminal-auth"];
        if let Some(program) = named["command"].as_str() {
            return Some(LoginCommand {
                program: program.into(),
                args: words(&named["args"]),
                env: env(&named["env"]),
            });
        }
        (m["type"] == "terminal").then(|| LoginCommand {
            program: spec.program.clone(),
            args: spec.args.iter().cloned().chain(words(&m["args"])).collect(),
            env: env(&m["env"]),
        })
    };
    let methods = methods.as_array().into_iter().flatten();
    methods
        .filter_map(|m| {
            Some(Login {
                id: m["id"].as_str()?.to_string(),
                name: m["name"].as_str().unwrap_or_default().to_string(),
                description: m["description"].as_str().unwrap_or_default().to_string(),
                terminal: terminal(m),
            })
        })
        .collect()
}

/// ACP stdio servers are configured on the session. Forward only the two bridge variables,
/// never the agent account, API keys or the rest of the launch environment.
fn servers(spec: &Spec) -> Vec<Value> {
    use duolo_core::tools::{server_name, PORT_ENV, SESSION_ENV};
    let Some((program, plugins)) = &spec.tool_bridge else { return vec![] };
    let value = |key| spec.env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v);
    let (Some(port), Some(token)) = (value(PORT_ENV), value(SESSION_ENV)) else { return vec![] };
    plugins
        .iter()
        .map(|plugin| {
            json!({
                "name": server_name(plugin), "command":program.to_string_lossy(),
                "args":["__cli","tool","mcp",plugin],
                "env":[{"name":PORT_ENV,"value":port},{"name":SESSION_ENV,"value":token}]
            })
        })
        .collect()
}

impl Driver for Acp {
    fn incoming(&self, link: &Link, message: Incoming) {
        match message {
            Incoming::Notification { method, params } if method == "session/update" => {
                let news = &params["update"];
                match news["sessionUpdate"].as_str() {
                    Some("usage_update") => {
                        link.context(news["used"].as_u64().unwrap_or_default(), news["size"].as_u64());
                    }
                    // Changed within the session, by one of the agent's own commands for instance.
                    Some("config_option_update") => {
                        let now = current(news);
                        if now.model.is_some() {
                            link.inner().in_use = now;
                        }
                    }
                    Some("available_commands_update") => link.commands(commands(&news["availableCommands"])),
                    _ => link.conversation(|c| update(c, news)),
                }
            }
            Incoming::Request { id, method, params } if method == "session/request_permission" => {
                let what = link.conversation(|c| permission(c, &params["toolCall"]));
                let options = params["options"].as_array().cloned().unwrap_or_default();
                // 都不问时选"总是允许"，免得同样的事再问；没有就选"允许这一次"。
                let kind = |k: &str| options.iter().position(|o| o["kind"] == k);
                let allow = kind("allow_always").or_else(|| kind("allow_once"));
                let options = options
                    .iter()
                    .map(|o| {
                        let name = o["name"].as_str().unwrap_or_default().to_string();
                        (name, json!({"outcome": {"outcome": "selected", "optionId": o["optionId"]}}))
                    })
                    .collect();
                link.ask(id, what, options, json!({"outcome": {"outcome": "cancelled"}}), allow);
            }
            // 没说过支持的（读写文件、开终端）：告诉它不支持，它会自己做。
            Incoming::Request { id, .. } => link.rpc.respond_error(id, -32601, "method not supported"),
            Incoming::Notification { .. } => {}
        }
    }

    fn open(&self, link: &Link, spec: &Spec) -> Result<(), Failure> {
        let reply = Self::initialize(link)?;
        *self.logins.lock().unwrap_or_else(|p| p.into_inner()) = logins(&reply["authMethods"], spec);
        if let Some(method) = &spec.authenticate {
            self.authenticate(link, method)?;
        }
        self.open_session(link, spec, &reply["agentCapabilities"]).inspect_err(|failure| self.refused(link, failure))
    }

    fn list_models(&self, link: &Link, spec: &Spec) -> Result<Vec<ModelInfo>, Failure> {
        let Some(method) = &spec.acp_model_list else { return Ok(Vec::new()) };
        let init = Self::initialize(link)?;
        let models = session_models(&json!({"models": init["_meta"]["modelState"]}));
        if !models.is_empty() {
            return Ok(models);
        }
        let reply = wait(&link.rpc.request(method, json!({})), Some(SETUP_TIMEOUT))?;
        // Extensions return either a model state or a list of select options.
        if reply["models"].is_array() {
            return Ok(session_models(&json!({"configOptions": [{
                "category": "model", "type": "select", "options": reply["models"]
            }]})));
        }
        Ok(session_models(&json!({"models": reply})))
    }

    fn prompt(&self, link: &Link, message: &Outgoing) -> Result<(), String> {
        let prompt =
            json!({"sessionId": link.session(), "prompt": content(message, self.images.load(Ordering::Relaxed))?});
        link.sent(message);
        let reply = link.rpc.request("session/prompt", prompt);
        if link.is_stopping() {
            self.interrupt(link);
        }
        let result = wait(&reply, None);
        if let Err(failure) = &result {
            self.refused(link, failure);
        }
        match result {
            Err(Failure::Rejected(err)) => Err(err.message),
            _ => Ok(()),
        }
    }

    fn interrupt(&self, link: &Link) {
        if let Some(session) = link.session() {
            link.rpc.notify("session/cancel", json!({"sessionId": session}));
        }
    }

    fn authenticate(&self, link: &Link, method: &str) -> Result<(), Failure> {
        wait(&link.rpc.request("authenticate", json!({"methodId": method})), Some(LOGIN_TIMEOUT))
            .map(|_| ())
            .inspect_err(|failure| self.refused(link, failure))
    }

    fn picks_up(&self) -> bool {
        self.picks_up.load(Ordering::Relaxed)
    }
}

fn commands(list: &Value) -> Vec<CommandInfo> {
    let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .filter_map(|c| {
            Some(CommandInfo {
                name: format!("/{}", c["name"].as_str()?.trim_start_matches('/')),
                description: c["description"].as_str().unwrap_or_default().to_string(),
                hint: c["input"]["hint"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

/// `params` of a session request with the spec's `_meta`.
fn with_meta(mut params: Value, spec: &Spec) -> Value {
    if let Some(meta) = &spec.session_meta {
        params["_meta"] = meta.clone();
    }
    params
}

impl Acp {
    fn initialize(link: &Link) -> Result<Value, Failure> {
        let init = json!({
            "protocolVersion": 1,
            "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
            "clientInfo": {"name": "duolo", "version": duolo_core::build()},
        });
        wait(&link.rpc.request("initialize", init), Some(SETUP_TIMEOUT))
    }

    /// Picks the earlier session up, or opens a new one.
    fn open_session(&self, link: &Link, spec: &Spec, caps: &Value) -> Result<(), Failure> {
        self.images.store(caps["promptCapabilities"]["image"].as_bool() == Some(true), Ordering::Relaxed);
        let cwd = spec.cwd.display().to_string();
        let mcp = servers(spec);
        let earlier = match &spec.session {
            Some(id) => Some(id.clone()),
            None if spec.resume_latest && caps["sessionCapabilities"]["list"].is_object() => {
                latest_session(link, &spec.cwd)?
            }
            None => None,
        };
        let loads = caps["loadSession"].as_bool() == Some(true);
        let resumes = caps["sessionCapabilities"]["resume"].is_object();
        self.picks_up.store(loads || resumes, Ordering::Relaxed);
        if let Some(id) = earlier.as_deref().filter(|_| loads) {
            link.begin_history();
            let load = with_meta(json!({"sessionId": id, "cwd": cwd, "mcpServers": mcp}), spec);
            let loaded = wait(&link.rpc.request("session/load", load), Some(SETUP_TIMEOUT));
            link.end_history(loaded.is_ok());
            match loaded {
                Ok(loaded) => {
                    link.set_session(id);
                    return pick_model(link, spec, id, &loaded, false);
                }
                // Signing in comes first: the session is picked up after.
                Err(failure) if wants_login(&failure) => return Err(failure),
                Err(_) => {}
            }
        }
        // Picks the session up without replaying it: the only way some agents offer (DeepSeek Harness), and the
        // next try when replaying it failed.
        if let Some(id) = earlier.as_deref().filter(|_| resumes) {
            let resume = with_meta(json!({"sessionId": id, "cwd": cwd, "mcpServers": mcp}), spec);
            match wait(&link.rpc.request("session/resume", resume), Some(SETUP_TIMEOUT)) {
                Ok(resumed) => {
                    link.set_session(id);
                    return pick_model(link, spec, id, &resumed, false);
                }
                Err(failure) if wants_login(&failure) => return Err(failure),
                Err(_) => {}
            }
        }
        if spec.require_session {
            return Err(crate::not_picked_up());
        }
        let new = with_meta(json!({"cwd": cwd, "mcpServers": mcp}), spec);
        let created = wait(&link.rpc.request("session/new", new), Some(SETUP_TIMEOUT))?;
        let id = created["sessionId"]
            .as_str()
            .ok_or_else(|| Failure::Rejected(RpcError { code: 0, message: "no sessionId".into() }))?;
        link.set_session(id);
        pick_model(link, spec, id, &created, true)?;
        link.first_prompt(spec);
        Ok(())
    }
}

/// The models a session offers, as the reply opening it lists them: the session's `models` (the ids some agents also
/// take in the terminal, as Antigravity), or else its `configOptions` of the model category.
fn session_models(session: &Value) -> Vec<ModelInfo> {
    let info = |id: &Value, name: &Value, description: &Value, current: &Value| {
        Some(ModelInfo {
            id: id.as_str()?.to_string(),
            name: name.as_str().unwrap_or_default().to_string(),
            description: description.as_str().unwrap_or_default().to_string(),
            default: !current.is_null() && id == current,
            ..ModelInfo::default()
        })
    };
    let models = &session["models"];
    let available = models["availableModels"].as_array().map(Vec::as_slice).unwrap_or_default();
    if !available.is_empty() {
        let current = &models["currentModelId"];
        return available.iter().filter_map(|m| info(&m["modelId"], &m["name"], &m["description"], current)).collect();
    }
    let Some(option) = model_option(session) else { return Vec::new() };
    let current = &option["currentValue"];
    select_options(option).filter_map(|o| info(&o["value"], &o["name"], &o["description"], current)).collect()
}

/// The model and thinking level a session is on, as the reply opening it (or changing an option) says.
fn current(session: &Value) -> ModelSelection {
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let level = session["configOptions"].as_array().into_iter().flatten().find(|o| o["category"] == "thought_level");
    ModelSelection {
        model: text(&session["models"]["currentModelId"]).or_else(|| text(&model_option(session)?["currentValue"])),
        effort: level.and_then(|o| text(&o["currentValue"])).filter(|level| level != "default"),
    }
}

/// The session's config option choosing the model.
fn model_option(session: &Value) -> Option<&Value> {
    let options = session["configOptions"].as_array()?;
    options.iter().find(|o| o["category"] == "model" && o["type"] == "select")
}

/// A select option's values, also those in groups.
fn select_options(option: &Value) -> impl Iterator<Item = &Value> {
    let options = option["options"].as_array().map(Vec::as_slice).unwrap_or_default();
    options.iter().flat_map(|o| match o["options"].as_array() {
        Some(group) => group.iter().collect::<Vec<_>>(),
        None => vec![o],
    })
}

/// Lists the models the session offers, then sets the one asked for: as a config option where it is one, or as the
/// session's model. A rejected choice leaves it on its own. A session picked up again (`created`
/// false) whose reply lists no models says nothing of them: it may still be on the one set when it was made.
fn pick_model(link: &Link, spec: &Spec, session: &str, reply: &Value, created: bool) -> Result<(), Failure> {
    let mut offered = session_models(reply);
    if offered.is_empty() && !created {
        return Ok(());
    }
    if !created {
        // What it is on is the session's own by now, not what a new one starts with.
        offered.iter_mut().for_each(|m| m.default = false);
    }
    link.models(offered);
    link.inner().in_use = current(reply);
    let Some(model) = &spec.model else { return Ok(()) };
    // Prefer the setting that advertised this id. An incomplete picker can still accept a custom id.
    let listed = reply["models"]["availableModels"]
        .as_array()
        .is_some_and(|list| list.iter().any(|m| m["modelId"] == model.as_str()));
    let option = model_option(reply).filter(|o| !listed || select_options(o).any(|v| v["value"] == model.as_str()));
    let request = match option {
        Some(option) => link.rpc.request(
            "session/set_config_option",
            json!({"sessionId": session, "configId": option["id"], "value": model}),
        ),
        None => link.rpc.request("session/set_model", json!({"sessionId": session, "modelId": model})),
    };
    match wait(&request, Some(SETUP_TIMEOUT)) {
        Err(reason) if wants_login(&reason) => return Err(reason),
        Err(Failure::Rejected(_)) => link.model_refused(model),
        Err(reason) => return Err(reason),
        // Another model may have another level: only what the reply says of it.
        Ok(set) => {
            let effort = current(&set).effort;
            link.inner().in_use = ModelSelection { model: Some(model.clone()), effort };
        }
    }
    Ok(())
}

/// What the user says. Agents that don't take images get their paths, to open the files themselves.
fn content(message: &Outgoing, images: bool) -> Result<Vec<Value>, String> {
    if !images {
        return Ok(vec![json!({"type": "text", "text": message.text_with_paths()})]);
    }
    let images = message
        .inline_images()?
        .into_iter()
        .map(|(mime, data)| json!({"type": "image", "mimeType": mime, "data": data}));
    let text = Some(message.text.trim()).filter(|t| !t.is_empty()).map(|text| json!({"type": "text", "text": text}));
    Ok(text.into_iter().chain(images).collect())
}

/// The latest session in this folder; none when it can't tell, unless it wants the user to sign in first.
fn latest_session(link: &Link, cwd: &Path) -> Result<Option<String>, Failure> {
    let request = link.rpc.request("session/list", json!({"cwd": cwd.display().to_string()}));
    let list = match wait(&request, Some(SETUP_TIMEOUT)) {
        Ok(list) => list,
        Err(failure) if wants_login(&failure) => return Err(failure),
        Err(_) => return Ok(None),
    };
    let Some(sessions) = list["sessions"].as_array() else { return Ok(None) };
    let mut sessions: Vec<&Value> = sessions.iter().collect();
    sessions.sort_by(|a, b| b["updatedAt"].as_str().cmp(&a["updatedAt"].as_str()));
    Ok(sessions.first().and_then(|s| s["sessionId"].as_str()).map(str::to_string))
}

/// `session/update` 的 `update`。你说的话只在重放以前的对话时记（见 `Conversation::replaying`）。
fn update(c: &mut Conversation, update: &Value) {
    match update["sessionUpdate"].as_str().unwrap_or_default() {
        kind @ ("agent_message_chunk" | "user_message_chunk") => {
            let content = &update["content"];
            if content["type"].as_str() == Some("text") {
                let text = content["text"].as_str().unwrap_or_default();
                c.text(kind == "user_message_chunk", update["messageId"].as_str(), text);
            }
        }
        "agent_thought_chunk" => c.thinks(update["content"]["text"].as_str().unwrap_or_default()),
        "tool_call" | "tool_call_update" => tool(c, update),
        _ => {}
    }
}

/// `tool_call` 或 `tool_call_update`：只有出现的字段才换掉原来的。
fn tool(c: &mut Conversation, update: &Value) {
    let Some(id) = update["toolCallId"].as_str() else { return };
    c.tool(id, |tool| {
        let text = |key: &str| update[key].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        if let Some(kind) = text("kind") {
            tool.kind = kind;
        }
        if let Some(title) = text("title") {
            tool.title = title;
        }
        if let Some(status) = text("status") {
            tool.status = status;
        }
        if update["rawInput"].as_object().is_some_and(|input| !input.is_empty()) {
            tool.input = update["rawInput"].clone();
        }
        if let Some(content) = update["content"].as_array().filter(|c| !c.is_empty()) {
            let texts = content.iter().filter_map(|c| c["content"]["text"].as_str());
            tool.output = texts.collect::<Vec<_>>().join("\n");
            let diffs = content.iter().filter(|c| c["type"] == "diff");
            let files: Vec<FilePatch> = diffs
                .filter_map(|d| {
                    let patch = detail::patch(d["oldText"].as_str().unwrap_or_default(), d["newText"].as_str()?);
                    Some(FilePatch { path: d["path"].as_str()?.to_string(), patch })
                })
                .collect();
            if !files.is_empty() {
                tool.files = files;
            }
        }
        if let Some(path) = update["locations"].get(0).and_then(|l| l["path"].as_str()) {
            tool.location = Some(path.to_string());
        }
    });
}

/// 请求授权的那个工具：用什么、对什么（命令、文件）。
fn permission(c: &mut Conversation, tool_call: &Value) -> (String, String) {
    tool(c, tool_call);
    let id = tool_call["toolCallId"].as_str().unwrap_or_default();
    c.describe_tool(id)
        .unwrap_or_else(|| (tool_name("", tool_call["title"].as_str().unwrap_or_default()), String::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Entry;

    /// Duolo's instructions go with every way of opening a session; without them the params stay as they were.
    #[test]
    fn sessions_open_with_the_specs_meta() {
        let params = json!({"cwd": "/w", "mcpServers": []});
        assert_eq!(with_meta(params.clone(), &Spec::default()), params);
        let meta = json!({"antigravity": {"systemPrompt": {"append": "You are Duolo Bot."}}});
        let spec = Spec { session_meta: Some(meta.clone()), ..Spec::default() };
        assert_eq!(with_meta(params, &spec)["_meta"], meta);
    }

    #[test]
    fn session_servers_use_only_the_writer_bridge_environment() {
        use duolo_core::tools::{PORT_ENV, SESSION_ENV};
        let mut spec = Spec {
            tool_bridge: Some(("a path/desktop".into(), vec!["acme.stats".into()])),
            env: vec![("SECRET".into(), "private".into()), (PORT_ENV.into(), "1234".into())],
            ..Default::default()
        };
        assert!(servers(&spec).is_empty());
        spec.env.push((SESSION_ENV.into(), "token".into()));
        let list = servers(&spec);
        assert_eq!(list[0]["name"], "acme_stats");
        assert_eq!(list[0]["args"], json!(["__cli", "tool", "mcp", "acme.stats"]));
        assert_eq!(list[0]["env"].as_array().unwrap().len(), 2);
        assert_eq!(list[0]["env"][1]["value"], "token");
        assert!(!json!(list).to_string().contains("private"));
    }

    /// 录下来的真实会话里 Agent 发来的 `session/update`。
    fn updates(fixture: &str) -> Vec<Value> {
        fixture
            .lines()
            .filter_map(|l| l.strip_prefix("<< "))
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|m| m["method"] == "session/update")
            .map(|m| m["params"]["update"].clone())
            .collect()
    }

    fn without_detail(entry: &mut Entry) -> Option<crate::ToolDetail> {
        let Entry::Tool { detail, .. } = entry else { return None };
        detail.take().map(|d| *d)
    }

    const OPENCODE: &str = include_str!("../tests/fixtures/opencode-1.19.6.txt");

    #[test]
    fn images_go_inline_when_the_agent_takes_them() {
        let message = crate::with_png("Why is this red?");
        let inline = content(&message, true).unwrap();
        assert_eq!(inline[1], json!({"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="}));
        let path = message.images[0].path.display().to_string();
        let paths = content(&message, false).unwrap();
        assert_eq!(paths, [json!({"type": "text", "text": format!("Why is this red?\n{path}")})]);
        std::fs::remove_file(&message.images[0].path).unwrap();
        assert!(content(&message, true).is_err());
    }

    #[test]
    fn real_session_becomes_a_conversation() {
        let all = updates(OPENCODE);
        // 前一半是这一轮，后一半是 session/load 重放的同一段对话。
        let replay_from = all.iter().position(|u| u["sessionUpdate"] == "user_message_chunk").unwrap();
        let mut live = Conversation::new(Path::new("/work/demo"));
        let mut drafts = Vec::new();
        for u in &all[..replay_from] {
            update(&mut live, u);
            drafts.push(live.draft());
        }
        live.finish_turn();
        let mut turn = live.take();
        assert!(turn.iter().any(|e| matches!(e, Entry::Thought(_))));
        turn.retain(|e| !matches!(e, Entry::Thought(_)));
        let details: Vec<_> = turn.iter_mut().filter_map(without_detail).collect();
        assert_eq!(details[0].files, [FilePatch { path: "hello.txt".into(), patch: "+hi\n".into() }]);
        assert!(details[1].input.contains("ls") && details[1].output.contains("README.md"), "{details:?}");
        assert_eq!(
            turn,
            vec![
                Entry::Tool { tool: "Edit".into(), target: "hello.txt".into(), detail: None },
                Entry::Tool { tool: "Bash".into(), target: "ls".into(), detail: None },
                Entry::Agent("`ls` lists `hello.txt` and `README.md`.".into()),
            ]
        );
        assert!(drafts.iter().any(|d| d.thinking), "先在想");
        assert!(drafts.iter().any(|d| d.tool == Some(("Bash".into(), "ls".into()))), "在跑命令");
        assert!(drafts.iter().any(|d| d.text == "`ls` lists `"), "话是一点点写出来的");

        let mut replay = Conversation::new(Path::new("/work/demo"));
        replay.replaying = true;
        for u in &all[replay_from..] {
            update(&mut replay, u);
        }
        replay.finish_turn();
        let mut history = replay.take();
        history.retain(|e| !matches!(e, Entry::Thought(_)));
        assert_eq!(history.iter_mut().filter_map(without_detail).count(), 2);
        assert_eq!(
            history[0],
            Entry::User(
                "Create a file hello.txt containing 'hi', then run `ls` and tell me the result in one sentence.".into()
            )
        );
        assert_eq!(history[1..], turn[..], "重放出来的和当时记下的一样，才能去重");
    }

    #[test]
    fn user_words_are_not_recorded_twice() {
        let mut c = Conversation::default();
        update(&mut c, &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "hi"}}));
        update(&mut c, &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hello"}}));
        update(&mut c, &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": " there"}}));
        update(&mut c, &json!({"sessionUpdate": "plan", "entries": []}));
        update(&mut c, &json!({"sessionUpdate": "something_new"}));
        c.finish_turn();
        assert_eq!(c.take(), vec![Entry::Agent("Hello there".into())], "发出去的话由发送的一方记");
    }

    #[test]
    fn permission_names_the_command() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        let call = json!({"toolCallId": "t1", "title": "pnpm test", "kind": "execute", "rawInput": {"command": "pnpm test\n--watch"}});
        assert_eq!(permission(&mut c, &call), ("Bash".into(), "pnpm test".into()));
        let unknown = json!({"toolCallId": "t2", "title": "mcp lookup"});
        assert_eq!(permission(&mut c, &unknown), ("mcp".into(), String::new()));
    }

    /// Copilot names the program to sign in with; an agent-run method has none.
    #[test]
    fn ways_to_sign_in() {
        let spec = Spec { program: "npx".into(), args: vec!["-y".into(), "pi-acp".into()], ..Spec::default() };
        let methods = json!([
            {"id": "copilot-login", "name": "Log in with Copilot CLI", "description": "Run `copilot login`",
             "_meta": {"terminal-auth": {"command": "/opt/copilot", "args": ["login"], "env": {"A": "1"}}}},
            {"id": "pi", "name": "Pi", "type": "terminal", "args": ["--terminal-login"]},
            {"id": "oauth", "name": "Log in with Google"},
            {"name": "no id"}
        ]);
        let found = logins(&methods, &spec);
        assert_eq!(found.len(), 3);
        let copilot = found[0].terminal.as_ref().unwrap();
        assert_eq!(
            (copilot.program.as_str(), copilot.args.as_slice()),
            ("/opt/copilot", ["login".to_string()].as_slice())
        );
        assert_eq!(copilot.env, [("A".to_string(), "1".to_string())]);
        assert_eq!(found[1].terminal.as_ref().unwrap().args, ["-y", "pi-acp", "--terminal-login"]);
        assert!(found[2].terminal.is_none());
    }
}
