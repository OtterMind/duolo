import { useEffect, useState } from "react";
import { Check, Cloud, GitBranch, Search } from "lucide-react";
import { errorMessage, useT } from "../i18n";
import { api, type BaseBranch, type ReviewBase } from "../lib/api";
import { composing } from "../lib/platform";
import { Popover } from "./AgentMenu";

/**
 * The menu to pick a branch: searched at the top (all of them), the first 50 listed. `branches`: null while still being
 * read. `remote`: the ones only on a remote, marked; `fetching`: the remotes are being fetched, the list may still grow.
 */
export function BranchMenu({
  title,
  branches,
  remote,
  reviews,
  fetching = false,
  selected,
  style,
  onPick,
  onClose,
}: {
  title: string;
  branches: string[] | null;
  remote?: Set<string>;
  reviews?: () => Promise<ReviewBase[]>;
  fetching?: boolean;
  selected: string | null;
  /** Passed to the popover, e.g. to open it towards the left. */
  style?: React.CSSProperties;
  onPick(branch: string): void;
  onClose(): void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const [items, setItems] = useState<ReviewBase[] | null>();
  const [failure, setFailure] = useState("");
  const showing = items !== undefined;
  const toggle = () => {
    setFailure("");
    if (showing) { setItems(undefined); return; }
    setItems(null);
    reviews?.().then(setItems, (e) => { setFailure(errorMessage(t, e)); setItems([]); });
  };
  const q = query.trim().toLowerCase();
  const list = (branches ?? []).filter((b) => !q || b.toLowerCase().includes(q)).slice(0, 50);
  const matching = items?.filter((r) => [r.title, r.branch, String(r.number)].some((s) => s.toLowerCase().includes(q)));
  const active = selected ?? branches?.[0];
  return (
    <Popover style={style} onClose={onClose}>
      <div className="menu-title row"><span className="grow">{showing ? t("hosted.reviews") : title}</span>
        {reviews && <button type="button" className="btn small" disabled={items === null} onClick={toggle}>{showing ? title : t("hosted.reviews")}</button>}
      </div>
      <div className="menu-search">
        <Search size={14} strokeWidth={1.75} />
        <input
          autoFocus
          value={query}
          placeholder={t("newTask.searchBranches")}
          aria-label={t("newTask.searchBranches")}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && !composing(e.nativeEvent) && (showing ? matching?.[0] && onPick(matching[0].branch) : list[0] && onPick(list[0]))}
        />
      </div>
      <div className="menu-list">
        {showing && (items === null ? <div className="menu-empty">…</div> :
          matching?.length ? matching.map((r) => <button key={r.number} type="button" className="menu-item" title={r.branch} onClick={() => onPick(r.branch)}>
            <span className="mono">{r.forge === "gitlab" ? "!" : "#"}{r.number}</span>
            <span className="ellipsis">{r.title}</span>
          </button>) : <div className="menu-empty">{failure || t("changes.noPr")}</div>)}
        {!showing && branches === null && <div className="menu-empty">…</div>}
        {!showing && list.map((b) => (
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

/** The branch new tasks start from in `repo`: its local and remote branches, fetched while open. */
export function RepoBranchMenu({
  repo,
  project,
  selected,
  onPick,
  onClose,
}: {
  repo: string;
  /** The repository's project: a remote host's repository is read and fetched there. */
  project: string;
  selected: string | null;
  onPick(branch: string): void;
  onClose(): void;
}) {
  const t = useT();
  const [branches, setBranches] = useState<BaseBranch[] | null>(null);
  const [fetching, setFetching] = useState(true);
  // What is known at once; then again once the remotes are fetched, so a branch just pushed by someone else shows up.
  useEffect(() => {
    let live = true;
    setFetching(true);
    api.branches(repo, project).then((list) => live && setBranches((had) => had ?? list), () => live && setBranches((had) => had ?? []));
    api
      .fetchBranches(repo, project)
      .then((list) => live && setBranches(list), () => {})
      .finally(() => live && setFetching(false));
    return () => {
      live = false;
    };
  }, [repo, project]);
  return (
    <BranchMenu
      title={t("newTask.baseBranch")}
      reviews={() => api.reviewBases(repo, project)}
      branches={branches?.map((b) => b.name) ?? null}
      remote={new Set(branches?.filter((b) => b.remote).map((b) => b.name))}
      fetching={fetching}
      selected={selected}
      onPick={onPick}
      onClose={onClose}
    />
  );
}

/** The branch a repository starts from: the one chosen, else the one checked out in it. */
export function BranchName({ repo, project, base }: { repo: string; project: string; base: string | null }) {
  const [current, setCurrent] = useState<string | null>(null);
  useEffect(() => {
    setCurrent(null);
    if (base !== null) return;
    let live = true;
    api.branches(repo, project).then((list) => live && setCurrent(list[0]?.name ?? null), () => {});
    return () => {
      live = false;
    };
  }, [repo, project, base]);
  return <span className="ellipsis">{base ?? current ?? "…"}</span>;
}
