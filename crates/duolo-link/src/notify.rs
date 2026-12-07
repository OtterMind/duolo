//! 推送通知的内容：截短到推送装得下。什么时候提醒由内置插件 `duolo.notifications` 决定（电脑上的系统通知用同一套规则）。

use duolo_core::wire::{DesktopMessage, Notice, NoticeReason, StateGroup, TaskState};

/// 推送里的标题、正文最多多少个字符，免得一条通知太长。
const MAX_TITLE: usize = 120;
const MAX_TEXT: usize = 240;
/// The server takes a push `body` of at most 2,048 characters: base64 of `1 + 12-byte nonce + plaintext + 16-byte
/// tag`, so the whole `notify` message may be 1,507 bytes once serialized. A little less, to be safe.
pub const MAX_PLAIN: usize = 1_500;
/// A project id longer than this is left out: the phone opens the task by its number alone.
const MAX_PROJECT: usize = 256;

/// Cuts the title and text until the serialized message fits [`MAX_PLAIN`] bytes. Counting characters isn't enough:
/// four-byte characters and JSON escapes (`\u001f`) make a message larger than it looks.
pub fn shorten(mut notice: Notice) -> Notice {
    if serde_json::to_string(&notice.project).map_or(0, |p| p.len()) > MAX_PROJECT {
        notice.project.clear();
    }
    cut_chars(&mut notice.title, MAX_TITLE);
    cut_chars(&mut notice.text, MAX_TEXT);
    loop {
        let size = crate::desk::encode(DesktopMessage::Notify(notice.clone())).len();
        if size <= MAX_PLAIN {
            return notice;
        }
        let over = size - MAX_PLAIN;
        let field = if !notice.text.is_empty() { &mut notice.text } else { &mut notice.title };
        if field.is_empty() {
            // Nothing left to cut: what remains is ids and numbers, far below the limit.
            return notice;
        }
        cut_bytes(field, over);
    }
}

/// How many pushes a phone gets one by one within [`BURST_WINDOW_MS`]; the rest are summed up in one (the server allows
/// a computer 30 pushes in 10 minutes and drops the rest).
const BURST: usize = 3;
pub const BURST_WINDOW_MS: u64 = 10_000;

/// What one phone gets of `notices`, given when it got its recent pushes (`recent`, updated): one by one while few, then
/// the rest as one summary — only for a phone that can read summaries (`summary`); older phones get them all.
pub fn for_phone(
    recent: &mut std::collections::VecDeque<u64>,
    now: u64,
    notices: &[Notice],
    summary: bool,
) -> Vec<Notice> {
    while recent.front().is_some_and(|&at| now.saturating_sub(at) >= BURST_WINDOW_MS) {
        recent.pop_front();
    }
    let allowed = BURST.saturating_sub(recent.len());
    let (one_by_one, rest) =
        if summary && notices.len() > allowed { notices.split_at(allowed) } else { (notices, &[][..]) };
    let mut out: Vec<Notice> = one_by_one.to_vec();
    if !rest.is_empty() {
        let waiting = rest.iter().filter(|n| n.state.group() == StateGroup::Attention).count() as u32;
        out.push(Notice {
            state: if waiting > 0 { TaskState::NeedsYou } else { TaskState::Written },
            reason: NoticeReason::Summary.code().into(),
            done: rest.len() as u32 - waiting,
            waiting,
            badge: rest.iter().filter_map(|n| n.badge).max(),
            at: now,
            ..Notice::default()
        });
    }
    recent.extend(std::iter::repeat_n(now, out.len()));
    out
}

fn cut_chars(text: &mut String, max: usize) {
    if let Some((end, _)) = text.char_indices().nth(max) {
        text.truncate(end);
        text.push('…');
    }
}

/// Drops at least `over` bytes (and at least one character) from the end, and marks the cut with `…`.
fn cut_bytes(text: &mut String, over: usize) {
    let body = text.strip_suffix('…').unwrap_or(text).to_string();
    let keep = body.len().saturating_sub(over + '…'.len_utf8());
    let mut end = keep.min(body.len().saturating_sub(1));
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    *text = if end == 0 { String::new() } else { format!("{}…", &body[..end]) };
}

#[cfg(test)]
mod tests {
    use duolo_core::wire::TaskState;
    use duolo_core::TaskId;

    use super::*;

    const T: TaskId = TaskId(1);

    fn notice(title: String, text: String, project: String) -> Notice {
        Notice {
            task: T,
            project,
            title,
            untitled: false,
            state: TaskState::NeedsYou,
            issues: 3,
            text,
            reason: "prompt".into(),
            plan: Some(u64::MAX),
            plan_safe: true,
            badge: Some(u32::MAX),
            at: u64::MAX,
            round: u32::MAX,
            done: u32::MAX,
            waiting: u32::MAX,
        }
    }

    /// The body the server gets: sealed and base64'd, as `Link::push` sends it.
    fn body_len(notice: &Notice) -> usize {
        let plain = crate::desk::encode(DesktopMessage::Notify(notice.clone()));
        crate::crypto::seal(&[7; 32], &plain, b"duolo/v1\nid\nfrom\nto").len()
    }

    #[test]
    fn shortens_long_text_to_fit_a_push() {
        let short = shorten(notice("t".repeat(500), "字".repeat(1_000), "shop".into()));
        assert_eq!(short.title.chars().count(), MAX_TITLE + 1);
        assert!(short.text.ends_with('…') && short.text.chars().count() == MAX_TEXT + 1);
        assert!(body_len(&short) <= 2_048);
    }

    /// The worst cases, by bytes: four-byte characters, characters JSON escapes, an overlong project id, every field set.
    #[test]
    fn the_sealed_body_always_fits_the_server() {
        let cases = [
            ("😀".repeat(500), "😀".repeat(1_000), "p".into()),
            ("\u{1f}".repeat(500), "\"\u{1}".repeat(1_000), "p".into()),
            ("t".into(), "x".into(), "host\u{1f}".repeat(200)),
            ("\u{1f}😀".repeat(400), "\\\u{1f}😀".repeat(400), "\u{1f}".repeat(250)),
        ];
        for (title, text, project) in cases {
            let short = shorten(notice(title, text, project));
            let len = body_len(&short);
            assert!(len <= 2_048, "{len}");
            assert!(!short.title.is_empty(), "the title stays when the text alone can make room");
        }
    }

    #[test]
    fn a_burst_is_summed_up_for_phones_that_read_summaries() {
        let at = |state| Notice { task: T, state, ..Notice::default() };
        let five = [
            at(TaskState::Written),
            at(TaskState::Passed),
            at(TaskState::NeedsYou),
            at(TaskState::Written),
            at(TaskState::Crashed),
        ];
        let mut recent = std::collections::VecDeque::new();
        let out = for_phone(&mut recent, 1_000, &five, true);
        assert_eq!(out.len(), 4, "three one by one, then one summary");
        let summary = &out[3];
        assert_eq!(
            (summary.task, summary.reason.as_str(), summary.done, summary.waiting),
            (TaskId(0), "summary", 1, 1)
        );
        assert_eq!(summary.state, TaskState::NeedsYou);
        // Within the window everything new is summed up; after it, one by one again.
        assert_eq!(for_phone(&mut recent, 5_000, &five[..1], true)[0].reason, "summary");
        assert_eq!(for_phone(&mut recent, 20_000, &five[..1], true)[0].reason, "");
        // An older phone doesn't know summaries: it gets every task's own push.
        let mut old = std::collections::VecDeque::new();
        assert!(for_phone(&mut old, 1_000, &five, false).iter().all(|n| n.task == T));
    }

    #[test]
    fn an_overlong_project_id_is_left_out() {
        assert_eq!(shorten(notice("t".into(), "x".into(), "p".repeat(300))).project, "");
        assert_eq!(shorten(notice("t".into(), "x".into(), "shop".into())).project, "shop");
    }
}
