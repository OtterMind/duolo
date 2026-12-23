//! Optional test that writes: run it only against a throwaway project (a local GitLab test instance). It clones the
//! project, opens two stacked reviews into `DUOLO_REVIEW_WRITE_BASE`, comments, replies, resolves, edits, merges the
//! lower one, moves the upper one down and closes it.
use duolo_git::{create_pull_request, hosting, stack_of, MergeHow, PullRequestDraft, ReviewEdit, ReviewState};
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn commit(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", file]);
    git(dir, &["-c", "user.name=Duolo", "-c", "user.email=duolo@example.test", "commit", "-qm", file]);
}

#[test]
#[ignore = "writes: set DUOLO_REVIEW_WRITE_URL (a throwaway project's clone URL) and DUOLO_REVIEW_WRITE_BASE"]
fn a_stack_of_reviews_from_open_to_merged() -> anyhow::Result<()> {
    let url = std::env::var("DUOLO_REVIEW_WRITE_URL")?;
    let base = std::env::var("DUOLO_REVIEW_WRITE_BASE")?;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("clone");
    let out = Command::new("git").args(["clone", "-q", &url]).arg(&dir).env("GIT_TERMINAL_PROMPT", "0").output()?;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let (lower, upper) = (format!("duolo-live-a-{stamp}"), format!("duolo-live-b-{stamp}"));
    // Files of their own: an earlier run's are on the base already, merged.
    let (low, moved, up) = (format!("lower-{stamp}.txt"), format!("moved-{stamp}.txt"), format!("upper-{stamp}.txt"));

    git(&dir, &["checkout", "-q", "-b", &lower, &format!("origin/{base}")]);
    commit(&dir, &low, "one\ntwo\nthree\n");
    let draft = PullRequestDraft {
        title: "-Live lower".into(),
        body: "-starts with a dash".into(),
        base: base.clone(),
        draft: true,
    };
    let opened = create_pull_request(&dir, &draft)?;
    assert!(!opened.existed && opened.pushed_only.is_none(), "{opened:?}");
    let host = hosting(&dir, &lower)?;
    let review = host.review_for_branch(&lower)?.expect("the review just opened");
    assert_eq!((review.url.as_str(), review.draft, review.base.as_str()), (opened.url.as_str(), true, base.as_str()));
    assert_eq!(host.body(review.number)?.trim(), "-starts with a dash");
    assert_eq!(opened.remote, "origin");

    // A fork that the branch pushes to by default (`remote.pushDefault`) has reviews of its own with the same
    // numbers: the description is still edited where the review was opened.
    if let Ok(fork) = std::env::var("DUOLO_REVIEW_WRITE_FORK_URL") {
        git(&dir, &["remote", "add", "fork", &fork]);
        git(&dir, &["config", "remote.pushDefault", "fork"]);
        let there = duolo_git::hosting(&dir, &lower)?;
        let theirs = there.body(review.number).ok();
        duolo_git::set_pull_request_body(&dir, &opened, "-edited where it was opened")?;
        assert_eq!(duolo_git::pull_request_body(&dir, &opened)?.trim(), "-edited where it was opened");
        assert_eq!(host.body(review.number)?.trim(), "-edited where it was opened");
        assert_eq!(there.body(review.number).ok(), theirs, "the fork's review of the same number is untouched");
        git(&dir, &["config", "--unset", "remote.pushDefault"]);
        git(&dir, &["remote", "remove", "fork"]);
    }

    // Files as the host has them, a comment on one of their lines, a reply and resolving it.
    let files = host.files(&review)?;
    assert_eq!(files.files.iter().map(|f| f.change.path.as_str()).collect::<Vec<_>>(), [low.as_str()]);
    assert_eq!(files.files[0].change.insertions, 3);
    let at = duolo_git::LineAt::find(&files, &low, 2).expect("an added line");
    assert_eq!(at.old_line, None);
    host.line_comment(&review, &at, "-Is two right?")?;
    let thread = host.threads(&review)?.into_iter().find(|t| t.path.as_deref() == Some(low.as_str())).unwrap();
    assert_eq!((thread.line, thread.resolvable, thread.resolved), (Some(2), true, false));
    host.reply(&review, &thread.id, "Yes.")?;
    host.resolve(&review, &thread.id)?;
    let thread = host.threads(&review)?.into_iter().find(|t| t.id == thread.id).unwrap();
    assert!(thread.resolved && thread.notes.len() == 2, "{thread:?}");
    host.comment(&review, "A general note.")?;
    assert!(host.activity(&host.review(review.number)?)? >= 3);

    // Editing, ready for review, closing and reopening.
    host.edit(review.number, &ReviewEdit { title: Some("Live lower".into()), ..ReviewEdit::default() })?;
    host.set_draft(&host.review(review.number)?, false)?;
    let review = host.review(review.number)?;
    assert!(!review.draft && review.title == "Live lower", "{review:?}");
    host.set_open(&review, false)?;
    assert_eq!(host.review(review.number)?.state, ReviewState::Closed);
    host.set_open(&review, true)?;
    assert_eq!(host.review(review.number)?.state, ReviewState::Open);
    assert!(!host.people(&review)?.is_empty());

    // Asking someone else keeps who was asked before (GitLab Free keeps one: the newest).
    if let Ok(names) = std::env::var("DUOLO_REVIEW_WRITE_REVIEWERS") {
        let (first, second) = names.split_once(',').expect("two usernames, comma-separated");
        let ask = |name: &str| {
            host.edit(review.number, &ReviewEdit { reviewers: vec![name.into()], ..ReviewEdit::default() })
        };
        ask(first)?;
        assert_eq!(host.review(review.number)?.reviewers, [first]);
        ask(second)?;
        let now = host.review(review.number)?.reviewers;
        assert_eq!(now.first().map(String::as_str), Some(second), "{now:?}");
        assert!(now.len() == 1 || now == [second, first], "{now:?}");
    }

    // A review onto the lower one's branch is stacked on it.
    git(&dir, &["checkout", "-q", "-b", &upper]);
    commit(&dir, &up, "four\n");
    // A renamed file with a changed line: its other lines are unchanged context in the upper review.
    git(&dir, &["mv", &low, &moved]);
    commit(&dir, &moved, "one\ntwo\ndrei\n");
    let stacked =
        PullRequestDraft { title: "Live upper".into(), body: String::new(), base: lower.clone(), draft: false };
    let opened_upper = create_pull_request(&dir, &stacked)?;
    let upper_host = hosting(&dir, &upper)?;
    let child = upper_host.review_for_branch(&upper)?.unwrap();
    assert_eq!((child.url.as_str(), child.base.as_str()), (opened_upper.url.as_str(), lower.as_str()));
    let child_files = upper_host.files(&child)?;
    let at = duolo_git::LineAt::find(&child_files, &moved, 1).expect("context line of the renamed file");
    assert_eq!((at.old_path.as_str(), at.old_line), (low.as_str(), Some(1)));
    upper_host.line_comment(&child, &at, "Unchanged line of a renamed file")?;
    let thread = upper_host.threads(&child)?.into_iter().find(|t| t.path.as_deref() == Some(moved.as_str())).unwrap();
    assert_eq!(thread.line, Some(1));
    let open = host.open_reviews()?;
    let (below, above) = stack_of(&child, &open);
    assert_eq!(below.iter().map(|e| e.number).collect::<Vec<_>>(), [review.number]);
    assert!(above.is_empty());
    assert_eq!(stack_of(&review, &open).1.iter().map(|e| e.number).collect::<Vec<_>>(), [child.number]);

    // Merging the lower one (only the head that was looked at), then moving the upper one down onto its base.
    // An older or busy GitLab works out whether it can merge after a push: until then it refuses (405).
    let mut merged = false;
    for _ in 0..60 {
        let review = host.review(review.number)?;
        match host.merge(&review, MergeHow::Merge, false) {
            Ok(done) => {
                merged = done;
                break;
            }
            Err(err) if err.downcast_ref() == Some(&duolo_core::UserError::ReviewNotMergeable) => {
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            Err(err) => return Err(err),
        }
    }
    assert!(merged, "merged within two minutes");
    let review = host.review(review.number)?;
    for c in host.open_reviews()?.iter().filter(|r| r.base == lower) {
        host.edit(c.number, &ReviewEdit { base: Some(base.clone()), ..ReviewEdit::default() })?;
    }
    let child = host.review(child.number)?;
    assert_eq!(child.base, base, "the upper review now merges into the lower one's base");
    host.set_open(&child, false)?;
    println!("{} merged, {} moved to {base} and closed", review.url, child.url);
    Ok(())
}
