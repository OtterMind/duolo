import { useState, useEffect } from "react";
import { ArrowRight, Check, CircleDot, GitPullRequest, Plus, Search } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import type { IssueSummary } from "../../lib/api";
import { composing } from "../../lib/platform";
import { Popover, type PanelContext } from "../../ui";

const ICON = { size: 14, strokeWidth: 1.75 } as const;
const ISSUES_MINE_KEY = "duolo.issuesMine";
const ISSUE_SEARCH_DELAY_MS = 400;

type Mode = "mine" | "all" | "todo";

/** Something waiting for the user (the plugin's `attention` command). */
export interface Attention {
  kind: "issue" | "review";
  number: number;
  title: string;
  url: string;
  reason: string;
  /** A GitLab to-do's id; empty on GitHub. */
  todo: string;
}

/** The backend performs the full validation before fetching an issue. */
export function looksLikeIssueLink(text: string): boolean {
  return /^(https?:\/\/)?\S+\/(?:issues|-\/work_items)\/\d+\S*$/.test(text.trim());
}

function looksLikeIssue(text: string): boolean {
  const s = text.trim();
  return /^#?\d+$/.test(s) || /^[\w.-]+\/[\w.-]+#\d+$/.test(s) || looksLikeIssueLink(s);
}

/** Picks an issue to start a task from, one waiting for the user, or opens a new one. `onReview` gets a pull or
 * merge request's number: a task that reviews it. */
export function IssueMenu({ ctx, repo, onPick, onReview, onClose }: {
  ctx: PanelContext;
  repo: string;
  onPick(ref: string): void;
  onReview(number: number): void;
  onClose(): void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const [mode, setModeState] = useState<Mode>(readMode);
  const [issues, setIssues] = useState<IssueSummary[] | null>(null);
  const [waiting, setWaiting] = useState<Attention[] | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [creating, setCreating] = useState(false);
  const direct = looksLikeIssue(query);
  const search = direct ? "" : query.trim();
  useEffect(() => {
    let live = true;
    setError(null);
    const fail = (err: unknown) => {
      if (!live) return;
      setError(err);
      setIssues([]);
      setWaiting([]);
    };
    if (mode === "todo") {
      setWaiting(null);
      ctx.run<Attention[]>("attention", [repo]).then((list) => live && setWaiting(list), fail);
      return () => { live = false; };
    }
    const timer = window.setTimeout(
      () => {
        setIssues(null);
        // The plugin's task source lists them (gh and glab both make network requests).
        ctx.run<IssueSummary[]>("list", [repo, search, String(mode === "mine")]).then((list) => live && setIssues(list), fail);
      },
      search ? ISSUE_SEARCH_DELAY_MS : 0,
    );
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [ctx, repo, search, mode]);
  const setMode = (value: Mode) => {
    setModeState(value);
    try {
      localStorage.setItem(ISSUES_MINE_KEY, value === "mine" ? "1" : value === "all" ? "0" : value);
    } catch {
      // Storage may be unavailable: the choice lasts while the menu is open.
    }
  };
  const done = (todo: string) => {
    ctx.run("done", [repo, todo]).then(
      () => setWaiting((w) => w?.filter((a) => a.todo !== todo) ?? null),
      setError,
    );
  };
  if (creating) return <Popover onClose={onClose}><NewIssue ctx={ctx} repo={repo} onCreated={(n) => onPick(String(n))} onCancel={() => setCreating(false)} /></Popover>;
  return (
    <Popover onClose={onClose}>
      <div className="menu-search">
        <Search {...ICON} />
        <input
          autoFocus
          value={query}
          placeholder={t("issue.search")}
          aria-label={t("issue.search")}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== "Enter" || composing(e.nativeEvent)) return;
            e.preventDefault();
            if (direct) onPick(query.trim());
            else if (mode !== "todo" && issues?.[0]) onPick(String(issues[0].number));
          }}
        />
        <div className="segmented" role="group">
          {(["mine", "all", "todo"] as const).map((m) => (
            <button key={m} className={`text-seg ${mode === m ? "is-on" : ""}`} onClick={() => setMode(m)}>
              {t(m === "mine" ? "issue.mine" : m === "all" ? "issue.all" : "issue.todo")}
            </button>
          ))}
        </div>
      </div>
      <div className="menu-list">
        {direct && (
          <button className="menu-item" onClick={() => onPick(query.trim())}>
            <ArrowRight {...ICON} className="dim" />
            <span className="ellipsis">{t("issue.open", { issue: query.trim() })}</span>
          </button>
        )}
        {error !== null && <div className="menu-empty issue-error">{errorMessage(t, error)}</div>}
        {mode !== "todo" && <>
          {issues === null && error === null && <div className="menu-empty">…</div>}
          {issues?.length === 0 && error === null && !direct && (
            <div className="menu-empty">{t(mode === "mine" && !search ? "issue.noneMine" : "issue.none")}</div>
          )}
          {issues?.map((i) => (
            <button key={i.number} className="menu-item" title={i.url} onClick={() => onPick(String(i.number))}>
              <CircleDot {...ICON} className="issue-open" />
              <span className="dim mono">#{i.number}</span>
              <span className="ellipsis grow">{i.title}</span>
              {i.labels.length > 0 && <span className="meta dim ellipsis">{i.labels.join(", ")}</span>}
            </button>
          ))}
        </>}
        {mode === "todo" && <>
          {waiting === null && error === null && <div className="menu-empty">…</div>}
          {waiting?.length === 0 && error === null && <div className="menu-empty">{t("issue.noneTodo")}</div>}
          {waiting?.filter((a) => !search || a.title.toLowerCase().includes(search.toLowerCase())).map((a) => (
            <div key={a.kind + a.number} className="menu-item-row">
              <button className="menu-item grow" title={a.url}
                onClick={() => (a.kind === "review" ? onReview(a.number) : onPick(a.url || String(a.number)))}>
                {a.kind === "review" ? <GitPullRequest {...ICON} className="issue-open" /> : <CircleDot {...ICON} className="issue-open" />}
                <span className="dim mono">{(a.url.includes("/-/") && a.kind === "review" ? "!" : "#") + a.number}</span>
                <span className="ellipsis grow">{a.title}</span>
                <span className="meta dim">{reason(t, a.reason)}</span>
              </button>
              {a.todo && <button className="icon-btn" title={t("issue.markDone")} onClick={() => done(a.todo)}><Check {...ICON} /></button>}
            </div>
          ))}
        </>}
        <button className="menu-item" onClick={() => setCreating(true)}>
          <Plus {...ICON} className="dim" />
          <span className="ellipsis">{t("issue.new")}</span>
        </button>
      </div>
    </Popover>
  );
}

function reason(t: ReturnType<typeof useT>, code: string): string {
  switch (code) {
    case "review_requested": return t("issue.reason.review");
    case "mentioned": case "directly_addressed": return t("issue.reason.mentioned");
    case "assigned": return t("issue.reason.assigned");
    case "build_failed": return t("issue.reason.failed");
    default: return "";
  }
}

/** A new issue: title, description and labels the repository has. */
function NewIssue({ ctx, repo, onCreated, onCancel }: {
  ctx: PanelContext; repo: string; onCreated(number: number): void; onCancel(): void;
}) {
  const t = useT();
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [labels, setLabels] = useState<string[] | null>(null);
  const [picked, setPicked] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  useEffect(() => {
    let live = true;
    // Labels are a nicety: without them the issue can still be opened.
    ctx.run<string[]>("labels", [repo]).then((l) => live && setLabels(l), () => live && setLabels([]));
    return () => { live = false; };
  }, [ctx, repo]);
  const create = async () => {
    if (!title.trim() || busy) return;
    setBusy(true);
    setError(null);
    try {
      const made = await ctx.run<{ number: number; url: string }>("create", [repo, title, body, picked.join(",")]);
      onCreated(made.number);
    } catch (err) {
      setError(err);
      setBusy(false);
    }
  };
  return (
    <div className="issue-new">
      <input autoFocus className="text-input" value={title} placeholder={t("issue.newTitle")} aria-label={t("issue.newTitle")}
        onChange={(e) => setTitle(e.target.value)} />
      <textarea className="text-input" rows={4} value={body} placeholder={t("issue.newBody")} aria-label={t("issue.newBody")}
        onChange={(e) => setBody(e.target.value)} />
      {labels && labels.length > 0 && <div className="issue-labels">
        {labels.map((l) => <button key={l} className={`chip ${picked.includes(l) ? "is-on" : ""}`}
          onClick={() => setPicked(picked.includes(l) ? picked.filter((p) => p !== l) : [...picked, l])}>{l}</button>)}
      </div>}
      {error !== null && <div className="issue-error">{errorMessage(t, error)}</div>}
      <div className="dialog-actions">
        <button className="btn" onClick={onCancel}>{t("common.cancel")}</button>
        <button className="btn primary" disabled={!title.trim() || busy} onClick={() => void create()}>{t("issue.create")}</button>
      </div>
    </div>
  );
}

function readMode(): Mode {
  try {
    const saved = localStorage.getItem(ISSUES_MINE_KEY);
    return saved === "0" ? "all" : saved === "todo" ? "todo" : "mine";
  } catch {
    return "mine";
  }
}
