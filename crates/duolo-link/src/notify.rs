//! What a push says, cut to fit in one. When to remind is the built-in plugin `duolo.notifications`'s to decide (the
//! computer's own notifications follow the same rules).

use duolo_core::wire::{DesktopMessage, Notice, NoticeReason, TaskState};

/// The most characters of a push's title and body, so one notification isn't too long.
const MAX_TITLE: usize = 120;
const MAX_TEXT: usize = 240;
/// The server takes a push `body` of at most 2,048 characters: base64 of `1 + 12-byte nonce + plaintext + 16-byte
/// tag`, so the whole `notify` message may be 1,507 bytes once serialized. A little less, to be safe.
pub const MAX_PLAIN: usize = 1_500;
/// A project id longer than this is left out: the phone opens the task by its number alone.
const MAX_PROJECT: usize = 256;
/// How many of its waiting keys a push names at most: a phone withdraws it once those are dealt with.
const MAX_KEYS: usize = 8;

/// Cuts the title and text until the serialized message fits [`MAX_PLAIN`] bytes. Counting characters isn't enough:
/// four-byte characters and JSON escapes (`\u001f`) make a message larger than it looks.
pub fn shorten(mut notice: Notice) -> Notice {
    if serde_json::to_string(&notice.project).map_or(0, |p| p.len()) > MAX_PROJECT {
        notice.project.clear();
    }
    cut_chars(&mut notice.title, MAX_TITLE);
    cut_chars(&mut notice.text, MAX_TEXT);
    notice.keys.truncate(MAX_KEYS);
    loop {
        let size = crate::desk::encode(DesktopMessage::Notify(notice.clone())).len();
        if size <= MAX_PLAIN {
            return notice;
        }
        let over = size - MAX_PLAIN;
        let field = if !notice.text.is_empty() { &mut notice.text } else { &mut notice.title };
        if field.is_empty() {
            // Keys go last: without them a phone withdraws it by the task's state.
            if notice.keys.pop().is_none() {
                // Nothing left to cut: what remains is ids and numbers, far below the limit.
                return notice;
            }
            continue;
        }
        cut_bytes(field, over);
    }
}

/// How many pushes a phone gets within [`BURST_WINDOW_MS`]; more are held and summed up in one (the server allows a
/// computer 30 pushes in 10 minutes and drops the rest).
const BURST: usize = 3;
pub const BURST_WINDOW_MS: u64 = 10_000;

/// One phone's recent pushes, and the reminders held back to be summed up once the window has room.
#[derive(Debug, Default)]
pub struct Burst {
    /// When it got its recent pushes.
    recent: std::collections::VecDeque<u64>,
    held: Vec<Notice>,
}

impl Burst {
    /// Whether reminders wait to be summed up: [`for_phone`] then has something to send without new ones.
    pub fn holds(&self) -> bool {
        !self.held.is_empty()
    }
}

/// What one phone gets of `notices` now. While its window has room they go one by one; what doesn't fit is summed up
/// in the last push the window has room for, or held until it has room again, across snapshots, so a busy stretch
/// costs at most [`BURST`] pushes per window. Only for a phone that can read summaries (`summary`); older phones get
/// them all.
pub fn for_phone(burst: &mut Burst, now: u64, notices: &[Notice], summary: bool) -> Vec<Notice> {
    while burst.recent.front().is_some_and(|&at| now.saturating_sub(at) >= BURST_WINDOW_MS) {
        burst.recent.pop_front();
    }
    let mut due: Vec<Notice> = std::mem::take(&mut burst.held);
    due.extend_from_slice(notices);
    let room = BURST.saturating_sub(burst.recent.len());
    let out = if !summary || due.len() <= room {
        due
    } else if room == 0 {
        burst.held = due;
        Vec::new()
    } else {
        let rest = due.split_off(room - 1);
        due.push(sum_up(&rest));
        due
    };
    burst.recent.extend(std::iter::repeat_n(now, out.len()));
    out
}

/// One push for several reminders: how many are done and how many wait for the user, by why each was sent.
fn sum_up(notices: &[Notice]) -> Notice {
    let waits = |n: &&Notice| {
        let reason = if n.reason.is_empty() { NoticeReason::of_state(n.state).code() } else { n.reason.as_str() };
        !matches!(reason, "written" | "reviewed")
    };
    let waiting = notices.iter().filter(waits).count() as u32;
    Notice {
        state: if waiting > 0 { TaskState::NeedsYou } else { TaskState::Written },
        reason: NoticeReason::Summary.code().into(),
        done: notices.len() as u32 - waiting,
        waiting,
        // The latest count: the held ones' may be older.
        badge: notices.iter().max_by_key(|n| n.at).and_then(|n| n.badge),
        at: notices.iter().map(|n| n.at).max().unwrap_or(0),
        ..Notice::default()
    }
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
            keys: (0..100).map(|n| format!("review-{}-{n}-{}", u32::MAX, u64::MAX)).collect(),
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
        let mut burst = Burst::default();
        let out = for_phone(&mut burst, 1_000, &five, true);
        assert_eq!(out.len(), 3, "two one by one, the rest summed up in the third");
        let summary = &out[2];
        assert_eq!(
            (summary.task, summary.reason.as_str(), summary.done, summary.waiting),
            (TaskId(0), "summary", 1, 2)
        );
        assert_eq!(summary.state, TaskState::NeedsYou);
        // The window is full: what comes in later snapshots is held until it has room, one by one while they fit, or
        // summed up.
        for (n, at) in [2_000, 3_000, 4_000, 5_000].into_iter().enumerate() {
            assert!(for_phone(&mut burst, at, &five[n..=n], true).is_empty());
        }
        assert!(burst.holds());
        let later = for_phone(&mut burst, 11_000, &[], true);
        assert_eq!(later.len(), 3);
        assert_eq!((later[2].reason.as_str(), later[2].done, later[2].waiting), ("summary", 1, 1));
        assert!(!burst.holds());
        // An older phone doesn't know summaries: it gets every task's own push.
        let mut old = Burst::default();
        assert!(for_phone(&mut old, 1_000, &five, false).iter().all(|n| n.task == T));
    }

    /// A summary counts by why each was sent: a task that is done with its writing but has a review to decide on
    /// waits for the user.
    #[test]
    fn a_summary_counts_by_reason() {
        let decide = Notice { task: T, state: TaskState::Written, reason: "decide".into(), ..Notice::default() };
        let done = Notice { task: T, state: TaskState::Written, reason: "written".into(), ..Notice::default() };
        let summary = sum_up(&[decide, done]);
        assert_eq!((summary.done, summary.waiting), (1, 1));
    }

    #[test]
    fn an_overlong_project_id_is_left_out() {
        assert_eq!(shorten(notice("t".into(), "x".into(), "p".repeat(300))).project, "");
        assert_eq!(shorten(notice("t".into(), "x".into(), "shop".into())).project, "shop");
    }
}
