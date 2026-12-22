//! 电脑这边怎么回应手机（约定见 docs/mobile.md「电脑端要遵守的」）。不碰网络，方便测试。

use duolo_core::wire::{
    ChangesOverview, DesktopMessage, FileDiffOverview, Overview, Packet, PhoneMessage, TaskOverview,
};
use std::collections::HashSet;

use duolo_core::{Command, CommandResult, EventKind, TaskEvent, TaskId, UserError};

use crate::saved::{DoneCommand, RunningCommand, Saved};

/// 电脑上的数据和能做的事，由桌面应用提供。
pub trait Host: Send + Sync + 'static {
    /// The first phone completed pairing and its credentials were saved.
    fn first_phone_paired(&self) {}

    /// 列表页的全部内容（`rev` 由连接自己填）。
    fn overview(&self) -> Overview;
    /// 任务第 `after` 条之后的事件。
    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent>;
    /// 最近一次审阅：结束时间（Unix 毫秒）和全文。
    fn review(&self, task: TaskId) -> Option<(u64, String)>;
    /// 执行一条命令（可能要几秒，在后台线程里调用）。`id` 是命令编号，新建的任务记下它。
    fn execute(&self, id: &str, command: Command) -> CommandResult;
    /// 命令编号 `id` 建过的任务（上次执行到一半电脑退出了）。
    fn created_by(&self, _id: &str, _command: &Command) -> Option<CommandResult> {
        None
    }
    /// An earlier round of a task's review, as a phone shows it, with its full text.
    fn review_round(&self, _task: TaskId, _round: u32) -> Round {
        Round::Gone
    }
    /// The agents' accounts and their usage (called on a thread of its own). `checked`: wait for the sign-in and
    /// usage checks (seconds; `force` skips the usage cache); otherwise answer at once from what is known.
    fn accounts(&self, _force: bool, _checked: bool) -> Option<duolo_core::wire::AccountsOverview> {
        None
    }
    /// The tokens the agents used in the last `days` days, the days starting `offset` minutes from UTC (called on a
    /// thread of its own: the first read takes a while). None when the token usage plugin is off.
    fn token_usage(&self, _days: u32, _offset: i32) -> Option<duolo_core::tokens::TokenReport> {
        None
    }
    /// The files a task changed (called on a thread of its own: git takes seconds); `Err` is an error code.
    fn changes(&self, _task: TaskId) -> Result<ChangesOverview, String> {
        Err(UserError::ComputerTooOld.code().into())
    }
    /// One file's diff, `from` and `to` as [`Host::changes`] gave them (on a thread of its own); `Err` is an error code.
    fn file_diff(
        &self,
        _task: TaskId,
        _from: &str,
        _to: &str,
        _path: &str,
        _old_path: Option<&str>,
    ) -> Result<FileDiffOverview, String> {
        Err(UserError::ComputerTooOld.code().into())
    }
    /// An agent's icon for phones ([`duolo_core::wire::PhoneMessage::AgentIcon`]; on a thread of its own: it may ask
    /// a remote host). `icon` is the hash wanted, if the phone said. None when there is no such icon.
    fn agent_icon(&self, _kind: &str, _icon: Option<&str>) -> Option<duolo_core::wire::AgentIconOverview> {
        None
    }
    /// The branches of a project's repository `repo` (by name) for a new task's base: the current one and all
    /// (on a thread of its own: runs git). None when there is no such repository.
    fn repo_branches(&self, _project: &str, _repo: &str) -> Option<(String, Vec<String>)> {
        None
    }
    /// The folders in `path` on this computer (none: the home folder), to add one as a project: the folder's own path,
    /// the one above it and those in it (on a thread of its own). `Err` is an error code.
    fn folders(
        &self,
        _path: Option<&str>,
    ) -> Result<(String, Option<String>, Vec<duolo_core::wire::FolderEntry>), String> {
        Err(UserError::ComputerTooOld.code().into())
    }
    /// The models an agent offers, as last listed (on a thread of its own).
    fn models(&self, _agent: &str) -> Vec<duolo_core::wire::ModelOverview> {
        Vec::new()
    }
    /// 配好对的手机能不能打开这台电脑本机的网页（设置 → 手机）。
    fn localhost_enabled(&self) -> bool {
        false
    }
    /// The terminals phones mirror and type into ([`crate::terminal`]); None where there are none.
    fn terminals(&self) -> Option<std::sync::Arc<dyn crate::terminal::Terminals>> {
        None
    }
}

/// 一次最多发多少条事件。
pub const PAGE: usize = 200;
/// 一条消息加密前最多多大。服务器的上限是加密后 256 KB，base64 会大三分之一。
pub const MAX_PLAIN: usize = 180 * 1024;
/// 单条事件里的文字太长时截到这么长。
const MAX_TEXT: usize = 16 * 1024;

pub fn encode(message: DesktopMessage) -> Vec<u8> {
    serde_json::to_vec(&Packet::new(message)).expect("messages serialize")
}

/// 解出手机发来的消息。不认识的 `type`、更新的版本返回空（忽略，不报错）。
pub fn decode(plaintext: &[u8]) -> Option<PhoneMessage> {
    let packet: Packet<PhoneMessage> = serde_json::from_slice(plaintext).ok()?;
    (packet.v == duolo_core::wire::VERSION).then_some(packet.message)
}

/// A command [`decode`] couldn't read (a newer phone sent one this computer doesn't know): its id, so the phone hears back
/// that the computer is too old instead of waiting for nothing.
pub fn unreadable_command(plaintext: &[u8]) -> Option<String> {
    let packet: serde_json::Value = serde_json::from_slice(plaintext).ok()?;
    (packet["type"] == "command").then(|| packet["id"].as_str().map(str::to_string)).flatten()
}

/// The whole overview, for a phone that doesn't read windows, within [`MAX_PLAIN`]: past it the server refuses it, or
/// drops this computer's connection, and the phone shows an old list or the computer offline. The numbered findings of
/// the reviews least recently touched are left out first (marked `truncated`: the phone shows the review's text
/// instead); then, as such a phone can't read pages, the tasks least recently touched that don't need the user. Returns
/// how many reviews and how many tasks were.
pub fn fit_overview(overview: &mut Overview) -> (usize, usize) {
    let size = |o: &Overview| serde_json::to_vec(&Packet::new(o)).map_or(usize::MAX, |b| b.len());
    let mut over = size(overview).saturating_sub(MAX_PLAIN);
    if over == 0 {
        return (0, 0);
    }
    let mut oldest: Vec<usize> = (0..overview.tasks.len())
        .filter(|&i| overview.tasks[i].review.as_ref().is_some_and(|r| !r.findings.is_empty()))
        .collect();
    oldest.sort_by_key(|&i| overview.tasks[i].updated_at);
    let mut left_out = 0;
    for i in oldest {
        let Some(review) = overview.tasks[i].review.as_mut() else { continue };
        over = over.saturating_sub(serde_json::to_vec(&review.findings).map_or(0, |b| b.len()));
        review.findings.clear();
        review.truncated = true;
        left_out += 1;
        if over == 0 {
            break;
        }
    }
    let over = size(overview).saturating_sub(MAX_PLAIN);
    let bot = overview.bot;
    let spared = |t: &TaskOverview| Some(t.id) == bot || crate::window::active(t);
    let tasks_left_out = crate::window::drop_oldest(&mut overview.tasks, over, spared).len();
    (left_out, tasks_left_out)
}

/// 任务的事件分成几条消息：每条最多 [`PAGE`] 条事件、不超过 [`MAX_PLAIN`]。
/// 只发第一页：手机看 `latest` 没到就接着要。
pub fn events_page(task: TaskId, events: Vec<TaskEvent>, latest: u64) -> DesktopMessage {
    let mut events: Vec<TaskEvent> = events.into_iter().take(PAGE).map(shorten).collect();
    loop {
        let message = DesktopMessage::Events { task, events: events.clone(), latest, request: None };
        if events.len() <= 1 || encode(message.clone()).len() <= MAX_PLAIN {
            return message;
        }
        events.truncate(events.len() / 2);
    }
}

/// 太长的对话截短，免得一条事件就超过消息的上限。
fn shorten(mut event: TaskEvent) -> TaskEvent {
    if let EventKind::Message { text, transform, .. } = &mut event.kind {
        for text in std::iter::once(text).chain(transform.as_mut().map(|t| &mut t.sent)) {
            if text.len() <= MAX_TEXT {
                continue;
            }
            let mut end = MAX_TEXT;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push('…');
        }
    }
    event
}

/// An answer named by the phone's `request` for it: given back on the answer, so the phone knows which request it
/// answers (an older one, one it no longer waits for). Messages that aren't answers stay as they are.
pub fn named(mut message: DesktopMessage, name: Option<String>) -> DesktopMessage {
    match &mut message {
        DesktopMessage::Events { request, .. }
        | DesktopMessage::ReviewRound { request, .. }
        | DesktopMessage::Changes { request, .. }
        | DesktopMessage::FileDiff { request, .. }
        | DesktopMessage::TaskPage { request, .. }
        | DesktopMessage::PlanHistory { request, .. }
        | DesktopMessage::Models { request, .. }
        | DesktopMessage::Folders { request, .. }
        | DesktopMessage::Branches { request, .. } => *request = name,
        DesktopMessage::AgentIcon(icon) => icon.request = name,
        DesktopMessage::Accounts(accounts) => accounts.request = name,
        DesktopMessage::TokenUsage(report) => report.request = name,
        _ => {}
    }
    message
}

/// The answer to a `fetch`: the first page of events, named by the phone's `request`, and the review's text when the
/// task has one.
pub fn fetch(host: &dyn Host, task: TaskId, after: u64, request: Option<String>) -> Vec<DesktopMessage> {
    let events = host.events_since(task, after);
    let latest = events.last().map_or(after, |e| e.seq);
    let mut out = vec![named(events_page(task, events, latest), request)];
    if let Some((finished_at, output)) = host.review(task) {
        out.push(DesktopMessage::Review { task, finished_at, output: cap_review(output) });
    }
    out
}

/// An earlier round of a task's review, as asked of the host it is on.
#[derive(Debug, Clone, PartialEq)]
pub enum Round {
    Kept(Box<duolo_core::wire::ReviewOverview>, String),
    /// No longer kept.
    Gone,
    /// The host it is on couldn't be asked now (not connected, not answering): not that it is gone.
    Unreachable,
}

/// The answer to a phone asking for a round, within [`MAX_PLAIN`] once serialized: the text is cut first, then each
/// finding's text and note, each cut marked with `…`; findings past what fits are left out last.
pub fn review_round(task: TaskId, round: u32, found: Round) -> DesktopMessage {
    let (mut review, mut output, unavailable) = match found {
        Round::Kept(mut review, output) => {
            review.truncated |= output.len() > MAX_PLAIN / 2;
            (Some(*review), cap_review(output), false)
        }
        Round::Gone => (None, String::new(), false),
        Round::Unreachable => (None, String::new(), true),
    };
    let size = |review: &Option<duolo_core::wire::ReviewOverview>, output: &str| {
        let message = DesktopMessage::ReviewRound {
            task,
            round,
            review: review.clone(),
            output: output.to_string(),
            unavailable,
            request: None,
        };
        encode(message).len()
    };
    let over = size(&review, &output).saturating_sub(MAX_PLAIN);
    if over > 0 {
        if let Some(r) = &mut review {
            r.truncated = true;
        }
        let keep = output.len().saturating_sub(over);
        cut_to(&mut output, keep);
    }
    let mut each = MAX_TEXT;
    while size(&review, &output) > MAX_PLAIN && each > 64 {
        for finding in review.iter_mut().flat_map(|r| r.findings.iter_mut()) {
            cut_to(&mut finding.text, each);
            cut_to(&mut finding.note, each);
        }
        each /= 2;
    }
    if size(&review, &output) > MAX_PLAIN {
        if let Some(r) = review.as_mut() {
            for text in [&mut r.summary, &mut r.verdict]
                .into_iter()
                .chain(r.reason.iter_mut())
                .chain(r.focus.iter_mut())
                .chain(r.reviewer.iter_mut())
            {
                cut_to(text, 2048);
            }
            for f in &mut r.findings {
                cut_to(&mut f.severity, 64);
                if let Some(location) = &mut f.location {
                    cut_to(location, MAX_TEXT);
                }
            }
        }
        while size(&review, &output) > MAX_PLAIN {
            let Some(r) = review.as_mut() else { break };
            if !r.findings.is_empty() {
                r.findings.truncate(r.findings.len() / 2);
            } else if !r.earlier.is_empty() {
                r.earlier.truncate(r.earlier.len() / 2);
            } else {
                output = "…".into();
                break;
            }
            if !output.ends_with('…') {
                output.push('…');
            }
        }
    }
    DesktopMessage::ReviewRound { task, round, review, output, unavailable, request: None }
}

/// A diff line longer than this is cut (minified files): the phone shows code, not a page of one line.
const MAX_DIFF_LINE: usize = 1000;

/// The answer to a phone asking for a task's changes, within [`MAX_PLAIN`]: files past what fits are counted in `more`.
pub fn changes(task: TaskId, found: Result<ChangesOverview, String>) -> DesktopMessage {
    let mut changes = match found {
        Ok(changes) => changes,
        Err(code) => return DesktopMessage::Changes { task, changes: None, error: Some(code), request: None },
    };
    let files = std::mem::take(&mut changes.files);
    let empty = DesktopMessage::Changes { task, changes: Some(changes.clone()), error: None, request: None };
    let mut room = MAX_PLAIN.saturating_sub(encode(empty).len());
    let mut kept = Vec::new();
    for file in files.iter() {
        // A file's share of the message: itself and the comma after it.
        let size = serde_json::to_vec(file).map_or(usize::MAX, |b| b.len() + 1);
        if size > room {
            break;
        }
        room -= size;
        kept.push(file.clone());
    }
    changes.more += (files.len() - kept.len()) as u32;
    changes.files = kept;
    DesktopMessage::Changes { task, changes: Some(changes), error: None, request: None }
}

/// The answer to a phone asking for a file's diff, within [`MAX_PLAIN`]: very long lines are cut, and lines past what
/// fits are left out, marked `truncated`; a hunk left with no lines goes too.
pub fn file_diff(task: TaskId, path: String, to: String, found: Result<FileDiffOverview, String>) -> DesktopMessage {
    let mut diff = match found {
        Ok(diff) => diff,
        Err(code) => return DesktopMessage::FileDiff { task, path, to, diff: None, error: Some(code), request: None },
    };
    let mut hunks = std::mem::take(&mut diff.hunks);
    let empty = DesktopMessage::FileDiff {
        task,
        path: path.clone(),
        to: to.clone(),
        diff: Some(diff.clone()),
        error: None,
        request: None,
    };
    // Room for `"truncated":true`, should it come to that.
    let mut room = MAX_PLAIN.saturating_sub(encode(empty).len() + 20);
    'hunks: for mut hunk in hunks.drain(..) {
        let lines = std::mem::take(&mut hunk.lines);
        let size = serde_json::to_vec(&hunk).map_or(usize::MAX, |b| b.len() + 1);
        if size > room {
            diff.truncated = true;
            break;
        }
        room -= size;
        for mut line in lines {
            cut_to(&mut line.text, MAX_DIFF_LINE);
            let size = serde_json::to_vec(&line).map_or(usize::MAX, |b| b.len() + 1);
            if size > room {
                diff.truncated = true;
                if !hunk.lines.is_empty() {
                    diff.hunks.push(hunk);
                }
                break 'hunks;
            }
            room -= size;
            hunk.lines.push(line);
        }
        diff.hunks.push(hunk);
    }
    DesktopMessage::FileDiff { task, path, to, diff: Some(diff), error: None, request: None }
}

/// Cuts `text` to at most `max` bytes, marking the cut with `…`.
fn cut_to(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push('…');
}

/// A review's full text, cut to half a message so the rest of it fits.
pub fn cap_review(mut output: String) -> String {
    cut_to(&mut output, MAX_PLAIN / 2);
    output
}

/// 一条命令现在该怎么处理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// 执行过了，回上次的结果。
    Done(CommandResult),
    /// 不执行，直接回这个结果。
    Refuse(CommandResult),
    /// 这个进程正在执行它（手机重发得比执行快）：执行完会回结果，这次什么都不做。
    Busy,
    /// 上次执行到一半电脑退出了，是新建任务：先照命令编号找建好的任务，找不到再执行。
    Recover,
    StorageFailure,
    Run,
}

pub(crate) fn refused(code: &str) -> CommandResult {
    CommandResult { ok: false, task: None, error: Some(code.into()), ..Default::default() }
}

/// 同一个编号只执行一次；太晚到的不执行；回答必须带上它回答的是哪条提示。
/// `busy` 是这个进程里正在执行的命令编号。
pub fn check(saved: &Saved, busy: &HashSet<String>, id: &str, at: u64, command: &Command, now: u64) -> Verdict {
    if let Some(result) = saved.result_of(id) {
        return Verdict::Done(result.clone());
    }
    if busy.contains(id) {
        return Verdict::Busy;
    }
    if saved.is_running(id) {
        // 建任务能照编号找回来；别的（发消息、回答……）不知道有没有到 Agent 那里，不能再做一遍。
        let creates = matches!(
            command,
            Command::CreateTask { .. } | Command::Handoff { mode: duolo_core::HandoffMode::Fork, .. }
        );
        return if creates { Verdict::Recover } else { Verdict::Refuse(refused(UserError::CommandUnconfirmed.code())) };
    }
    if command.is_expired(at, now) {
        return Verdict::Refuse(refused(UserError::CommandExpired.code()));
    }
    if matches!(command, Command::Answer { prompt: None, .. }) {
        return Verdict::Refuse(refused(UserError::PromptChanged.code()));
    }
    Verdict::Run
}

/// 开始执行：先记下来（要保存），电脑在执行中退出时下次能认出来。
pub fn start(saved: &mut Saved, id: &str, at: u64, now: u64) {
    if !saved.is_running(id) {
        saved.running.push(RunningCommand { id: id.to_string(), at: now, sent: at });
    }
}

/// 记下执行的结果。`at` 是手机发出命令的时间。
pub fn remember(saved: &mut Saved, id: &str, at: u64, now: u64, result: &CommandResult) {
    saved.running.retain(|r| r.id != id);
    saved.done.retain(|d| d.id != id);
    saved.done.push(DoneCommand { id: id.to_string(), at: now, result: result.clone(), sent: at });
}

#[cfg(test)]
mod tests {
    use duolo_core::Speaker;

    use super::*;

    fn message(task: u64, seq: u64, text: &str) -> TaskEvent {
        TaskEvent {
            task: TaskId(task),
            seq,
            at: seq,
            kind: EventKind::Message {
                transform: None,
                images: Vec::new(),
                speaker: Speaker::Agent,
                agent: 0,
                text: text.into(),
            },
        }
    }

    /// Every kind of answer gives the phone's name for its request back; what isn't an answer stays as it is.
    #[test]
    fn answers_are_named_by_their_request() {
        let name = || Some("r5".to_string());
        let changes = named(changes(TaskId(3), Err("gone".into())), name());
        assert!(matches!(changes, DesktopMessage::Changes { request: Some(r), .. } if r == "r5"));
        let diff = named(file_diff(TaskId(3), "a".into(), "b".into(), Err("gone".into())), name());
        assert!(matches!(diff, DesktopMessage::FileDiff { request: Some(r), .. } if r == "r5"));
        let round = named(review_round(TaskId(3), 1, Round::Gone), name());
        assert!(matches!(round, DesktopMessage::ReviewRound { request: Some(r), .. } if r == "r5"));
        let models = DesktopMessage::Models { agent: "claude".into(), models: Vec::new(), request: None };
        assert!(matches!(named(models, name()), DesktopMessage::Models { request: Some(r), .. } if r == "r5"));
        let encoded = String::from_utf8(encode(named(a_branches_answer(), name()))).unwrap();
        assert!(encoded.contains(r#""request":"r5""#), "{encoded}");
        assert_eq!(named(DesktopMessage::SyncAgain, name()), DesktopMessage::SyncAgain);
    }

    fn a_branches_answer() -> DesktopMessage {
        DesktopMessage::Branches {
            project: "shop".into(),
            repo: None,
            branch: "main".into(),
            branches: Vec::new(),
            request: None,
        }
    }

    /// A fetch's first page names the request it answers; the review's text that goes with it doesn't need to.
    #[test]
    fn a_fetch_answer_names_its_request() {
        struct Log;
        impl Host for Log {
            fn overview(&self) -> Overview {
                Overview::default()
            }
            fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent> {
                (after + 1..=after + 3).map(|seq| message(task.0, seq, "m")).collect()
            }
            fn review(&self, _: TaskId) -> Option<(u64, String)> {
                Some((1, "Fine".into()))
            }
            fn execute(&self, _: &str, _: Command) -> CommandResult {
                unreachable!()
            }
        }
        let answer = fetch(&Log, TaskId(3), 40, Some("e7".into()));
        let [DesktopMessage::Events { events, latest, request, .. }, DesktopMessage::Review { .. }] = answer.as_slice()
        else {
            panic!("{answer:?}")
        };
        assert_eq!((events[0].seq, *latest, request.as_deref()), (41, 43, Some("e7")));
        let [DesktopMessage::Events { request: None, .. }, ..] = fetch(&Log, TaskId(3), 40, None).as_slice() else {
            panic!("an older phone's fetch is answered as before")
        };
    }

    #[test]
    fn decodes_phone_messages_and_ignores_unknown_ones() {
        assert_eq!(
            decode(br#"{"v":1,"type":"sync"}"#),
            Some(PhoneMessage::Sync {
                rev: None,
                features: vec![],
                watching: None,
                rows: vec![],
                older: None,
                older_states: Default::default(),
                older_issues: Default::default()
            })
        );
        assert_eq!(
            decode(br#"{"v":1,"type":"fetch","task":3,"after":10}"#),
            Some(PhoneMessage::Fetch { task: TaskId(3), after: 10, request: None })
        );
        assert_eq!(
            decode(br#"{"v":1,"type":"fetch","task":3,"after":10,"request":"e4"}"#),
            Some(PhoneMessage::Fetch { task: TaskId(3), after: 10, request: Some("e4".into()) })
        );
        assert_eq!(decode(br#"{"v":1,"type":"dance"}"#), None);
        assert_eq!(decode(br#"{"v":2,"type":"sync"}"#), None);
        assert_eq!(decode(b"not json"), None);
    }

    #[test]
    fn a_command_it_does_not_know_still_has_an_id_to_answer() {
        let newer = br#"{"v":1,"type":"command","id":"c-1","at":1,"command":{"type":"brew_coffee"}}"#;
        assert_eq!(decode(newer), None);
        assert_eq!(unreadable_command(newer).as_deref(), Some("c-1"));
        assert_eq!(unreadable_command(br#"{"v":1,"type":"dance","id":"x"}"#), None);
        assert_eq!(unreadable_command(br#"{"v":1,"type":"command"}"#), None);
        assert_eq!(unreadable_command(b"not json"), None);
    }

    /// A round with many long findings still fits one message, every cut marked; a host that couldn't be asked isn't
    /// a round that is gone.
    #[test]
    fn a_review_round_fits_a_message() {
        let finding = |id| duolo_core::wire::FindingOverview {
            revision: 0,
            id,
            severity: "critical".into(),
            location: None,
            text: "字\"".repeat(20_000),
            fixed: Some(false),
            note: "n".repeat(20_000),
            decision: None,
            open: true,
            sent: false,
            queued: false,
            blocking: Some(true),
            looked: false,
        };
        let review: duolo_core::wire::ReviewOverview =
            serde_json::from_value(serde_json::json!({ "finishedAt": 1, "ok": true, "verdict": "issues" })).unwrap();
        let review = duolo_core::wire::ReviewOverview { findings: (1..=40).map(finding).collect(), ..review };
        let message = review_round(TaskId(1), 2, Round::Kept(Box::new(review), "x".repeat(MAX_PLAIN)));
        assert!(encode(message.clone()).len() <= MAX_PLAIN);
        let DesktopMessage::ReviewRound { review: Some(review), output, unavailable: false, .. } = message else {
            panic!()
        };
        assert!(output.ends_with('…') && !review.findings.is_empty());
        assert!(review.findings.iter().all(|f| f.text.ends_with('…') && f.note.ends_with('…')));
        let DesktopMessage::ReviewRound { review: None, unavailable: true, .. } =
            review_round(TaskId(1), 2, Round::Unreachable)
        else {
            panic!()
        };
    }

    /// An overview too large for a message loses the findings of the reviews least recently touched, as few as it
    /// takes, each marked; one that fits goes as it is.
    #[test]
    fn an_overview_fits_a_message() {
        let finding = |id| -> duolo_core::wire::FindingOverview {
            serde_json::from_value(serde_json::json!({ "id": id, "severity": "critical", "text": "字".repeat(400) }))
                .unwrap()
        };
        let task = |id: u64| -> duolo_core::wire::TaskOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": "t", "status": "idle", "state": "written",
                "writer": {"kind": "claude", "name": "Claude"}, "reviewer": {"kind": "codex", "name": "Codex"},
                "updatedAt": 100 - id,
                "review": { "finishedAt": 1, "ok": false, "verdict": "issues",
                    "findings": (1..=20).map(finding).collect::<Vec<_>>() }
            }))
            .unwrap()
        };
        let mut small = Overview { tasks: vec![task(1)], ..Overview::default() };
        assert_eq!(fit_overview(&mut small), (0, 0));
        assert!(small.tasks[0].review.as_ref().is_some_and(|r| !r.truncated && r.findings.len() == 20));

        // About 25 KB a review: some of the ten have to go, the oldest (highest ids), and no more than it takes.
        let size = |o: &Overview| encode(DesktopMessage::Overview(Box::new(o.clone()))).len();
        let mut large = Overview { tasks: (1..=10).map(task).collect(), ..Overview::default() };
        let (left_out, tasks) = fit_overview(&mut large);
        assert_eq!(tasks, 0, "the findings were enough");
        assert!((1..10).contains(&left_out) && size(&large) <= MAX_PLAIN);
        let cut: Vec<u64> =
            large.tasks.iter().filter(|t| t.review.as_ref().unwrap().truncated).map(|t| t.id.0).collect();
        assert_eq!(cut, (11 - left_out as u64..=10).collect::<Vec<_>>(), "the least recently touched");
        assert!(large
            .tasks
            .iter()
            .all(|t| t.review.as_ref().unwrap().truncated == t.review.as_ref().unwrap().findings.is_empty()));
        let mut one_less = Overview { tasks: (1..=10).map(task).collect(), ..Overview::default() };
        for t in &mut one_less.tasks[11 - left_out..] {
            t.review.as_mut().unwrap().findings.clear();
        }
        assert!(size(&one_less) > MAX_PLAIN);
    }

    /// A whole overview of many tasks, for a phone that can't read pages, loses the tasks least recently touched that
    /// don't need the user once the findings aren't enough; those that need the user stay.
    #[test]
    fn a_whole_overview_of_many_tasks_fits_a_message() {
        let task = |id: u64, state: &str| -> duolo_core::wire::TaskOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": "t".repeat(1_000), "status": "idle", "state": state,
                "writer": {"kind": "claude", "name": "Claude"}, "reviewer": {"kind": "codex", "name": "Codex"},
                "updatedAt": id
            }))
            .unwrap()
        };
        let mut tasks: Vec<_> = (1..=1_000).map(|i| task(i, "written")).collect();
        tasks[0] = task(1, "needs_you");
        let mut whole = Overview { tasks, ..Overview::default() };
        let (reviews, dropped) = fit_overview(&mut whole);
        assert!(reviews == 0 && dropped > 800, "{dropped}");
        assert!(encode(DesktopMessage::Overview(Box::new(whole.clone()))).len() <= MAX_PLAIN);
        assert!(whole.tasks.iter().any(|t| t.id.0 == 1), "what needs the user stays");
        assert!(whole.tasks.iter().any(|t| t.id.0 == 1_000) && !whole.tasks.iter().any(|t| t.id.0 == 2));
    }

    /// Thousands of files still fit one message: the ones left out are counted in `more`, on top of those the computer
    /// didn't list. An error comes back as its code.
    #[test]
    fn changes_fit_a_message() {
        use duolo_core::wire::FileChangeOverview;
        let file = |i| FileChangeOverview {
            path: format!("src/{}/file{i}.rs", "deep/".repeat(20)),
            kind: "modified".into(),
            insertions: 1,
            ..Default::default()
        };
        let found = ChangesOverview {
            from: "a".into(),
            to: "b".into(),
            files: (0..3000).map(file).collect(),
            more: 5,
            ..Default::default()
        };
        let message = changes(TaskId(1), Ok(found));
        assert!(encode(message.clone()).len() <= MAX_PLAIN);
        let DesktopMessage::Changes { changes: Some(listed), error: None, .. } = message else { panic!() };
        assert!(!listed.files.is_empty());
        assert_eq!(listed.files.len() as u32 + listed.more, 3005);
        assert_eq!(listed.files[0].path, file(0).path);
        let DesktopMessage::Changes { changes: None, error: Some(code), .. } =
            changes(TaskId(1), Err("needsGit".into()))
        else {
            panic!()
        };
        assert_eq!(code, "needsGit");
    }

    /// A long diff is cut to fit and says so, its minified lines shortened; a short one comes whole.
    #[test]
    fn a_file_diff_fits_a_message() {
        use duolo_core::wire::{DiffLineOverview, HunkOverview};
        let line = |n: u32, text: String| DiffLineOverview { kind: "added".into(), old: None, new: Some(n), text };
        let hunk = |start: u32, len: u32| HunkOverview {
            section: "fn main()".into(),
            old_start: start,
            new_start: start,
            lines: (start..start + len).map(|n| line(n, format!("let x = \"{n}\";"))).collect(),
        };
        let mut long =
            FileDiffOverview { hunks: (0..50).map(|i| hunk(i * 1000 + 1, 500)).collect(), ..Default::default() };
        long.hunks[0].lines[0].text = "m".repeat(50_000);
        let message = file_diff(TaskId(1), "a.rs".into(), "b".into(), Ok(long));
        assert!(encode(message.clone()).len() <= MAX_PLAIN);
        let DesktopMessage::FileDiff { diff: Some(diff), path, to, .. } = message else { panic!() };
        assert_eq!((path.as_str(), to.as_str()), ("a.rs", "b"));
        assert!(diff.truncated && !diff.hunks.is_empty());
        assert!(diff.hunks.iter().all(|h| !h.lines.is_empty()));
        assert!(diff.hunks[0].lines[0].text.ends_with('…') && diff.hunks[0].lines[0].text.len() <= MAX_DIFF_LINE);

        let short = FileDiffOverview { hunks: vec![hunk(1, 3)], ..Default::default() };
        let DesktopMessage::FileDiff { diff: Some(diff), .. } =
            file_diff(TaskId(1), "a.rs".into(), "b".into(), Ok(short.clone()))
        else {
            panic!()
        };
        assert_eq!(diff, short);
    }

    #[test]
    fn a_round_with_only_escaped_metadata_always_fits() {
        let huge = "\0".repeat(MAX_PLAIN);
        let review = serde_json::from_value(serde_json::json!({
            "finishedAt":1,"ok":true,"verdict":"issues","summary":huge,"reason":huge,"focus":huge,"reviewer":huge
        }))
        .unwrap();
        assert!(encode(review_round(TaskId(1), 1, Round::Kept(Box::new(review), String::new()))).len() <= MAX_PLAIN);
    }

    #[test]
    fn pages_events_by_count_and_size() {
        let many: Vec<_> = (1..=450).map(|n| message(1, n, "hi")).collect();
        let DesktopMessage::Events { events, latest, .. } = events_page(TaskId(1), many, 450) else { panic!() };
        assert_eq!((events.len(), events[0].seq, latest), (PAGE, 1, 450));

        let big = "x".repeat(10_000);
        let heavy: Vec<_> = (1..=100).map(|n| message(1, n, &big)).collect();
        let page = events_page(TaskId(1), heavy, 100);
        assert!(encode(page.clone()).len() <= MAX_PLAIN);
        let DesktopMessage::Events { events, .. } = page else { panic!() };
        assert!(!events.is_empty() && events.len() < 100);

        // 一条就超长的截短。
        let huge = "字".repeat(MAX_TEXT);
        let DesktopMessage::Events { events, .. } = events_page(TaskId(1), vec![message(1, 1, &huge)], 1) else {
            panic!()
        };
        let EventKind::Message { text, .. } = &events[0].kind else { panic!() };
        assert!(text.len() <= MAX_TEXT + '…'.len_utf8() && text.ends_with('…'));
    }

    #[test]
    fn runs_each_command_once_and_refuses_late_or_blind_answers() {
        let mut saved = Saved::default();
        let none = HashSet::new();
        let send = Command::SendMessage { task: TaskId(1), text: "go".into(), images: Vec::new() };
        assert_eq!(check(&saved, &none, "c1", 1_000, &send, 2_000), Verdict::Run);
        let ok = CommandResult { ok: true, task: None, error: None, ..Default::default() };
        remember(&mut saved, "c1", 1_000, 2_000, &ok);
        assert_eq!(check(&saved, &none, "c1", 1_000, &send, 3_000), Verdict::Done(ok));
        let answer = Command::Answer { task: TaskId(1), option: 0, prompt: Some(4) };
        let late = duolo_core::wire::LIVE_COMMAND_TTL_MS + 10;
        let Verdict::Refuse(result) = check(&saved, &none, "c2", 0, &answer, late) else { panic!() };
        assert_eq!(result.error.as_deref(), Some("commandExpired"));
        let blind = Command::Answer { task: TaskId(1), option: 0, prompt: None };
        let Verdict::Refuse(result) = check(&saved, &none, "c3", 0, &blind, 1) else { panic!() };
        assert_eq!(result.error.as_deref(), Some("promptChanged"));
    }

    /// A fork Duolo quit in the middle of is found again by its command id, like a new task; a relay isn't (whether
    /// the writer was stopped is unknown).
    #[test]
    fn a_fork_cut_short_is_recovered_like_a_new_task() {
        let mut saved = Saved::default();
        start(&mut saved, "c1", 1_000, 1_000);
        let handoff =
            |mode| Command::Handoff { task: TaskId(1), to: "codex".into(), mode, request: String::new(), seen: None };
        let none = HashSet::new();
        assert_eq!(check(&saved, &none, "c1", 1_000, &handoff(duolo_core::HandoffMode::Fork), 1_500), Verdict::Recover);
        let Verdict::Refuse(result) =
            check(&saved, &none, "c1", 1_000, &handoff(duolo_core::HandoffMode::Relay), 1_500)
        else {
            panic!()
        };
        assert_eq!(result.error.as_deref(), Some("commandUnconfirmed"));
    }

    /// 手机重发得比执行快：正在执行的不再执行一次。
    #[test]
    fn a_resend_while_running_waits_for_the_first() {
        let mut saved = Saved::default();
        let send = Command::SendMessage { task: TaskId(1), text: "go".into(), images: Vec::new() };
        start(&mut saved, "c1", 1_000, 1_000);
        let busy = HashSet::from(["c1".to_string()]);
        assert_eq!(check(&saved, &busy, "c1", 1_000, &send, 1_500), Verdict::Busy);
        let ok = CommandResult { ok: true, task: None, error: None, ..Default::default() };
        remember(&mut saved, "c1", 1_000, 2_000, &ok);
        assert!(!saved.is_running("c1"));
        assert_eq!(check(&saved, &HashSet::new(), "c1", 1_000, &send, 2_500), Verdict::Done(ok));
    }

    /// 执行到一半电脑退出了（记了开始、没记结果）：建任务去找回，别的回"不确定"，都不直接再做一遍。
    #[test]
    fn a_resend_after_a_crash_is_not_run_blindly() {
        let mut saved = Saved::default();
        let none = HashSet::new();
        let create = Command::CreateTask {
            account: None,
            project: "p".into(),
            prompt: "x".into(),
            repo: None,
            base: None,
            branch: None,
            writer: None,
            reviewer: None,
            images: Vec::new(),
            repos: Vec::new(),
            model: None,
            effort: None,
            fast: None,
            bases: Default::default(),
        };
        let send = Command::SendMessage { task: TaskId(1), text: "go".into(), images: Vec::new() };
        start(&mut saved, "c1", 1_000, 1_000);
        start(&mut saved, "c2", 1_000, 1_000);
        assert_eq!(check(&saved, &none, "c1", 1_000, &create, 2_000), Verdict::Recover);
        let Verdict::Refuse(result) = check(&saved, &none, "c2", 1_000, &send, 2_000) else { panic!() };
        assert_eq!(result.error.as_deref(), Some("commandUnconfirmed"));
    }
}
