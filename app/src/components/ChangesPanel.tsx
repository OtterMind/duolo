import { Fragment, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ChevronDown,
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
} from "lucide-react";

import { errorMessage, useT } from "../i18n";
import {
  api,
  type Changes,
  type DiffLine,
  type FileChange,
  type FileDiff,
  type LineComment,
  type PrTarget,
  type Task,
} from "../lib/api";
import { writerOf } from "../lib/format";
import { BranchMenu } from "./BranchMenu";
import { useModalFocus } from "../lib/modal";
import { matches } from "../lib/platform";

/** 还没发出去的留言，按任务记着：关掉面板、切到别的任务再回来还在。 */
const drafts = new Map<number, LineComment[]>();

/** diff 里的一行（展开成一列，方便按位置选几行）。 */
type Row = { kind: "hunk"; section: string; at: string } | { kind: "line"; line: DiffLine };

/**
 * 任务页的"改动"面板：左边是改了的文件（包括没提交的和新文件），右边是选中文件的 diff。
 * 在 diff 的行号上点一下（⇧ 点选几行）写留言，攒几条后一起发给写代码的 Agent；底部合并进基准分支、提 PR。
 * `stamp` 是侧边栏的改动统计，变了就重新读。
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
  const [comments, setCommentsState] = useState<LineComment[]>(() => drafts.get(task.id) ?? []);
  const [sent, setSent] = useState(false);
  const [dialog, setDialog] = useState<"merge" | "pr" | null>(null);
  const setComments = (list: LineComment[]) => {
    drafts.set(task.id, list);
    setCommentsState(list);
  };

  const load = () => {
    setLoading(true);
    api
      .taskChanges(task.id)
      .then((c) => {
        setFailure(null);
        setChanges(c);
        // 选中的文件还在就留着，否则选第一个。
        setPicked((p) => (p && c.files.some((f) => f.path === p) ? p : (c.files[0]?.path ?? null)));
      })
      // 读不出来就在面板里说明，不然一直显示"正在读取"。
      .catch((err) => setFailure(errorMessage(t, err)))
      .finally(() => setLoading(false));
  };
  useEffect(load, [task.id, stamp]);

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

  const nothing = changes != null && changes.files.length === 0 && changes.commits === 0;
  return (
    <aside className="changes-panel" style={{ width }}>
      <div className="review-head">
        <span className="grow">
          {t("changes.title")}
          {changes && changes.files.length > 0 && <span className="meta"> · {t("changes.files", { count: changes.files.length + changes.more })}</span>}
          {changes?.uncommitted && <span className="meta"> · {t("changes.uncommitted")}</span>}
        </span>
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
              {changes.files.map((f) => (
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
          {t("changes.pr")}
        </button>
        <button className="btn" disabled={nothing} onClick={() => setDialog("merge")} title={t("changes.mergeHint", { base: task.base })}>
          <GitMerge size={13} strokeWidth={1.75} />
          {t("changes.merge", { base: task.base })}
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
          }}
        />
      )}
    </aside>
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

/** 一行在留言里怎么认：现在的文件里的行号；删掉的行用原来的行号。 */
function anchor(line: DiffLine): { old: boolean; n: number } {
  return line.new != null ? { old: false, n: line.new } : { old: true, n: line.old ?? 0 };
}

/** 选中的几行（`rows` 里从 `a` 到 `b`）变成一条留言的位置和代码。 */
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

/** 和 git、GitHub 一样的 hunk 头：`@@ -起始,行数 +起始,行数 @@`。 */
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
  // 正在写留言的几行（`rows` 里的位置）。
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
  // 留言显示在它最后一行的下面。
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
                            if (e.key === "Escape") setPicked(null);
                            if (matches(e.nativeEvent, "⌘↵") && !e.nativeEvent.isComposing) save();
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

/** 弹窗的外壳：Esc 关闭，点外面关闭。 */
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

/** 没提交的改动要先提交：提交信息，默认是任务的标题。 */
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
  // 任务名可能截短过，从 issue 建的用 issue 的完整标题。
  if (task.issue) return task.issue.title;
  return task.untitled ? `Duolo task #${task.id}` : task.title;
}

/** PR 的说明：从 issue 建的只关联 issue（需求里还有写给 Agent 的话，不该贴进 PR）；否则是任务的需求。 */
function defaultPrBody(task: Task) {
  return task.issue ? `Fixes ${task.issue.url}` : task.prompt;
}

/**
 * 合并进基准分支。不能快进时先问要不要建合并提交；有冲突、基准分支所在的文件夹有没提交的改动等情况，
 * 后端什么都不改并报错，这里原样说明。合并好了提示可以关闭任务。
 */
function MergeDialog({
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
  const [needsMergeCommit, setNeedsMergeCommit] = useState(false);
  const [merged, setMerged] = useState<{ folder: string | null } | null>(null);

  const run = async (mergeCommit: boolean) => {
    setRunning(true);
    setError(null);
    try {
      const result = await api.mergeTask(task.id, message.trim() || defaultMessage(task), mergeCommit);
      setMerged({ folder: result.worktree });
    } catch (err) {
      if (err && typeof err === "object" && (err as { code?: string }).code === "mergeNotFastForward") setNeedsMergeCommit(true);
      else setError(errorMessage(t, err));
    } finally {
      setRunning(false);
    }
  };

  if (merged) {
    return (
      <Dialog title={t("changes.mergedTitle", { base: task.base })} onDone={onDone}>
        <p>{t("changes.mergedBody", { branch: task.branch, base: task.base })}</p>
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
  if (needsMergeCommit) {
    return (
      <Dialog title={t("changes.notFastForwardTitle", { base: task.base })} onDone={onDone}>
        <p>{t("changes.notFastForwardBody", { base: task.base })}</p>
        {error && <p className="changes-error selectable">{error}</p>}
        <div className="dialog-actions">
          <button className="btn" onClick={onDone}>
            {t("common.cancel")}
          </button>
          <button className="btn primary" disabled={running} onClick={() => void run(true)}>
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
        <button className="btn primary" disabled={running} onClick={() => void run(false)}>
          {running ? t("common.pleaseWait") : t("changes.mergeAction")}
        </button>
      </div>
    </Dialog>
  );
}

/** 提 PR：标题和说明默认是任务的标题和需求（从 issue 建的关联 issue），可以改。用 gh 推送并创建，完成后给出链接。 */
function PrDialog({ task, uncommitted, onDone }: { task: Task; uncommitted: boolean; onDone(): void }) {
  const t = useT();
  const [message, setMessage] = useState(() => defaultMessage(task));
  const [title, setTitle] = useState(() => defaultMessage(task));
  const [body, setBody] = useState(() => defaultPrBody(task));
  // 合并到远程的哪个分支：默认值和可选的分支要问远程，几秒。
  const [target, setTarget] = useState<PrTarget | null>(null);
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
      (err) => alive && setError(errorMessage(t, err)),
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
            <span className="grow ellipsis">{target ? base : t("changes.loading")}</span>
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
