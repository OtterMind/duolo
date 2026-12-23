import { useEffect, useRef, useState } from "react";
import { Check, ChevronDown, ChevronLeft, Cpu, RefreshCw, Search, Zap } from "lucide-react";

import { useT } from "../i18n";
import { api, type AgentModels, type ModelInfo, type Surface } from "../lib/api";
import { taskOn } from "../lib/hosts";
import { onLaunchSettings } from "../lib/permissions";
import { composing } from "../lib/platform";
import { pluginName } from "../lib/plugins";
import { Popover } from "./AgentMenu";
import { EffortPanel, effortName, usePersistentToggle } from "./EffortPanel";

/** The model chosen for a new task: as the agent takes it; `typed` when the user wrote it rather than picked it. */
export interface ModelChoice {
  id: string;
  typed: boolean;
  chatOnly?: boolean;
  effort?: string | null;
  fast?: boolean | null;
}

/** A model's name as the agent gives it, its id otherwise. */
export function modelName(m: ModelInfo) {
  return m.name || m.id;
}

/**
 * Read the account's catalog where the task runs. A draft uses the project's host before it has a task id.
 */
export function useModels(
  agent: string,
  account: string | null,
  listed: boolean,
  onAutoAccount?: (id: string | null) => void,
  task?: number,
  host?: string,
) {
  const [models, setModels] = useState<AgentModels | null>(null);
  const [loading, setLoading] = useState(false);
  const asked = useRef(0);
  const load = (refresh: "never" | "stale" | "now") => {
    const request = ++asked.current;
    if (refresh !== "never") setLoading(true);
    return api
      .agentModels(agent, account, refresh, host ?? task)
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
    const unsubscribe = listed && !host && (task === undefined || !taskOn(task))
      ? onLaunchSettings(() => void load("never"))
      : undefined;
    return () => {
      unsubscribe?.();
      asked.current++;
    };
  }, [agent, account, listed, task, host]);
  // Session-only catalogs may arrive after the footer was mounted. Recheck the cache on demand.
  const onOpen = () => {
    const awaitingLevels = models?.chatEffort && !models.models.some((m) => m.efforts?.length);
    if (!loading && (!models?.canList || awaitingLevels)) void load("never");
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
  host,
  signedOut,
  onAutoAccount,
  value,
  onPick,
}: {
  agent: string;
  account: string | null;
  surface: Surface;
  listed: boolean;
  host?: string;
  signedOut?: boolean;
  onAutoAccount?(id: string | null): void;
  value: ModelChoice | null;
  onPick(model: ModelChoice | null): void;
}) {
  const t = useT();
  const [page, setPage] = useState<"model" | "effort" | null>(null);
  const [keyboard, setKeyboard] = useState(false);
  const toggle = usePersistentToggle();
  const open = page !== null;
  const catalog = useModels(agent, account, listed, onAutoAccount, undefined, host);
  const { models } = catalog;
  const list = models && (surface === "chat" || models.terminal) ? models.models.filter((m) => !m.hidden) : [];

  const terminal = surface === "terminal";
  const locked = terminal && models?.modelOverridden;
  const allowEffort = terminal ? models?.terminalEffort && !models.effortOverridden : models?.chatEffort;
  const allowSpeed = !terminal || (models?.terminalSpeed && !models.speedOverridden);
  const info = (choice: ModelChoice | null) => list.find((m) => choice?.id ? choice.id === m.id : m.default);
  const choices = (choice: ModelChoice | null) => !locked && allowEffort ? info(choice)?.efforts ?? [] : [];
  const speed = (choice: ModelChoice | null) => !locked && allowSpeed && !!info(choice)?.fastTier;
  const chosen = info(value);
  const options = choices(value);
  const hasPanel = options.length > 0 || speed(value);
  const name = chosen ? modelName(chosen) : value?.id || t("model.default");
  const label = value?.id ? name : t("model.default");
  const fast = speed(value) ? value?.fast ?? chosen?.defaultFast ?? false : null;
  const effort = value?.effort && options.includes(value.effort) ? value.effort : null;
  const level = effort ?? chosen?.defaultEffort ?? null;
  const tune = (next: string | null, enabled: boolean | null) => {
    const base = value ?? { id: "", typed: false };
    onPick(!base.id && !next && enabled === null ? null : { ...base, effort: next, fast: enabled });
  };
  // A change of surface or launch preferences may leave only one of the controls available.
  useEffect(() => {
    if (!value) return;
    if (terminal && !value.typed && (value.chatOnly || (models?.terminal === false && models.models.length > 0))) {
      onPick(null);
      return;
    }
    if (!models || (catalog.loading && !chosen)) return;
    if ((value.effort && !effort) || (value.fast != null && fast === null)) {
      tune(effort, fast === null ? null : value.fast ?? null);
    }
  }, [models, surface, value, effort, fast, catalog.loading]);
  const pick = (model: ModelChoice | null) => {
    const panel = choices(model).length || speed(model);
    setPage("effort");
    if ((value?.id ?? "") !== (model?.id ?? "") || !panel) onPick(model);
  };
  return (
    <div className="dropdown-anchor account-picker model-picker">
      <button
        className={`chip ${open ? "is-open" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        title={t(locked ? "model.fromSettings" : "model.tooltip")}
        disabled={!!locked}
        onClick={(e) => {
          if (!open) catalog.onOpen();
          setKeyboard(!e.detail);
          setPage(open ? null : hasPanel ? "effort" : "model");
        }}
      >
        {fast ? <Zap size={13} fill="currentColor" /> : <Cpu size={13} strokeWidth={1.75} />}
        <span className="ellipsis">{label}</span>
        {!!options.length && level && <span className="ellipsis dim">{effortName(t, level)}</span>}
        <ChevronDown size={12} strokeWidth={1.75} className="dim" />
      </button>
      {open && (
        <Popover onClose={() => setPage(null)}>
          {page === "effort" && hasPanel && chosen ? (
            <EffortPanel
              name={name}
              options={options}
              level={level}
              fast={fast}
              keyboard={keyboard}
              pending={false}
              onModels={() => setPage("model")}
              onPick={(next) => tune(next, value?.fast ?? null)}
              onSpeed={(next) => tune(effort, next)}
              onReset={() => tune(null, null)}
              onPersistent={() => tune(toggle(chosen.id, effort, chosen.defaultEffort ?? null, options), value?.fast ?? null)}
              onDone={() => setPage(null)}
            />
          ) : (
            <ModelOptions
              catalog={catalog}
              list={list}
              selected={value?.id}
              pick={pick}
              onBack={hasPanel ? () => setPage("effort") : undefined}
              hint={signedOut ? t("chat.signInFirst", { agent: pluginName(agent) }) : t(list.length ? "model.hint" : "model.hintNoList")}
            />
          )}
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
  onDone,
}: {
  catalog: ReturnType<typeof useModels>;
  list: ModelInfo[];
  selected?: string;
  pick(model: ModelChoice | null): void;
  hint: string;
  onBack?(): void;
  onDone?(): void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const select = (model: ModelChoice | null) => {
    // Keep Escape and keyboard navigation in the list when a pointer selection leaves it open.
    if (document.activeElement === document.body) search.current?.focus({ preventScroll: true });
    pick(model);
  };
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
    if (exact) select(fromList(exact.id));
    else if (q) select({ id: q, typed: true });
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
          ref={search}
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
          <button className="menu-item" aria-pressed={!selected} onClick={() => select(null)}>
            <span className="check">{!selected && <Check size={13} strokeWidth={2} />}</span>
            <span>{t("model.default")}</span>
            {byDefault && <span className="meta ellipsis">{modelName(byDefault)}</span>}
          </button>
        )}
        {q && !exact && (
          <button className="menu-item" aria-pressed={selected === q} onClick={choose}>
            <span className="check" />
            <span className="ellipsis">{t("model.use", { model: q })}</span>
          </button>
        )}
        {/* Some agents list hundreds (Kilo): the search finds the rest. */}
        {shown.slice(0, 200).map((m) => (
          <button key={m.id} className="menu-item" aria-pressed={selected === m.id} title={m.description || m.id} onClick={() => select(fromList(m.id))}>
            <span className="check">{selected === m.id && <Check size={13} strokeWidth={2} />}</span>
            <span className="ellipsis">{modelName(m)}</span>
            {m.name && m.name.toLowerCase().replaceAll(" ", "-") !== m.id.toLowerCase() && (
              <span className="meta ellipsis mono">{m.id}</span>
            )}
          </button>
        ))}
      </div>
      <div className="menu-hint">{hint}</div>
      {onDone && <button className="effort-done" type="button" onClick={onDone}>{t("common.done")}</button>}
    </>
  );
}
