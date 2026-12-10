//! 任务页的"改动"：看改了哪些文件和 diff、按行留言交回给写代码的 Agent、合并进基准分支、提 PR。
//!
//! git 要好几秒（大仓库、推送、`gh` 联网），都不拿着引擎的锁做：先拿锁读出任务的 worktree 和基准分支，再放开锁干活。

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use anyhow::Result;
use duolo_core::{TaskId, UserError};
use duolo_git::{Changes, FileDiff, Merged, PrTarget, PullRequest, PullRequestDraft};

use crate::engine::Engine;

fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|p| p.into_inner())
}

/// 任务的 worktree 和基准分支；任务正在关闭时报错。
fn task_place(engine: &Mutex<Engine>, id: TaskId) -> Result<(PathBuf, String)> {
    let engine = lock(engine);
    engine.check_open(id)?;
    let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
    // 直接在项目文件夹里运行的任务没有分支，看改动、合并、提 PR 都做不了。
    if task.in_place {
        return Err(UserError::NeedsGit.into());
    }
    Ok((task.worktree.clone(), task.base.clone()))
}

/// The local branches the task can be based on: its repository's, other than its own.
pub fn task_branches(engine: &Mutex<Engine>, id: TaskId) -> Result<Vec<String>> {
    let (worktree, _) = task_place(engine, id)?;
    let own = lock(engine).state().task(id).map(|t| t.branch.clone());
    let mut branches = duolo_git::branches(&worktree)?;
    branches.retain(|b| Some(b) != own.as_ref());
    Ok(branches)
}

/// Bases the task on another local branch of its repository (see [`Engine::set_base`]).
pub fn set_base(engine: &Mutex<Engine>, id: TaskId, base: &str) -> Result<()> {
    let base = base.trim();
    let (worktree, _) = task_place(engine, id)?;
    if !duolo_git::branch_exists(&worktree, base) {
        return Err(UserError::BaseNotUsable { name: base.into() }.into());
    }
    lock(engine).set_base(id, base)
}

/// 任务改了哪些文件（包括没提交的改动和新文件）。
pub fn task_changes(engine: &Mutex<Engine>, id: TaskId) -> Result<Changes> {
    let (worktree, base) = task_place(engine, id)?;
    duolo_git::changed_files(&worktree, &base)
}

/// 一个文件的 diff，`from` / `to` 是 [`task_changes`] 给的。
pub fn task_file_diff(
    engine: &Mutex<Engine>,
    id: TaskId,
    from: &str,
    to: &str,
    path: &str,
    old_path: Option<&str>,
) -> Result<FileDiff> {
    let (worktree, _) = task_place(engine, id)?;
    duolo_git::file_diff(&worktree, from, to, path, old_path)
}

/// 任务相对基准分支的完整 diff（命令行用）。
pub fn task_diff_text(engine: &Mutex<Engine>, id: TaskId) -> Result<String> {
    let (worktree, base) = task_place(engine, id)?;
    duolo_git::diff_text(&worktree, &base)
}

/// 没给提交信息时用的：任务的标题。
pub fn default_commit_message(engine: &Mutex<Engine>, id: TaskId) -> Result<String> {
    let engine = lock(engine);
    let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
    Ok(if task.title.trim().is_empty() { format!("Duolo task #{}", id.0) } else { task.title.clone() })
}

/// 合并的结果，加上有没有先提交没提交的改动。
#[derive(Debug, Clone)]
pub struct MergeResult {
    pub merged: Merged,
    pub committed: bool,
}

/// 先用 `message` 提交没提交的改动，再把任务的分支合并进基准分支（见 [`duolo_git::merge_into_base`]）。
/// 不能快进时 `merge_commit` 为 true 才建合并提交。
/// `confirmed` is the base the user saw when confirming the merge: when the task's base has changed since (from
/// another window), nothing is merged and the user is asked again.
pub fn merge_task(
    engine: &Mutex<Engine>,
    id: TaskId,
    message: &str,
    merge_commit: bool,
    confirmed: Option<&str>,
) -> Result<MergeResult> {
    let (worktree, base) = task_place(engine, id)?;
    if confirmed.is_some_and(|confirmed| confirmed != base) {
        return Err(UserError::BaseChanged { base }.into());
    }
    let committed = duolo_git::commit_changes(&worktree, message)?;
    let merged = duolo_git::merge_into_base(&worktree, &base, merge_commit)?;
    Ok(MergeResult { merged, committed })
}

/// PR 能合并到远程的哪些分支、默认哪个（要问远程，几秒）。
pub fn pr_target(engine: &Mutex<Engine>, id: TaskId) -> Result<PrTarget> {
    let (worktree, base) = task_place(engine, id)?;
    duolo_git::pr_target(&worktree, &base)
}

/// 没给提交信息时用的 PR 标题和说明：从 issue 建的用 issue 的完整标题、只关联 issue
/// （需求里还有写给 Agent 的话，不该贴进 PR）；否则是任务的标题和需求。
pub fn default_pr_text(engine: &Mutex<Engine>, id: TaskId) -> Result<(String, String)> {
    let engine = lock(engine);
    let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
    Ok(match &task.issue {
        Some(issue) => (issue.title.clone(), format!("Fixes {}", issue.url)),
        None => (task.title.clone(), task.prompt.clone()),
    })
}

/// 先用 `message` 提交没提交的改动，推送任务的分支，用 `gh` 创建合并到远程 `base` 分支的 PR；
/// `base` 为 None 时用 [`pr_target`] 默认的。
pub fn pull_request(
    engine: &Mutex<Engine>,
    id: TaskId,
    message: &str,
    title: &str,
    body: &str,
    base: Option<&str>,
) -> Result<PullRequest> {
    let (worktree, task_base) = task_place(engine, id)?;
    let base = match base {
        Some(base) => base.to_string(),
        None => duolo_git::pr_target(&worktree, &task_base)?.base,
    };
    duolo_git::commit_changes(&worktree, message)?;
    let draft = PullRequestDraft { title: title.to_string(), body: body.to_string(), base };
    duolo_git::create_pull_request(&worktree, &draft)
}

/// diff 上的一条留言：哪个文件的哪几行，那几行的代码，说了什么。
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineComment {
    pub path: String,
    pub start: u32,
    pub end: u32,
    /// 留言在删掉的行上：行号是原来的文件里的。
    #[serde(default)]
    pub old: bool,
    #[serde(default)]
    pub code: String,
    pub body: String,
}

/// 把留言组成一条发给 Agent 的话（英文，见 docs/i18n.md 的"发给 Agent 的提示词"）。
pub fn comments_message(comments: &[LineComment]) -> String {
    let mut text = String::from(
        "I reviewed your changes and left comments on specific lines. Please address each one \
(line numbers are in the current version of the file unless noted):\n",
    );
    for (i, c) in comments.iter().enumerate() {
        let lines = if c.start == c.end { format!("line {}", c.start) } else { format!("lines {}-{}", c.start, c.end) };
        let old = if c.old { ", removed lines (numbers in the original version)" } else { "" };
        text.push_str(&format!("\n{}. {} ({lines}{old})\n", i + 1, c.path));
        let code = c.code.trim_end_matches('\n');
        if !code.trim().is_empty() {
            // 代码里有 ``` 时用更长的围栏。
            let fence = "`".repeat(3.max(longest_backticks(code) + 1));
            text.push_str(&format!("{fence}\n{code}\n{fence}\n"));
        }
        text.push_str(c.body.trim());
        text.push('\n');
    }
    text.trim_end().to_string()
}

fn longest_backticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

impl Engine {
    /// 把 diff 上的留言发给任务写代码的 Agent：在运行时用 [`Engine::submit`]（它停在对话框上时先排队），
    /// 没在运行时接着上次的会话启动，准备好后再发。
    pub fn send_comments(&mut self, task: TaskId, comments: &[LineComment]) -> Result<()> {
        let comments: Vec<LineComment> = comments.iter().filter(|c| !c.body.trim().is_empty()).cloned().collect();
        if comments.is_empty() {
            return Ok(());
        }
        self.check_open(task)?;
        let text = comments_message(&comments);
        let key = self.writer_key(task)?;
        if self.is_running(key) {
            self.submit(key, &text)
        } else {
            self.start_agent(key)?;
            self.queue_message(key, text);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_become_one_message_with_paths_lines_and_code() {
        let comments = [
            LineComment {
                path: "src/a.rs".into(),
                start: 3,
                end: 3,
                old: false,
                code: "let x = 1;".into(),
                body: "Use a constant".into(),
            },
            LineComment {
                path: "README.md".into(),
                start: 10,
                end: 12,
                old: true,
                code: "```sh\nrun\n```".into(),
                body: " Why was this removed? ".into(),
            },
        ];
        let text = comments_message(&comments);
        assert!(text.contains("\n1. src/a.rs (line 3)\n```\nlet x = 1;\n```\nUse a constant\n"), "{text}");
        assert!(text.contains("2. README.md (lines 10-12, removed lines"), "{text}");
        assert!(text.contains("````\n```sh\nrun\n```\n````\nWhy was this removed?"), "{text}");
    }
}
