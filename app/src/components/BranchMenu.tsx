import { useState } from "react";
import { Check, GitBranch, Search } from "lucide-react";
import { useT } from "../i18n";
import { Popover } from "./AgentMenu";

/** 选分支的下拉菜单：上面能搜，列出前 50 个。`branches` 为 null 时还在读。 */
export function BranchMenu({
  title,
  branches,
  selected,
  style,
  onPick,
  onClose,
}: {
  title: string;
  branches: string[] | null;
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
          <button key={b} className="menu-item mono" onClick={() => onPick(b)}>
            <GitBranch size={12} strokeWidth={1.75} className="dim" />
            <span className="ellipsis">{b}</span>
            <span className="grow" />
            {b === active && <Check size={13} strokeWidth={2} />}
          </button>
        ))}
      </div>
    </Popover>
  );
}
