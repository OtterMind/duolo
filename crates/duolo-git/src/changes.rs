//! 任务改了哪些文件、每个文件的 diff。都相对任务分出来的提交（[`fork_point`]）算，到 worktree 现在的样子
//! （[`snapshot_tree`]：包括没提交的改动和还没加进 git 的新文件），不动 worktree、分支和暂存区。

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;

use super::{fork_point, git, git_raw, snapshot_tree};

/// 列表最多列这么多个文件（通常是忘了忽略的生成物），多的只算个数。
const MAX_FILES: usize = 3000;
/// 比这大的文件不算 diff（大概是生成的、打包的文件）。
const MAX_DIFF_BYTES: u64 = 4 * 1024 * 1024;
/// 一个文件的 diff 最多给这么多行，多的截掉。
const MAX_DIFF_LINES: usize = 20_000;

/// 文件名原样输出，不转义成 `\346\226…`；不用外部 diff 工具，不按 textconv 转换。
const PLAIN: [&str; 2] = ["-c", "core.quotePath=false"];

/// 文件是怎么改的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
}

/// 改动列表里的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    /// 现在的路径（删掉的文件是原来的路径），相对仓库根目录，用 `/` 分隔。
    pub path: String,
    /// 改名前的路径。
    pub old_path: Option<String>,
    pub kind: ChangeKind,
    pub insertions: u32,
    pub deletions: u32,
    /// 二进制文件：没有行数。
    pub binary: bool,
}

/// 任务的全部改动。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    /// 从哪个提交算起（任务分出来的地方）。
    pub from: String,
    /// 算到哪里：worktree 现在的样子写成的 tree 对象。看某个文件的 diff 时原样交回 [`file_diff`]。
    pub to: String,
    pub files: Vec<FileChange>,
    /// 文件太多时没列出来的个数。
    pub more: usize,
    /// worktree 里有没提交的改动（包括新文件）。
    pub uncommitted: bool,
    /// 任务分支上从分出来之后的提交数。
    pub commits: u32,
}

/// diff 里一行是什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// 在原来的文件里是第几行（新加的行没有）。
    pub old: Option<u32>,
    /// 在现在的文件里是第几行（删掉的行没有）。
    pub new: Option<u32>,
    pub text: String,
}

/// diff 的一段（`@@ -a,b +c,d @@`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// `@@` 后面 git 给的上下文（一般是所在的函数），可以为空。
    pub section: String,
    pub old_start: u32,
    pub new_start: u32,
    pub lines: Vec<DiffLine>,
}

/// 一个文件的 diff。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileDiff {
    pub hunks: Vec<Hunk>,
    pub binary: bool,
    /// 文件太大，没有算 diff。
    pub too_large: bool,
    /// diff 太长，后面的截掉了。
    pub truncated: bool,
}

/// 只认提交号、tree 号（十六进制）：这两个值从界面传回来，不能让它变成 git 的选项。
fn object_id(id: &str) -> Result<&str> {
    if !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        anyhow::bail!("not an object id: {id}")
    }
}

/// 任务相对 `base` 改了哪些文件（见模块说明）。
pub fn changed_files(worktree: &Path, base: &str) -> Result<Changes> {
    // 没有共同的提交（例如任务新建了孤立分支）时直接和 base 比，和 diff_stat 一样。
    let from = fork_point(worktree, base).unwrap_or_else(|_| crate::base_ref(worktree, base));
    let from = git(worktree, &["rev-parse", "--verify", &format!("{from}^{{commit}}")])?;
    let to = snapshot_tree(worktree)?;
    let diff = |format: &str| {
        git_raw(
            worktree,
            &[&PLAIN[..], &["diff", "--no-ext-diff", format, "-z", "--find-renames", &from, &to]].concat(),
            &[],
        )
    };
    let mut files = parse_name_status(&diff("--name-status")?);
    let counts = parse_numstat(&diff("--numstat")?);
    for file in &mut files {
        match counts.get(&file.path) {
            Some(Some((ins, del))) => (file.insertions, file.deletions) = (*ins, *del),
            Some(None) => file.binary = true,
            None => {}
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let more = files.len().saturating_sub(MAX_FILES);
    files.truncate(MAX_FILES);
    let status = git_raw(worktree, &["status", "--porcelain", "-z", "--untracked-files=normal"], &[])?;
    let commits = git(worktree, &["rev-list", "--count", &format!("{from}..HEAD")])?.parse().unwrap_or(0);
    Ok(Changes { from, to, files, more, uncommitted: !status.is_empty(), commits })
}

/// `git diff --name-status -z`：`M\0路径\0`，改名是 `R100\0原来的\0现在的\0`。
fn parse_name_status(out: &str) -> Vec<FileChange> {
    let mut fields = out.split('\0');
    let mut files = Vec::new();
    while let Some(status) = fields.next().filter(|s| !s.is_empty()) {
        let file = |kind, path: Option<&str>, old_path: Option<&str>| FileChange {
            path: path.unwrap_or_default().to_string(),
            old_path: old_path.map(String::from),
            kind,
            insertions: 0,
            deletions: 0,
            binary: false,
        };
        let change = match status.as_bytes()[0] {
            b'R' => {
                let old = fields.next();
                file(ChangeKind::Renamed, fields.next(), old)
            }
            // 复制（没打开复制检测时不会出现）当作新文件。
            b'C' => {
                let _ = fields.next();
                file(ChangeKind::Added, fields.next(), None)
            }
            b'A' => file(ChangeKind::Added, fields.next(), None),
            b'D' => file(ChangeKind::Deleted, fields.next(), None),
            // M、T（文件类型变了，例如普通文件换成链接）等都算修改。
            _ => file(ChangeKind::Modified, fields.next(), None),
        };
        if !change.path.is_empty() {
            files.push(change);
        }
    }
    files
}

/// `git diff --numstat -z`：`增\t删\t路径\0`，改名是 `增\t删\t\0原来的\0现在的\0`；二进制文件的增删是 `-`。
/// 按现在的路径返回行数，二进制文件为 None。
fn parse_numstat(out: &str) -> HashMap<String, Option<(u32, u32)>> {
    let mut fields = out.split('\0');
    let mut counts = HashMap::new();
    while let Some(record) = fields.next().filter(|s| !s.is_empty()) {
        let mut parts = record.splitn(3, '\t');
        let (Some(ins), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let path = if path.is_empty() {
            let _old = fields.next();
            fields.next().unwrap_or_default()
        } else {
            path
        };
        let lines = ins.parse().ok().zip(del.parse().ok());
        counts.insert(path.to_string(), lines);
    }
    counts
}

/// Diff of a single file from `from` to `to` (as returned by [`changed_files`]). Pass `old_path` for renamed files.
pub fn file_diff(worktree: &Path, from: &str, to: &str, path: &str, old_path: Option<&str>) -> Result<FileDiff> {
    if path.is_empty() || old_path.is_some_and(str::is_empty) {
        return Ok(FileDiff::default());
    }
    let (from, to) = (object_id(from)?, object_id(to)?);
    let obj_type = |rev: &str, p: &str| git(worktree, &["cat-file", "-t", &format!("{rev}:{p}")]).ok();
    if [obj_type(from, old_path.unwrap_or(path)), obj_type(to, path)].iter().flatten().any(|t| t == "tree") {
        return Ok(FileDiff::default());
    }
    // Check blob size first so huge generated files return `too_large` without buffering hundreds of MB of diff text.
    let size = |rev: &str, p: &str| {
        git(worktree, &["cat-file", "-s", &format!("{rev}:{p}")]).ok().and_then(|s| s.parse::<u64>().ok())
    };
    let sizes = [size(from, old_path.unwrap_or(path)), size(to, path)];
    if sizes.iter().flatten().any(|s| *s > MAX_DIFF_BYTES) {
        return Ok(FileDiff { too_large: true, ..FileDiff::default() });
    }
    let mut args = vec![
        "--literal-pathspecs",
        "diff",
        "--no-ext-diff",
        "--no-color",
        "--find-renames",
        "-U3",
        from,
        to,
        "--",
        path,
    ];
    args.extend(old_path);
    let out = crate::git_raw_bounded(
        worktree,
        &[&PLAIN[..], &args].concat(),
        &[("GIT_LITERAL_PATHSPECS", std::ffi::OsStr::new("1"))],
        Some(16 * 1024 * 1024),
    )?;
    Ok(parse_diff(&out))
}

/// 读 `git diff` 的输出（一个文件）。
fn parse_diff(out: &str) -> FileDiff {
    let mut diff = FileDiff::default();
    let (mut old, mut new, mut count) = (0u32, 0u32, 0usize);
    let mut in_hunk = false;
    for line in out.split('\n') {
        if let Some(rest) = line.strip_prefix("@@ ") {
            let Some((ranges, section)) = rest.split_once(" @@") else { continue };
            let mut ranges = ranges.split(' ');
            let start = |r: Option<&str>| -> u32 {
                r.and_then(|r| r[1..].split(',').next()).and_then(|n| n.parse().ok()).unwrap_or(0)
            };
            (old, new) = (start(ranges.next()), start(ranges.next()));
            diff.hunks.push(Hunk {
                section: section.trim().to_string(),
                old_start: old,
                new_start: new,
                lines: Vec::new(),
            });
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
                diff.binary = true;
            }
            continue;
        }
        let Some(hunk) = diff.hunks.last_mut() else { continue };
        let (kind, text) = match line.as_bytes().first() {
            Some(b'+') => (LineKind::Added, &line[1..]),
            Some(b'-') => (LineKind::Deleted, &line[1..]),
            Some(b' ') => (LineKind::Context, &line[1..]),
            // `\ No newline at end of file`
            Some(b'\\') => continue,
            // 下一个文件的开头（只有一个文件时不会出现），或者最后的空行。
            _ => {
                in_hunk = line.is_empty();
                continue;
            }
        };
        if count >= MAX_DIFF_LINES {
            diff.truncated = true;
            break;
        }
        count += 1;
        let line = DiffLine {
            kind,
            old: (kind != LineKind::Added).then_some(old),
            new: (kind != LineKind::Deleted).then_some(new),
            text: text.strip_suffix('\r').unwrap_or(text).to_string(),
        };
        old += u32::from(kind != LineKind::Added);
        new += u32::from(kind != LineKind::Deleted);
        hunk.lines.push(line);
    }
    diff
}

/// 任务相对 `base` 的完整 diff（`git diff` 的格式），给命令行用。
pub fn diff_text(worktree: &Path, base: &str) -> Result<String> {
    let changes = changed_files(worktree, base)?;
    git_raw(
        worktree,
        &[&PLAIN[..], &["diff", "--no-ext-diff", "--find-renames", &changes.from, &changes.to]].concat(),
        &[],
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{add_worktree, commit_all, current_branch, init_repo};

    /// 一个仓库和它的 worktree（在 `feat` 分支上），返回基准分支名。
    fn repo_with_worktree() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(repo.join("old.txt"), "keep me\n".repeat(20)).unwrap();
        std::fs::write(repo.join("gone.txt"), "bye\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
        init_repo(&repo).unwrap();
        let wt = dir.path().join("wt");
        add_worktree(&repo, &wt, "feat", "HEAD").unwrap();
        let base = current_branch(&repo).unwrap();
        (dir, repo, wt, base)
    }

    fn find<'a>(changes: &'a Changes, path: &str) -> &'a FileChange {
        changes.files.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} not in {:?}", changes.files))
    }

    #[test]
    fn lists_every_kind_of_change_including_uncommitted_and_new_files() {
        let (_dir, repo, wt, base) = repo_with_worktree();
        let empty = changed_files(&wt, &base).unwrap();
        assert!(empty.files.is_empty() && !empty.uncommitted && empty.commits == 0, "{empty:?}");

        // 别人往基准分支上的提交不算。
        std::fs::write(repo.join("theirs.txt"), "x\n").unwrap();
        commit_all(&repo, "theirs").unwrap();

        // 提交过的改名、没提交的修改和删除、新文件（含中文名）、二进制文件、被忽略的文件。
        std::fs::rename(wt.join("old.txt"), wt.join("new.txt")).unwrap();
        commit_all(&wt, "rename").unwrap();
        std::fs::write(wt.join("a.txt"), "one\n2\nthree\nfour\n").unwrap();
        std::fs::remove_file(wt.join("gone.txt")).unwrap();
        std::fs::write(wt.join("新文件.txt"), "你好\n").unwrap();
        std::fs::write(wt.join("pic.bin"), b"\0\x01\x02").unwrap();
        std::fs::write(wt.join("debug.log"), "noise\n").unwrap();
        let before = git(&wt, &["status", "--porcelain"]).unwrap();

        let changes = changed_files(&wt, &base).unwrap();
        assert!(changes.uncommitted);
        assert_eq!(changes.commits, 1);
        let paths: Vec<&str> = changes.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.txt", "gone.txt", "new.txt", "pic.bin", "新文件.txt"]);
        let a = find(&changes, "a.txt");
        assert_eq!((a.kind, a.insertions, a.deletions), (ChangeKind::Modified, 2, 1));
        assert_eq!(find(&changes, "gone.txt").kind, ChangeKind::Deleted);
        let renamed = find(&changes, "new.txt");
        assert_eq!((renamed.kind, renamed.old_path.as_deref()), (ChangeKind::Renamed, Some("old.txt")));
        assert!(find(&changes, "pic.bin").binary);
        assert_eq!(find(&changes, "新文件.txt").kind, ChangeKind::Added);
        assert_eq!(git(&wt, &["status", "--porcelain"]).unwrap(), before, "worktree 和暂存区没动");

        // 一个文件的 diff：行号、增删。
        let diff = file_diff(&wt, &changes.from, &changes.to, "a.txt", None).unwrap();
        assert!(!diff.binary && !diff.too_large && diff.hunks.len() == 1);
        let lines: Vec<(LineKind, Option<u32>, Option<u32>, &str)> =
            diff.hunks[0].lines.iter().map(|l| (l.kind, l.old, l.new, l.text.as_str())).collect();
        assert_eq!(
            lines,
            [
                (LineKind::Context, Some(1), Some(1), "one"),
                (LineKind::Deleted, Some(2), None, "two"),
                (LineKind::Added, None, Some(2), "2"),
                (LineKind::Context, Some(3), Some(3), "three"),
                (LineKind::Added, None, Some(4), "four"),
            ]
        );
        let added = file_diff(&wt, &changes.from, &changes.to, "新文件.txt", None).unwrap();
        assert_eq!(added.hunks[0].lines[0].text, "你好");
        assert!(file_diff(&wt, &changes.from, &changes.to, "pic.bin", None).unwrap().binary);
        let renamed = file_diff(&wt, &changes.from, &changes.to, "new.txt", Some("old.txt")).unwrap();
        assert!(renamed.hunks.is_empty(), "只改了名，没有内容的改动");

        let text = diff_text(&wt, &base).unwrap();
        assert!(text.contains("+four") && text.contains("新文件.txt") && !text.contains("theirs"), "{text}");
    }

    #[test]
    fn large_files_and_bad_ids_are_refused() {
        let (_dir, _repo, wt, base) = repo_with_worktree();
        std::fs::write(wt.join("big.txt"), "x\n".repeat(3 * 1024 * 1024)).unwrap();
        let changes = changed_files(&wt, &base).unwrap();
        let diff = file_diff(&wt, &changes.from, &changes.to, "big.txt", None).unwrap();
        assert!(diff.too_large && diff.hunks.is_empty());
        assert!(file_diff(&wt, "--output=/tmp/x", &changes.to, "big.txt", None).is_err());
    }

    #[test]
    fn diff_lines_keep_trailing_spaces_and_skip_markers() {
        let out = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@ fn main()\n-a\n\\ No newline at end of file\n+a\n  \n";
        let diff = parse_diff(out);
        assert_eq!(diff.hunks[0].section, "fn main()");
        let texts: Vec<&str> = diff.hunks[0].lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["a", "a", " "]);
        assert_eq!(diff.hunks[0].lines[2].new, Some(2));
    }
}
