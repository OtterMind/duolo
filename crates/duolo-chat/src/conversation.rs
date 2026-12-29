//! What a session holds: each protocol turns the messages it gets into the few changes here (a bit more of a passage,
//! thinking, a tool starting or done), which make up the conversation (what the user and the agent said, tool calls),
//! the passage being written, and the subagents and commands running in the background.

use std::path::Path;

use serde_json::Value;

use crate::detail::{FilePatch, ToolDetail, ToolStep};
use crate::{BackgroundTask, Draft, Entry};

/// Most characters kept of one stretch of thinking, and shown of the one going on.
const THOUGHT: usize = 8_000;
const THOUGHT_SHOWN: usize = 600;

#[derive(Debug, Default)]
pub(crate) struct Conversation {
    /// 任务目录：工具的路径在它下面时去掉这一段。
    cwd: String,
    /// 重放以前的对话时为真：这时你说的话也要记下来；平时你说的话由发送的一方记。
    pub replaying: bool,
    /// 正在拼的一段话。
    pending: Option<Pending>,
    tools: Vec<ToolCall>,
    thinking: bool,
    /// What it thinks, for agents that tell.
    thought: String,
    done: Vec<Entry>,
    /// Running apart from the turn, which may end before them.
    background: Vec<Background>,
    /// Calls recorded earlier that have more to them now (a subagent that is done).
    details: Vec<ToolDetail>,
}

#[derive(Debug)]
struct Background {
    task: BackgroundTask,
    /// The agent's id of the call that started it.
    tool: String,
    /// What the agent calls it by when it tells what it does: the call's id, or the subagent's own.
    name: String,
    detail: ToolDetail,
}

#[derive(Debug)]
struct Pending {
    user: bool,
    id: Option<String>,
    text: String,
    /// Where in `text` the last piece that came begins (see [`Conversation::cut_error`]).
    last_piece: usize,
}

/// 一次工具调用。`kind` 是 ACP 的工具种类，没有时用 `title` 的第一个词当工具名（见 [`tool_name`]）。
#[derive(Debug, Default)]
pub(crate) struct ToolCall {
    id: String,
    pub kind: String,
    pub title: String,
    /// 参数：从里面找路径、命令（见 [`target_of`]）。
    pub input: Value,
    pub location: Option<String>,
    pub output: String,
    pub files: Vec<FilePatch>,
    /// What the subagent it started did, once that is done.
    steps: Vec<ToolStep>,
    /// Duolo's number for it ([`ToolDetail::id`]).
    call: String,
    /// `completed`、`failed` 时记下来。
    pub status: String,
    recorded: bool,
}

impl Conversation {
    pub fn new(cwd: &Path) -> Self {
        Self { cwd: cwd.display().to_string(), ..Self::default() }
    }

    /// 一段话又写了一点。`id` 不同就是另一段；没有 `id` 时接在同一个人正在说的话后面。
    pub fn text(&mut self, user: bool, id: Option<&str>, chunk: &str) {
        self.stop_thinking();
        let same = self.pending.as_ref().is_some_and(|p| p.user == user && (id.is_none() || p.id.as_deref() == id));
        if !same {
            self.flush();
            self.pending = Some(Pending { user, id: id.map(str::to_string), text: String::new(), last_piece: 0 });
        }
        if let Some(pending) = &mut self.pending {
            pending.last_piece = pending.text.len();
            pending.text.push_str(chunk);
        }
    }

    /// The turn is over: when the last piece of what the agent said begins with one of `errors`, takes it out of the
    /// conversation and returns it. Only a piece of its own, one line after an empty one: the same words within what the
    /// model writes stay.
    pub fn cut_error(&mut self, errors: &[String]) -> Option<String> {
        let pending = self.pending.as_mut().filter(|p| !p.user)?;
        let piece = &pending.text[pending.last_piece..];
        let error = piece.trim().to_string();
        if !piece.starts_with("\n\n") || error.contains('\n') {
            return None;
        }
        if !errors.iter().any(|start| error.starts_with(start.as_str())) {
            return None;
        }
        pending.text.truncate(pending.last_piece);
        Some(error)
    }

    /// The agent finished a passage, `text` being all of it: it replaces the one being streamed when that is this
    /// passage. A streamed passage without an id is this one when `text` starts with it (Claude Code gives its
    /// pieces no id with some API providers, DeepSeek's among them, and the reply would show twice).
    pub fn said(&mut self, id: Option<&str>, text: &str) {
        self.stop_thinking();
        let same = self.pending.as_ref().is_some_and(|p| {
            !p.user && ((id.is_some() && p.id.as_deref() == id) || (p.id.is_none() && text.starts_with(&p.text)))
        });
        if !same {
            self.flush();
        }
        self.pending = Some(Pending { user: false, id: id.map(str::to_string), text: text.to_string(), last_piece: 0 });
        self.flush();
    }

    /// Whether what it is streaming as thinking so far is exactly `text`.
    pub fn thinking_is(&self, text: &str) -> bool {
        self.thinking && self.thought.trim() == text.trim()
    }

    pub fn think(&mut self) {
        self.flush();
        self.thinking = true;
    }

    /// Some more of what it thinks.
    pub fn thinks(&mut self, chunk: &str) {
        self.think();
        self.thought.push_str(chunk);
    }

    fn stop_thinking(&mut self) {
        self.thinking = false;
        let thought = std::mem::take(&mut self.thought);
        if !thought.trim().is_empty() {
            self.done.push(Entry::Thought(duolo_core::text::truncate_chars(thought.trim(), THOUGHT)));
        }
    }

    /// The agent summed up the conversation so far to make room.
    pub fn compacted(&mut self) {
        self.flush();
        self.stop_thinking();
        self.done.push(Entry::Compacted);
    }

    /// 工具调用开始或者有变化：`change` 只改有的字段。结束（完成、失败）时记下来。
    pub fn tool(&mut self, id: &str, change: impl FnOnce(&mut ToolCall)) {
        self.flush();
        self.stop_thinking();
        let index = match self.tools.iter().position(|t| t.id == id) {
            Some(i) => i,
            None => {
                let call = uuid::Uuid::new_v4().simple().to_string();
                self.tools.push(ToolCall { id: id.to_string(), call, ..ToolCall::default() });
                self.tools.len() - 1
            }
        };
        change(&mut self.tools[index]);
        if matches!(self.tools[index].status.as_str(), "completed" | "failed") {
            self.record_tool(index);
        }
    }

    /// 这个工具用什么、对什么（命令、文件）；没见过时为 None。
    pub fn describe_tool(&self, id: &str) -> Option<(String, String)> {
        self.tools.iter().find(|t| t.id == id).map(|t| self.describe(t))
    }

    /// 一轮结束（回复了、会话重放完了）：写到一半的都算写完。
    pub fn finish_turn(&mut self) {
        self.flush();
        self.stop_thinking();
        for i in 0..self.tools.len() {
            self.record_tool(i);
        }
        self.tools.clear();
    }

    /// 写完的对话，取一次就清空。
    pub fn take(&mut self) -> Vec<Entry> {
        std::mem::take(&mut self.done)
    }

    /// Calls recorded earlier that have more to them now, once each.
    pub fn take_details(&mut self) -> Vec<ToolDetail> {
        std::mem::take(&mut self.details)
    }

    /// `task` runs in the background, started by the agent's call `tool`.
    pub fn background(&mut self, tool: &str, task: BackgroundTask) {
        self.background_as(tool, tool, task);
    }

    /// The same for one of several a call starts: `name` is what [`Conversation::subagent`] knows it by.
    pub fn background_as(&mut self, tool: &str, name: &str, mut task: BackgroundTask) {
        if self.background.iter().any(|b| b.task.id == task.id) {
            return;
        }
        let from = self.tools.iter().find(|t| t.id == tool);
        let detail = from.map(|t| self.detail(t)).unwrap_or_default();
        task.call.clone_from(&detail.id);
        self.background.push(Background { task, tool: tool.to_string(), name: name.to_string(), detail });
    }

    /// The background task `id` goes on: what it does now, and how many tools it used so far.
    pub fn background_goes_on(&mut self, id: &str, doing: &str, tools: Option<u32>) {
        let Some(running) = self.background.iter_mut().find(|b| b.task.id == id) else { return };
        running.task.doing = short(doing);
        running.task.tools = tools.unwrap_or(running.task.tools);
    }

    /// The background task `id` can be stopped from now on.
    pub fn background_stoppable(&mut self, id: &str) {
        if let Some(running) = self.background.iter_mut().find(|b| b.task.id == id) {
            running.task.stoppable = true;
        }
    }

    /// What the subagent `of` did, or said when `name` is empty.
    pub fn subagent(&mut self, of: &str, name: &str, target: &str) {
        let target = if name.is_empty() { target.to_string() } else { self.relative(&short(target)) };
        let Some(running) = self.background.iter_mut().find(|b| b.name == of) else { return };
        running.detail.step(name, &target);
        if !name.is_empty() {
            running.task.tools += 1;
            running.task.doing = format!("{name} {target}").trim().to_string();
        }
    }

    /// The background task `id` ended, `summary` being what it came to.
    pub fn background_ended(&mut self, id: &str, failed: bool, summary: &str) {
        let Some(at) = self.background.iter().position(|b| b.task.id == id) else { return };
        let Background { mut detail, tool, .. } = self.background.remove(at);
        if let Some(call) = self.tools.iter_mut().find(|t| t.id == tool && !t.recorded) {
            // The call waits for it, and its result is still to come.
            call.steps = detail.steps;
            return;
        }
        // The call's own result only says that it runs in the background.
        if !summary.trim().is_empty() {
            detail.output = summary.to_string();
        }
        detail.failed = failed;
        if !detail.id.is_empty() {
            self.details.push(detail.trimmed());
        }
    }

    /// Running in the background now.
    pub fn running(&self) -> Vec<BackgroundTask> {
        self.background.iter().map(|b| b.task.clone()).collect()
    }

    /// The background task started by call `call` as far as it got.
    pub fn running_detail(&self, call: &str) -> Option<ToolDetail> {
        self.background.iter().find(|b| b.detail.id == call).map(|b| b.detail.clone().trimmed())
    }

    /// 正在写的话、在想、在用的工具。
    pub fn draft(&self) -> Draft {
        let text = self.pending.as_ref().filter(|p| !p.user).map(|p| p.text.clone()).unwrap_or_default();
        let tool = self.tools.iter().rev().find(|t| !t.recorded).map(|t| self.describe(t));
        let shown = self.thought.char_indices().rev().nth(THOUGHT_SHOWN).map_or(0, |(at, _)| at);
        Draft { text, thinking: self.thinking, thought: self.thought[shown..].trim_start().to_string(), tool }
    }

    /// 拼好的一段话放进写完的对话。
    fn flush(&mut self) {
        let Some(pending) = self.pending.take() else { return };
        let text = pending.text.trim();
        if text.is_empty() {
            return;
        }
        if !pending.user {
            self.done.push(Entry::Agent(text.to_string()));
        } else if self.replaying {
            self.done.push(Entry::User(text.to_string()));
        }
    }

    fn record_tool(&mut self, index: usize) {
        if self.tools[index].recorded {
            return;
        }
        self.tools[index].recorded = true;
        let (tool, target) = self.describe(&self.tools[index]);
        let mut detail = self.detail(&self.tools[index]);
        if let Some(running) = self.background.iter_mut().find(|b| b.tool == self.tools[index].id) {
            detail.steps.append(&mut running.detail.steps);
            running.detail = detail.clone();
        }
        let detail = (!detail.is_empty()).then(|| Box::new(detail.trimmed()));
        self.done.push(Entry::Tool { tool, target, detail });
    }

    fn detail(&self, tool: &ToolCall) -> ToolDetail {
        let command = match &tool.input["command"] {
            Value::String(command) => Some(command.clone()),
            Value::Array(parts) => Some(parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
            _ => None,
        };
        let mut files = tool.files.clone();
        let edits =
            tool.kind == "edit" || matches!(tool.title.as_str(), "Edit" | "MultiEdit" | "Write" | "NotebookEdit");
        if files.is_empty() && edits && tool.status != "failed" {
            files.extend(crate::detail::asked(&tool.input));
        }
        files.retain(|f| !f.patch.is_empty());
        for file in &mut files {
            file.path = self.relative(&file.path);
        }
        let input = match (&tool.input, command) {
            // What was changed says it all.
            _ if !files.is_empty() => String::new(),
            (_, Some(command)) => command,
            (Value::Object(fields), _) if !fields.is_empty() => {
                serde_json::to_string_pretty(&tool.input).unwrap_or_default()
            }
            _ => String::new(),
        };
        ToolDetail {
            id: tool.call.clone(),
            input,
            output: tool.output.clone(),
            files,
            steps: tool.steps.clone(),
            failed: tool.status == "failed",
        }
    }

    /// 工具名（和别的 Agent 的会话记录用同一套：Read、Edit、Bash…）和它的对象（相对任务目录的路径、命令）。
    fn describe(&self, tool: &ToolCall) -> (String, String) {
        let target = target_of(&tool.input).or_else(|| tool.location.clone()).unwrap_or_else(|| {
            if tool.kind.is_empty() {
                String::new()
            } else {
                tool.title.clone()
            }
        });
        (tool_name(&tool.kind, &tool.title), self.relative(&short(&target)))
    }

    fn relative(&self, path: &str) -> String {
        let inside = path.strip_prefix(&self.cwd).and_then(|rest| rest.strip_prefix(['/', '\\']));
        inside.filter(|rest| !rest.is_empty()).unwrap_or(path).to_string()
    }
}

/// ACP 的工具种类换成会话记录里常见的名字；`other` 和没写的用它自己的标题。
pub(crate) fn tool_name(kind: &str, title: &str) -> String {
    let name = match kind {
        "read" => "Read",
        "edit" => "Edit",
        "delete" => "Delete",
        "move" => "Move",
        "search" => "Search",
        "execute" => "Bash",
        "fetch" => "Fetch",
        "think" => "Think",
        _ => title.split_whitespace().next().unwrap_or("Tool"),
    };
    name.to_string()
}

/// What a tool's parameters say it is used on: a path, what to search for, an address, a command.
pub(crate) fn target_of(input: &Value) -> Option<String> {
    for key in ["file_path", "filePath", "path", "notebook_path", "pattern", "url", "query"] {
        if let Some(s) = input[key].as_str().filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
    }
    match &input["command"] {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Array(parts) => Some(parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        _ => None,
    }
}

/// 第一行，最多 160 个字符。
fn short(s: &str) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    duolo_core::text::truncate_chars(line, 160)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn finished_text_replaces_what_was_streamed() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        c.text(false, Some("m1"), "Hel");
        assert_eq!(c.draft().text, "Hel");
        c.said(Some("m1"), "Hello there");
        c.said(Some("m2"), "Second");
        assert_eq!(c.take(), vec![Entry::Agent("Hello there".into()), Entry::Agent("Second".into())]);
    }

    #[test]
    fn streamed_text_without_an_id_is_not_said_twice() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        c.text(false, None, "O");
        c.text(false, None, "K");
        c.said(Some("uuid-1"), "OK");
        c.text(false, None, "Next");
        c.said(Some("uuid-2"), "Something else");
        assert_eq!(
            c.take(),
            vec![Entry::Agent("OK".into()), Entry::Agent("Next".into()), Entry::Agent("Something else".into())]
        );
    }

    #[test]
    fn only_an_error_said_in_one_piece_at_the_end_is_cut() {
        let errors = ["Error: Lost:".to_string()];
        let said = |pieces: &[&str]| {
            let mut c = Conversation::new(Path::new("/work/demo"));
            pieces.iter().for_each(|piece| c.text(false, None, piece));
            let cut = c.cut_error(&errors);
            c.finish_turn();
            (cut, c.take())
        };
        let agent = |text: &str| vec![Entry::Agent(text.into())];
        assert_eq!(said(&["Editing.", "\n\nError: Lost: PING"]), (Some("Error: Lost: PING".into()), agent("Editing.")));
        assert_eq!(said(&["\n\nError: Lost: PING"]), (Some("Error: Lost: PING".into()), vec![]));
        // The model's own words, in pieces as it writes them, or not at the end.
        assert_eq!(said(&["Error:", " Lost: PING"]), (None, agent("Error: Lost: PING")));
        assert_eq!(said(&["Error: Lost: PING", " means"]), (None, agent("Error: Lost: PING means")));
        assert_eq!(said(&["Error: Other"]), (None, agent("Error: Other")));
        assert_eq!(said(&[]), (None, vec![]));
    }

    #[test]
    fn tools_are_recorded_once_when_done() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        c.tool("t1", |t| {
            t.title = "Read".into();
            t.input = json!({"file_path": "/work/demo/src/main.rs"});
        });
        assert_eq!(c.draft().tool, Some(("Read".into(), "src/main.rs".into())));
        c.tool("t1", |t| t.status = "completed".into());
        c.tool("t1", |t| t.status = "completed".into());
        c.finish_turn();
        let [Entry::Tool { tool, target, detail: Some(detail) }] = &c.take()[..] else { panic!("one call") };
        assert_eq!((tool.as_str(), target.as_str()), ("Read", "src/main.rs"));
        assert!(detail.input.contains("/work/demo/src/main.rs") && !detail.id.is_empty());
    }

    /// A subagent outlives the call and the turn that started it: its steps are told once it is done.
    #[test]
    fn a_subagent_goes_on_after_its_turn() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        c.tool("t1", |t| t.title = "Agent".into());
        let task = BackgroundTask { id: "a1".into(), name: "List files".into(), ..BackgroundTask::default() };
        c.background("t1", task);
        c.tool("t1", |t| {
            t.output = "Launched".into();
            t.status = "completed".into();
        });
        c.finish_turn();
        let [Entry::Tool { detail: Some(first), .. }] = &c.take()[..] else { panic!("one call") };
        c.subagent("t1", "Bash", "ls /work/demo");
        c.subagent("t1", "", "One file.");
        let running = c.running();
        assert_eq!((running[0].tools, running[0].doing.as_str()), (1, "Bash ls /work/demo"));
        assert_eq!(running[0].call, first.id);
        assert_eq!(c.running_detail(&first.id).unwrap().steps.len(), 2);
        assert!(c.take_details().is_empty());
        c.background_ended("a1", false, "There is one file.");
        let [done] = &c.take_details()[..] else { panic!("told once") };
        assert_eq!((&done.id, done.output.as_str(), done.steps.len()), (&first.id, "There is one file.", 2));
        assert!(c.running().is_empty());
    }

    #[test]
    fn thinking_is_told_once_it_ends() {
        let mut c = Conversation::new(Path::new("/work/demo"));
        c.think();
        c.thinks("Look at ");
        c.thinks("the tests.");
        assert_eq!((c.draft().thinking, c.draft().thought.as_str()), (true, "Look at the tests."));
        c.text(false, None, "Done");
        c.finish_turn();
        assert_eq!(c.take(), vec![Entry::Thought("Look at the tests.".into()), Entry::Agent("Done".into())]);
    }
}
