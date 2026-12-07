//! 新 worktree 里没有被 git 忽略的文件（`.env`、`.env.local`…），Agent 第一步常常跑不起来。
//! 建好 worktree 后把主仓库里被忽略、又是要带过去的文件复制过去。
//!
//! 带哪些：仓库根目录有 `.worktreeinclude`（gitignore 的写法，Claude Code 也用这个约定）就按它；
//! 没有时带上任何一层的 `.env`、`.env.*`。只看被 git 忽略的文件：已跟踪的 worktree 里本来就有，
//! 没跟踪也没忽略的是用户正在写的新文件，不该悄悄带走。
//!
//! 被忽略的目录（`node_modules`、`target`）由 git 整个列出来、不展开，所以很快；规则里点名的目录整个复制，
//! 没点名的往里找要带的文件，常见的大目录不进去。

use std::path::{Path, PathBuf};

use anyhow::Result;

/// 写着要带哪些被忽略文件的文件，在仓库根目录。
pub const INCLUDE_FILE: &str = ".worktreeinclude";

/// 没有 [`INCLUDE_FILE`] 时的规则。
const DEFAULT_RULES: &str = ".env\n.env.*\n";

/// 没点名时不进去找的目录：装依赖、编译产物、缓存，动辄几万个文件，里面不会有要带的配置。
const HEAVY_DIRS: [&str; 16] = [
    "node_modules",
    ".git",
    "target",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".turbo",
    ".cache",
    ".venv",
    "venv",
    "__pycache__",
    ".gradle",
    "Pods",
    "DerivedData",
];

/// 往没点名的被忽略目录里找时，最多看多少项，免得碰上很大的目录卡住建任务。
const WALK_BUDGET: usize = 20_000;

/// 把 `from`（主仓库或别的 worktree）里被 git 忽略、又按规则要带的文件复制到新 worktree `to`。
/// `to` 里已经有的不覆盖。返回复制了几个文件。
pub fn copy_ignored(from: &Path, to: &Path) -> Result<usize> {
    let mut copied = 0;
    for rel in ignored_to_copy(from)? {
        let dest = to.join(&rel);
        if dest.symlink_metadata().is_ok() {
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if copy_entry(&from.join(&rel), &dest).is_ok() {
            copied += 1;
        }
    }
    Ok(copied)
}

/// Copies a private checkout input without following symlinked destination directories.
pub(crate) fn restore_directory(from: &Path, to: &Path) -> Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            match dest.symlink_metadata() {
                Ok(meta) if !meta.is_dir() => continue,
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&dest)?,
                Err(err) => return Err(err.into()),
            }
            restore_directory(&entry.path(), &dest)?;
        } else if dest.symlink_metadata().is_err() {
            copy_entry(&entry.path(), &dest)?;
        }
    }
    Ok(())
}

/// `repo` 里要带到新 worktree 的被忽略文件（相对仓库根目录的路径）。
pub fn ignored_to_copy(repo: &Path) -> Result<Vec<PathBuf>> {
    let rules = match std::fs::read_to_string(repo.join(INCLUDE_FILE)) {
        Ok(text) => Rules::parse(&text),
        Err(_) => Rules::parse(DEFAULT_RULES),
    };
    // 被忽略的目录只列一行（`node_modules/`），不展开。
    let listed = crate::git(repo, &["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"])?;
    let mut found = Vec::new();
    let mut budget = WALK_BUDGET;
    for entry in listed.split('\0').filter(|e| !e.is_empty()) {
        match entry.strip_suffix('/') {
            Some(dir) if rules.includes(dir, true) => collect_all(repo, dir, &rules, &mut found),
            Some(dir) if !is_heavy(dir) => search(repo, dir, &rules, &mut found, &mut budget),
            Some(_) => {}
            None if rules.includes(entry, false) => found.push(PathBuf::from(entry)),
            None => {}
        }
    }
    // git 有时把同一项列好几次（全是被忽略文件的目录既列目录、又列里面的文件）。
    found.sort();
    found.dedup();
    Ok(found)
}

/// The standard cache-directory marker (<https://bford.info/cachedir/>): Cargo's `target` and others write it; everything inside can be regenerated.
const CACHEDIR_TAG: &str = "CACHEDIR.TAG";

/// Directories in `repo` that can be removed and come back with a rebuild (relative to the repo root): git-ignored, and either carrying [`CACHEDIR_TAG`]
/// or named in `names`. Ones [`INCLUDE_FILE`] asks to copy into new worktrees don't count, and nothing that isn't ignored ever does.
pub fn build_dirs(repo: &Path, names: &[String]) -> Result<Vec<PathBuf>> {
    let rules = std::fs::read_to_string(repo.join(INCLUDE_FILE)).map(|text| Rules::parse(&text)).ok();
    let listed = crate::git(repo, &["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"])?;
    let mut found: Vec<PathBuf> = listed
        .split('\0')
        .filter_map(|entry| entry.strip_suffix('/'))
        .filter(|dir| {
            let name = dir.rsplit('/').next().unwrap_or(dir);
            let tagged = repo.join(dir).join(CACHEDIR_TAG).is_file();
            (tagged || names.iter().any(|n| n == name)) && !rules.as_ref().is_some_and(|r| r.includes(dir, true))
        })
        .map(PathBuf::from)
        .collect();
    found.sort();
    found.dedup();
    Ok(found)
}

fn is_heavy(rel: &str) -> bool {
    rel.rsplit('/').next().is_some_and(|name| HEAVY_DIRS.contains(&name))
}

/// 规则点名的目录：里面的文件都带上，规则里单独排除的除外。
fn collect_all(repo: &Path, rel: &str, rules: &Rules, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(repo.join(rel)) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = format!("{rel}/{name}");
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                if rules.includes(&child, true) {
                    collect_all(repo, &child, rules, found);
                }
            }
            Ok(_) if rules.includes(&child, false) => found.push(PathBuf::from(child)),
            Ok(_) => {}
            Err(_) => {}
        }
    }
}

/// 没点名的被忽略目录：往里找规则要带的。
fn search(repo: &Path, rel: &str, rules: &Rules, found: &mut Vec<PathBuf>, budget: &mut usize) {
    let Ok(entries) = std::fs::read_dir(repo.join(rel)) else { return };
    for entry in entries.flatten() {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = format!("{rel}/{name}");
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                if rules.includes(&child, true) {
                    collect_all(repo, &child, rules, found);
                } else if !HEAVY_DIRS.contains(&name.as_str()) {
                    search(repo, &child, rules, found, budget);
                }
            }
            Ok(_) if rules.includes(&child, false) => found.push(PathBuf::from(child)),
            _ => {}
        }
    }
}

/// 复制一个文件；符号链接照样建一个链接（链到的东西不跟着复制）。
fn copy_entry(src: &Path, dest: &Path) -> std::io::Result<()> {
    let meta = src.symlink_metadata()?;
    #[cfg(unix)]
    if meta.file_type().is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(src)?, dest);
    }
    if meta.is_dir() {
        return Ok(());
    }
    std::fs::copy(src, dest).map(|_| ())
}

/// gitignore 写法的一组规则。
struct Rules(Vec<Rule>);

struct Rule {
    pattern: Vec<char>,
    /// `!` 开头：不带。
    negate: bool,
    /// `/` 结尾：只配目录。
    dir_only: bool,
    /// 中间或开头有 `/`：从仓库根目录算起；否则配任何一层的名字。
    anchored: bool,
}

impl Rules {
    fn parse(text: &str) -> Self {
        let rules = text
            .lines()
            .filter_map(|line| {
                let line = line.trim_end();
                if line.is_empty() || line.starts_with('#') {
                    return None;
                }
                let (negate, line) = match line.strip_prefix('!') {
                    Some(rest) => (true, rest),
                    None => (false, line),
                };
                let (dir_only, line) = match line.strip_suffix('/') {
                    Some(rest) => (true, rest),
                    None => (false, line),
                };
                let anchored = line.contains('/');
                let line = line.strip_prefix('/').unwrap_or(line);
                (!line.is_empty()).then(|| Rule { pattern: line.chars().collect(), negate, dir_only, anchored })
            })
            .collect();
        Self(rules)
    }

    /// 最后一条配上的规则说了算：带（true）、不带（false），都没配上为 None。
    fn decide(&self, rel: &str, is_dir: bool) -> Option<bool> {
        let path: Vec<char> = rel.chars().collect();
        let name: Vec<char> = rel.rsplit('/').next().unwrap_or(rel).chars().collect();
        self.0.iter().rev().find_map(|rule| {
            if rule.dir_only && !is_dir {
                return None;
            }
            let target = if rule.anchored { &path } else { &name };
            wildmatch(&rule.pattern, target).then_some(!rule.negate)
        })
    }

    /// `rel`（相对仓库根目录）要不要带。配上自己的规则说了算；没有配上的，跟最近一层配上了的上层目录走，
    /// 所以 `secrets/` 带上整个目录时，`!secrets/key.pem` 还能把里面的一个排除掉。
    fn includes(&self, rel: &str, is_dir: bool) -> bool {
        if let Some(decided) = self.decide(rel, is_dir) {
            return decided;
        }
        let mut dir = rel;
        while let Some(at) = dir.rfind('/') {
            dir = &dir[..at];
            if let Some(decided) = self.decide(dir, true) {
                return decided;
            }
        }
        false
    }
}

/// gitignore 的通配：`*`、`?` 不跨 `/`，`**` 跨目录，`[a-z]`、`[!a-z]` 是字符集，`\` 转义。
fn wildmatch(p: &[char], t: &[char]) -> bool {
    match p.first() {
        None => t.is_empty(),
        Some('*') if p.get(1) == Some(&'*') => {
            let rest = &p[2..];
            match rest.split_first() {
                // `**/`：零层或多层目录。
                Some(('/', after)) => {
                    wildmatch(after, t) || t.iter().enumerate().any(|(i, &c)| c == '/' && wildmatch(after, &t[i + 1..]))
                }
                _ => (0..=t.len()).any(|i| wildmatch(rest, &t[i..])),
            }
        }
        Some('*') => {
            let rest = &p[1..];
            for i in 0..=t.len() {
                if wildmatch(rest, &t[i..]) {
                    return true;
                }
                if t.get(i) == Some(&'/') {
                    break;
                }
            }
            false
        }
        Some('?') => t.first().is_some_and(|&c| c != '/') && wildmatch(&p[1..], &t[1..]),
        Some('[') => match class(&p[1..], t.first().copied()) {
            Some((true, len)) => wildmatch(&p[1 + len..], &t[1..]),
            Some((false, _)) => false,
            // 没有配对的 `]`：当普通字符。
            None => t.first() == Some(&'[') && wildmatch(&p[1..], &t[1..]),
        },
        Some('\\') if p.len() > 1 => t.first() == Some(&p[1]) && wildmatch(&p[2..], &t[1..]),
        Some(&c) => t.first() == Some(&c) && wildmatch(&p[1..], &t[1..]),
    }
}

/// `[` 后面的字符集配不配得上 `c`。返回（配上没有，字符集连同 `]` 占几个字符）；没有 `]` 时为 None。
fn class(p: &[char], c: Option<char>) -> Option<(bool, usize)> {
    let (negate, start) = match p.first() {
        Some('!' | '^') => (true, 1),
        _ => (false, 0),
    };
    // 紧跟在开头的 `]` 是普通字符。
    let end = p.iter().skip(start + 1).position(|&x| x == ']')? + start + 1;
    let set = &p[start..end];
    let Some(c) = c.filter(|&c| c != '/') else { return Some((false, end + 1)) };
    let mut hit = false;
    let mut i = 0;
    while i < set.len() {
        if i + 2 < set.len() && set[i + 1] == '-' {
            hit |= set[i] <= c && c <= set[i + 2];
            i += 3;
        } else {
            hit |= set[i] == c;
            i += 1;
        }
    }
    Some((hit != negate, end + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// 一个仓库：忽略 `.env*`、`node_modules/`、`secrets/`、`*.log`，`.env.example` 已跟踪。
    fn repo() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        write(&repo.join(".gitignore"), ".env*\n!.env.example\nnode_modules/\nsecrets/\n*.log\n");
        write(&repo.join(".env.example"), "KEY=\n");
        write(&repo.join("README.md"), "shop\n");
        crate::init_repo(&repo).unwrap();
        write(&repo.join(".env"), "KEY=1\n");
        write(&repo.join(".env.local"), "KEY=2\n");
        write(&repo.join("apps/web/.env.development"), "KEY=3\n");
        write(&repo.join("node_modules/pkg/.env"), "KEY=4\n");
        write(&repo.join("node_modules/pkg/index.js"), "\n");
        write(&repo.join("secrets/api.json"), "{}\n");
        write(&repo.join("secrets/nested/.env"), "KEY=5\n");
        write(&repo.join("debug.log"), "log\n");
        // 没跟踪也没忽略：用户正在写的新文件，不带。
        write(&repo.join("draft.env"), "KEY=6\n");
        write(&repo.join("notes/.env.todo"), "x\n");
        git(&repo, &["check-ignore", "-q", ".env"]);
        (dir, repo)
    }

    fn sorted(mut files: Vec<PathBuf>) -> Vec<String> {
        files.sort();
        files.into_iter().map(|p| p.to_string_lossy().replace('\\', "/")).collect()
    }

    /// 没有 `.worktreeinclude`：带上各层被忽略的 `.env`、`.env.*`，不进 node_modules，已跟踪的不算。
    #[test]
    fn copies_ignored_env_files_by_default() {
        let (_dir, repo) = repo();
        // notes/.env.todo 被 `.env*` 忽略了，所以带上；draft.env 不是 .env 开头，没被忽略。
        assert_eq!(
            sorted(ignored_to_copy(&repo).unwrap()),
            [".env", ".env.local", "apps/web/.env.development", "notes/.env.todo", "secrets/nested/.env"]
        );
    }

    /// Build output: ignored directories named on the list or carrying the cache marker; ignored files, ones asked to be copied, and unignored ones don't count.
    #[test]
    fn build_dirs_are_ignored_and_known_or_tagged() {
        let (_dir, repo) = repo();
        write(&repo.join(".gitignore"), ".env*\nnode_modules/\nsecrets/\n*.log\nout/\ncache/\n");
        write(&repo.join("out/CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55\n");
        write(&repo.join("cache/data.bin"), "x\n");
        write(&repo.join("dist/app.js"), "\n");
        let names = vec!["node_modules".to_string(), "dist".to_string(), "secrets".to_string()];
        assert_eq!(sorted(build_dirs(&repo, &names).unwrap()), ["node_modules", "out", "secrets"]);
        write(&repo.join(INCLUDE_FILE), "secrets/\n");
        assert_eq!(sorted(build_dirs(&repo, &names).unwrap()), ["node_modules", "out"]);
    }

    /// 有 `.worktreeinclude`：按它来，点名的目录整个带上，`!` 排除；没被忽略的照样不带。
    #[test]
    fn follows_worktreeinclude() {
        let (_dir, repo) = repo();
        write(&repo.join(INCLUDE_FILE), "# local config\n/.env*\n!.env.local\nsecrets/\n*.log\nREADME.md\ndraft.env\n");
        assert_eq!(
            sorted(ignored_to_copy(&repo).unwrap()),
            [".env", "debug.log", "secrets/api.json", "secrets/nested/.env"]
        );

        write(&repo.join(INCLUDE_FILE), "secrets/\n!secrets/api.json\n");
        assert_eq!(sorted(ignored_to_copy(&repo).unwrap()), ["secrets/nested/.env"], "点名的目录里排除一个文件");

        write(&repo.join(INCLUDE_FILE), "/apps/**/.env.*\nnode_modules/\n");
        let found = sorted(ignored_to_copy(&repo).unwrap());
        assert_eq!(found, ["apps/web/.env.development", "node_modules/pkg/.env", "node_modules/pkg/index.js"]);
    }

    /// 复制到新 worktree：目录跟着建好，worktree 里已经有的不覆盖。
    #[test]
    fn copies_into_a_new_worktree_without_overwriting() {
        let (dir, repo) = repo();
        let worktree = dir.path().join("wt");
        crate::add_worktree(&repo, &worktree, "duolo/1-x", &crate::current_branch(&repo).unwrap()).unwrap();
        write(&worktree.join(".env.local"), "mine\n");
        let copied = copy_ignored(&repo, &worktree).unwrap();
        assert_eq!(copied, 4);
        assert_eq!(std::fs::read_to_string(worktree.join(".env")).unwrap(), "KEY=1\n");
        assert_eq!(std::fs::read_to_string(worktree.join("apps/web/.env.development")).unwrap(), "KEY=3\n");
        assert_eq!(std::fs::read_to_string(worktree.join(".env.local")).unwrap(), "mine\n");
        // 提交过的文件，Windows 上签出时可能换成 CRLF。
        assert_eq!(std::fs::read_to_string(worktree.join(".env.example")).unwrap().replace("\r\n", "\n"), "KEY=\n");
        assert!(!worktree.join("node_modules").exists());
    }

    #[test]
    fn gitignore_style_patterns() {
        let rules = |text| Rules::parse(text);
        let r = rules("*.env\n/top.txt\nconf/*.json\n**/deep/x\na/**/b\n[ab]c?\n!keep.env\nbuild/\n");
        assert!(r.includes("x.env", false) && r.includes("sub/y.env", false));
        assert!(!r.includes("keep.env", false), "! 排除");
        assert!(r.includes("top.txt", false) && !r.includes("sub/top.txt", false), "/ 开头只配根目录");
        assert!(r.includes("conf/a.json", false) && !r.includes("conf/sub/a.json", false), "* 不跨目录");
        assert!(r.includes("deep/x", false) && r.includes("p/q/deep/x", false));
        assert!(r.includes("a/b", false) && r.includes("a/x/y/b", false));
        assert!(r.includes("ac1", false) && r.includes("bcd", false) && !r.includes("cc1", false));
        assert!(r.includes("build", true) && !r.includes("build", false), "/ 结尾只配目录");
        assert!(r.includes("build/out.js", false), "目录配上了，里面的都算");
        let r = rules("secrets/\n!secrets/key.pem\n!secrets/old/\n");
        assert!(r.includes("secrets/api.json", false) && r.includes("secrets/a/b.json", false));
        assert!(!r.includes("secrets/key.pem", false), "带上的目录里还能排除一个文件");
        assert!(!r.includes("secrets/old", true) && !r.includes("secrets/old/x", false), "也能排除一个子目录");
    }
}
