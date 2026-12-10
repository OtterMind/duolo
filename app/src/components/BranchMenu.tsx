import { useState } from "react";
import { Check, Cloud, GitBranch, Search } from "lucide-react";
import { useT } from "../i18n";
import { Popover } from "./AgentMenu";

/**
 * The menu to pick a branch: searched at the top (all of them), the first 50 listed. `branches`: null while still being
 * read. `remote`: the ones only on a remote, marked; `fetching`: the remotes are being fetched, the list may still grow.
 */
export function BranchMenu({
  title,
  branches,
  remote,
  fetching = false,
  selected,
  style,
  onPick,
  onClose,
}: {
  title: string;
  branches: string[] | null;
  remote?: Set<string>;
  fetching?: boolean;
  selected: string | null;
  /** Passed to the popover, e.g. to open it towards the left. */
  style?: React.CSSProperties;
  onPick(branch: string): void;
  onClose(): void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const list = (branches ?? []).filter((b) => !q || b.toLowerCase().includes(q)).slice(0, 50);
  const active = selected ?? branches?.[0];
  return (
    <Popover style={style} onClose={onClose}>
      <div className="menu-title">{title}</div>
      <div className="menu-search">
        <Search size={14} strokeWidth={1.75} />
        <input
          autoFocus
          value={query}
          placeholder={t("newTask.searchBranches")}
          aria-label={t("newTask.searchBranches")}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && list[0] && onPick(list[0])}
        />
      </div>
      <div className="menu-list">
        {branches === null && <div className="menu-empty">…</div>}
        {list.map((b) => (
          <button
            key={b}
            className="menu-item mono"
            title={remote?.has(b) ? t("newTask.remoteBranch") : undefined}
            onClick={() => onPick(b)}
          >
            {remote?.has(b) ? (
              <Cloud size={12} strokeWidth={1.75} className="dim" />
            ) : (
              <GitBranch size={12} strokeWidth={1.75} className="dim" />
            )}
            <span className="ellipsis">{b}</span>
            <span className="grow" />
            {b === active && <Check size={13} strokeWidth={2} />}
          </button>
        ))}
      </div>
      {fetching && <div className="menu-hint">{t("newTask.fetchingBranches")}</div>}
    </Popover>
  );
}
