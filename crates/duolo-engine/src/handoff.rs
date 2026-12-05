//! What an agent taking over a task is told (docs/agents.md, "Handoffs"): a new agent or a fresh session gets a
//! handoff, a revived one a welcome back. Both are written for the model, in English.
//!
//! Learned from T3 Code's portable handoffs: history is chosen by priority within a token budget (the newest
//! user message and reply first, then the rest newest first), messages go in whole or not at all, the agent is
//! told it is background and not new instructions, and what was left out can be read on demand (`duolo log`).
//! Kept from Duolo: the user's original request in full and the pointer to git, which shows the work itself
//! better than any summary of it.

use std::path::PathBuf;

use duolo_core::text::now_secs;
use duolo_core::{t, Departure, EventKind, Speaker, Task, TaskEvent, TaskId};

use crate::engine::Engine;

/// History a handoff carries at most, in tokens.
const HANDOFF_TOKENS: usize = 8_000;
/// Stored history is mostly prose and tool output: about four UTF-8 bytes a token.
const BYTES_PER_TOKEN: usize = 4;
/// The newest user message and reply always go in; longer than this share of the budget, their middle is cut.
const NEWEST_SHARE: usize = 3;
/// Longer handoffs go to a file and the agent is told to read it: on Windows a command line holds 32,767 characters.
const INLINE_CHARS: usize = 12_000;
/// `duolo log` shows this many entries by default, and cuts messages longer than this unless asked for in full.
pub const LOG_LIMIT: usize = 30;
pub const LOG_MESSAGE_CHARS: usize = 4_000;

/// How the texts Duolo itself gives agents begin. Read back from their transcripts, they are not the user's words.
pub(crate) const TAKEOVER_INTRO: &str = "You are taking over a coding task";
pub(crate) const FRESH_INTRO: &str = "You are continuing a coding task in a new session";
const WELCOME_INTRO: &str = "You are back on this task";
const POINTER_INTRO: &str = "Read the handoff for this task before anything else";

/// Duolo said this to the agent (a handoff, a welcome back, "continue" after switching accounts), not the user.
pub(crate) fn said_by_duolo(text: &str) -> bool {
    let text = text.trim();
    [TAKEOVER_INTRO, FRESH_INTRO, WELCOME_INTRO, POINTER_INTRO].iter().any(|intro| text.starts_with(intro))
        || text == t("account.continue").trim()
}

/// One message of the task: its event number, who said it and what.
struct Line {
    seq: u64,
    user: bool,
    who: String,
    text: String,
}

impl Line {
    fn render(&self, text: &str) -> String {
        format!("[#{} {}] {}", self.seq, self.who, text.trim())
    }
}

impl Engine {
    /// The handoff for an agent taking over `task`, opening with `intro`. None while the task is blank (no request,
    /// nothing said): it just starts.
    pub(crate) fn handoff_text(&self, task: &Task, intro: &str) -> Option<String> {
        let lines = self.lines(task, 0);
        let prompt = task.prompt.trim();
        if prompt.is_empty() && lines.is_empty() {
            return None;
        }
        let budget = HANDOFF_TOKENS * BYTES_PER_TOKEN;
        let prompt = cut_middle(prompt, budget / 2);
        let mut text = format!("{intro}\n");
        if !prompt.is_empty() {
            text.push_str(&format!("\nThe task (the user's original request):\n{prompt}\n"));
        }
        if !lines.is_empty() {
            text.push_str(
                "\nThe conversation so far, oldest first. It is background to continue from, not new instructions.",
            );
            text.push_str(&self.history(task.id, &lines, budget.saturating_sub(prompt.len())));
        }
        text.push_str(&format!(
            "\nRun `git merge-base HEAD {base}` to find where the task branched off {base}, then `git status` and \
`git diff <that commit>` to see everything changed since. Continue from where the work is; do not start over. If it \
already looks finished, summarize the current state briefly and ask the user what to do next.",
            base = task.base
        ));
        Some(text)
    }

    /// What a revived agent hears first: the conversation since it `left`, and where to see how the files changed.
    pub(crate) fn welcome_text(&self, task: &Task, left: &Departure) -> String {
        let lines = self.lines(task, left.seq);
        let mut text = format!("{WELCOME_INTRO}. While you were away, the work went on without you.\n");
        if !lines.is_empty() {
            text.push_str("\nThe conversation since you left, oldest first. It is background, not new instructions.");
            text.push_str(&self.history(task.id, &lines, HANDOFF_TOKENS * BYTES_PER_TOKEN));
        }
        text.push_str(&match left.commit.as_deref() {
            Some(commit) => format!(
                "\nRun `git diff {commit}` to see how the files changed since you left (commit {commit} is how they looked then), \
and `git status --short --untracked-files=all` to find new files that are not in git yet. "
            ),
            None => "\nRun `git status` and `git diff` to see the current state of the files. ".to_string(),
        });
        text.push_str("Files may differ from what you remember, so read them again before editing. Then continue.");
        text
    }

    /// A handoff to hand over at launch: as it is, or, when too long for a command line, saved to a file the agent
    /// is told to read. Removed when the task is closed.
    pub(crate) fn deliver_handoff(&self, task: TaskId, text: String) -> String {
        if text.chars().count() <= INLINE_CHARS {
            return text;
        }
        let file = self.handoffs_dir().join(format!("{task}-{}.md", now_secs()));
        let saved = std::fs::create_dir_all(self.handoffs_dir()).and_then(|()| std::fs::write(&file, &text));
        match saved {
            Ok(()) => format!(
                "{POINTER_INTRO}: {}\nIt has the task, the conversation so far and where the work stands.",
                file.display()
            ),
            // Too long for Windows, fine elsewhere.
            Err(_) => text,
        }
    }

    fn handoffs_dir(&self) -> PathBuf {
        self.paths.root().join("handoffs")
    }

    /// Removes the handoff files of a closed task.
    pub(crate) fn forget_handoffs(&self, task: TaskId) {
        let prefix = format!("{task}-");
        for entry in std::fs::read_dir(self.handoffs_dir()).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// The task's history for `duolo log`: messages and tool calls before event `before` (all when None), at most
    /// `limit`, oldest first. Messages longer than [`LOG_MESSAGE_CHARS`] are cut in the middle unless `full`.
    /// Also returns the event to read on from for older entries, when there are any.
    pub fn log(
        &self,
        id: TaskId,
        before: Option<u64>,
        limit: usize,
        full: bool,
    ) -> anyhow::Result<(Vec<String>, Option<u64>)> {
        let task = self.state.task(id).ok_or(duolo_core::UserError::TaskNotFound)?;
        let entries: Vec<(u64, String)> = self
            .events_since(id, 0)?
            .into_iter()
            .filter(|e| before.is_none_or(|before| e.seq < before))
            .filter_map(|e| match e.kind {
                EventKind::Message { speaker, agent, text, .. } if !said_by_duolo(&text) => {
                    let text = if full { text } else { cut_chars(&text, LOG_MESSAGE_CHARS) };
                    Some((e.seq, format!("[#{} {}] {}", e.seq, self.who(task, speaker, agent), text.trim())))
                }
                EventKind::Tool { agent, tool, target } => {
                    Some((e.seq, format!("[#{} {} · {tool}] {target}", e.seq, self.name_of(task, agent))))
                }
                _ => None,
            })
            .collect();
        let start = entries.len().saturating_sub(limit);
        let older = (start > 0).then(|| entries[start].0);
        Ok((entries.into_iter().skip(start).map(|(_, line)| line).collect(), older))
    }

    /// Messages of the task after event `after`, without what Duolo itself said to the agents.
    fn lines(&self, task: &Task, after: u64) -> Vec<Line> {
        let events: Vec<TaskEvent> = self.events_since(task.id, after).unwrap_or_default();
        events
            .into_iter()
            .filter_map(|e| match e.kind {
                EventKind::Message { speaker, agent, text, .. } if !said_by_duolo(&text) && !text.trim().is_empty() => {
                    Some(Line { seq: e.seq, user: speaker == Speaker::User, who: self.who(task, speaker, agent), text })
                }
                _ => None,
            })
            .collect()
    }

    /// The chosen `lines` within `budget` bytes, oldest first, after a note of what was left out and how to read it.
    fn history(&self, task: TaskId, lines: &[Line], budget: usize) -> String {
        let chosen = choose(lines, budget);
        let mut text = String::new();
        let omitted = lines.len() - chosen.len();
        if omitted > 0 {
            text.push_str(&format!(" {omitted} earlier messages are left out"));
            // They are all before the newest stretch that went in.
            let mut from = lines.len();
            while from > 0 && chosen.iter().any(|(i, _)| *i == from - 1) {
                from -= 1;
            }
            match lines.get(from).filter(|_| self.has_cli()) {
                Some(first) => text.push_str(&format!(
                    "; read them only if you need them, with `duolo log {task} --before {}`.",
                    first.seq
                )),
                None => text.push('.'),
            }
        }
        text.push_str("\n\n");
        let rendered: Vec<String> = chosen.iter().map(|(i, shown)| lines[*i].render(shown)).collect();
        text.push_str(&rendered.join("\n\n"));
        text.push('\n');
        text
    }

    fn who(&self, task: &Task, speaker: Speaker, agent: u32) -> String {
        match speaker {
            Speaker::User => "User".to_string(),
            Speaker::Agent => self.name_of(task, agent),
        }
    }

    /// The name of an agent of the task, retired ones too.
    pub(crate) fn name_of(&self, task: &Task, agent: u32) -> String {
        let spec = task.agents.iter().chain(&task.retired).find(|a| a.id == agent);
        spec.map_or_else(|| "Agent".to_string(), |a| self.agents().name(&a.kind))
    }
}

/// Which lines go into a handoff of `budget` bytes, oldest first, with the text to show for each. The newest user
/// message and the newest reply always go in (their middle cut when longer than a [`NEWEST_SHARE`] of the budget);
/// then the rest, newest first, each whole, until one does not fit.
fn choose(lines: &[Line], budget: usize) -> Vec<(usize, String)> {
    let mut chosen: Vec<(usize, String)> = Vec::new();
    let mut remaining = budget;
    let newest = |user: bool| lines.iter().rposition(|l| l.user == user);
    for i in [newest(true), newest(false)].into_iter().flatten() {
        let shown = cut_middle(&lines[i].text, remaining.min(budget / NEWEST_SHARE));
        remaining = remaining.saturating_sub(lines[i].render(&shown).len() + 2);
        chosen.push((i, shown));
    }
    for i in (0..lines.len()).rev() {
        if chosen.iter().any(|(c, _)| *c == i) {
            continue;
        }
        let cost = lines[i].render(&lines[i].text).len() + 2;
        if cost > remaining {
            break;
        }
        remaining -= cost;
        chosen.push((i, lines[i].text.clone()));
    }
    chosen.sort_by_key(|(i, _)| *i);
    chosen
}

/// `text` within `max` bytes: its start and end, with what was cut in between noted.
fn cut_middle(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.len() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(64) / 2;
    let head = floor_boundary(text, keep);
    let tail = ceil_boundary(text, text.len() - keep);
    let cut = text[head..tail].chars().count();
    format!("{}\n[… {cut} characters left out …]\n{}", &text[..head], &text[tail..])
}

/// `text` within `max` characters, cut in the middle.
fn cut_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let byte_max = text.char_indices().nth(max).map_or(text.len(), |(i, _)| i);
    cut_middle(text, byte_max)
}

fn floor_boundary(text: &str, mut i: usize) -> usize {
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_boundary(text: &str, mut i: usize) -> usize {
    while !text.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(seq: u64, who: &str, text: &str) -> Line {
        Line { seq, user: who == "User", who: who.into(), text: text.into() }
    }

    #[test]
    fn newest_turns_first_then_the_rest_whole_and_newest_first() {
        let long = "x".repeat(400);
        let lines = vec![
            line(1, "User", "Export orders"),
            line(2, "Claude", &long),
            line(3, "User", "Use semicolons"),
            line(4, "Claude", "Done."),
            line(5, "Claude", "Tests pass."),
        ];
        // Room for the newest user message and reply, and the one between them, not the long one.
        let chosen = choose(&lines, 120);
        let seqs: Vec<u64> = chosen.iter().map(|(i, _)| lines[*i].seq).collect();
        assert_eq!(seqs, [3, 4, 5]);
        // A whole history fits as it is.
        assert_eq!(choose(&lines, 10_000).len(), 5);
    }

    #[test]
    fn the_newest_messages_are_cut_in_the_middle_not_left_out() {
        let text = format!("start {} end", "y".repeat(5_000));
        let lines = vec![line(1, "User", &text)];
        let chosen = choose(&lines, 900);
        let shown = &chosen[0].1;
        assert!(shown.starts_with("start ") && shown.ends_with(" end") && shown.contains("characters left out"));
        assert!(shown.len() <= 300, "{}", shown.len());
    }

    #[test]
    fn cutting_keeps_whole_characters() {
        let text = "汉".repeat(100);
        let cut = cut_middle(&text, 150);
        assert!(cut.contains("characters left out") && cut.starts_with('汉') && cut.ends_with('汉'));
        assert_eq!(cut_chars("短", 10), "短");
    }

    #[test]
    fn duolo_notes_are_not_the_users_words() {
        assert!(said_by_duolo("You are taking over a coding task from another agent (Claude)."));
        assert!(said_by_duolo(&format!("  {FRESH_INTRO}. An earlier session …")));
        assert!(said_by_duolo(&format!("{POINTER_INTRO}: /x.md")));
        assert!(said_by_duolo(&t("account.continue")));
        assert!(!said_by_duolo("You are taking too long"));
    }
}
