import { useEffect, useRef, useState, type ReactNode } from "react";
import { ChevronDown, GitBranch } from "lucide-react";
import { errorMessage, useT } from "../i18n";
import { api, type PrTarget, type Task } from "../lib/api";
import { useModalFocus } from "../lib/modal";
import { BranchMenu } from "./BranchMenu";

/** Close with Escape or a click on the scrim. */
function Dialog({ title, onDone, children }: { title: string; onDone(): void; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  useModalFocus(box);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onDone();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onDone]);
  return (
    <div className="scrim" onMouseDown={onDone}>
      <div ref={box} tabIndex={-1} className="dialog changes-dialog" role="dialog" onMouseDown={(e) => e.stopPropagation()}>
        <h2>{title}</h2>
        {children}
      </div>
    </div>
  );
}

/** A commit message is required for outstanding changes. */
function CommitField({ value, onChange }: { value: string; onChange(v: string): void }) {
  const t = useT();
  return (
    <label className="changes-field">
      <span className="handoff-label">{t("changes.commitMessage")}</span>
      <input className="text-input" value={value} onChange={(e) => onChange(e.target.value)} />
      <span className="meta">{t("changes.commitNote")}</span>
    </label>
  );
}

function defaultMessage(task: Task) {
  // The issue title preserves text that may be truncated in the task title.
  if (task.issue) return task.issue.title;
  return task.untitled ? `Duolo task #${task.id}` : task.title;
}

/** For issue tasks, link to the issue without publishing the agent prompt. */
function defaultPrBody(task: Task) {
  return task.issue ? `Fixes ${task.issue.url}` : task.prompt;
}

/**
 * Confirm before merging into the base branch or creating a non-fast-forward commit.
 * Surface errors from the backend and offer to close the task after a successful merge.
 */
export function MergeDialog({
  task,
  uncommitted,
  onDone,
  onCloseTask,
}: {
  task: Task;
  uncommitted: boolean;
  onDone(): void;
  onCloseTask(): void;
}) {
  const t = useT();
  const [message, setMessage] = useState(() => defaultMessage(task));
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** The base that couldn't be fast-forwarded: a merge commit is asked for into that one only. */
  const [needsMergeCommit, setNeedsMergeCommit] = useState<string | null>(null);
  /** What was merged where, as the merge reported it: the task's base may change afterwards. */
  const [merged, setMerged] = useState<{ base: string; branch: string; folder: string | null } | null>(null);

  const run = async (mergeCommit: boolean, base: string) => {
    setRunning(true);
    setError(null);
    try {
      const result = await api.mergeTask(task.id, message.trim() || defaultMessage(task), mergeCommit, base);
      setMerged({ base: result.base, branch: task.branch, folder: result.worktree });
    } catch (err) {
      if (err && typeof err === "object" && (err as { code?: string }).code === "mergeNotFastForward") setNeedsMergeCommit(base);
      else setError(errorMessage(t, err));
    } finally {
      setRunning(false);
    }
  };

  if (merged) {
    return (
      <Dialog title={t("changes.mergedTitle", { base: merged.base })} onDone={onDone}>
        <p>{t("changes.mergedBody", { branch: merged.branch, base: merged.base })}</p>
        {merged.folder && <p className="selectable">{t("changes.mergedFolder", { path: merged.folder })}</p>}
        <p>{t("changes.closeTaskHint")}</p>
        <div className="dialog-actions">
          <button className="btn" onClick={onDone}>
            {t("changes.done")}
          </button>
          <button
            className="btn primary"
            onClick={() => {
              onDone();
              onCloseTask();
            }}
          >
            {t("task.close")}
          </button>
        </div>
      </Dialog>
    );
  }
  // The base changed (from another window) since: back to the plain confirmation, for the new base.
  if (needsMergeCommit != null && needsMergeCommit === task.base) {
    const base = needsMergeCommit;
    return (
      <Dialog title={t("changes.notFastForwardTitle", { base })} onDone={onDone}>
        <p>{t("changes.notFastForwardBody", { base })}</p>
        {error && <p className="changes-error selectable">{error}</p>}
        <div className="dialog-actions">
          <button className="btn" onClick={onDone}>
            {t("common.cancel")}
          </button>
          <button className="btn primary" disabled={running} onClick={() => void run(true, base)}>
            {running ? t("common.pleaseWait") : t("changes.mergeCommitAction")}
          </button>
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title={t("changes.mergeTitle", { base: task.base })} onDone={onDone}>
      <p>{t("changes.mergeBody", { branch: task.branch, base: task.base })}</p>
      {uncommitted && <CommitField value={message} onChange={setMessage} />}
      {error && <p className="changes-error selectable">{error}</p>}
      <div className="dialog-actions">
        <button className="btn" onClick={onDone}>
          {t("common.cancel")}
        </button>
        <button className="btn primary" disabled={running} onClick={() => void run(false, task.base)}>
          {running ? t("common.pleaseWait") : t("changes.mergeAction")}
        </button>
      </div>
    </Dialog>
  );
}

/** The user can edit the proposed PR title, description and target before publishing. */
export function PrDialog({ task, uncommitted, onDone }: { task: Task; uncommitted: boolean; onDone(): void }) {
  const t = useT();
  const [message, setMessage] = useState(() => defaultMessage(task));
  const [title, setTitle] = useState(() => defaultMessage(task));
  const [body, setBody] = useState(() => defaultPrBody(task));
  // Load the available base branches and the remote default asynchronously.
  const [target, setTarget] = useState<PrTarget | null>(null);
  // Loading the branches failed (no remote, for one): the error says why, the field stops saying "Loading".
  const [noTarget, setNoTarget] = useState(false);
  const [base, setBase] = useState("");
  const [picking, setPicking] = useState(false);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<{ url: string; existed: boolean } | null>(null);

  useEffect(() => {
    let alive = true;
    api.prTarget(task.id).then(
      (found) => {
        if (!alive) return;
        setTarget(found);
        setBase((b) => b || found.base);
      },
      (err) => {
        if (!alive) return;
        setNoTarget(true);
        setError(errorMessage(t, err));
      },
    );
    return () => {
      alive = false;
    };
  }, [task.id]);

  const run = async () => {
    setRunning(true);
    setError(null);
    try {
      setDone(await api.createPr(task.id, message.trim() || defaultMessage(task), title.trim(), body, base.trim()));
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setRunning(false);
    }
  };

  if (done) {
    return (
      <Dialog title={t(done.existed ? "changes.prExisted" : "changes.prCreated")} onDone={onDone}>
        <p className="selectable">
          <a
            href={done.url}
            onClick={(e) => {
              e.preventDefault();
              void api.openUrl(done.url);
            }}
          >
            {done.url}
          </a>
        </p>
        <div className="dialog-actions">
          <button className="btn" onClick={() => void navigator.clipboard.writeText(done.url)}>
            {t("changes.copyLink")}
          </button>
          <button className="btn primary" onClick={() => void api.openUrl(done.url).then(onDone)}>
            {t("changes.openPr")}
          </button>
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title={t("changes.prTitle")} onDone={onDone}>
      <p>{t("changes.prBody", { branch: task.branch, base: base.trim() || "…" })}</p>
      <div className="changes-field">
        <span className="handoff-label">{t("changes.prFieldBase")}</span>
        <span className="dropdown-anchor">
          <button
            type="button"
            className="text-input mono pr-base"
            disabled={!target}
            onClick={() => setPicking((p) => !p)}
          >
            <GitBranch size={13} strokeWidth={1.75} className="dim" />
            <span className="grow ellipsis">{target ? base : noTarget ? "—" : t("changes.loading")}</span>
            <ChevronDown size={13} strokeWidth={1.75} className="dim" />
          </button>
          {picking && target && (
            <BranchMenu
              title={t("changes.prFieldBase")}
              branches={target.branches}
              selected={base}
              onPick={(b) => {
                setBase(b);
                setPicking(false);
              }}
              onClose={() => setPicking(false)}
            />
          )}
        </span>
      </div>
      <label className="changes-field">
        <span className="handoff-label">{t("changes.prFieldTitle")}</span>
        <input className="text-input" value={title} onChange={(e) => setTitle(e.target.value)} />
      </label>
      <label className="changes-field">
        <span className="handoff-label">{t("changes.prFieldBody")}</span>
        <textarea className="text-input" rows={5} value={body} onChange={(e) => setBody(e.target.value)} />
      </label>
      {uncommitted && <CommitField value={message} onChange={setMessage} />}
      {error && <p className="changes-error selectable">{error}</p>}
      <div className="dialog-actions">
        <button className="btn" onClick={onDone}>
          {t("common.cancel")}
        </button>
        <button className="btn primary" disabled={running || !title.trim() || !base.trim()} onClick={() => void run()}>
          {running ? t("common.pleaseWait") : t("changes.prAction")}
        </button>
      </div>
    </Dialog>
  );
}
