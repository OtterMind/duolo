//! Pi's JSONL RPC. The command response acknowledges a prompt. Only agent_settled ends a model
//! turn, since retries and compaction can follow agent_end. Extension commands can instead finish
//! inside the prompt request, including any dialogs they open.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use duolo_core::models::ModelInfo;
use duolo_core::{t, FormAnswer, Question, QuestionOption, TextInput};
use serde_json::{json, Value};

use crate::conversation::Conversation;
use crate::rpc::{lock, wait, Failure, Incoming, RpcError};
use crate::{Ask, Asked, CommandInfo, Driver, FormReply, Link, Outgoing, PendingAsk, Spec, SETUP_TIMEOUT};

#[derive(Default)]
pub(crate) struct Pi {
    // A failed attempt can be retried automatically. Only surface the final failure.
    error: Mutex<Option<String>>,
    commands: Asked,
    stats: Asked,
}

impl Driver for Pi {
    fn open(&self, link: &Link, spec: &Spec) -> Result<(), Failure> {
        let state = wait(&link.rpc.request("get_state", json!({})), Some(SETUP_TIMEOUT))?;
        let Some(id) = state["sessionId"].as_str().filter(|id| !id.is_empty()) else {
            return Err(Failure::Rejected(RpcError { code: 0, message: t("error.agentNotRunning") }));
        };
        let resuming = spec.session.is_some() || spec.resume_latest;
        if spec.session.as_deref().is_some_and(|wanted| wanted != id) || (spec.require_session && !resuming) {
            return Err(crate::not_picked_up());
        }
        if resuming {
            // --session-id can silently create a new session with the requested id.
            let history = wait(&link.rpc.request("get_messages", json!({})), Some(SETUP_TIMEOUT))?;
            let messages =
                history["messages"].as_array().filter(|ms| !ms.is_empty()).ok_or_else(crate::not_picked_up)?;
            link.begin_history();
            link.conversation(|c| {
                for message in messages {
                    record(c, message);
                }
            });
            link.end_history(true);
        }
        link.set_session(id);
        if let Some(model) = &spec.model {
            let selected = model.split_once('/').is_some_and(|(provider, name)| {
                let params = json!({"provider":provider, "modelId":name});
                wait(&link.rpc.request("set_model", params), Some(SETUP_TIMEOUT)).is_ok()
            });
            if !selected {
                link.model_refused(model);
            }
        }
        if !resuming {
            link.first_prompt(spec);
        }
        Ok(())
    }

    fn list_models(&self, link: &Link, _: &Spec) -> Result<Vec<ModelInfo>, Failure> {
        let data = wait(&link.rpc.request("get_available_models", json!({})), Some(SETUP_TIMEOUT))?;
        Ok(data["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|model| {
                let provider = model["provider"].as_str().filter(|v| !v.is_empty())?;
                let id = model["id"].as_str().filter(|v| !v.is_empty())?;
                Some(ModelInfo {
                    name: model["name"].as_str().unwrap_or_default().into(),
                    ..ModelInfo::new(format!("{provider}/{id}"))
                })
            })
            .collect())
    }

    fn prompt(&self, link: &Link, message: &Outgoing) -> Result<(), String> {
        *lock(&self.error) = None;
        let mut params = json!({"message":message.text});
        if !message.images.is_empty() {
            let images: Vec<_> = message
                .inline_images()?
                .into_iter()
                .map(|(mime, data)| json!({"type":"image","mimeType":mime,"data":data}))
                .collect();
            params["images"] = json!(images);
        }
        link.sent(message);
        // A command may wait indefinitely for its own interactive extension before acknowledging.
        match wait(&link.rpc.request("prompt", params), None) {
            // Earlier versions report whether a model was invoked instead of a disposition.
            Ok(data) if data["disposition"] == "handled" || data["agentInvoked"] == false => Ok(()),
            Ok(_) => link.wait_turn(self),
            Err(Failure::Rejected(err)) => Err(err.message),
            Err(_) => Err(t("error.agentNotRunning")),
        }
    }

    fn look_up_commands(&self, link: &Link) -> bool {
        match self.commands.once(|| link.rpc.request("get_commands", json!({}))) {
            Err(()) => return true,
            Ok(Some(listed)) => {
                let list = listed["commands"].as_array().into_iter().flatten();
                let command = |c: &Value| {
                    Some(CommandInfo {
                        name: format!("/{}", c["name"].as_str()?),
                        description: c["description"].as_str().unwrap_or_default().into(),
                        ..CommandInfo::default()
                    })
                };
                link.commands(list.filter_map(command).collect());
            }
            Ok(None) => {}
        }
        false
    }

    fn look_up_context(&self, link: &Link) {
        if let Ok(Some(stats)) = self.stats.answer() {
            let usage = &stats["contextUsage"];
            link.context(usage["tokens"].as_u64().unwrap_or_default(), usage["contextWindow"].as_u64());
        }
    }

    fn interrupt(&self, link: &Link) {
        link.rpc.send(json!({"type":"abort"}));
    }

    fn incoming(&self, link: &Link, message: Incoming) {
        let (event, data) = match message {
            Incoming::Request { id, method, params } => return dialog(link, id, &method, &params),
            Incoming::Notification { method, params } => (method, params),
        };
        match event.as_str() {
            "agent_start" => *lock(&self.error) = None,
            "message_update" => {
                let part = &data["assistantMessageEvent"];
                link.conversation(|c| match part["type"].as_str() {
                    Some("text_delta") => c.text(false, Some("assistant"), part["delta"].as_str().unwrap_or_default()),
                    Some("thinking_start") => c.think(),
                    Some("thinking_delta") => c.thinks(part["delta"].as_str().unwrap_or_default()),
                    _ => {}
                });
            }
            "message_end" => {
                let message = &data["message"];
                if message["role"] == "assistant" {
                    *lock(&self.error) = message["errorMessage"].as_str().map(str::to_owned);
                    link.conversation(|c| record(c, message));
                }
            }
            "tool_execution_start" | "tool_execution_end" => {
                let Some(id) = data["toolCallId"].as_str() else { return };
                link.conversation(|c| {
                    c.tool(id, |tool| {
                        if let Some(name) = data["toolName"].as_str() {
                            tool.title = name.into();
                        }
                        if event == "tool_execution_start" {
                            tool.input = data["args"].clone();
                        } else {
                            let content = data["result"]["content"].as_array().into_iter().flatten();
                            tool.output = content.filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
                            tool.status = if data["isError"] == true { "failed" } else { "completed" }.into();
                        }
                    })
                });
            }
            "compaction_end" if data["aborted"] != true && data["errorMessage"].is_null() => {
                link.conversation(Conversation::compacted);
            }
            "auto_retry_end" => *lock(&self.error) = data["finalError"].as_str().map(str::to_owned),
            "agent_settled" => {
                let error = lock(&self.error).take().filter(|_| data["aborted"] != true);
                link.inner().asks.clear();
                link.end_turn(error.map_or(Ok(()), Err));
                self.stats.ask(link.rpc.request("get_session_stats", json!({})));
            }
            _ => {}
        }
    }
}

/// A completed message supersedes its streamed text. History has toolCall blocks, live turns
/// instead have tool_execution events with the same ids.
fn record(c: &mut Conversation, message: &Value) {
    let user = match message["role"].as_str() {
        Some("user") if c.replaying => true,
        Some("assistant") => false,
        _ => return,
    };
    let content = &message["content"];
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    let text = content.as_str().map(str::to_owned).unwrap_or_else(|| {
        blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")
    });
    if user {
        c.text(true, None, &text);
    } else if !text.is_empty() {
        c.said(Some("assistant"), &text);
    }
    if c.replaying {
        for block in blocks.iter().filter(|b| b["type"] == "toolCall") {
            let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else { continue };
            c.tool(id, |tool| {
                tool.title = name.into();
                tool.input = block["arguments"].clone();
                tool.status = "completed".into();
            });
        }
        c.finish_turn();
    }
}

fn dialog(link: &Link, request: Value, method: &str, params: &Value) {
    let cancel = json!({"cancelled":true});
    let title = params["title"].as_str().unwrap_or_default();
    let message = params["message"].as_str().unwrap_or_default();
    let mut ask = Ask { id: 0, tool: title.into(), target: message.into(), options: vec![], questions: vec![] };
    let mut answers = Vec::new();
    let mut form = None;
    match method {
        "confirm" => {
            // A confirmation can be any question, including a destructive operation. Never auto-accept it.
            ask.options = vec![t("chat.allow"), t("chat.deny")];
            answers = vec![json!({"confirmed":true}), json!({"confirmed":false})];
        }
        "select" | "input" | "editor" => {
            let question = [title, message].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
            let mut q = Question { question, ..Default::default() };
            if method == "select" {
                let Some(labels) = params["options"].as_array().filter(|a| !a.is_empty()) else {
                    return link.rpc.respond(request, cancel);
                };
                for label in labels {
                    let Some(label) = label.as_str() else { return link.rpc.respond(request, cancel) };
                    q.options.push(QuestionOption { label: label.into(), ..Default::default() });
                }
                let labels = labels.clone();
                form = Some(FormReply(Box::new(move |a: &[FormAnswer]| json!({"value":labels[a[0].picked[0]]}))));
            } else {
                q.text_input = Some(TextInput {
                    multiline: method == "editor",
                    prefill: params["prefill"].as_str().unwrap_or_default().into(),
                    placeholder: params["placeholder"].as_str().unwrap_or_default().into(),
                });
                form = Some(FormReply(Box::new(|a: &[FormAnswer]| json!({"value":a[0].text}))));
            }
            ask.questions.push(q);
        }
        // Notifications and UI decoration need no response.
        _ => return,
    }
    let expires = params["timeout"]
        .as_u64()
        .filter(|&ms| ms > 0)
        .and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms)));
    let mut inner = link.inner();
    if inner.asks.iter().any(|a| a.request == request) {
        return;
    }
    if inner.asks.len() >= 32 {
        return link.rpc.respond(request, cancel);
    }
    inner.next_ask += 1;
    ask.id = inner.next_ask;
    inner.asks.push_back(PendingAsk { ask, request, answers, cancel, allow: None, form, expires });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{Framing, Rpc};

    #[test]
    fn dialogs_queue_once_and_skip_expired_requests() {
        let (out, sent) = std::sync::mpsc::channel();
        let link = Link { rpc: Rpc::new(out, Framing::Pi), shared: Default::default(), deliver: Box::new(|_| {}) };
        link.inner().permission = duolo_core::Permission::Full;
        for _ in 0..2 {
            dialog(&link, json!("a"), "confirm", &json!({"title":"Continue?"}));
        }
        dialog(&link, json!("b"), "input", &json!({"title":"Name", "timeout":10000}));
        dialog(&link, json!("c"), "editor", &json!({"title":"Draft", "prefill":"  one\ntwo"}));
        {
            let mut inner = link.inner();
            assert_eq!(inner.asks.len(), 3);
            let confirm = inner.asks.pop_front().unwrap();
            assert!(confirm.allow.is_none());
            assert_eq!(confirm.answers[1], json!({"confirmed":false}));
            assert!(inner.asks[0].expires.is_some());
            inner.asks[0].expires = Some(Instant::now());
        }
        let edit = link.inner().asks.pop_front().unwrap();
        assert_eq!(edit.request, "c");
        let input = edit.ask.questions[0].text_input.as_ref().unwrap();
        assert!(input.multiline);
        assert_eq!(input.prefill, "  one\ntwo");
        assert_eq!((edit.form.unwrap().0)(&[FormAnswer::default()]), json!({"value":""}));
        assert!(sent.try_recv().is_err());
        dialog(&link, json!("d"), "select", &json!({"options":[]}));
        let reply: Value = serde_json::from_str(&sent.try_recv().unwrap()).unwrap();
        assert_eq!(reply, json!({"type":"extension_ui_response","id":"d","cancelled":true}));
    }
}
