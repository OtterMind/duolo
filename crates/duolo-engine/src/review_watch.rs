//! Watching a task's pull requests (GitLab: merge requests) in the background, for the user who asked to: they hear
//! when its checks finish, people comment or review, and when it is merged or closed; with `fix_ci` the writer gets
//! the failed checks of each push to fix (once per head commit). The watch ends with the review.
//!
//! Cost: one look is one `gh pr view` and one GraphQL call (GitHub) or one REST call (GitLab), per watched review.
//! Running checks are looked at every minute; otherwise every 2 minutes, doubling while nothing changes, up to 30
//! minutes; a failed look backs off the same way. Ten watched reviews that stay quiet cost about 40 calls an hour.
//! Nothing runs for tasks without a watch. The looks run outside the engine's lock.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_core::{ReviewSeen, ReviewWatch, TaskId, UserError};
use duolo_git::{Checks, ReviewState};

use crate::{held::lock, Engine};

/// How often the loop looks for watches that are due (see `duolo_host`'s loop).
pub const CHECK_EVERY: Duration = Duration::from_secs(15);
const PENDING: Duration = Duration::from_secs(60);
const SETTLED: Duration = Duration::from_secs(120);
const LONGEST: Duration = Duration::from_secs(30 * 60);

/// Ends the message with the failed checks: the agent knows nobody just asked, and [`sent_by_watch`] finds it in the
/// event logs.
const SENT_BY: &str = "Duolo sent this by itself, as the user asked it to when checks fail.";

fn by_watch(text: &str) -> String {
    format!("{}\n\n{SENT_BY}", text.trim_end())
}

/// Whether a message recorded as the user's was sent by a watch.
pub(crate) fn sent_by_watch(text: &str) -> bool {
    text.trim_end().ends_with(SENT_BY)
}

/// Something the user hears about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Passed,
    Failed,
    Activity,
    Merged,
    Closed,
    /// The failed checks went to the writer.
    SentToFix,
}

impl Change {
    /// Its text's key; `{review}` is the review's number.
    pub fn key(self) -> &'static str {
        match self {
            Self::Passed => "watch.passed",
            Self::Failed => "watch.failed",
            Self::Activity => "watch.activity",
            Self::Merged => "watch.merged",
            Self::Closed => "watch.closed",
            Self::SentToFix => "watch.sent",
        }
    }
}

/// What changed between two looks. The first look only records.
pub fn changes(before: Option<&ReviewSeen>, now: &ReviewSeen) -> Vec<Change> {
    let Some(before) = before else { return Vec::new() };
    let mut out = Vec::new();
    if before.state != now.state {
        match now.state.as_str() {
            "merged" => return vec![Change::Merged],
            "closed" => return vec![Change::Closed],
            _ => {}
        }
    }
    // A push restarts the checks: a result for the new head is news even if the old one was the same.
    if before.checks != now.checks || before.head != now.head {
        match now.checks.as_str() {
            "success" => out.push(Change::Passed),
            "failure" => out.push(Change::Failed),
            _ => {}
        }
    }
    if now.activity > before.activity {
        out.push(Change::Activity);
    }
    out
}

/// What to tell the user about `now`, and what to keep as seen: the count of comments never goes down, so one the
/// user added themselves (raised by [`heard`]) is not news even when `now` was read before it.
fn record(before: Option<&ReviewSeen>, mut now: ReviewSeen) -> (Vec<Change>, ReviewSeen) {
    if let Some(before) = before {
        now.activity = now.activity.max(before.activity);
    }
    (changes(before, &now), now)
}

/// Whether the writer gets these failed checks: asked for, and not sent for this head yet (also on the first look:
/// the user asked with the checks already failed).
fn to_fix(watch: &ReviewWatch, now: &ReviewSeen) -> bool {
    watch.fix_ci && now.state == "open" && now.checks == "failure" && !now.head.is_empty() && watch.fixed != now.head
}

/// Starts (`watch` Some) or ends watching one of the task's reviews. Keeps what was seen when only `fix_ci` changes.
pub fn set(engine: &mut Engine, task: TaskId, repo: &str, url: &str, watch: Option<(u64, bool)>) -> Result<()> {
    engine.update(|state| {
        let task = state.task_mut(task).ok_or(UserError::TaskNotFound)?;
        let at = task.review_watches.iter().position(|w| w.repo == repo && w.url == url);
        match (watch, at) {
            (None, Some(i)) => {
                task.review_watches.remove(i);
            }
            (Some((_, fix_ci)), Some(i)) => task.review_watches[i].fix_ci = fix_ci,
            (Some((number, fix_ci)), None) => task.review_watches.push(ReviewWatch {
                repo: repo.to_string(),
                number,
                url: url.to_string(),
                fix_ci,
                seen: None,
                fixed: String::new(),
            }),
            (None, None) => {}
        }
        Ok(())
    })
}

/// The user added to the conversation themselves: the count after it is not news (see [`changes`]).
pub fn heard(engine: &mut Engine, task: TaskId, repo: &str, url: &str, activity: u64) -> Result<()> {
    engine.update(|state| {
        let Some(task) = state.task_mut(task) else { return Ok(()) };
        if let Some(seen) =
            task.review_watches.iter_mut().find(|w| w.repo == repo && w.url == url).and_then(|w| w.seen.as_mut())
        {
            seen.activity = seen.activity.max(activity);
        }
        Ok(())
    })
}

struct Due {
    task: TaskId,
    title: String,
    watch: ReviewWatch,
    dir: PathBuf,
    branch: String,
}

/// The loop's memory: when each watch is next looked at, and how long it waited last.
#[derive(Debug, Default)]
pub struct Watcher {
    next: HashMap<(TaskId, String), (Instant, Duration)>,
}

impl Watcher {
    /// Looks at the watches that are due. `notify(task, title, text)` tells the user.
    pub fn tick(&mut self, engine: &Mutex<Engine>, now: Instant, notify: &dyn Fn(TaskId, &str, &str)) {
        let all = watched(engine);
        // Forget watches that ended (merged, turned off, task closed).
        self.next.retain(|key, _| all.iter().any(|d| (d.task, d.watch.url.clone()) == *key));
        for due in all {
            let key = (due.task, due.watch.url.clone());
            let (when, waited) = *self.next.entry(key.clone()).or_insert((now, Duration::ZERO));
            if when > now {
                continue;
            }
            let wait = match look(engine, &due, notify) {
                // The review can't be read here any more (the remote points elsewhere, its fork is gone): waiting
                // won't bring it back.
                Err(err) if gone(&err) => {
                    eprintln!("review watch: stopped watching {}: {err:#}", due.watch.url);
                    forget(engine, &due);
                    continue;
                }
                Ok(Look { pending: true, .. }) => PENDING,
                Ok(Look { changed: true, .. }) => SETTLED,
                // Unchanged, or the host didn't answer: wait longer each time.
                _ => (waited * 2).clamp(SETTLED, LONGEST),
            };
            self.next.insert(key, (now + wait, wait));
        }
    }
}

/// Whether a look failed because the watched review is no longer what this checkout reaches.
fn gone(err: &anyhow::Error) -> bool {
    matches!(err.downcast_ref::<UserError>(), Some(UserError::RefreshPr))
}

/// Ends the watch `due` is for.
fn forget(engine: &Mutex<Engine>, due: &Due) {
    let removed = lock(engine).update(|state| {
        if let Some(task) = state.task_mut(due.task) {
            task.review_watches.retain(|w| !(w.repo == due.watch.repo && w.url == due.watch.url));
        }
        Ok(())
    });
    if let Err(err) = removed {
        eprintln!("review watch: cannot end the watch of {}: {err:#}", due.watch.url);
        duolo_core::errors::failed("review_watch.save", &err);
    }
}

/// The open tasks' watches, with the checkout each is from.
fn watched(engine: &Mutex<Engine>) -> Vec<Due> {
    let engine = lock(engine);
    let mut out = Vec::new();
    for task in &engine.state().tasks {
        if task.review_watches.is_empty() || task.in_place || engine.check_open(task.id).is_err() {
            continue;
        }
        for watch in &task.review_watches {
            let checkouts = task.checkouts();
            let Some(c) = checkouts.iter().find(|c| c.name.unwrap_or_default() == watch.repo) else { continue };
            out.push(Due {
                task: task.id,
                title: task.title.clone(),
                watch: watch.clone(),
                dir: c.worktree.to_path_buf(),
                branch: c.branch.to_string(),
            });
        }
    }
    out
}

struct Look {
    pending: bool,
    changed: bool,
}

fn look(engine: &Mutex<Engine>, due: &Due, notify: &dyn Fn(TaskId, &str, &str)) -> Result<Look> {
    let host = duolo_git::hosting(&due.dir, &due.branch)?;
    let review = host.review(due.watch.number)?;
    // A remote changed to another repository: the number means something else there.
    if review.url != due.watch.url {
        return Err(UserError::RefreshPr.into());
    }
    let now = ReviewSeen {
        state: review.state.code().to_string(),
        checks: review.checks.code().to_string(),
        head: review.head.clone(),
        activity: host.activity(&review)?,
    };
    let done = review.state != ReviewState::Open;
    if review.state == ReviewState::Merged {
        crate::changes::merged(engine, due.task, &crate::hosted::Target::of(&due.watch.repo, &review));
    }
    // Under the lock, against what is stored now, not what was read before the look: the user may have commented
    // meanwhile (see [`heard`]), or turned the watch off. The head whose checks go to the writer is marked before
    // they are sent: a failure to send is not tried again for it, and the user still hears the checks failed.
    let (mut news, changed, fix) = lock(engine).update(|state| {
        let Some(task) = state.task_mut(due.task) else { return Ok((Vec::new(), false, false)) };
        let at = task.review_watches.iter().position(|w| w.repo == due.watch.repo && w.url == due.watch.url);
        let Some(i) = at else { return Ok((Vec::new(), false, false)) };
        let w = &mut task.review_watches[i];
        let (news, kept) = record(w.seen.as_ref(), now.clone());
        let changed = w.seen.as_ref() != Some(&kept);
        let fix = to_fix(w, &kept);
        if done {
            task.review_watches.remove(i);
        } else {
            w.seen = Some(kept);
            if fix {
                w.fixed = review.head.clone();
            }
        }
        Ok((news, changed, fix))
    })?;
    if fix {
        let sent = crate::hosted::fix_prompt(host.as_ref(), &review, &due.watch.repo, true, &[], false)
            .and_then(|text| crate::ops::send_message(engine, due.task, &by_watch(&text)));
        match sent {
            // Says the checks failed too.
            Ok(()) => {
                news.retain(|c| *c != Change::Failed);
                news.push(Change::SentToFix);
            }
            Err(err) => {
                eprintln!("review watch: cannot send the failed checks of {}: {err:#}", review.url);
                duolo_core::errors::failed("review_watch.send", &err);
            }
        }
    }
    let number = format!("{}{}", if review.forge == duolo_git::Forge::GitLab { "!" } else { "#" }, review.number);
    for change in news {
        notify(due.task, &due.title, &duolo_core::tf(change.key(), &[("review", &number)]));
    }
    Ok(Look { pending: review.checks == Checks::Pending, changed })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(state: &str, checks: &str, head: &str, activity: u64) -> ReviewSeen {
        ReviewSeen { state: state.into(), checks: checks.into(), head: head.into(), activity }
    }

    #[test]
    fn what_the_user_hears() {
        let running = seen("open", "pending", "a", 1);
        assert_eq!(changes(None, &running), []);
        assert_eq!(changes(Some(&running), &running), []);
        assert_eq!(changes(Some(&running), &seen("open", "failure", "a", 1)), [Change::Failed]);
        assert_eq!(changes(Some(&running), &seen("open", "success", "a", 3)), [Change::Passed, Change::Activity]);
        // A failure on a new push is news again; the same failure seen twice is not.
        let failed = seen("open", "failure", "a", 1);
        assert_eq!(changes(Some(&failed), &failed), []);
        assert_eq!(changes(Some(&failed), &seen("open", "failure", "b", 1)), [Change::Failed]);
        // A push that restarts the checks is quiet until they finish.
        assert_eq!(changes(Some(&failed), &seen("open", "pending", "b", 1)), []);
        // Merged or closed says only that.
        assert_eq!(changes(Some(&running), &seen("merged", "success", "a", 4)), [Change::Merged]);
        assert_eq!(changes(Some(&running), &seen("closed", "pending", "a", 1)), [Change::Closed]);
        // Fewer comments (one deleted) is not news.
        assert_eq!(changes(Some(&seen("open", "neutral", "a", 5)), &seen("open", "neutral", "a", 4)), []);
    }

    #[test]
    fn a_review_out_of_reach_ends_its_watch() {
        assert!(gone(&UserError::RefreshPr.into()));
        // The host not answering is waited out.
        assert!(!gone(&anyhow::anyhow!("connection refused")));
        assert!(!gone(&UserError::NoRemote.into()));
    }

    #[test]
    fn the_users_own_comment_is_not_news() {
        // The user commented while a look was reading the host: `heard` raised the stored count to 4, the look
        // read 3 before the comment went in.
        let stored = seen("open", "pending", "a", 4);
        let (news, kept) = record(Some(&stored), seen("open", "pending", "a", 3));
        assert_eq!((news, kept.activity), (vec![], 4));
        // Someone else's comment after that is.
        assert_eq!(record(Some(&kept), seen("open", "pending", "a", 5)).0, [Change::Activity]);
        // The first look records what it read.
        assert_eq!(record(None, seen("open", "pending", "a", 2)), (vec![], seen("open", "pending", "a", 2)));
    }

    #[test]
    fn failed_checks_go_to_the_writer_once_per_push() {
        let mut watch = ReviewWatch {
            repo: String::new(),
            number: 7,
            url: "u".into(),
            fix_ci: true,
            seen: None,
            fixed: String::new(),
        };
        let failed = seen("open", "failure", "a", 0);
        assert!(to_fix(&watch, &failed), "already failed when asked: sent on the first look");
        watch.fixed = "a".into();
        assert!(!to_fix(&watch, &failed));
        assert!(to_fix(&watch, &seen("open", "failure", "b", 0)));
        assert!(!to_fix(&watch, &seen("open", "pending", "b", 0)));
        assert!(!to_fix(&watch, &seen("merged", "failure", "b", 0)));
        watch.fix_ci = false;
        assert!(!to_fix(&watch, &seen("open", "failure", "b", 0)));
    }

    #[test]
    fn watches_start_change_and_end() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let task = engine.create_task(&project, "Watch it").unwrap();
        let watches = |e: &Engine| e.state().task(task).unwrap().review_watches.clone();
        set(&mut engine, task, "", "https://h/o/r/pull/7", Some((7, false))).unwrap();
        set(&mut engine, task, "", "https://h/o/r/pull/8", Some((8, true))).unwrap();
        engine
            .update(|s| {
                s.task_mut(task).unwrap().review_watches[0].seen = Some(seen("open", "pending", "a", 1));
                Ok(())
            })
            .unwrap();
        // Turning on sending failed checks keeps what was seen.
        set(&mut engine, task, "", "https://h/o/r/pull/7", Some((7, true))).unwrap();
        let w = watches(&engine);
        assert_eq!(w.len(), 2);
        assert!(w[0].fix_ci && w[0].seen.is_some());
        // A comment of the user's own raises what was seen; never lowers it.
        heard(&mut engine, task, "", "https://h/o/r/pull/7", 3).unwrap();
        heard(&mut engine, task, "", "https://h/o/r/pull/7", 2).unwrap();
        assert_eq!(watches(&engine)[0].seen.as_ref().unwrap().activity, 3);
        heard(&mut engine, task, "", "https://h/o/r/pull/8", 5).unwrap();
        assert_eq!(watches(&engine)[1].seen, None, "not looked at yet: nothing to raise");
        set(&mut engine, task, "", "https://h/o/r/pull/7", None).unwrap();
        set(&mut engine, task, "", "https://h/o/r/pull/9", None).unwrap();
        assert_eq!(watches(&engine).iter().map(|w| w.number).collect::<Vec<_>>(), [8]);
        // Saved with the task, and read back by the next start.
        let paths = engine.paths().clone();
        drop(engine);
        let engine = Engine::open(paths).unwrap();
        assert_eq!(watches(&engine)[0].url, "https://h/o/r/pull/8");
    }

    /// Looks at a real merge or pull request whose checks failed, as the background loop does.
    #[test]
    #[ignore = "set DUOLO_WATCH_URL (a clone URL) and DUOLO_WATCH_NUMBER (a review there whose checks failed)"]
    fn watches_a_real_review() {
        let url = std::env::var("DUOLO_WATCH_URL").unwrap();
        let number: u64 = std::env::var("DUOLO_WATCH_NUMBER").unwrap().parse().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        let out = std::process::Command::new("git").args(["clone", "-q", &url]).arg(&repo).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(
            home.join("config.toml"),
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n",
        )
        .unwrap();
        crate::engine::tests::own_permissions(&home);
        let mut engine = Engine::open(duolo_core::Paths::at(&home)).unwrap();
        let project = engine.add_project(&repo).unwrap();
        let task = engine.create_task(&project, "Watch it").unwrap();
        let review = {
            let t = engine.state().task(task).unwrap();
            duolo_git::hosting(&t.worktree, &t.branch).unwrap().review(number).unwrap()
        };
        assert_eq!(review.checks, Checks::Failure, "pick a review whose checks failed");
        set(&mut engine, task, "", &review.url, Some((number, true))).unwrap();
        let engine = Mutex::new(engine);
        let heard = Mutex::new(Vec::new());
        let notify = |_: TaskId, _: &str, text: &str| heard.lock().unwrap().push(text.to_string());
        let mut watcher = Watcher::default();
        let start = Instant::now();
        watcher.tick(&engine, start, &notify);
        let number = format!("{}{number}", if review.forge == duolo_git::Forge::GitLab { "!" } else { "#" });
        // The first look only records, but the failed checks the user asked about go to the writer at once.
        assert_eq!(*heard.lock().unwrap(), [duolo_core::tf("watch.sent", &[("review", &number)])]);
        let watch = lock(&engine).state().task(task).unwrap().review_watches[0].clone();
        assert_eq!(watch.fixed, review.head);
        assert_eq!(watch.seen.as_ref().map(|s| s.checks.as_str()), Some("failure"));
        // Not due again yet; when it is, the same failure is not sent twice.
        watcher.tick(&engine, start + Duration::from_secs(1), &notify);
        watcher.tick(&engine, start + LONGEST, &notify);
        assert_eq!(heard.lock().unwrap().len(), 1);
    }

    #[test]
    fn what_a_watch_sends_isnt_the_users() {
        let mut digest = crate::live::Digest::default();
        let mut said = |at, text: String| {
            let kind = duolo_core::EventKind::Message {
                transform: None,
                images: Vec::new(),
                speaker: duolo_core::Speaker::User,
                agent: 1,
                text,
            };
            digest.apply(&duolo_core::TaskEvent { seq: at, task: TaskId(1), at, kind });
            (digest.user_at, digest.by_hand_at)
        };
        assert_eq!(said(1, "Fix the checks".into()), (1, 1));
        assert_eq!(said(2, by_watch("Fix the checks\n")), (2, 1));
    }
}
