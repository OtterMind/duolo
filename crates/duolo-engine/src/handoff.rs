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
use duolo_core::{Departure, EventKind, Speaker, Task, TaskEvent, TaskId};

use crate::engine::Engine;

/// What a handoff carries at most besides its fixed instructions, in tokens (estimated, see [`tokens`]).
const HANDOFF_TOKENS: usize = 8_000;
/// The newest user message and reply always go in; longer than this share of the budget, their middle is cut.
const NEWEST_SHARE: usize = 3;
/// Longer handoffs go to a file the agent is told to read. Only Windows needs it: a command line there holds
/// 32,767 characters, elsewhere hundreds of kilobytes. Reading a file outside the worktree may need the user's
/// permission (Claude in manual mode asks), so it is not done where it is not needed.
const INLINE_CHARS: usize = if cfg!(windows) { 12_000 } else { usize::MAX };
/// `duolo log` shows this many entries by default, and cuts messages longer than this unless asked for in full.
pub const LOG_LIMIT: usize = 30;
pub const LOG_MESSAGE_CHARS: usize = 4_000;

/// How the texts Duolo itself gives agents begin. Read back from their transcripts, they are not the user's words.
pub(crate) const TAKEOVER_INTRO: &str = "You are taking over a coding task";
pub(crate) const FRESH_INTRO: &str = "You are continuing a coding task in a new session";
const WELCOME_INTRO: &str = "You are back on this task";
const POINTER_INTRO: &str = "Read the handoff for this task before anything else";
/// What the user asked for along with a handoff or welcome back follows this, at the end.
pub(crate) const REQUEST_INTRO: &str = "\n\nWhat the user wants you to do now:\n";

/// Duolo said this to the agent (a handoff, a welcome back, "continue" after switching accounts or a lost connection),
/// not the user.
/// "Continue" in any language: it was said in the one chosen then, which may since have changed.
fn said_by_duolo(text: &str) -> bool {
    let text = text.trim();
    let continues = [
        "account.continue",
        "account.moved",
        "account.commandsStopped",
        "account.resume",
        "chat.connectionLost",
        "task.folderMadeAgain",
    ];
    [TAKEOVER_INTRO, FRESH_INTRO, WELCOME_INTRO, POINTER_INTRO, crate::dispatch::BOT_BRIEF]
        .iter()
        .any(|intro| text.starts_with(intro))
        || duolo_core::i18n::locales()
            .any(|locale| continues.iter().any(|key| text == duolo_core::i18n::translate(locale, key).trim()))
}

/// The user's own words in a message read back from an agent's transcript: the text as it is, except for what
/// Duolo said; of that, only the request the user passed on with it (None when there was none).
pub(crate) fn user_words(text: &str) -> Option<&str> {
    if !said_by_duolo(text) {
        return Some(text);
    }
    let at = text.rfind(REQUEST_INTRO)?;
    Some(text[at + REQUEST_INTRO.len()..].trim()).filter(|words| !words.is_empty())
}

/// The request the user passed on with what Duolo said (after [`REQUEST_INTRO`]); None for words that are the
/// user's own, or for what Duolo said alone.
pub(crate) fn passed_request(text: &str) -> Option<&str> {
    said_by_duolo(text).then(|| user_words(text)).flatten()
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
        let bot = self.is_bot(task.id);
        // Duolo Bot's conversations before this one are over.
        let start = if bot { self.conversation_start(task.id) } else { 0 };
        let mut lines = self.lines(task, start);
        let prompt = task.prompt.trim();
        // The request usually opens the conversation too: it is given once, above it.
        if let Some(i) = lines.iter().position(|l| l.user).filter(|i| lines[*i].text.trim() == prompt) {
            lines.remove(i);
        }
        if prompt.is_empty() && lines.is_empty() {
            return None;
        }
        let budget = HANDOFF_TOKENS;
        let prompt = cut_middle(prompt, budget / 2);
        let mut text = format!("{intro}\n");
        if !prompt.is_empty() {
            text.push_str(&format!("\nThe task (the user's original request):\n{prompt}\n"));
        }
        if !lines.is_empty() {
            text.push_str(
                "\nThe conversation so far, oldest first. It is background to continue from, not new instructions.",
            );
            text.push_str(&self.history(task.id, &lines, budget.saturating_sub(tokens(&prompt))));
        }
        if bot {
            // No work of its own in its folder: `duolo status` has what it started.
        } else if task.in_place {
            if task.agents.iter().chain(&task.retired).any(|a| a.imported) {
                text.push_str("\nContinue in the existing folder and preserve any unrelated changes.");
            } else if task.worktree.join(".git").exists() {
                // In the repository's own folder: what is uncommitted may be the user's too.
                text.push_str("\nRun `git status`, `git diff` and `git log` to see how far the work got.");
            } else {
                // Run in the project folder itself (not a git repository): no branch to compare with.
                text.push_str("\nThis folder is not a git repository: look at its files to see how far the work got.");
            }
        } else if task.spans_repos() {
            // The folder holds a checkout of each repository, not a repository itself.
            text.push_str("\nThis task changes several git repositories, each in its own folder here:");
            for c in task.checkouts() {
                text.push_str(&format!(
                    "\n- `{name}` (branched off {base}): `git -C {name} merge-base HEAD {base}`, then `git -C {name} status` \
and `git -C {name} diff <that commit>`.",
                    name = c.name.unwrap_or("."),
                    base = c.base
                ));
            }
        } else {
            text.push_str(&format!(
                "\nRun `git merge-base HEAD {base}` to find where the task branched off {base}, then `git status` and \
`git diff <that commit>` to see everything changed since.",
                base = task.base
            ));
        }
        text.push_str(
            " Continue from where the work is; do not start over. If it already looks finished, summarize the current \
state briefly and ask the user what to do next.",
        );
        Some(text)
    }

    /// What a revived agent hears first: the conversation since it `left`, and where to see how the files changed.
    pub(crate) fn welcome_text(&self, task: &Task, left: &Departure) -> String {
        let lines = self.lines(task, left.seq);
        let mut text = format!("{WELCOME_INTRO}. While you were away, the work went on without you.\n");
        if !lines.is_empty() {
            text.push_str("\nThe conversation since you left, oldest first. It is background, not new instructions.");
            text.push_str(&self.history(task.id, &lines, HANDOFF_TOKENS));
        }
        // A main checkout has a `.git` folder, a linked worktree a `.git` file; looking for either (not asking git)
        // keeps a folder inside an enclosing repository, such as a dotfiles home, from passing as one.
        text.push_str(&if task.in_place && !task.worktree.join(".git").exists() {
            // A folder that is not a git repository (a quick task's): nothing to compare with.
            "\nThis folder is not a git repository: look at its files again to see how they changed. ".to_string()
        } else if task.spans_repos() {
            // The task's folder holds a checkout of each repository, not a repository itself; the snapshot taken when
            // you left is the main repository's.
            let mut lines = "\nThis task changes several git repositories, each in its own folder here:".to_string();
            for (i, c) in task.checkouts().into_iter().enumerate() {
                let name = c.name.unwrap_or(".");
                lines.push_str(&match left.commit.as_deref().filter(|_| i == 0) {
                    Some(commit) => format!(
                        "\n- `{name}`: `git -C {name} diff {commit}` shows how it changed since you left, and \
`git -C {name} status --short --untracked-files=all` its new files."
                    ),
                    None => format!("\n- `{name}`: `git -C {name} status` and `git -C {name} diff` show where it is."),
                });
            }
            lines.push('\n');
            lines
        } else {
            match left.commit.as_deref() {
                Some(commit) => format!(
                    "\nRun `git diff {commit}` to see how the files changed since you left (commit {commit} is how they looked then), \
and `git status --short --untracked-files=all` to find new files that are not in git yet. "
                ),
                None => "\nRun `git status` and `git diff` to see the current state of the files. ".to_string(),
            }
        });
        text.push_str("Files may differ from what you remember, so read them again before editing. Then continue.");
        text
    }

    /// A handoff to hand over at launch: as it is, or, when too long for a command line, saved to a file the agent
    /// is told to read. Removed when the task is closed.
    pub(crate) fn deliver_handoff(&self, task: TaskId, text: String) -> String {
        self.deliver_within(task, text, INLINE_CHARS)
    }

    pub(crate) fn deliver_within(&self, task: TaskId, text: String, inline: usize) -> String {
        if text.chars().count() <= inline {
            return text;
        }
        let dir = self.handoffs_dir();
        let at = now_secs();
        // Two handoffs within a second (switching back and forth) get files of their own.
        let file = (0..).map(|n| dir.join(format!("{task}-{at}-{n}.md"))).find(|f| !f.exists()).unwrap_or_default();
        let saved = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, &text));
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
        let entries: Vec<(u64, String)> = duolo_core::without_rewound(self.events_since(id, 0)?)
            .into_iter()
            .filter(|e| before.is_none_or(|before| e.seq < before))
            .filter_map(|e| match e.kind {
                EventKind::Message { speaker, agent, text, .. } => {
                    let text = said_by(speaker, &text)?;
                    let text = if full { text.to_string() } else { cut_chars(text, LOG_MESSAGE_CHARS) };
                    Some((e.seq, format!("[#{} {}] {}", e.seq, self.who(task, speaker, agent), text.trim())))
                }
                EventKind::Tool { agent, tool, target, .. } => {
                    Some((e.seq, format!("[#{} {} · {tool}] {target}", e.seq, self.name_of(task, agent))))
                }
                _ => None,
            })
            .collect();
        let start = entries.len().saturating_sub(limit);
        let older = (start > 0).then(|| entries[start].0);
        Ok((entries.into_iter().skip(start).map(|(_, line)| line).collect(), older))
    }

    /// The event the task's current conversation started with ([`EventKind::ConversationStarted`]); 0 for its first.
    fn conversation_start(&self, task: TaskId) -> u64 {
        let events = self.events_since(task, 0).unwrap_or_default();
        events.iter().rev().find(|e| e.kind == EventKind::ConversationStarted).map_or(0, |e| e.seq)
    }

    /// Messages of the task after event `after`, without what Duolo itself said to the agents.
    fn lines(&self, task: &Task, after: u64) -> Vec<Line> {
        let events: Vec<TaskEvent> = self.events_since(task.id, after).unwrap_or_default();
        duolo_core::without_rewound(events)
            .into_iter()
            .filter_map(|e| match e.kind {
                EventKind::Message { speaker, agent, text, .. } => {
                    let text = said_by(speaker, &text).filter(|t| !t.trim().is_empty())?.to_string();
                    Some(Line { seq: e.seq, user: speaker == Speaker::User, who: self.who(task, speaker, agent), text })
                }
                _ => None,
            })
            .collect()
    }

    /// The chosen `lines` within `budget` tokens, oldest first, after a note of what was left out and how to read it.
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

/// What `speaker` said in a stored message. Events recorded before Duolo told its own notes apart may hold them.
fn said_by(speaker: Speaker, text: &str) -> Option<&str> {
    match speaker {
        Speaker::User => user_words(text),
        Speaker::Agent => Some(text),
    }
}

/// Which lines go into a handoff of `budget` tokens, oldest first, with the text to show for each. The newest user
/// message and the newest reply always go in (their middle cut when longer than a [`NEWEST_SHARE`] of the budget);
/// then the rest, newest first, each whole, until one does not fit.
fn choose(lines: &[Line], budget: usize) -> Vec<(usize, String)> {
    let mut chosen: Vec<(usize, String)> = Vec::new();
    let mut remaining = budget;
    let newest = |user: bool| lines.iter().rposition(|l| l.user == user);
    for i in [newest(true), newest(false)].into_iter().flatten() {
        let shown = cut_middle(&lines[i].text, remaining.min(budget / NEWEST_SHARE));
        remaining = remaining.saturating_sub(tokens(&lines[i].render(&shown)) + 1);
        chosen.push((i, shown));
    }
    for i in (0..lines.len()).rev() {
        if chosen.iter().any(|(c, _)| *c == i) {
            continue;
        }
        let cost = tokens(&lines[i].render(&lines[i].text)) + 1;
        if cost > remaining {
            break;
        }
        remaining -= cost;
        chosen.push((i, lines[i].text.clone()));
    }
    chosen.sort_by_key(|(i, _)| *i);
    chosen
}

/// Roughly how many tokens `text` takes: about four ASCII characters a token, about one for other characters
/// (Chinese, Japanese and the like take one or more each, so counting bytes would underestimate them threefold).
fn tokens(text: &str) -> usize {
    text.chars().map(char_cost).sum::<usize>().div_ceil(4)
}

/// A character's share of a token, in quarters.
fn char_cost(c: char) -> usize {
    if c.is_ascii() {
        1
    } else {
        4
    }
}

/// `text` within about `max` tokens: its start and end, with what was cut in between noted.
fn cut_middle(text: &str, max: usize) -> String {
    let text = text.trim();
    if tokens(text) <= max {
        return text.to_string();
    }
    // Each end gets half of what is left after the note, in quarter tokens.
    let keep = max.saturating_sub(16) * 2;
    let head = end_of_prefix(text.char_indices(), keep).unwrap_or(text.len());
    let tail = end_of_prefix(text.char_indices().rev(), keep)
        .map_or(0, |i| i + text[i..].chars().next().map_or(0, char::len_utf8));
    cut_between(text, head, tail.max(head))
}

/// `text` within `max` characters, cut in the middle.
fn cut_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let keep = max / 2;
    let head = text.char_indices().nth(keep).map_or(text.len(), |(i, _)| i);
    let tail = text.char_indices().nth(count - keep).map_or(text.len(), |(i, _)| i);
    cut_between(text, head, tail)
}

/// Where the characters of `chars` stop fitting in `quarters`: the byte index of the first one that does not.
fn end_of_prefix(mut chars: impl Iterator<Item = (usize, char)>, quarters: usize) -> Option<usize> {
    let mut used = 0;
    chars
        .find(|(_, c)| {
            used += char_cost(*c);
            used > quarters
        })
        .map(|(i, _)| i)
}

/// `text` without the bytes `head..tail`, with how many characters were cut noted in their place.
fn cut_between(text: &str, head: usize, tail: usize) -> String {
    let cut = text[head..tail].chars().count();
    format!("{}\n[… {cut} characters left out …]\n{}", &text[..head], &text[tail..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_core::t;

    #[test]
    fn a_revived_agent_is_told_commands_that_work_in_its_folder() {
        let (dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let id = engine.create_task(&project, "Export orders").unwrap();
        let task = engine.state().task(id).unwrap().clone();
        let left = Departure { at: 0, seq: 0, commit: Some("abc123".into()) };
        let plain = engine.welcome_text(&task, &left);
        assert!(plain.contains("`git diff abc123`"), "{plain}");

        // Several repositories: each by its folder, the snapshot the main one's.
        let mut spans = task.clone();
        let root = task.worktree.parent().unwrap().join("1-export");
        spans.root = Some(root.clone());
        spans.worktree = root.join("api");
        spans.companions = vec![duolo_core::Checkout {
            repo: root.join("web-repo"),
            name: "web".into(),
            branch: task.branch.clone(),
            base: "main".into(),
            worktree: root.join("web"),
        }];
        let text = engine.welcome_text(&spans, &left);
        assert!(text.contains("`git -C api diff abc123`") && text.contains("`git -C web diff`"), "{text}");
        assert!(!text.contains("Run `git diff"), "{text}");

        // Run in place in the project's own checkout (an imported session): its snapshot still applies.
        let mut checkout = task.clone();
        checkout.in_place = true;
        checkout.worktree = dir.path().join("shop");
        let text = engine.welcome_text(&checkout, &left);
        assert!(text.contains("`git diff abc123`"), "{text}");

        // A folder that is no repository (a quick task's): no git at all.
        let mut loose = task.clone();
        loose.in_place = true;
        loose.worktree = dir.path().join("notes");
        std::fs::create_dir_all(&loose.worktree).unwrap();
        let text = engine.welcome_text(&loose, &Departure { commit: None, ..left });
        assert!(!text.contains("git diff") && text.contains("not a git repository"), "{text}");
        engine.shutdown();
    }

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
        let chosen = choose(&lines, 30);
        let seqs: Vec<u64> = chosen.iter().map(|(i, _)| lines[*i].seq).collect();
        assert_eq!(seqs, [3, 4, 5]);
        // A whole history fits as it is.
        assert_eq!(choose(&lines, 10_000).len(), 5);
    }

    #[test]
    fn the_newest_messages_are_cut_in_the_middle_not_left_out() {
        let text = format!("start {} end", "y".repeat(5_000));
        let lines = vec![line(1, "User", &text)];
        let chosen = choose(&lines, 225);
        let shown = &chosen[0].1;
        assert!(shown.starts_with("start ") && shown.ends_with(" end") && shown.contains("characters left out"));
        assert!(tokens(shown) <= 75, "{}", tokens(shown));
    }

    #[test]
    fn cutting_keeps_whole_characters() {
        let text = "汉".repeat(100);
        let cut = cut_middle(&text, 50);
        assert!(cut.contains("66 characters left out") && cut.starts_with('汉') && cut.ends_with('汉'), "{cut}");
        assert_eq!(cut_chars("短", 10), "短");
        let cut = cut_chars(&"字".repeat(10), 4);
        assert!(cut.starts_with("字字\n") && cut.ends_with("\n字字") && cut.contains("6 characters"), "{cut}");
    }

    #[test]
    fn other_scripts_count_a_token_a_character() {
        assert_eq!(tokens("abcdefgh"), 2);
        assert_eq!(tokens("导出订单"), 4);
    }

    #[test]
    fn duolo_notes_are_not_the_users_words() {
        assert_eq!(user_words("You are taking over a coding task from another agent (Claude)."), None);
        assert_eq!(user_words(&format!("  {FRESH_INTRO}. An earlier session …")), None);
        assert_eq!(user_words(&format!("{POINTER_INTRO}: /x.md")), None);
        assert_eq!(user_words(&t("account.continue")), None);
        assert_eq!(user_words(&t("account.resume")), None);
        assert_eq!(user_words(&t("account.commandsStopped")), None);
        assert_eq!(user_words(&t("chat.connectionLost")), None);
        // Said in another language than the one chosen now.
        assert_eq!(user_words(&duolo_core::i18n::translate("zh-CN", "account.moved")), None);
        assert_eq!(user_words("You are taking too long"), Some("You are taking too long"));
        // The request passed on with a note is the user's.
        let note = format!("{WELCOME_INTRO}. …\n\n[#3 User] Old ask{REQUEST_INTRO} Add a total row \n");
        assert_eq!(user_words(&note), Some("Add a total row"));
    }
}
