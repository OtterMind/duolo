import { useEffect, useRef, useState } from "react";
import { Check, ChevronDown, ChevronLeft, RefreshCw, Search } from "lucide-react";

import { useT } from "../i18n";
import { api, type AgentModels, type ModelInfo, type Surface } from "../lib/api";
import { taskOn } from "../lib/hosts";
import { onLaunchSettings } from "../lib/permissions";
import { composing } from "../lib/platform";
import { pluginName } from "../lib/plugins";
import { Popover } from "./AgentMenu";

/** The model chosen for a new task: as the agent takes it; `typed` when the user wrote it rather than picked it. */
export interface ModelChoice {
  id: string;
  typed: boolean;
  chatOnly?: boolean;
}

/** A model's name as the agent gives it, its id otherwise. */
export function modelName(m: ModelInfo) {
  return m.name || m.id;
}

/**
 * The agent's models with an account (`account` null: the one chosen for the agent), as cached; looked up again in the
 * background when that may be out of date. `listed` false: none are looked up (a remote host's project).
 */
export function useModels(
  agent: string,
  account: string | null,
  listed: boolean,
  onAutoAccount?: (id: string | null) => void,
  task?: number,
) {
  const [models, setModels] = useState<AgentModels | null>(null);
  const [loading, setLoading] = useState(false);
  const asked = useRef(0);
  const load = (refresh: "never" | "stale" | "now") => {
    const request = ++asked.current;
    if (refresh !== "never") setLoading(true);
    return api
      .agentModels(agent, account, refresh, task)
      .then((found) => {
        if (request !== asked.current) return;
        if (account === null) onAutoAccount?.(found.account);
        setModels(found);
        if (refresh === "never" && found.stale) void load("stale");
        else setLoading(false);
      })
      .catch(() => {
        if (request !== asked.current) return;
        if (refresh === "never" && account === null) onAutoAccount?.(null);
        setLoading(false);
      });
  };
  useEffect(() => {
    setModels(null);
    setLoading(false);
    if (listed) void load("never");
    const unsubscribe = listed && task !== undefined && !taskOn(task)
      ? onLaunchSettings(() => void load("never"))
      : undefined;
    return () => {
      unsubscribe?.();
      asked.current++;
    };
  }, [agent, account, listed, task]);
  // Session-only catalogs may arrive after the footer was mounted. Recheck the cache on demand.
  const onOpen = () => {
    if (!loading && (!models || !models.canList)) void load("never");
  };
  return { models, loading, onOpen, refresh: () => void load("now") };
}

/**
 * Which model a new task's writer runs on (docs/design/task-models.md): Default (the agent's own), one of those it
 * lists, or one typed in. The list is the one for `surface`: some agents list theirs in chat mode only.
 */
export function ModelMenu({
  agent,
  account,
  surface,
  listed,
  signedOut,
  onAutoAccount,
  value,
  onPick,
}: {
  agent: string;
  account: string | null;
  surface: Surface;
  listed: boolean;
  signedOut?: boolean;
  onAutoAccount?(id: string | null): void;
  value: ModelChoice | null;
  onPick(model: ModelChoice | null): void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const catalog = useModels(agent, account, listed, onAutoAccount);
  const { models } = catalog;
  const list = models && (surface === "chat" || models.terminal) ? models.models.filter((m) => !m.hidden) : [];
  // A refreshed catalog may be partial. Only a change to an incompatible mode invalidates a pick.
  useEffect(() => {
    if (surface === "terminal" && value && !value.typed && (value.chatOnly || models?.terminal === false && models.models.length > 0)) {
      onPick(null);
    }
  }, [surface, value, models?.terminal]);

  const chosen = value && list.find((m) => m.id === value.id);
  const label = value ? (chosen ? modelName(chosen) : value.id) : t("newTask.defaultModel");
  const pick = (model: ModelChoice | null) => {
    setOpen(false);
    onPick(model);
  };
  return (
    <div className="dropdown-anchor account-picker model-picker">
      <button
        className={`chip ${open ? "is-open" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        title={t("model.tooltip")}
        onClick={() => setOpen(!open)}
      >
        <span className="ellipsis" title={value ? label : undefined}>{label}</span>
        <ChevronDown size={12} strokeWidth={1.75} className="dim" />
      </button>
      {open && (
        <Popover onClose={() => setOpen(false)}>
          <ModelOptions
            catalog={catalog}
            list={list}
            selected={value?.id}
            pick={pick}
            hint={signedOut ? t("chat.signInFirst", { agent: pluginName(agent) }) : t(list.length ? "model.hint" : "model.hintNoList")}
          />
        </Popover>
      )}
    </div>
  );
}

/** Shared catalog, search and manual entry. The caller decides when a selection takes effect. */
export function ModelOptions({
  catalog: { models, loading, refresh },
  list,
  selected,
  pick,
  hint,
  onBack,
}: {
  catalog: ReturnType<typeof useModels>;
  list: ModelInfo[];
  selected?: string;
  pick(model: ModelChoice | null): void;
  hint: string;
  onBack?(): void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const fromList = (id: string): ModelChoice => ({
    id, typed: false, ...(!models?.terminal ? { chatOnly: true } : {}),
  });
  const q = query.trim();
  const shown = list.filter(
    (m) => !q || m.id.toLowerCase().includes(q.toLowerCase()) || (m.name ?? "").toLowerCase().includes(q.toLowerCase()),
  );
  const exact = list.find((m) => m.id === q);
  const byDefault = list.find((m) => m.default);
  const choose = () => {
    if (exact) pick(fromList(exact.id));
    else if (q) pick({ id: q, typed: true });
  };

  return (
    <>
      <div className="menu-title model-title">
        {onBack && (
          <button className="icon-btn" type="button" title={t("model.effort")} aria-label={t("model.effort")} onClick={onBack}>
            <ChevronLeft size={14} />
          </button>
        )}
        <span className="grow">{t("model.title")}</span>
        {loading && <span className="status status-running" title={t("model.loading")} />}
        {models?.canList && (
          <button className="icon-btn" title={t("model.refresh")} aria-label={t("model.refresh")} disabled={loading} onClick={refresh}>
            <RefreshCw size={12} strokeWidth={1.75} />
          </button>
        )}
      </div>
      <div className="menu-search">
        <Search size={14} strokeWidth={1.75} />
        <input
          autoFocus
          value={query}
          placeholder={t(list.length > 0 ? "model.search" : "model.other")}
          aria-label={t(list.length > 0 ? "model.search" : "model.other")}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== "Enter" || composing(e.nativeEvent)) return;
            e.preventDefault();
            choose();
          }}
        />
      </div>
      <div className="menu-list">
        {!q && (
          <button className="menu-item" aria-pressed={!selected} onClick={() => pick(null)}>
            <span className="check">{!selected && <Check size={13} strokeWidth={2} />}</span>
            <span>{t("model.default")}</span>
            {byDefault && <span className="meta ellipsis">{modelName(byDefault)}</span>}
          </button>
        )}
        {q && !exact && (
          <button className="menu-item" onClick={choose}>
            <span className="check" />
            <span className="ellipsis">{t("model.use", { model: q })}</span>
          </button>
        )}
        {/* Some agents list hundreds (Kilo): the search finds the rest. */}
        {shown.slice(0, 200).map((m) => (
          <button key={m.id} className="menu-item" aria-pressed={selected === m.id} title={m.description || m.id} onClick={() => pick(fromList(m.id))}>
            <span className="check">{selected === m.id && <Check size={13} strokeWidth={2} />}</span>
            <span className="ellipsis">{modelName(m)}</span>
            {m.name && m.name.toLowerCase().replaceAll(" ", "-") !== m.id.toLowerCase() && (
              <span className="meta ellipsis mono">{m.id}</span>
            )}
          </button>
        ))}
      </div>
      <div className="menu-hint">{hint}</div>
    </>
  );
}
