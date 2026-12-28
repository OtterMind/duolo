# GitHub and GitLab reviews

A task can publish a pull request (GitHub) or merge request (GitLab), inspect checks and discussions, ask the writer to fix the code, push again and merge. A task spanning several repositories can use both hosts. The user controls each remote write. A request for help with CI does not give the writer instructions to push, merge, post or resolve comments.

## Boundaries

- `duolo_core::forge` resolves an origin or push URL. The core GitHub and GitLab modules run the user's CLI with finite input, a deadline and process-tree cleanup. No token is persisted in a project or task. The issue plugin uses the same resolver through core and keeps its existing identity and activation settings.
- `duolo_git::hosting` owns the `Hosting` trait and neutral review, discussion and check types. `remote.rs` performs git-only operations. `github.rs` uses gh, GraphQL and the Actions API. `gitlab.rs` uses glab and project-scoped REST v4 paths with the full namespace encoded as one path segment. GitLab numbers are project-local iids. Creation and edits use JSON on stdin so titles beginning with a dash and nested parameters keep their meaning.
- `duolo_engine::changes` handles publication and cross-links. `duolo_engine::hosted` accepts a task id, a checkout name and the review number, URL, base and head seen by the user. It resolves the checkout under the engine lock and releases the lock before invoking git or a CLI. It reloads the review and checks branch, URL, number, head and base before acting. GitHub branch lookups check the source repository owner and name so a matching branch in another fork cannot supply the review. Merge also passes the expected SHA to the provider. Job ids and discussion ids are checked against fresh lists. No client-supplied path selects a repository.
- `duolo-host` exposes the same commands to the local desktop and remote hosts. The Tauri commands forward parameters and run blocking work off the UI thread. `api.ts` routes requests to the task’s host. The CLI posts a repair request through the running Duolo instance’s message queue. Desktop actions use the writer’s ordinary message path, including hooks and the engine's submit or startup queue.
- A failed detail request is reported independently. A project can expose CI but restrict discussions. A missing or signed-out glab still permits a git push and the creation link printed by the server. GitHub keeps its existing gh setup errors. Unknown hosts only get git operations.

## Instance identity

GitLab.com works without a discovery call. Other GitLab hosts come from `glab auth status --all`, with a fallback for older glab, or a token scoped by `GITLAB_HOST`. The CLI may contact its configured hosts. Results are cached for one minute, including negative results. Environment tokens are removed for other hosts. GitHub Enterprise can also be recognized by gh’s local sign-in records.

Web ports identify instances. An SSH port is transport only. The resolver tries the configured SSH hostname for aliases. Ambiguous SSH hosts are skipped. Use a full web URL for two API hosts on different ports or when the SSH name is unrelated. A web path must include any mount advertised by `Subfolder` or the REST endpoint. SSH paths normally omit it. TLS, VPN, CA and proxy setup remain with git and the two CLIs.

## Cost and delivery

The visible Changes panel loads a branch summary per checkout. A refresh costs one gh call or one glab list and, for a match, one glab detail call per repository, plus cached host discovery and local git commands. Pending checks refresh after 30 seconds. Other open reviews start at two minutes and back off to 15 minutes when unchanged or on error. The timer stops on hide, unmount or when no review remains open. A task with ten GitLab repositories and stable open reviews therefore makes up to 20 API calls per 15 minutes at steady state, plus host discovery. Threads, job lists, log tails and descriptions load on demand.

A review's files, people and stack load on demand: one paged files call (GitHub adds one GraphQL call for viewed marks), one members or assignees call, and the open-review list the details already read.

### Background watch

`duolo_engine::review_watch` keeps the reviews the user asked to watch in `Task::review_watches`, with what was last seen (state, checks, head, comment count) and the head whose failed checks were last sent. The desktop process runs one loop that wakes every 15 seconds and looks at the watches that are due, outside the engine lock. A look is one `gh pr view` and one GraphQL count on GitHub, or one MR read on GitLab, whose `user_notes_count` carries the comments. Running checks are looked at every minute; otherwise two minutes after a change, doubling while unchanged or failing, up to 30 minutes. Ten quiet watched reviews cost about 40 calls an hour; tasks without a watch cost nothing. The state is saved only when something changed. The first look only records. Later looks notify on finished checks (again for a new head), more comments or reviews, merge and close; the watch ends with the review. With `fix_ci` the writer gets the failed checks of each head once, through the ordinary message path, also on the first look. Evidence is bounded to 24 KiB, at most five failed jobs with 200 log lines each, and labelled untrusted. No token or copy of a log is stored.

### Stacks

`stack_of` follows open reviews by branch: the review whose branch is this one's target is below, those targeting this one's branch are above. It stops on ambiguity or a cycle and after 20 steps. After a merge, the open reviews targeting the merged branch are moved onto its target. On github.com, a new review onto another open review's branch also joins GitHub's native stack (`repos/o/r/stacks`), and a merge inside a stack uses `merge-async`, which merges everything below it; where the API is missing (HTTP 404, GitHub Enterprise) the ordinary merge is used.

### Older GitLab

Verified against CE 14.10.5 and 19.7. Before 15.7 there is no `merge_requests/:iid/diffs`, so the files fall back to `changes`, whose `overflow` marks a cut list. `detailed_merge_status` (15.6) falls back to `merge_status`, `draft` (14.0) to `work_in_progress`, and the auto-merge flag is read from `merge_when_pipeline_succeeds`. glab reports errors as `glab: HTTP 404` on older servers and `(HTTP 404)` on newer ones; both are recognised.

### After a merge

A merge on the code host changes nothing in the local repository, so the task's changes would still count what went in. When the desktop or `duolo serve` sees that a review is merged (the Changes panel's lookup, a merge from Duolo, the background watch), `changes::merged` fetches the remote branch the task's base tracks: in the background, once per review and base, with two more tries when it fails or the merge isn't there yet, and not at all when the branch has the review's head. `duolo pr merge` fetches once before it ends, for 10 seconds at most. git runs in the repository's own folder, so the worktree can be closed meanwhile, and no local branch moves. The count goes by the refs (`diffs.rs`) and drops to what is left.

It stays after a squashed or rebased merge, whose commits are not the task's; when the review went into another branch than the task's base tracks (a stacked review moved to main, a fork); and when nobody looks at the review (no open Changes panel, no watch).

## Comparison with Orca

Compared with the local Orca 1.4.214 sources under `src/main/ipc/source-control`, `src/main/github`, `src/main/gitlab` and `src/main/source-control`. This table distinguishes the task review flow from the rest of Orca's work-item and repository tools.

| Orca feature group | Duolo coverage | Limits |
|---|---|---|
| Hosted review lookup, creation, draft, templates and status | GitHub, GitHub Enterprise, GitLab.com and self-managed GitLab (CE 14.10 and later verified) | Default or sole GitLab template, standard GitHub template locations. No template chooser. |
| Stacked reviews | Stack shown above and below; children retargeted after a merge; github.com native stacks joined on create and merged with `merge-async` | GitLab has no native stacks; the branch chain is used. |
| MR list, start points, associated branches | New task base picker lists up to 100 open reviews on origin | Same repository only. No fork synchronization (Orca has none either) or takeover of an existing review. |
| Checks, job trace, retry | Per-job log and retry, rerun failed checks, failed logs to the writer | Third-party GitHub statuses link to their external service. GitLab reads up to 100 jobs in the latest pipeline. |
| Review threads, replies, resolution and comments | Both services, selected discussions to the writer, inline comments on the host's diff | New-side lines only. GitHub reads up to 100 threads, 50 comments per thread, 50 recent reviews and 50 general comments. GitLab reads up to 500 discussions. No reactions: GitLab would need one call per note. |
| Remote diff and viewed files | Files changed from the host, up to 300 files, with GitHub's viewed marks | GitLab keeps no viewed state through its API. |
| Change title, description, reviewers, draft and open state | Both services, reviewer picker from members or assignees, removal | GitLab requests one reviewer. No approval rules. |
| Merge, auto-merge and cancellation | Both services, SHA guard, conflict handoff | GitLab uses project merge behavior with optional squash. GitHub also offers rebase. Host policy and permissions apply. |
| Visibility, refresh, notifications, automation | Backoff in Changes; persisted background watch with system notifications and optional CI repair once per head | No autonomous retry of an agent's fix beyond one handoff per push. |
| Connection diagnosis and quota | `duolo pr doctor` and the Changes check: remote, host, CLI, account, server version, rate limit | GitLab reports a rate limit only where the instance sends `RateLimit-*` headers. |
| Clone and issue task source | Both services: search, assigned issues, links, recent comments, closing links | Account picker shows up to 200 GitHub and 100 GitLab repositories per queried host. |
| Issue management and inbox | Create (with labels), comment, close, reopen; GitHub review requests and mentions, GitLab To-Dos with mark done; review a requested PR in a new task | No issue editing beyond that, Projects boards or GitLab Work Items: they are project management rather than the task loop. |
| Other forges | Push and server-provided link | No Bitbucket, Azure DevOps or Gitea API integration. |

## Verification

Run `cargo test --workspace` for the parser, fake CLI, push and engine tests. A read-only live check is available with `DUOLO_REVIEW_REPO` pointing to a checkout and `DUOLO_REVIEW_NUMBER` set to a same-repository review number. Run `cargo test -p duolo-git --test hosted -- --ignored --nocapture`. For an anonymous GitLab.com read, `DUOLO_REVIEW_ANONYMOUS=1` permits an explicit HTTP 401 on discussions while still checking the review, CI and branch listing. To check the writer prompt without sending it, select a failed review with an unresolved comment and set `DUOLO_REVIEW_LOG_TEXT` to a short expected log fragment. Run `cargo test -p duolo-engine combines_live_ci_and_selected_feedback -- --ignored`. Use a throwaway project and target branch for write tests. The live test never writes.

Write paths have their own ignored test: `DUOLO_REVIEW_WRITE_URL=<clone URL> DUOLO_REVIEW_WRITE_BASE=<throwaway branch> cargo test -p duolo-git --test hosted_write -- --ignored` opens two stacked reviews, comments on a line of the host's diff, replies, resolves, edits, closes and reopens, merges the lower one and moves the upper one down. With `DUOLO_REVIEW_WRITE_FORK_URL` (a second instance's copy of the project) it also adds that as a `pushDefault` fork, to check that a description is edited where the review was opened, not on the fork's review of the same number. `DUOLO_REVIEW_WRITE_REVIEWERS=<user>,<other user>` asks one, then the other, for a review: the second is added in front of the first (GitLab Free keeps only the newest). `DUOLO_WATCH_URL` and `DUOLO_WATCH_NUMBER` (a review whose checks failed) run the background watch against it: `cargo test -p duolo-engine watches_a_real_review -- --ignored`. The issue plugin's live tests use `DUOLO_ISSUES_WRITE_REPO` and `DUOLO_ISSUES_READ_REPO`.

### Integration coverage

- Local GitLab CE 19.7 and CE 14.10.5, each with glab and a Docker runner. On both: the stacked write test, the background watch on a failing MR, the read test (checks, discussions, files, people, activity), issue create, comment, close, reopen and To-Dos, and the connection check. On 19.7 earlier: job retry, auto-merge, cancellation, reviewer changes and a squash merge after a fix. On 14.10 the files fell back to `changes` and the error parser had to accept `glab: HTTP 404`.
- The 19.7 instance was readable through an SSH remote with a different web port and through a temporary HTTPS proxy mounted at `/apps/gitlab/` using a private test certificate trusted by glab. GitHub Enterprise still needs live verification.
- GitHub and GitLab.com checks were read-only: review, checks, files with viewed marks, people, activity, labels and the review-request inbox. Public writes, including stacks, merge and retry, need an authorized test repository.
