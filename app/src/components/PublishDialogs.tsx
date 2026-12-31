import { useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ChevronDown, GitBranch } from "lucide-react";
import { errorMessage, useT } from "../i18n";
import { api, type PrTarget, type PullRequest, type Task } from "../lib/api";
import { useModalFocus } from "../lib/modal";
import { composing } from "../lib/platform";
import { BranchMenu } from "./BranchMenu";

/** Close with Escape or a click on the scrim. Rendered into the body: an opener such as the task footer is a
 * size container, which would otherwise become the scrim's containing block and clip it. */
export function Dialog({ title, onDone, children }: { title: string; onDone(): void; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  useModalFocus(box);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented && !composing(e)) {
        e.preventDefault();
        onDone();
      }
    };
    // Let nested popovers handle Escape first, so closing the branch picker keeps the draft.
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onDone]);
  return createPortal(
    <div className="scrim" onMouseDown={onDone}>
      <div ref={box} tabIndex={-1} className="dialog changes-dialog" role="dialog" onMouseDown={(e) => e.stopPropagation()}>
        <h2>{title}</h2>
        {children}
      </div>
    </div>,
    document.body,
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
  return task.untitled ? `Duolo task #${task.id}` : fullTitle(task.title, task.prompt);
}

/** A title cut from the request (it ends with "…"): the request's first line in full, as `text::full_title`. */
function fullTitle(title: string, prompt: string) {
  const line = prompt.split("\n").map((l) => l.trim()).find((l) => l) ?? "";
  const cut = title.endsWith("…") ? title.slice(0, -1) : "";
  return cut && line.startsWith(cut) ? line : title;
}

/** For issue tasks, link to the issue without publishing the agent prompt. */
function defaultPrBody(task: Task) {
  return task.issue ? `Fixes ${task.issue.url}` : task.prompt;
}

/**
 * Commit and merge, in one confirmation: commit outstanding changes, merge into the base (or another local branch
 * picked here), and by default push the task's branch and the merge. Nothing changes when the remote's branch has
 * commits the local one lacks, the merge would conflict, or the checkout is busy; a merge that can't fast-forward
 * asks before creating a merge commit. Offers to close the task afterwards.
 */
export function MergeDialog({
  task,
  uncommitted,
  blocked,
  onDone,
  onCloseTask,
}: {
  task: Task;
  uncommitted: boolean;
  blocked?: ReactNode;
  onDone(): void;
  onCloseTask(): void;
}) {
  const t = useT();
  const [message, setMessage] = useState(() => defaultMessage(task));
  /** A branch the user picked; until then the task's base, as it is now (another window may change it). */
  const [picked, setPicked] = useState<string | null>(null);
  const target = picked ?? task.base;
  /** Each repository of a multi-repo task merges into its own base: no other branch is offered (pushing is). */
  const multi = (task.checkouts?.length ?? 0) > 1;
  /** The task's host knows the branch to merge into and pushing (an older remote host ignores both). */
  const [options, setOptions] = useState(!task.host);
  const [branches, setBranches] = useState<string[] | null>(null);
  const [picking, setPicking] = useState(false);
  const [push, setPush] = useState(true);
  /** The repository has a remote to push to, as `merge_check` says; null until it answers, so a quick confirm
   * doesn't merge without the push the dialog is about to offer. */
  const [remote, setRemote] = useState<boolean | null>(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** The branch that couldn't be fast-forwarded: a merge commit is asked for into that one only. */
  const [needsMergeCommit, setNeedsMergeCommit] = useState<string | null>(null);
  /** What was merged where, as the merge reported it: the task's base may change afterwards. */
  const [merged, setMerged] = useState<{
    base: string;
    branch: string;
    folder: string | null;
    pushed: string | null;
    /** Merged, but the push failed: why. */
    pushError: string | null;
  } | null>(null);
  // Pushing is offered only where there is a remote: without one the push check would stop the merge.
  const canPush = options && remote === true;
  const pushing = canPush && push;

  // A remote host answering `merge_check` (added with these options) knows them too. A host from before
  // `hasRemote` doesn't say, nor does a failed check (the task's base isn't a local branch, while another is
  // picked here): it is taken to have one, as before, and a push with nowhere to go says so.
  useEffect(() => {
    let alive = true;
    api.mergeCheck(task.id).then(
      (check) => {
        if (!alive) return;
        setOptions(true);
        setRemote(check?.hasRemote ?? true);
      },
      () => alive && setRemote(true),
    );
    return () => {
      alive = false;
    };
  }, [task.id]);

  useEffect(() => {
    let alive = true;
    api.taskBranches(task.id).then(
      (found) => alive && setBranches(found.includes(task.base) ? found : [task.base, ...found]),
      () => alive && setBranches([task.base]),
    );
    return () => {
      alive = false;
    };
  }, [task.id, task.base]);

  const run = async (mergeCommit: boolean, into: string) => {
    setRunning(true);
    setError(null);
    try {
      // Only a branch other than the base goes as `into`: the base is checked against the one confirmed here.
      const other = options && !multi && into !== task.base ? into : undefined;
      const result = await api.mergeTask(task.id, message.trim() || defaultMessage(task), mergeCommit, task.base, other, pushing);
      setMerged({ base: result.base, branch: task.branch, folder: result.worktree, pushed: result.pushed ?? null, pushError: null });
    } catch (err) {
      const code = err && typeof err === "object" ? (err as { code?: string }).code : undefined;
      if (code === "mergeNotFastForward") setNeedsMergeCommit(into);
      // The merge is done and stays: show it as merged, with what went wrong and a way to push again.
      else if (code === "mergedNotPushed") {
        setMerged({ base: into, branch: task.branch, folder: null, pushed: null, pushError: errorMessage(t, err) });
      } else setError(errorMessage(t, err));
    } finally {
      setRunning(false);
    }
  };

  const pushAgain = async (base: string) => {
    setRunning(true);
    try {
      const remote = await api.pushMerge(task.id, base);
      setMerged((m) => m && { ...m, pushed: remote, pushError: null });
    } catch (err) {
      setMerged((m) => m && { ...m, pushError: errorMessage(t, err) });
    } finally {
      setRunning(false);
    }
  };

  if (merged) {
    return (
      <Dialog title={t("changes.mergedTitle", { base: merged.base })} onDone={onDone}>
        <p>{t("changes.mergedBody", { branch: merged.branch, base: merged.base })}</p>
        {merged.pushed && <p>{t("merge.pushed", { branch: merged.branch, base: merged.base, remote: merged.pushed })}</p>}
        {merged.pushError && <p className="changes-error selectable">{merged.pushError}</p>}
        {merged.folder && <p className="selectable">{t("changes.mergedFolder", { path: merged.folder })}</p>}
        <p>{t("changes.closeTaskHint")}</p>
        <div className="dialog-actions">
          <button className="btn" onClick={onDone}>
            {t("changes.done")}
          </button>
          {merged.pushError && (
            <button className="btn" disabled={running} onClick={() => void pushAgain(merged.base)}>
              {running ? t("common.pleaseWait") : t("merge.pushAgain")}
            </button>
          )}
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
  if (needsMergeCommit != null && needsMergeCommit === target) {
    const base = needsMergeCommit;
    return (
      <Dialog title={t("changes.notFastForwardTitle", { base })} onDone={onDone}>
        <p>{t("changes.notFastForwardBody", { base })}</p>
        {error && <p className="changes-error selectable">{error}</p>}
        {blocked}
        <div className="dialog-actions">
          <button className="btn" onClick={onDone}>
            {t("common.cancel")}
          </button>
          <button className="btn primary" disabled={running || !!blocked} onClick={() => void run(true, base)}>
            {running ? t("common.pleaseWait") : t("changes.mergeCommitAction")}
          </button>
        </div>
      </Dialog>
    );
  }
  const steps = [
    ...(uncommitted ? [t("merge.stepCommit")] : []),
    ...(pushing ? [t("merge.stepPush", { branch: task.branch })] : []),
    t("merge.stepMerge", { base: target }),
    ...(pushing ? [t("merge.stepPush", { branch: target })] : []),
  ];
  return (
    <Dialog title={t("merge.button")} onDone={onDone}>
      <div className="changes-field">
        <span className="handoff-label">{t("changes.prFieldBase")}</span>
        <span className="dropdown-anchor">
          <button
            type="button"
            className="text-input mono pr-base"
            disabled={!branches || !options || multi}
            onClick={() => setPicking((p) => !p)}
          >
            <GitBranch size={13} strokeWidth={1.75} className="dim" />
            <span className="grow ellipsis">{target}</span>
            <ChevronDown size={13} strokeWidth={1.75} className="dim" />
          </button>
          {picking && (
            <BranchMenu
              title={t("changes.prFieldBase")}
              branches={branches}
              selected={target}
              onPick={(b) => {
                setPicked(b);
                setPicking(false);
              }}
              onClose={() => setPicking(false)}
            />
          )}
        </span>
      </div>
      {uncommitted && <CommitField value={message} onChange={setMessage} />}
      {canPush && (
        <label className="merge-push">
          <input type="checkbox" checked={push} onChange={(e) => setPush(e.target.checked)} />
          <span>{t("merge.pushOption", { base: target })}</span>
        </label>
      )}
      <p className="meta merge-steps">{steps.join(" → ")}</p>
      <p className="meta">{t("changes.mergeBody", { branch: task.branch, base: target })}</p>
      {error && <p className="changes-error selectable">{error}</p>}
      {blocked}
      <div className="dialog-actions">
        <button className="btn" onClick={onDone}>
          {t("common.cancel")}
        </button>
        <button className="btn primary" disabled={running || !!blocked || !target || remote == null} onClick={() => void run(false, target)}>
          {running ? t("common.pleaseWait") : t("merge.button")}
        </button>
      </div>
    </Dialog>
  );
}

/** The user can edit the proposed PR title, description and target before publishing. */
export function PrDialog({ task, uncommitted, blocked, onDone }: { task: Task; uncommitted: boolean; blocked?: ReactNode; onDone(): void }) {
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
  const [done, setDone] = useState<PullRequest | null>(null);
  // Remembered: whoever opens drafts usually keeps doing so.
  const [draft, setDraft] = useState(() => localStorage.getItem("duolo.prDraft") === "1");

  useEffect(() => {
    let alive = true;
    api.prTarget(task.id).then(
      (found) => {
        if (!alive) return;
        setTarget(found);
        if (found.template) setBody((value) => value === defaultPrBody(task) ? [found.template!.trimEnd(), value].filter(Boolean).join("\n\n") : value);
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
      setDone(await api.createPr(task.id, message.trim() || defaultMessage(task), title.trim(), body, base.trim(), draft));
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setRunning(false);
    }
  };

  // Keep the fields for a mixed task where another repository can still open a review.
  const pushOnly = (task.checkouts?.length ?? 0) > 1 ? null : target?.pushedOnly;
  const mr = (done?.forge ?? target?.forge) === "gitlab";
  if (done?.pushedOnly && !done.url) {
    return (
      <Dialog title={t("changes.prPushed")} onDone={onDone}>
        <p>{t("changes.prPushedNoLink", { host: done.pushedOnly })}</p>
        {mr && <p>{t("error.glabSignedOut", { host: done.pushedOnly })}</p>}
        <div className="dialog-actions">
          <button className="btn primary" onClick={onDone}>
            {t("common.done")}
          </button>
        </div>
      </Dialog>
    );
  }
  if (done) {
    const handleLink = async (action: "copy" | "open" | "openAndClose") => {
      if (running) return;
      setRunning(true);
      setError(null);
      try {
        if (action === "copy") await navigator.clipboard.writeText(done.url);
        else await api.openUrl(done.url);
        if (action === "openAndClose") onDone();
      } catch (err) {
        setError(errorMessage(t, err));
      } finally {
        setRunning(false);
      }
    };
    const title = done.pushedOnly ? "changes.prPushed" : done.existed ? (mr ? "hosted.updated" : "changes.prExisted") : (mr ? "hosted.created" : "changes.prCreated");
    return (
      <Dialog title={t(title)} onDone={onDone}>
        {done.pushedOnly && <p>{t("changes.prPushedBody", { host: done.pushedOnly })}</p>}
        <p className="selectable">
          <a
            href={done.url}
            onClick={(e) => {
              e.preventDefault();
              void handleLink("open");
            }}
          >
            {done.url}
          </a>
        </p>
        {error && <p role="alert" className="changes-error selectable">{error}</p>}
        <div className="dialog-actions">
          <button className="btn" disabled={running} onClick={() => void handleLink("copy")}>
            {t("changes.copyLink")}
          </button>
          <button className="btn primary" disabled={running} onClick={() => void handleLink("openAndClose")}>
            {t("changes.openPr")}
          </button>
        </div>
      </Dialog>
    );
  }
  return (
    // Pull request or merge request: unknown until the remote is read, so no title rather than the wrong one.
    <Dialog title={target || noTarget ? t(mr ? "hosted.create" : "changes.prTitle") : "\u00a0"} onDone={onDone}>
      <p>
        {pushOnly
          ? t("changes.prPushOnlyNote", { host: pushOnly })
          : t(mr ? "hosted.mrBody" : "changes.prBody", { branch: task.branch, base: base.trim() || "…" })}
      </p>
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
      {/* Only pushed: the merge request is written on its host's website, so nothing is asked for it here. */}
      {!pushOnly && (
        <>
          <label className="changes-field">
            <span className="handoff-label">{t("changes.prFieldTitle")}</span>
            <input className="text-input" value={title} onChange={(e) => setTitle(e.target.value)} />
          </label>
          <label className="changes-field">
            <span className="handoff-label">{t("changes.prFieldBody")}</span>
            <textarea className="text-input" rows={5} value={body} onChange={(e) => setBody(e.target.value)} />
          </label>
        </>
      )}
      {uncommitted && <CommitField value={message} onChange={setMessage} />}
      {!pushOnly && (
        <label className="check-row">
          <input
            type="checkbox"
            checked={draft}
            onChange={(e) => {
              setDraft(e.target.checked);
              localStorage.setItem("duolo.prDraft", e.target.checked ? "1" : "0");
            }}
          />
          <span>{t("changes.prDraft")}</span>
        </label>
      )}
      {(task.checkouts?.length ?? 0) > 1 && <p className="dim">{t("changes.prEachRepo", { count: task.checkouts!.length })}</p>}
      <p className="meta merge-steps">
        {[
          ...(uncommitted ? [t("merge.stepCommit")] : []),
          t("merge.stepPush", { branch: task.branch }),
          ...(pushOnly ? [] : [t(mr ? "hosted.step" : "merge.stepPr", { base: base.trim() || "…" })]),
        ].join(" → ")}
      </p>
      {error && <p className="changes-error selectable">{error}</p>}
      {blocked}
      <div className="dialog-actions">
        <button className="btn" onClick={onDone}>
          {t("common.cancel")}
        </button>
        <button className="btn primary" disabled={running || !!blocked || (!pushOnly && !title.trim()) || !base.trim()} onClick={() => void run()}>
          {running ? t("common.pleaseWait") : pushOnly ? t("hosted.push") : t(mr ? "hosted.create" : "changes.prAction")}
        </button>
      </div>
    </Dialog>
  );
}
