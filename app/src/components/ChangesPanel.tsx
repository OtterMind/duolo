import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import {
  Activity,
  Check,
  CheckCircle2,
  ChevronDown,
  Clock,
  ExternalLink,
  GitBranch,
  GitMerge,
  GitPullRequest,
  RefreshCw,
  Trash2,
  X,
  XCircle,
} from "lucide-react";

import { errorMessage, useT } from "../i18n";
import {
  api,
  type Changes,
  type FileChange,
  type FileDiff,
  type LineComment,
  type RepoPr,
  type Task,
} from "../lib/api";
import { Popover } from "./AgentMenu";
import { writerOf } from "../lib/format";
import { HostedReview, reviewNumber } from "./HostedReview";
import { BranchMenu } from "./BranchMenu";
import { DiffView, FileRow } from "./DiffView";
import { HostingCheck } from "./HostingCheck";
import { MergeDialog, PrDialog } from "./PublishDialogs";

/** Draft comments per task, kept across panel unmounts and restarts (unsent work the user wrote). */
const DRAFTS_KEY = "duolo.lineCommentDrafts";
interface Drafts { comments: LineComment[]; sending: boolean }
const drafts = new Map<number, Drafts>();
const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

function storedDrafts(): Record<string, LineComment[]> {
  try {
    return JSON.parse(localStorage.getItem(DRAFTS_KEY) ?? "{}") as Record<string, LineComment[]>;
  } catch {
    return {};
  }
}

function draftsOf(task: number): Drafts {
  let draft = drafts.get(task);
  if (!draft) {
    draft = { comments: storedDrafts()[task] ?? [], sending: false };
    drafts.set(task, draft);
  }
  return draft;
}

function keepDrafts(task: number, list: LineComment[], sending?: boolean) {
  const previous = draftsOf(task);
  drafts.set(task, { comments: list, sending: sending ?? previous.sending });
  listeners.forEach((notify) => notify());
  // An in-flight send belongs to the task across panel switches, but not across restarts.
  if (list === previous.comments) return;
  try {
    const all = storedDrafts();
    if (list.length > 0) all[task] = list;
    else delete all[task];
    localStorage.setItem(DRAFTS_KEY, JSON.stringify(all));
  } catch {
    // Storage may be unavailable: the drafts still last until Duolo quits.
  }
}

/**
 * The file list includes staged, unstaged and untracked changes.
 * Comments can span a range of lines and are sent to the writer as a batch.
 * A change to the sidebar diff stamp refreshes the panel.
 */
export function ChangesPanel({
  task,
  stamp,
  width,
  embedded = false,
  onClose,
  onCloseTask,
  onSent,
  onError,
}: {
  task: Task;
  stamp: string;
  width: string;
  embedded?: boolean;
  onClose(): void;
  onCloseTask(): void;
  onSent(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const writer = writerOf(task)?.name ?? "";
  const [changes, setChanges] = useState<Changes | null>(null);
  const [loading, setLoading] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [diff, setDiff] = useState<FileDiff | null>(null);
  const { comments, sending } = useSyncExternalStore(subscribe, () => draftsOf(task.id));
  const [sent, setSent] = useState(false);
  const [dialog, setDialog] = useState<"merge" | "pr" | null>(null);
  // A multi-repo task's files shown: all, or one repository's (by its folder name).
  const [scope, setScope] = useState<string | null>(null);
  const repoNames = task.checkouts && task.checkouts.length > 1 ? task.checkouts.map((c) => c.name) : null;
  const inScope = (f: FileChange) => !scope || f.path.startsWith(`${scope}/`);
  // The repository shown when a load answers (it may have been picked meanwhile).
  const scopeNow = useRef(scope);
  scopeNow.current = scope;
  const [prsShown, setPrsShown] = useState(0);
  // Another repository shown: its first file is picked, not one now hidden.
  const pickScope = (next: string | null) => {
    setScope(next);
    const first = changes?.files.find((f) => !next || f.path.startsWith(`${next}/`));
    setPicked((p) => (p && (!next || p.startsWith(`${next}/`)) ? p : (first?.path ?? null)));
  };
  const remove = (comment: LineComment) => keepDrafts(task.id, draftsOf(task.id).comments.filter((c) => c !== comment));

  // Only the latest load counts: one for the old base may answer after the new one.
  const latest = useRef(0);
  // The base the shown list was loaded for: after a base change it goes, so the new load's state or error shows.
  const loadedFor = useRef(task.base);
  const load = () => {
    const call = ++latest.current;
    const current = () => call === latest.current;
    if (loadedFor.current !== task.base) {
      loadedFor.current = task.base;
      setChanges(null);
      setFailure(null);
    }
    setLoading(true);
    api
      .taskChanges(task.id)
      .then((c) => {
        if (!current()) return;
        setFailure(null);
        setChanges(c);
        // Keep the selected file if it still exists; else the first of the repository shown.
        const shown = (f: FileChange) => !scopeNow.current || f.path.startsWith(`${scopeNow.current}/`);
        setPicked((p) => (p && c.files.some((f) => f.path === p) ? p : (c.files.find(shown)?.path ?? null)));
      })
      // Show the error instead of leaving the panel in its loading state.
      .catch((err) => current() && setFailure(errorMessage(t, err)))
      .finally(() => current() && setLoading(false));
  };
  useEffect(load, [task.id, task.base, stamp]);

  const [diffError, setDiffError] = useState<string | null>(null);
  const file = changes?.files.find((f) => f.path === picked) ?? null;
  useEffect(() => {
    setDiff(null);
    setDiffError(null);
    if (!changes || !file) return;
    let alive = true;
    api.fileDiff(task.id, changes.from, changes.to, file.path, file.oldPath).then(
      (d) => alive && setDiff(d),
      (err) => alive && setDiffError(errorMessage(t, err)),
    );
    return () => {
      alive = false;
    };
  }, [changes, file?.path]);

  const send = async () => {
    const batch = draftsOf(task.id);
    if (batch.sending || !batch.comments.length) return;
    keepDrafts(task.id, batch.comments, true);
    try {
      await api.sendComments(task.id, batch.comments);
    } catch (err) {
      keepDrafts(task.id, draftsOf(task.id).comments, false);
      return onError(err);
    }
    // Two identical comments can be separate drafts. Remove only the objects we actually sent.
    const submitted = new Set(batch.comments);
    const left = draftsOf(task.id).comments.filter((c) => !submitted.has(c));
    keepDrafts(task.id, left, false);
    setSent(true);
    window.setTimeout(() => setSent(false), 4000);
    onSent();
  };

  // The stamp can change while a publish dialog is open. Keep the user's draft and let them retry there.
  const blocked = loading ? <p className="meta">{t("changes.loading")}</p> : failure != null ? (
    <p className="changes-error selectable" role="alert">
      {failure} <button className="btn" onClick={load}>{t("changes.refresh")}</button>
    </p>
  ) : changes == null || (!changes.files.length && !changes.commits) ? (
    <p className="meta">{t("changes.none", { base: task.base })}</p>
  ) : null;
  return (
    <aside className={`changes-panel ${embedded ? "is-embedded" : ""}`} style={embedded ? undefined : { width }}>
      <div className="review-head">
        {/* One line: in a narrow pane its counts give way to the repository filter and buttons, not the line. */}
        <span className="grow ellipsis" title={changes?.uncommitted ? t("changes.uncommitted") : undefined}>
          {t("changes.title")}
          {changes && changes.files.length > 0 && <span className="meta"> · {t("changes.files", { count: changes.files.length + changes.more })}</span>}
          {changes?.uncommitted && <span className="meta"> · {t("changes.uncommitted")}</span>}
        </span>
        {repoNames && changes && (
          <RepoFilter names={repoNames} files={changes.files} scope={scope} onScope={pickScope} />
        )}
        <PrRollup key={task.id} published={prsShown} task={task} comments={comments}
          posted={remove} />
        <BasePicker task={task} onChanged={load} onError={onError} />
        <button className="icon-btn" title={t("changes.refresh")} onClick={load} disabled={loading}>
          <RefreshCw size={13} strokeWidth={1.75} className={loading ? "spin" : ""} />
        </button>
        {!embedded && (
          <button className="icon-btn" title={t("common.collapse")} onClick={onClose}>
            <X size={14} strokeWidth={1.75} />
          </button>
        )}
      </div>
      {changes && failure && <p className="review-note changes-empty changes-error selectable" role="alert">{failure}</p>}
      <div className="changes-body">
        {changes == null && failure ? (
          <p className="review-note changes-empty changes-error selectable" role="alert">{failure}</p>
        ) : changes == null ? (
          <p className="review-note changes-empty">{t("changes.loading")}</p>
        ) : changes.files.length === 0 ? (
          <p className="review-note changes-empty">{t("changes.none", { base: task.base })}</p>
        ) : (
          <>
            <ul className="changes-files">
              {changes.files.filter(inScope).map((f) => (
                <FileRow
                  key={f.path}
                  file={f}
                  on={f.path === picked}
                  comments={comments.filter((c) => c.path === f.path).length}
                  onPick={() => setPicked(f.path)}
                />
              ))}
              {changes.more > 0 && <li className="changes-more">{t("changes.more", { count: changes.more })}</li>}
            </ul>
            <div className="changes-diff">
              {file && (
                <DiffView
                  key={file.path}
                  file={file}
                  diff={diff}
                  error={diffError}
                  comments={comments.filter((c) => c.path === file.path)}
                  onAdd={(c) => keepDrafts(task.id, [...draftsOf(task.id).comments, c])}
                  onRemove={remove}
                />
              )}
            </div>
          </>
        )}
      </div>
      <div className="review-foot changes-foot">
        {comments.length > 0 ? (
          <>
            <button className="btn primary" disabled={sending} onClick={() => void send()}>
              {t("changes.send", { agent: writer, count: comments.length })}
            </button>
            <button className="icon-btn" title={t("changes.discard")} onClick={() => keepDrafts(task.id, [])}>
              <Trash2 size={14} strokeWidth={1.75} />
            </button>
          </>
        ) : (
          sent && <span className="meta">{t("changes.sent", { agent: writer })}</span>
        )}
        <span className="grow" />
        <button className="btn" disabled={!!blocked} onClick={() => setDialog("pr")} title={t("changes.prHint")}>
          <GitPullRequest size={13} strokeWidth={1.75} />
          {t("merge.prButton")}
        </button>
        <button className="btn" disabled={!!blocked} onClick={() => setDialog("merge")} title={t("merge.hint", { base: task.base })}>
          <GitMerge size={13} strokeWidth={1.75} />
          {t("merge.button")}
        </button>
      </div>
      {dialog === "merge" && (
        <MergeDialog
          task={task}
          blocked={blocked}
          uncommitted={changes?.uncommitted ?? false}
          onDone={() => {
            setDialog(null);
            load();
          }}
          onCloseTask={onCloseTask}
        />
      )}
      {dialog === "pr" && (
        <PrDialog
          task={task}
          blocked={blocked}
          uncommitted={changes?.uncommitted ?? false}
          onDone={() => {
            setDialog(null);
            load();
            // A pull request may have just been opened: ask again.
            setPrsShown((n) => n + 1);
          }}
        />
      )}
    </aside>
  );
}

/** A multi-repo task's files: all of them, or one repository's, each with how many files changed (as in Orca). */
function RepoFilter({
  names,
  files,
  scope,
  onScope,
}: {
  names: string[];
  files: FileChange[];
  scope: string | null;
  onScope(scope: string | null): void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const count = (name: string) => files.filter((f) => f.path.startsWith(`${name}/`)).length;
  const row = (name: string | null, label: string, n: number) => (
    <button
      key={name ?? ""}
      className="menu-item"
      onClick={() => {
        onScope(name);
        setOpen(false);
      }}
    >
      <Check size={13} strokeWidth={2} style={{ opacity: scope === name ? 1 : 0 }} />
      <span className="ellipsis grow">{label}</span>
      <span className="meta mono">{n}</span>
    </button>
  );
  return (
    <span className="dropdown-anchor">
      <button className="chip" title={t("changes.repoFilter")} onClick={() => setOpen((o) => !o)}>
        <span className="ellipsis">{scope ?? t("changes.allRepos")}</span>
        <ChevronDown size={12} strokeWidth={1.75} className="dim" />
      </button>
      {open && (
        <Popover onClose={() => setOpen(false)}>
          <div className="menu-list">
            {row(null, t("changes.allRepos"), files.length)}
            {names.map((name) => row(name, name, count(name)))}
          </div>
        </Popover>
      )}
    </span>
  );
}

/** How a pull request's checks went, as an icon. */
function ChecksIcon({ checks }: { checks: string }) {
  if (checks === "success") return <CheckCircle2 size={12} strokeWidth={1.75} className="checks-pass" />;
  if (checks === "failure") return <XCircle size={12} strokeWidth={1.75} className="checks-fail" />;
  if (checks === "pending") return <Clock size={12} strokeWidth={1.75} className="warn" />;
  return <GitPullRequest size={12} strokeWidth={1.75} />;
}

const WORST = ["failure", "pending", "success", "neutral"];

/** Refresh only open reviews in the visible panel. A failed or unchanged lookup backs off. */
function PrRollup({ task, published, comments, posted }: {
  task: Task; published: number; comments: LineComment[]; posted(comment: LineComment): void;
}) {
  const t = useT();
  const [repos, setRepos] = useState<RepoPr[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [open, setOpen] = useState(false);
  const [selected, setSelected] = useState<RepoPr | null>(null);
  const [checking, setChecking] = useState(false);
  const [asked, ask] = useState(0);
  const refresh = () => ask((n) => n + 1);
  useEffect(() => {
    let alive = true;
    let timer = 0;
    let loading = false;
    let tracking = true;
    let previous = "";
    let delay = 120000;
    const poll = async () => {
      if (!alive || loading || document.hidden || !tracking) return;
      loading = true;
      try {
        const list = await api.taskPullRequests(task.id);
        if (!alive) return;
        setRepos(list);
        setSelected((shown) => {
          if (!shown?.pr) return shown;
          const fresh = list.find((r) => r.pr?.url === shown.pr?.url);
          // Pin a dialog to the revision that was opened. A changed head needs a fresh confirmation.
          return fresh?.pr?.head === shown.pr.head && fresh?.pr?.base === shown.pr.base ? fresh ?? shown : shown;
        });
        const error = list.some((r) => r.error != null);
        setFailed(error);
        const reviewing = list.filter((r) => r.pr?.state === "open");
        tracking = reviewing.length > 0 || (error && !!previous);
        const stamp = JSON.stringify(list);
        delay = error ? Math.min(900000, delay * 2) : reviewing.some((r) => r.pr?.checks === "pending") ? 30000
          : previous === stamp ? Math.min(900000, delay * 2) : 120000;
        previous = stamp;
      } catch {
        if (alive) { setFailed(true); setRepos((last) => last ?? []); }
        delay = Math.min(900000, delay * 2);
        tracking = !!previous;
      } finally {
        loading = false;
        if (alive && tracking && !document.hidden) timer = window.setTimeout(poll, delay);
      }
    };
    const visibility = () => {
      window.clearTimeout(timer);
      if (!document.hidden) void poll();
    };
    document.addEventListener("visibilitychange", visibility);
    void poll();
    return () => {
      alive = false;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [task.id, asked, published]);
  const live = (repos ?? []).filter((r) => r.pr?.state === "open");
  // The dialog's review as the last look found it, when its head or base moved on.
  const latest = selected?.pr && repos?.find((r) => r.name === selected.name && r.pr?.url === selected.pr?.url);
  const newer = latest && (latest.pr!.head !== selected!.pr!.head || latest.pr!.base !== selected!.pr!.base) ? latest : undefined;
  const gitlab = repos?.some((r) => r.pr?.forge === "gitlab");
  const worst = live.map((r) => r.pr!.checks).sort((a, b) => WORST.indexOf(a) - WORST.indexOf(b))[0] ?? "neutral";
  // Nowhere to open a review (a local project, a host it only pushes to): not an error to show on every open.
  if (repos?.length && repos.every((r) => r.unhosted)) return null;
  return (
    <span className="dropdown-anchor">
      {checking && <HostingCheck task={task.id} onDone={() => setChecking(false)} />}
      {selected?.pr && <HostedReview key={JSON.stringify([selected.pr.url, selected.pr.head, selected.pr.base])} task={task.id} repo={selected.name} pr={selected.pr}
        newer={newer?.pr ?? undefined} onNewer={() => newer && setSelected(newer)} comments={comments} posted={posted} onDone={() => setSelected(null)} refresh={refresh} />}
      <button className="chip" title={t("changes.prRollupHint")} onClick={() => setOpen((o) => !o)}>
        {repos == null ? (
          <RefreshCw size={12} strokeWidth={1.75} className="spin" />
        ) : failed ? (
          <XCircle size={12} strokeWidth={1.75} className="warn" />
        ) : (
          <ChecksIcon checks={worst} />
        )}
        <span>{repos == null || !repos.length ? t("changes.prs") : t(gitlab ? "hosted.count" : "changes.prCount", { open: live.length, total: repos.length })}</span>
      </button>
      {open && (
        <Popover onClose={() => setOpen(false)}>
          <div className="menu-title row">
            <span className="grow">{t(gitlab ? "hosted.reviews" : "changes.prs")}</span>
            <button className="icon-btn" title={t("doctor.title")} onClick={() => { setOpen(false); setChecking(true); }}>
              <Activity size={12} strokeWidth={1.75} />
            </button>
            <button className="icon-btn" title={t("changes.refresh")} disabled={repos == null} onClick={() => ask((n) => n + 1)}>
              <RefreshCw size={12} strokeWidth={1.75} className={repos == null ? "spin" : ""} />
            </button>
          </div>
          <div className="menu-list">
            {(repos ?? []).map((r) => (
              <div key={r.name} className="menu-item pr-row" title={r.error ?? r.pr?.title ?? r.branch}>
                <span className="grow pr-row-name">
                  <span className="ellipsis">{r.name || r.pr?.title}</span>
                  <span className="meta mono ellipsis">{r.branch}</span>
                </span>
                {r.pr ? (
                  <button className="btn small" onClick={() => {
                    if (!r.pr?.head) return void api.openUrl(r.pr!.url);
                    setOpen(false); setSelected(r);
                  }}>
                    <ChecksIcon checks={r.pr.state === "open" ? r.pr.checks : "neutral"} />
                    <span className="mono">{reviewNumber(r.pr)}</span>
                    {r.pr.state !== "open" && <span className="meta">{t(r.pr.state === "merged" ? "changes.prMerged" : "changes.prClosed")}</span>}
                    {r.pr.draft && r.pr.state === "open" && <span className="meta">{t("changes.prDraftShort")}</span>}
                    {!r.pr.head && <ExternalLink size={11} strokeWidth={1.75} className="dim" />}
                  </button>
                ) : (
                  r.error != null ? <button className="btn small" title={t("doctor.title")} onClick={() => { setOpen(false); setChecking(true); }}>
                    {t("changes.prUnavailable")}<Activity size={11} strokeWidth={1.75} className="dim" />
                  </button> : <span className="meta">{t("changes.noPr")}</span>
                )}
              </div>
            ))}
          </div>
        </Popover>
      )}
    </span>
  );
}

/** The branch the task is based on, and a menu to base it on another local branch. */
function BasePicker({ task, onChanged, onError }: { task: Task; onChanged(): void; onError(err: unknown): void }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [branches, setBranches] = useState<string[] | null>(null);
  useEffect(() => {
    if (!open) return;
    let active = true;
    setBranches(null);
    api.taskBranches(task.id).then((list) => {
      if (active) setBranches(list);
    }, (err) => {
      if (!active) return;
      setBranches([]);
      onError(err);
    });
    return () => { active = false; };
  }, [open, task.id]);
  const pick = (base: string) => {
    setOpen(false);
    if (base === task.base) return;
    api.setBase(task.id, base).then(onChanged, onError);
  };
  return (
    <div className="dropdown-anchor changes-base">
      <button
        className={`chip mono ${open ? "is-open" : ""}`}
        title={t("changes.base", { base: task.base })}
        onClick={() => setOpen(!open)}
      >
        <GitBranch size={12} strokeWidth={1.75} />
        <span className="ellipsis">{task.base}</span>
        <ChevronDown size={12} strokeWidth={1.75} className="dim" />
      </button>
      {open && (
        <BranchMenu
          title={t("newTask.baseBranch")}
          branches={branches}
          selected={task.base}
          style={{ left: "auto", right: 0 }}
          onPick={pick}
          onClose={() => setOpen(false)}
        />
      )}
    </div>
  );
}
