//! What a tool call was given and gave back, for whoever opens it in the chat. The conversation itself only keeps the
//! tool's name and what it was used on.

use duolo_core::text::truncate_chars;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Most characters kept of what a tool was given, gave back, and changed in one file.
const INPUT: usize = 16_000;
const OUTPUT: usize = 32_000;
const PATCH: usize = 64_000;
/// Most steps kept of a subagent, and characters of each.
const STEPS: usize = 500;
const STEP: usize = 2_000;
/// Unchanged lines shown around a change.
const AROUND: usize = 3;
/// Two texts are compared line by line up to this many pairs of lines; bigger ones show as replaced whole.
const PAIRS: usize = 1_000_000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolDetail {
    /// Duolo's own number for the call, different for every call.
    pub id: String,
    /// The command, or the parameters as JSON. Empty when `files` says it all.
    pub input: String,
    pub output: String,
    pub files: Vec<FilePatch>,
    /// What the subagent it started did.
    pub steps: Vec<ToolStep>,
    pub failed: bool,
}

/// What a call changed in one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FilePatch {
    /// Relative to the task's folder when inside it.
    pub path: String,
    /// As in a unified diff, without the file headers.
    pub patch: String,
}

/// One thing a subagent did (`tool` on `target`) or, without a tool, said (`target`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolStep {
    pub tool: String,
    pub target: String,
}

impl ToolDetail {
    /// Nothing worth opening.
    pub fn is_empty(&self) -> bool {
        self.input.is_empty() && self.output.is_empty() && self.files.is_empty() && self.steps.is_empty()
    }

    /// The files it changed, each once, with the lines added and removed.
    pub fn changed_files(&self) -> Vec<duolo_core::ChangedFile> {
        let mut files: Vec<duolo_core::ChangedFile> = Vec::new();
        for FilePatch { path, patch } in &self.files {
            let count = |sign| u32::try_from(patch.lines().filter(|l| l.starts_with(sign)).count()).unwrap_or(u32::MAX);
            let (insertions, deletions) = (count('+'), count('-'));
            match files.iter_mut().find(|f| f.path == *path) {
                Some(file) => {
                    file.insertions = file.insertions.saturating_add(insertions);
                    file.deletions = file.deletions.saturating_add(deletions);
                }
                None => files.push(duolo_core::ChangedFile { path: path.clone(), insertions, deletions }),
            }
        }
        files
    }

    pub(crate) fn step(&mut self, tool: &str, target: &str) {
        let target = target.trim();
        if self.steps.len() < STEPS && !(tool.is_empty() && target.is_empty()) {
            self.steps.push(ToolStep { tool: tool.into(), target: truncate_chars(target, STEP) });
        }
    }

    /// Kept small enough to store: the end of an output says more than its middle.
    pub(crate) fn trimmed(mut self) -> Self {
        self.input = truncate_chars(self.input.trim(), INPUT);
        self.output = ends(self.output.trim_matches('\n'), OUTPUT);
        for file in &mut self.files {
            file.patch = truncate_chars(&file.patch, PATCH);
        }
        self
    }
}

/// `text`, or a quarter of `most` characters of its start and the rest of its end.
fn ends(text: &str, most: usize) -> String {
    let length = text.chars().count();
    if length <= most {
        return text.to_string();
    }
    let head: String = text.chars().take(most / 4).collect();
    let tail: String = text.chars().skip(length - most * 3 / 4).collect();
    format!("{head}\n…\n{tail}")
}

/// What an edit was asked to change, for agents that don't tell what it did: by the names the common ones give the
/// parameters of their editing tools.
pub(crate) fn asked(input: &Value) -> Option<FilePatch> {
    let text = |of: &Value, keys: &[&str]| keys.iter().find_map(|key| of[*key].as_str()).map(str::to_string);
    let path = text(input, &["file_path", "filePath", "notebook_path", "path"])?;
    if let Some(content) = text(input, &["content"]) {
        return Some(FilePatch { path, patch: whole('+', &content) });
    }
    let edits = input["edits"].as_array().map_or_else(|| vec![input], |edits| edits.iter().collect());
    let edit = |edit: &Value| {
        let old = text(edit, &["old_string", "oldString", "oldText", "old_str"]).unwrap_or_default();
        let new = text(edit, &["new_string", "newString", "newText", "new_str", "new_source"]).unwrap_or_default();
        patch(&old, &new)
    };
    Some(FilePatch { path, patch: edits.into_iter().map(edit).collect() })
}

/// A patch that only adds (`sign` `+`) or removes (`-`) every line of `text`.
pub(crate) fn whole(sign: char, text: &str) -> String {
    text.lines().map(|line| format!("{sign}{line}\n")).collect()
}

/// `old` turned into `new`, as the body of a unified diff.
pub(crate) fn patch(old: &str, new: &str) -> String {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = |(a, b): &(&&str, &&str)| a == b;
    let start = old.iter().zip(&new).take_while(same).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(same).count();
    let (gone, come) = (&old[start..old.len() - end], &new[start..new.len() - end]);
    if gone.is_empty() && come.is_empty() {
        return String::new();
    }
    let mut lines: Vec<(char, &str)> = old[..start].iter().map(|l| (' ', *l)).collect();
    lines.extend(compare(gone, come));
    lines.extend(old[old.len() - end..].iter().map(|l| (' ', *l)));
    hunks(&lines)
}

/// The lines of both in order: kept (` `), only in `old` (`-`), only in `new` (`+`).
fn compare<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(char, &'a str)> {
    let (rows, columns) = (old.len(), new.len());
    if rows.saturating_mul(columns) > PAIRS {
        return old.iter().map(|l| ('-', *l)).chain(new.iter().map(|l| ('+', *l))).collect();
    }
    // The longest run of common lines from (i, j) on.
    let width = columns + 1;
    let mut common = vec![0u32; (rows + 1) * width];
    for i in (0..rows).rev() {
        for j in (0..columns).rev() {
            common[i * width + j] = if old[i] == new[j] {
                common[(i + 1) * width + j + 1] + 1
            } else {
                common[(i + 1) * width + j].max(common[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut lines = Vec::with_capacity(rows + columns);
    while i < rows || j < columns {
        if i < rows && j < columns && old[i] == new[j] {
            lines.push((' ', old[i]));
            (i, j) = (i + 1, j + 1);
        } else if j == columns || (i < rows && common[(i + 1) * width + j] >= common[i * width + j + 1]) {
            lines.push(('-', old[i]));
            i += 1;
        } else {
            lines.push(('+', new[j]));
            j += 1;
        }
    }
    lines
}

/// The changed lines with a few around them, each stretch under its `@@` line.
fn hunks(lines: &[(char, &str)]) -> String {
    let mut out = String::new();
    let (mut at, mut old, mut new) = (0, 1, 1);
    let near = |i: usize| {
        lines[i.saturating_sub(AROUND)..lines.len().min(i + AROUND + 1)].iter().any(|(sign, _)| *sign != ' ')
    };
    while at < lines.len() {
        if !near(at) {
            (at, old, new) = (at + 1, old + 1, new + 1);
            continue;
        }
        let stretch: Vec<_> = (at..lines.len()).take_while(|&i| near(i)).map(|i| lines[i]).collect();
        let olds = stretch.iter().filter(|(sign, _)| *sign != '+').count();
        let news = stretch.iter().filter(|(sign, _)| *sign != '-').count();
        out.push_str(&format!("@@ -{old},{olds} +{new},{news} @@\n"));
        for (sign, line) in &stretch {
            out.push(*sign);
            out.push_str(line);
            out.push('\n');
        }
        (at, old, new) = (at + stretch.len(), old + olds, new + news);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_shows_what_changed_and_a_little_around_it() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\nm\nn\n";
        let new = "a\nb\nc\nd\nE\nf\ng\nh\ni\nj\nk\nl\nm\nn\no\n";
        assert_eq!(
            patch(old, new),
            "@@ -2,7 +2,7 @@\n b\n c\n d\n-e\n+E\n f\n g\n h\n@@ -12,3 +12,4 @@\n l\n m\n n\n+o\n"
        );
        assert_eq!(patch("same\n", "same\n"), "");
        assert_eq!(patch("", "hi"), "@@ -1,0 +1,1 @@\n+hi\n");
        let file = |path: &str| FilePatch { path: path.into(), patch: patch(old, new) };
        let detail = ToolDetail { files: vec![file("a"), file("b"), file("a")], ..ToolDetail::default() };
        let changed: Vec<_> = detail.changed_files().into_iter().map(|f| (f.path, f.insertions, f.deletions)).collect();
        assert_eq!(changed, [("a".into(), 4, 2), ("b".into(), 2, 1)]);
    }

    #[test]
    fn long_output_keeps_its_start_and_its_end() {
        let long: String = (0..20_000).map(|n| format!("{n}\n")).collect();
        let kept = ToolDetail { output: long, ..ToolDetail::default() }.trimmed().output;
        assert!(kept.starts_with("0\n1\n") && kept.ends_with("19999") && kept.contains("\n…\n"));
        assert!(kept.chars().count() <= OUTPUT + 3);
    }
}
