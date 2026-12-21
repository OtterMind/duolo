import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  CheckCircle2,
  ChevronDown,
  Clock,
  ExternalLink,
  FileMinus2,
  FilePen,
  FilePlus2,
  FileSymlink,
  GitBranch,
  GitMerge,
  GitPullRequest,
  Plus,
  RefreshCw,
  Trash2,
  X,
  XCircle,
} from "lucide-react";

import { errorMessage, useT } from "../i18n";
import {
  api,
  type Changes,
  type DiffLine,
  type FileChange,
  type FileDiff,
  type LineComment,
  type RepoPr,
  type Task,
} from "../lib/api";
import { Popover } from "./AgentMenu";
import { writerOf } from "../lib/format";
import { BranchMenu } from "./BranchMenu";
import { MergeDialog, PrDialog } from "./PublishDialogs";
import { composing, matches } from "../lib/platform";

/** Draft comments per task, kept across panel unmounts and restarts (unsent work the user wrote). */
const DRAFTS_KEY = "duolo.lineCommentDrafts";
const drafts = new Map<number, LineComment[]>();

function storedDrafts(): Record<string, LineComment[]> {
  try {
    return JSON.parse(localStorage.getItem(DRAFTS_KEY) ?? "{}") as Record<string, LineComment[]>;
  } catch {
    return {};
  }
}

function draftsOf(task: number): LineComment[] {
  return drafts.get(task) ?? storedDrafts()[task] ?? [];
}

function keepDrafts(task: number, list: LineComment[]) {
  drafts.set(task, list);
  try {
    const all = storedDrafts();
    if (list.length > 0) all[task] = list;
    else delete all[task];
    localStorage.setItem(DRAFTS_KEY, JSON.stringify(all));
  } catch {
    // Storage may be unavailable: the drafts still last until Duolo quits.
  }
}

/** A flattened diff row for range selection. */
type Row = { kind: "hunk"; section: string; at: string } | { kind: "line"; line: DiffLine };

/**
 * The file list includes staged, unstaged and untracked changes.
 * Comments can span a range of lines and are sent to the writer as a batch.
 * A change to the sidebar diff stamp refreshes the panel.
 */
export function ChangesPanel({
  task,
  stamp,
  width,
  onClose,
  onCloseTask,
  onSent,
  onError,
}: {
  task: Task;
  stamp: string;
  width: string;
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
  const [comments, setCommentsState] = useState<LineComment[]>(() => draftsOf(task.id));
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
  const setComments = (list: LineComment[]) => {
    keepDrafts(task.id, list);
    setCommentsState(list);
  };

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

  const file = changes?.files.find((f) => f.path === picked) ?? null;
  useEffect(() => {
    setDiff(null);
    if (!changes || !file) return;
    let alive = true;
    api.fileDiff(task.id, changes.from, changes.to, file.path, file.oldPath).then((d) => alive && setDiff(d), onError);
    return () => {
      alive = false;
    };
  }, [changes, file?.path]);

  const send = async () => {
    try {
      await api.sendComments(task.id, comments);
      setComments([]);
      setSent(true);
      window.setTimeout(() => setSent(false), 4000);
      onSent();
    } catch (err) {
      onError(err);
    }
  };

  // Merging or opening a pull request waits for the list of what it would bring.
  const nothing = changes == null || (changes.files.length === 0 && changes.commits === 0);
  return (
    <aside className="changes-panel" style={{ width }}>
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
        {repoNames && <PrRollup key={`${task.id}-${prsShown}`} task={task} />}
        <BasePicker task={task} onChanged={load} onError={onError} />
        <button className="icon-btn" title={t("changes.refresh")} onClick={load} disabled={loading}>
          <RefreshCw size={13} strokeWidth={1.75} className={loading ? "spin" : ""} />
        </button>
        <button className="icon-btn" title={t("common.collapse")} onClick={onClose}>
          <X size={14} strokeWidth={1.75} />
        </button>
      </div>
      <div className="changes-body">
        {changes == null && failure ? (
          <p className="review-note changes-empty changes-error selectable">{failure}</p>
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
                  comments={comments.filter((c) => c.path === file.path)}
                  onAdd={(c) => setComments([...comments, c])}
                  onRemove={(c) => setComments(comments.filter((x) => x !== c))}
                />
              )}
            </div>
          </>
        )}
      </div>
      <div className="review-foot changes-foot">
        {comments.length > 0 ? (
          <>
            <button className="btn primary" onClick={() => void send()}>
              {t("changes.send", { agent: writer, count: comments.length })}
            </button>
            <button className="icon-btn" title={t("changes.discard")} onClick={() => setComments([])}>
              <Trash2 size={14} strokeWidth={1.75} />
            </button>
          </>
        ) : (
          sent && <span className="meta">{t("changes.sent", { agent: writer })}</span>
        )}
        <span className="grow" />
        <button className="btn" disabled={nothing} onClick={() => setDialog("pr")} title={t("changes.prHint")}>
          <GitPullRequest size={13} strokeWidth={1.75} />
          {t("merge.prButton")}
        </button>
        <button className="btn" disabled={nothing} onClick={() => setDialog("merge")} title={t("merge.hint", { base: task.base })}>
          <GitMerge size={13} strokeWidth={1.75} />
          {t("merge.button")}
        </button>
      </div>
      {dialog === "merge" && (
        <MergeDialog
          task={task}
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

/** A multi-repo task's pull requests rolled up (as Orca does): how many repositories have one open and the worst of
 *  their checks; the menu lists each. Asked once when shown and on refresh, never polled. */
function PrRollup({ task }: { task: Task }) {
  const t = useT();
  const [repos, setRepos] = useState<RepoPr[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [open, setOpen] = useState(false);
  const [asked, ask] = useState(0);
  useEffect(() => {
    let alive = true;
    setRepos(null);
    api.taskPullRequests(task.id).then(
      (list) => {
        if (!alive) return;
        setRepos(list);
        setFailed(list.some((r) => r.error != null));
      },
      () => alive && (setRepos([]), setFailed(true)),
    );
    return () => {
      alive = false;
    };
  }, [task.id, asked]);
  const live = (repos ?? []).filter((r) => r.pr && r.pr.state !== "closed");
  const worst = live.map((r) => r.pr!.checks).sort((a, b) => WORST.indexOf(a) - WORST.indexOf(b))[0] ?? "neutral";
  return (
    <span className="dropdown-anchor">
      <button className="chip" title={t("changes.prRollupHint")} onClick={() => setOpen((o) => !o)}>
        {repos == null ? (
          <RefreshCw size={12} strokeWidth={1.75} className="spin" />
        ) : failed ? (
          <XCircle size={12} strokeWidth={1.75} className="warn" />
        ) : (
          <ChecksIcon checks={worst} />
        )}
        <span>{repos == null || !repos.length ? t("changes.prs") : t("changes.prCount", { open: live.length, total: repos.length })}</span>
      </button>
      {open && (
        <Popover onClose={() => setOpen(false)}>
          <div className="menu-title row">
            <span className="grow">{t("changes.prs")}</span>
            <button className="icon-btn" title={t("changes.refresh")} disabled={repos == null} onClick={() => ask((n) => n + 1)}>
              <RefreshCw size={12} strokeWidth={1.75} className={repos == null ? "spin" : ""} />
            </button>
          </div>
          <div className="menu-list">
            {(repos ?? []).map((r) => (
              <div key={r.name} className="menu-item pr-row" title={r.error ?? r.pr?.title ?? r.branch}>
                <span className="grow pr-row-name">
                  <span className="ellipsis">{r.name}</span>
                  <span className="meta mono ellipsis">{r.branch}</span>
                </span>
                {r.pr ? (
                  <button className="btn small" onClick={() => void api.openUrl(r.pr!.url)}>
                    <ChecksIcon checks={r.pr.state === "open" ? r.pr.checks : "neutral"} />
                    <span className="mono">#{r.pr.number}</span>
                    {r.pr.state !== "open" && <span className="meta">{t(r.pr.state === "merged" ? "changes.prMerged" : "changes.prClosed")}</span>}
                    {r.pr.draft && r.pr.state === "open" && <span className="meta">{t("changes.prDraftShort")}</span>}
                    <ExternalLink size={11} strokeWidth={1.75} className="dim" />
                  </button>
                ) : (
                  <span className="meta">{r.error != null ? t("changes.prUnavailable") : t("changes.noPr")}</span>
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
    setBranches(null);
    api.taskBranches(task.id).then(setBranches, (err) => {
      setBranches([]);
      onError(err);
    });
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

const KIND_LABEL = {
  added: "changes.kind.added",
  modified: "changes.kind.modified",
  deleted: "changes.kind.deleted",
  renamed: "changes.kind.renamed",
} as const;

function FileRow({ file, on, comments, onPick }: { file: FileChange; on: boolean; comments: number; onPick(): void }) {
  const t = useT();
  const Icon = { added: FilePlus2, modified: FilePen, deleted: FileMinus2, renamed: FileSymlink }[file.kind];
  const slash = file.path.lastIndexOf("/");
  return (
    <li>
      <button
        className={`changes-file is-${file.kind} ${on ? "is-on" : ""}`}
        title={file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}
        onClick={onPick}
      >
        <span title={t(KIND_LABEL[file.kind])} className="changes-kind">
          <Icon size={13} strokeWidth={1.75} />
        </span>
        <span className="changes-name ellipsis">
          {file.path.slice(slash + 1)}
          {slash > 0 && <span className="dim"> {file.path.slice(0, slash)}</span>}
        </span>
        {comments > 0 && <span className="changes-badge">{comments}</span>}
        {file.binary ? (
          <span className="dim">{t("changes.binaryShort")}</span>
        ) : (
          <span className="changes-count">
            <span className="ins">+{file.insertions}</span> <span className="del">−{file.deletions}</span>
          </span>
        )}
      </button>
    </li>
  );
}

/** Deleted lines keep their original line numbers. */
function anchor(line: DiffLine): { old: boolean; n: number } {
  return line.new != null ? { old: false, n: line.new } : { old: true, n: line.old ?? 0 };
}

/** Convert a selected row range to the location and code for a comment. */
function selection(rows: Row[], a: number, b: number) {
  const lines = rows.slice(Math.min(a, b), Math.max(a, b) + 1).flatMap((r) => (r.kind === "line" ? [r.line] : []));
  const current = lines.filter((l) => l.new != null).map((l) => l.new!);
  const old = current.length === 0;
  const numbers = old ? lines.map((l) => l.old ?? 0) : current;
  const sign = { added: "+", deleted: "-", context: " " };
  return {
    old,
    start: Math.min(...numbers),
    end: Math.max(...numbers),
    code: lines.map((l) => sign[l.kind] + l.text).join("\n"),
  };
}

/** Format hunk headers in unified diff notation. */
function hunkHeader(h: FileDiff["hunks"][number]) {
  const old = h.lines.filter((l) => l.kind !== "added").length;
  const now = h.lines.filter((l) => l.kind !== "deleted").length;
  const range = (start: number, count: number) => (count === 1 ? `${start}` : `${start},${count}`);
  return `@@ -${range(h.oldStart, old)} +${range(h.newStart, now)} @@`;
}

function DiffView({
  file,
  diff,
  comments,
  onAdd,
  onRemove,
}: {
  file: FileChange;
  diff: FileDiff | null;
  comments: LineComment[];
  onAdd(c: LineComment): void;
  onRemove(c: LineComment): void;
}) {
  const t = useT();
  const rows = useMemo<Row[]>(
    () =>
      diff?.hunks.flatMap((h) => [
        { kind: "hunk" as const, section: h.section, at: hunkHeader(h) },
        ...h.lines.map((line) => ({ kind: "line" as const, line })),
      ]) ?? [],
    [diff],
  );
  // Row range under the open comment editor.
  const [picked, setPicked] = useState<{ a: number; b: number } | null>(null);
  const [text, setText] = useState("");

  const pick = (i: number, extend: boolean) => {
    setPicked((p) => (extend && p ? { a: p.a, b: i } : { a: i, b: i }));
  };
  const save = () => {
    if (!picked || !text.trim()) return;
    onAdd({ path: file.path, ...selection(rows, picked.a, picked.b), body: text.trim() });
    setPicked(null);
    setText("");
  };
  // Attach each comment after the last line in its selection.
  const after = (line: DiffLine) => {
    const at = anchor(line);
    return comments.filter((c) => c.old === at.old && c.end === at.n);
  };

  if (!diff) return <p className="review-note changes-empty">{t("changes.loading")}</p>;
  const lo = picked ? Math.min(picked.a, picked.b) : -1;
  const hi = picked ? Math.max(picked.a, picked.b) : -1;
  return (
    <div className="diff">
      <div className="diff-file-head">
        <span className="diff-file-path ellipsis">{file.path}</span>
        <span className="diff-file-ins">+{file.insertions}</span>
        <span className="diff-file-del">−{file.deletions}</span>
      </div>
      {file.oldPath && <p className="diff-note">{t("changes.renamedFrom", { path: file.oldPath })}</p>}
      {diff.binary && <p className="diff-note">{t("changes.binary")}</p>}
      {diff.tooLarge && <p className="diff-note">{t("changes.tooLarge")}</p>}
      {!diff.binary && !diff.tooLarge && rows.length === 0 && <p className="diff-note">{t("changes.noContent")}</p>}
      <table className="diff-table">
        <tbody>
          {rows.map((row, i) =>
            row.kind === "hunk" ? (
              <tr key={i} className="diff-hunk">
                <td className="diff-hunk-num" colSpan={2} />
                <td className="diff-hunk-text">
                  {row.at} {row.section}
                </td>
              </tr>
            ) : (
              <Fragment key={i}>
                <tr className={`diff-line is-${row.line.kind} ${i >= lo && i <= hi ? "is-picked" : ""}`}>
                  <td className="diff-num">{row.line.old ?? ""}</td>
                  <td
                    className="diff-num is-new"
                    title={t("changes.commentHint")}
                    onClick={(e) => pick(i, e.shiftKey)}
                  >
                    <span className="diff-add-comment">
                      <Plus size={11} strokeWidth={2.25} />
                    </span>
                    {row.line.new ?? ""}
                  </td>
                  <td className="diff-text">
                    <span className="diff-sign">{row.line.kind === "added" ? "+" : row.line.kind === "deleted" ? "-" : " "}</span>
                    {row.line.text}
                  </td>
                </tr>
                {after(row.line).map((c, j) => (
                  <tr key={`c${j}`} className="diff-comment-row">
                    <td colSpan={3}>
                      <div className="diff-comment">
                        <span className="dim">
                          {c.start === c.end ? t("changes.line", { n: c.start }) : t("changes.lines", { start: c.start, end: c.end })}
                        </span>
                        <span className="grow diff-comment-body">{c.body}</span>
                        <button className="icon-btn" title={t("changes.deleteComment")} onClick={() => onRemove(c)}>
                          <X size={12} strokeWidth={1.75} />
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
                {i === hi && (
                  <tr className="diff-comment-row">
                    <td colSpan={3}>
                      <div className="diff-compose">
                        <textarea
                          className="text-input"
                          autoFocus
                          rows={3}
                          value={text}
                          placeholder={t("changes.commentPlaceholder")}
                          onChange={(e) => setText(e.target.value)}
                          onKeyDown={(e) => {
                            if (composing(e.nativeEvent)) return;
                            if (e.key === "Escape") setPicked(null);
                            if (matches(e.nativeEvent, "⌘↵")) save();
                          }}
                        />
                        <div className="diff-compose-actions">
                          <button className="btn" onClick={() => setPicked(null)}>
                            {t("common.cancel")}
                          </button>
                          <button className="btn primary" disabled={!text.trim()} onClick={save}>
                            {t("changes.addComment")}
                          </button>
                        </div>
                      </div>
                    </td>
                  </tr>
                )}
              </Fragment>
            ),
          )}
        </tbody>
      </table>
      {diff.truncated && <p className="diff-note">{t("changes.truncated")}</p>}
    </div>
  );
}
