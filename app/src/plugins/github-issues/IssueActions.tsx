import { useState } from "react";
import { ChevronDown, CircleDot } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import { Popover, type PanelContext } from "../../ui";

/** The task's issue in its top bar: opened in the browser, or commented on, closed and reopened from here. Only on
 * the user's word: the agent is told to leave the issue alone. */
export function IssueActions({ ctx, repo, issue, onOpen }: {
  /** Null when the issues plugin is off: only the link. */
  ctx: PanelContext | null;
  repo: string;
  issue: { number: number; url: string; title: string };
  onOpen(): void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState<unknown>(null);
  // A task's issue is open when the task starts; after closing it here, the button reopens it.
  const [closed, setClosed] = useState(false);
  const run = async (command: "comment" | "close" | "reopen") => {
    if (!ctx || busy) return;
    setBusy(true);
    setError(null);
    setNotice("");
    try {
      // By its link: the issue may be in another repository than the task's checkout.
      const which = issue.url || String(issue.number);
      await ctx.run(command, command === "comment" ? [repo, which, body] : [repo, which]);
      if (command === "comment") setBody("");
      else setClosed(command === "close");
      setNotice(t(command === "comment" ? "issue.commented" : command === "close" ? "issue.closed" : "issue.reopened"));
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <span className="dropdown-anchor topbar-issue-group">
      <button className="topbar-issue" title={t("issue.openInBrowser", { number: issue.number, title: issue.title })} onClick={onOpen}>
        <CircleDot size={12} strokeWidth={1.75} className="issue-open" />#{issue.number}
      </button>
      {ctx && <button className="topbar-issue" aria-label={t("issue.actions")} title={t("issue.actions")} onClick={() => setOpen(!open)}>
        <ChevronDown size={12} strokeWidth={1.75} />
      </button>}
      {open && ctx && <Popover onClose={() => setOpen(false)}>
        <div className="issue-new">
          <textarea className="text-input" rows={3} value={body} placeholder={t("issue.commentPlaceholder")} aria-label={t("issue.commentPlaceholder")}
            onChange={(e) => setBody(e.target.value)} />
          {error !== null && <div className="issue-error">{errorMessage(t, error)}</div>}
          <div className="dialog-actions">
            <span className="meta grow">{busy ? t("common.pleaseWait") : notice}</span>
            {closed
              ? <button className="btn" disabled={busy} onClick={() => void run("reopen")}>{t("issue.reopen")}</button>
              : <button className="btn" disabled={busy} onClick={() => void run("close")}>{t("issue.close")}</button>}
            <button className="btn primary" disabled={busy || !body.trim()} onClick={() => void run("comment")}>{t("issue.comment")}</button>
          </div>
        </div>
      </Popover>}
    </span>
  );
}
