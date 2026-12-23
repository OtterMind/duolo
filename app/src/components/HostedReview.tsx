import { useEffect, useRef, useState } from "react";
import { Check, ExternalLink, RefreshCw, X } from "lucide-react";
import { errorCode, errorMessage, useT } from "../i18n";
import { api, type HostedAction, type HostedResult, type LineComment, type RepoPr } from "../lib/api";
import { DiffView, FileRow } from "./DiffView";
import { Dialog } from "./PublishDialogs";

type Pr = NonNullable<RepoPr["pr"]>;
const stateLabel = { success: "hosted.success", failure: "sidebar.reviewFailed", pending: "hosted.pending", neutral: "hosted.neutral" } as const;

export function reviewNumber(pr: Pr) {
  return (pr.forge === "gitlab" ? "!" : "#") + pr.number;
}

export function HostedReview({ task, repo, pr, newer, onNewer, comments, posted, onDone, refresh }: {
  task: number; repo: string; pr: Pr;
  /** The head or base changed since the dialog opened: what it acts on stays the revision shown until the user
   * takes the new one (`onNewer`). */
  newer?: Pr; onNewer?(): void;
  comments: LineComment[]; posted(c: LineComment): void;
  onDone(): void; refresh(): void;
}) {
  const t = useT();
  const [data, setData] = useState<HostedResult>();
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");
  // The host turned down the revision shown because the branch moved on: the notice about the newer push says so.
  const [stale, setStale] = useState(false);
  const fail = (e: unknown) => { setError(errorMessage(t, e)); setStale(errorCode(e) === "refreshPr"); };
  const [notice, setNotice] = useState("");
  const [log, setLog] = useState("");
  const [selected, select] = useState<string[]>([]);
  const [reply, setReply] = useState<Record<string, string>>({});
  const [title, setTitle] = useState(pr.title);
  const [body, setBody] = useState("");
  const [editedBody, setEditedBody] = useState(false);
  const [reviewers, setReviewers] = useState<string[]>([]);
  const [person, setPerson] = useState("");
  const [people, setPeople] = useState<HostedResult["people"] | null>(null);
  const [files, setFiles] = useState<HostedResult["files"]>(null);
  const [shown, setShown] = useState("");
  const [how, setHow] = useState<"merge" | "squash" | "rebase">("merge");
  const [auto, setAuto] = useState(false);
  const [confirm, setConfirm] = useState<"merge" | "close" | null>(null);
  const open = pr.state === "open";
  const call = (action: HostedAction) => api.hostedReview(task, repo, pr, action);
  const load = (result: HostedResult) => {
    setData(result);
    if (!editedBody) setBody(result.body ?? "");
    // Keep what is still there: a reload (checks finishing) doesn't undo a selection being made.
    select((ids) => ids.filter((id) => result.threads.some((thread) => thread.id === id)));
  };
  // Calls in flight, the reload below and the user's actions together: busy until the last one ends, so a reload
  // finishing first doesn't let a second merge go out while the first is on its way.
  const working = useRef(0);
  const start = () => {
    working.current += 1;
    setBusy(true);
  };
  const end = () => {
    working.current -= 1;
    if (working.current === 0) setBusy(false);
  };
  useEffect(() => {
    let live = true;
    start();
    setConfirm(null);
    setFiles(null);
    call({ kind: "details" }).then((result) => live && load(result), (e) => live && fail(e)).finally(end);
    return () => { live = false; };
  }, [task, repo, pr.url, pr.head, pr.checks, pr.state]);

  const run = async (action: HostedAction, success?: () => void) => {
    if (working.current > 0) return;
    start();
    setError("");
    setNotice("");
    setConfirm(null);
    try {
      const result = await call(action);
      success?.();
      if (action.kind === "log") setLog(result.log || t("hosted.noLog"));
      else if (action.kind === "files") setFiles(result.files);
      else if (action.kind === "people") setPeople(result.people);
      else if (action.kind === "viewed") setFiles((f) => f && { ...f, files: f.files.map((x) =>
        x.file.path === action.path ? { ...x, viewed: action.viewed } : x) });
      else if (action.kind === "fix") setNotice(t("review.sentBack"));
      else if (action.kind === "merge" && result.retargeted.length > 0) {
        // Keep the dialog open to say what moved.
        setNotice(t("hosted.retargeted", { list: result.retargeted.map((n) => (gitlab ? "!" : "#") + n).join(", "), base: pr.base ?? "" }));
        refresh();
      }
      else if (action.kind === "details") { load(result); refresh(); }
      else if (["comment", "reply", "resolve", "line", "retry", "retryJob", "removeReviewer", "cancelAuto", "watch"].includes(action.kind)) {
        setNotice(t("common.done"));
        load(await call({ kind: "details" }));
        refresh();
      } else {
        refresh();
        onDone();
      }
    } catch (e) {
      fail(e);
    } finally {
      end();
    }
  };

  const compose = (thread = "") => {
    const value = reply[thread] ?? "";
    return <div className="hosted-row">
      <textarea className="text-input grow" rows={2} placeholder={t(thread ? "community.reply" : "changes.addComment")}
        value={value} onChange={(e) => setReply({ ...reply, [thread]: e.target.value })} />
      <button className="btn small" disabled={!value.trim()} onClick={() => void run(
        thread ? { kind: "reply", thread, body: value } : { kind: "comment", body: value },
        () => setReply({ ...reply, [thread]: "" }),
      )}>{t(thread ? "community.reply" : "changes.addComment")}</button>
    </div>;
  };
  const addPerson = () => {
    const name = person.trim().replace(/^@/, "");
    if (name && !reviewers.includes(name)) setReviewers([...reviewers, name]);
    setPerson("");
  };
  const fix = (ci: boolean, threads: string[], conflicts = false) => void run({ kind: "fix", ci, threads, conflicts });
  const failed = data?.checks.filter((c) => c.state === "failure") ?? [];
  const gitlab = pr.forge === "gitlab";
  return <Dialog title={reviewNumber(pr) + " " + pr.title} onDone={onDone}>
    <div className="hosted-row">
      <span className="mono grow ellipsis">{pr.head?.slice(0, 8)} → {pr.base}</span>
      <button className="icon-btn" title={t("changes.openPr")} onClick={() => void api.openUrl(pr.url)}><ExternalLink size={15} /></button>
      {/* Also looks again at the branch: a push shows up as `newer`. */}
      <button className="icon-btn" disabled={busy} title={t("changes.refresh")} onClick={() => { refresh(); void run({ kind: "details" }); }}><RefreshCw size={15} /></button>
    </div>
    {newer && <div className="hosted-row changes-error">
      <span className="grow">{t("hosted.newHead", { head: newer.head?.slice(0, 8) ?? "", base: newer.base ?? "" })}</span>
      <button className="btn" onClick={onNewer}>{t("hosted.loadNewHead")}</button>
    </div>}
    <fieldset className="hosted-body selectable" disabled={busy}>
      {data?.errors.map((msg, i) => <p key={i} className="changes-error">{msg}</p>)}
      {data && <>
        {(data.below.length > 0 || data.above.length > 0) && <section>
          <strong>{t("hosted.stack")}</strong>
          {[...data.below, null, ...data.above].map((e) => e ? <div className="hosted-row" key={e.number}>
            <span className="grow ellipsis" title={e.branch + " → " + e.base}>{(gitlab ? "!" : "#") + e.number} {e.title}</span>
            <button className="icon-btn" title={t("changes.openPr")} onClick={() => void api.openUrl(e.url)}><ExternalLink size={14} /></button>
          </div> : <div className="hosted-row" key="self"><b className="grow ellipsis">{reviewNumber(pr)} {pr.title}</b></div>)}
        </section>}
        <details>
          <summary>{t("menu.edit")}</summary>
          <label className="changes-field">{t("changes.prFieldTitle")}<input className="text-input" value={title} onChange={(e) => setTitle(e.target.value)} /></label>
          {data.body !== null && <label className="changes-field">{t("changes.prFieldBody")}<textarea className="text-input" rows={5} value={body} onChange={(e) => { setEditedBody(true); setBody(e.target.value); }} /></label>}
          <div className="hosted-row">{data.reviewers.map((name) =>
            <button key={name} className="btn small" title={t("context.remove", { name })} onClick={() => void run({kind: "removeReviewer", name})}>@{name}<X size={12} /></button>
          )}</div>
          {reviewers.length > 0 && <div className="hosted-row">{reviewers.map((name) =>
            <button key={name} className="btn small" title={t("context.remove", { name })} onClick={() => setReviewers(reviewers.filter((r) => r !== name))}>+@{name}<X size={12} /></button>
          )}</div>}
          {/* GitLab's free edition takes one reviewer; asking for a second replaces the first. */}
          {!(gitlab && reviewers.length > 0) && <div className="hosted-row">
            <input className="text-input grow" aria-label={t("hosted.reviewers")} placeholder={t("hosted.reviewers")} list={"people-" + pr.number}
              value={person} onFocus={() => { if (!people) void run({ kind: "people" }); }} onChange={(e) => setPerson(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter") addPerson(); }} />
            <datalist id={"people-" + pr.number}>{people?.filter((p) => !data.reviewers.includes(p.login)).map((p) =>
              <option key={p.login} value={p.login}>{p.name}</option>)}</datalist>
            <button className="btn small" disabled={!person.trim()} onClick={addPerson}>{t("hosted.addReviewer")}</button>
          </div>}
          <button className="btn small" disabled={!title.trim()}
            onClick={() => void run({ kind: "edit", title: title !== pr.title ? title : undefined, body: editedBody && data.body !== null && body !== data.body ? body : undefined,
              reviewers }, () => setReviewers([]))}>{t("community.save")}</button>
        </details>
        <details onToggle={(e) => { if (e.currentTarget.open && !files) void run({ kind: "files" }); }}>
          <summary>{t("hosted.files")}{files && " · " + files.files.length + (files.more ? "+" : "")}</summary>
          {files && <ul className="changes-files">{files.files.map((f) => <FileRow key={f.file.path} file={f.file} on={shown === f.file.path} comments={0}
            onPick={() => setShown(shown === f.file.path ? "" : f.file.path)}
            after={f.viewed !== null && <label className="check-row" title={t("hosted.viewedHint")}>
              <input type="checkbox" checked={f.viewed} onChange={(e) => void run({ kind: "viewed", path: f.file.path, viewed: e.target.checked })} />{t("hosted.viewed")}</label>} />)}
          </ul>}
          {files?.files.filter((f) => f.file.path === shown).map((f) => <DiffView key={f.file.path} file={f.file} diff={f.diff} comments={[]} onRemove={() => {}}
            placeholder={t("hosted.linePlaceholder")}
            onAdd={(c) => c.old ? setError(t("hosted.newSideOnly")) : void run({ kind: "line", path: c.path, line: c.end, body: c.body })} />)}
          {files?.more && <p className="dim">{t("hosted.moreFiles")}</p>}
        </details>
        <section>
          <strong>{t("hosted.ci", { status: t(stateLabel[pr.checks]) })}</strong>
          {data.checks.map((c, i) => <div className="hosted-row" key={i}>
            <span className="grow ellipsis" title={c.name}>{[c.group, c.name].filter(Boolean).join(" / ")}</span>
            <span className={c.state === "failure" ? "checks-fail" : c.state === "success" ? "checks-pass" : "dim"}>{t(stateLabel[c.state])}</span>
            {open && c.job && c.state === "failure" && <button className="btn small" onClick={() => void run({kind: "retryJob", job: c.job})}>{t("community.retry")}</button>}
            {c.job && <button className="btn small" onClick={() => void run({ kind: "log", job: c.job })}>{t("hosted.log")}</button>}
            {/^https?:\/\//i.test(c.url) && <button className="icon-btn" title={t("changes.openPr")} onClick={() => void api.openUrl(c.url)}><ExternalLink size={14} /></button>}
          </div>)}
          {log && <div><button className="btn small" onClick={() => setLog("")}>{t("common.collapse")}</button>
            <pre className="hosted-log">{log}</pre></div>}
          {open && failed.length > 0 && <div className="hosted-row">
            <button className="btn small" onClick={() => fix(true, [])}>{t("hosted.fixCi")}</button>
            {failed.some((c) => c.run) && <button className="btn small" onClick={() => void run({ kind: "retry" })}>{t("hosted.retry")}</button>}
          </div>}
          {open && <label className="check-row" title={t("hosted.watchHint")}><input type="checkbox" checked={data.watching !== null}
            onChange={(e) => void run({ kind: "watch", on: e.target.checked, fixCi: data.watching ?? false })} />{t("hosted.watchBackground")}</label>}
          {open && data.watching !== null && <label className="check-row"><input type="checkbox" checked={data.watching}
            onChange={(e) => void run({ kind: "watch", on: true, fixCi: e.target.checked })} />{t("hosted.watch")}</label>}
        </section>
        <section>
          <strong>{t("hosted.discussions")} · {data.threads.length}</strong>
          {data.threads.map((thread) => <details key={thread.id} open={!thread.resolved && !thread.outdated}>
            <summary>{thread.path ? thread.path + ":" + thread.line : "@" + thread.notes[0]?.author}
              {thread.resolved && <Check size={14} />} {thread.outdated && t("hosted.outdated")}</summary>
            {thread.notes.map((n, i) => <p key={i}><b>@{n.author}</b> {n.body}</p>)}
            <div className="hosted-row">
              {open && !thread.resolved && <label className="check-row grow"><input type="checkbox" checked={selected.includes(thread.id)}
                onChange={(e) => select(e.target.checked ? [...selected, thread.id] : selected.filter((id) => id !== thread.id))} />{t("review.pickTitle")}</label>}
              {thread.resolvable && !thread.resolved && <button className="btn small" onClick={() => void run({ kind: "resolve", thread: thread.id })}>{t("hosted.resolve")}</button>}
            </div>
            {compose(thread.id)}
          </details>)}
          {selected.length > 0 && <button className="btn small" onClick={() => fix(false, selected)}>{t("hosted.fixReview", { count: selected.length })}</button>}
          {compose()}
          {comments.map((c, i) => {
            if (c.old || (repo && !c.path.startsWith(repo + "/"))) return null;
            const path = repo ? c.path.slice(repo.length + 1) : c.path;
            return <div className="hosted-row" key={i}>
              <span className="grow">{path}:{c.end} · {c.body}</span>
              <button className="btn small" onClick={() => void run({ kind: "line", path, line: c.end, body: c.body }, () => posted(c))}>{t("hosted.post")}</button>
            </div>;
          })}
        </section>
        {open && <section>
          {data.autoMerge ? <div className="hosted-row"><strong>{t("hosted.auto")}</strong>
            <button className="btn small" onClick={() => void run({ kind: "cancelAuto" })}>{t("common.cancel")}</button>
          </div> : pr.mergeable === "conflicts" ? <button className="btn" onClick={() => fix(false, [], true)}>{t("hosted.conflicts")}</button> :
            !pr.draft && <>
              <div className="hosted-row">
                <select className="text-input" aria-label={t("plan.merge")} value={how} onChange={(e) => setHow(e.target.value as typeof how)}>
                  <option value="merge">{t("plan.merge")}</option><option value="squash">{t("hosted.squash")}</option>
                  {!gitlab && <option value="rebase">{t("hosted.rebase")}</option>}
                </select>
                <label className="check-row"><input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} />{t("hosted.auto")}</label>
              </div>
              {data.below.length > 0 && <p className="dim">{t("hosted.stackedMerge", { base: pr.base ?? "", number: (gitlab ? "!" : "#") + data.below[data.below.length - 1].number })}</p>}
              <button className="btn primary" onClick={() => setConfirm("merge")}>{t("plan.merge")} → {pr.base}</button>
            </>}
          <div className="hosted-row">
            <button className="btn small" onClick={() => void run({ kind: "draft", draft: !pr.draft })}>{t(pr.draft ? "hosted.ready" : "hosted.draft")}</button>
            <button className="btn small" onClick={() => setConfirm("close")}>{t("hosted.close")}</button>
          </div>
        </section>}
        {pr.state === "closed" && <button className="btn" onClick={() => void run({ kind: "open", open: true })}>{t("shell.reopen")}</button>}
      </>}
    </fieldset>
    {error && !(stale && newer) && <p className="changes-error selectable" role="alert">{error}</p>}
    <div className="dialog-actions">
      <span className="meta grow">{busy ? t("common.pleaseWait") : notice}</span>
      {confirm ? <>
        <button className="btn" onClick={() => setConfirm(null)}>{t("common.cancel")}</button>
        <button className="btn primary" disabled={busy} onClick={() => void run(confirm === "merge" ? { kind: "merge", how, auto } : { kind: "open", open: false })}>
          {t(confirm === "merge" ? "plan.merge" : "hosted.close")} {reviewNumber(pr)} · {pr.head?.slice(0, 8)}
        </button>
      </> : <button className="btn" onClick={onDone}>{t("common.done")}</button>}
    </div>
  </Dialog>;
}
