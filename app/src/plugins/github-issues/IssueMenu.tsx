import { useState, useEffect } from "react";
import { ArrowRight, CircleDot, Search } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import type { IssueSummary } from "../../lib/api";
import { panelContext } from "../../lib/pluginContext";
import { Popover } from "../../ui";

const ICON = { size: 14, strokeWidth: 1.75 } as const;
const ISSUES_MINE_KEY = "duolo.issuesMine";
const ISSUE_SEARCH_DELAY_MS = 400;

/** The backend performs the full validation before fetching an issue. */
export function looksLikeIssue(text: string): boolean {
  const s = text.trim();
  return /^#?\d+$/.test(s) || /^[\w.-]+\/[\w.-]+#\d+$/.test(s) || /^(https?:\/\/)?[^\s]+\/issues\/\d+\S*$/.test(s);
}

export function IssueMenu({ repo, onPick, onClose }: { repo: string; onPick(ref: string): void; onClose(): void }) {
  const t = useT();
  const [query, setQuery] = useState("");
  const [mine, setMineState] = useState(readMine);
  const [issues, setIssues] = useState<IssueSummary[] | null>(null);
  const [error, setError] = useState<unknown>(null);
  const direct = looksLikeIssue(query);
  const search = direct ? "" : query.trim();
  useEffect(() => {
    let live = true;
    setError(null);
    const timer = window.setTimeout(
      () => {
        setIssues(null);
        // The plugin's task source lists them (it runs gh, which goes to the network).
        panelContext("duolo.github-issues").run<IssueSummary[]>("list", [repo, search, String(mine)]).then(
          (list) => live && setIssues(list),
          (err) => {
            if (!live) return;
            setError(err);
            setIssues([]);
          },
        );
      },
      search ? ISSUE_SEARCH_DELAY_MS : 0,
    );
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [repo, search, mine]);
  const setMine = (value: boolean) => {
    setMineState(value);
    try {
      localStorage.setItem(ISSUES_MINE_KEY, value ? "1" : "0");
    } catch {

    }
  };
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
            if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
            e.preventDefault();
            if (direct) onPick(query.trim());
            else if (issues?.[0]) onPick(String(issues[0].number));
          }}
        />
        <div className="segmented" role="group">
          <button className={`text-seg ${mine ? "is-on" : ""}`} onClick={() => setMine(true)}>
            {t("issue.mine")}
          </button>
          <button className={`text-seg ${mine ? "" : "is-on"}`} onClick={() => setMine(false)}>
            {t("issue.all")}
          </button>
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
        {issues === null && error === null && <div className="menu-empty">…</div>}
        {issues?.length === 0 && error === null && !direct && (
          <div className="menu-empty">{t(mine && !search ? "issue.noneMine" : "issue.none")}</div>
        )}
        {issues?.map((i) => (
          <button key={i.number} className="menu-item" title={i.url} onClick={() => onPick(String(i.number))}>
            <CircleDot {...ICON} className="issue-open" />
            <span className="dim mono">#{i.number}</span>
            <span className="ellipsis grow">{i.title}</span>
            {i.labels.length > 0 && <span className="meta dim ellipsis">{i.labels.join(", ")}</span>}
          </button>
        ))}
      </div>
    </Popover>
  );
}

function readMine(): boolean {
  try {
    return localStorage.getItem(ISSUES_MINE_KEY) !== "0";
  } catch {
    return true;
  }
}
