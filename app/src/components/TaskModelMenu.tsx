import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { ChevronRight, Cpu, Infinity as InfinityIcon, RotateCcw, Zap } from "lucide-react";

import { useT, type MessageKey, type Translate } from "../i18n";
import { api, type Agent, type Task } from "../lib/api";
import { isLive } from "../lib/format";
import { composing } from "../lib/platform";
import { Popover } from "./AgentMenu";
import type { ConfirmSpec } from "./Confirm";
import { ModelOptions, modelName, useModels } from "./ModelMenu";

const levels = new Map<string, MessageKey>([
  ["none", "model.effort.none"],
  ["minimal", "model.effort.minimal"],
  ["low", "model.effort.low"],
  ["medium", "model.effort.medium"],
  ["high", "model.effort.high"],
  ["xhigh", "model.effort.xhigh"],
  ["max", "model.effort.max"],
  ["ultra", "model.effort.ultra"],
  ["persistent", "model.effort.persistent"],
]);

function effortName(t: Translate, level?: string | null) {
  if (!level) return t("model.default");
  const key = levels.get(level);
  return key ? t(key) : level;
}

interface PanelProps {
  name: string;
  options: string[];
  level: string | null;
  fast: boolean | null;
  onSpeed(fast: boolean): void;
  onReset(): void;
  onPersistent(): void;
  keyboard: boolean;
  pending: boolean;
  onModels(): void;
  onPick(level: string): void;
  onDone(): void;
}

function EffortPanel({
  name, options, level, fast, keyboard, pending, onModels, onPick, onSpeed, onReset, onPersistent, onDone,
}: PanelProps) {
  const t = useT();
  const [showFocus, setShowFocus] = useState(keyboard);
  const [preview, setPreview] = useState<string | null>(null);
  const range = useRef<HTMLInputElement>(null);
  const moved = useRef(false);
  const steps = options.filter((option) => option !== "persistent");
  const shown = preview ?? level;
  const persistent = shown === "persistent";
  const index = steps.indexOf(shown ?? "");
  const last = steps.length - 1;
  const position = persistent ? last : Math.max(index, 0);
  const label = effortName(t, shown);

  // React's onChange fires on each input. The native change event commits a drag just once.
  useLayoutEffect(() => {
    const input = range.current;
    if (!input) return;
    const commit = () => {
      moved.current = true;
      setPreview(null);
      onPick(steps[input.valueAsNumber]);
    };
    input.addEventListener("change", commit);
    return () => input.removeEventListener("change", commit);
  }, [steps, onPick]);

  return (
    <div
      className="effort-panel"
      data-keyboard={showFocus}
      onPointerDownCapture={() => setShowFocus(false)}
      onKeyDownCapture={() => setShowFocus(true)}
      onClick={() => {
        // WebKit drops focus on pointer clicks. Keep the next arrow key and Escape in the picker.
        if (document.activeElement === document.body) range.current?.focus({ preventScroll: true });
      }}
    >
      <div className="effort-heading">
        {fast !== null && (
          <button
            type="button"
            className="effort-fast"
            aria-pressed={fast}
            title={t("model.fastHint")}
            onClick={() => onSpeed(!fast)}
          >
            <Zap size={13} strokeWidth={1.8} />
            {t("model.fast")}
          </button>
        )}
        <div className="effort-center">
          {options.length > 0 && <div className="effort-value ellipsis" title={label}>{label}</div>}
          <button
            type="button"
            className="effort-model"
            title={t("model.title")}
            aria-label={[t("model.title"), name].join(" · ")}
            autoFocus={last < 1}
            onClick={onModels}
          >
            <span className="ellipsis">{name}</span>
            <ChevronRight size={12} strokeWidth={1.65} />
          </button>
        </div>
        <button
          type="button"
          className="effort-reset"
          aria-label={t("model.effort.reset")}
          title={t("model.effort.reset")}
          onClick={onReset}
        >
          <RotateCcw size={15} strokeWidth={1.7} />
        </button>
      </div>
      <div className="effort-controls">
        {last > 0 && (
          <div className="effort-track" data-selected={index >= 0}>
            <div className="effort-rail" aria-hidden="true">
              {(index >= 0 || persistent) && (
                <span className="effort-fill" style={{ width: persistent ? "100%" : `calc(14px + (100% - 28px) * ${index / last})` }} />
              )}
              <div className="effort-dots">
                {steps.map((step, i) => <i key={step} className={persistent || i <= index ? "filled" : undefined} />)}
              </div>
            </div>
            <input
              ref={range}
              autoFocus
              type="range"
              min={0}
              max={last}
              step={1}
              value={position}
              aria-label={t("model.effort")}
              aria-valuetext={label}
              onInput={(e) => setPreview(steps[e.currentTarget.valueAsNumber])}
              onPointerDown={() => { moved.current = false; }}
              onPointerCancel={() => setPreview(null)}
              onClick={(e) => {
                // A click on the existing thumb emits no change, including the end stop beside infinity.
                if (!moved.current && (index < 0 || pending)) onPick(steps[e.currentTarget.valueAsNumber]);
              }}
            />
          </div>
        )}
        {last === 0 && (
          <button type="button" className="effort-only" aria-pressed={index === 0} onClick={() => onPick(steps[0])}>
            {effortName(t, steps[0])}
          </button>
        )}
        {options.includes("persistent") && (
          <button
            type="button"
            className="effort-persistent"
            title={t("model.effort.persistent")}
            aria-label={t("model.effort.persistent")}
            aria-pressed={persistent}
            onClick={onPersistent}
          >
            <InfinityIcon size={17} strokeWidth={1.6} />
          </button>
        )}
      </div>
      {pending && <button className="effort-done" type="button" onClick={onDone}>{t("common.done")}</button>}
    </div>
  );
}

interface Props {
  task: Task;
  agent: Agent;
  controls: NonNullable<Task["modelControls"]>;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}

interface Menu {
  page: "model" | "effort";
  right: number;
  keyboard: boolean;
  model: string | null;
  effort: string | null;
  fast: boolean | null;
}

/** A single picker for the writer's model and the levels offered by its current account. */
export function TaskModelMenu({ task, agent, controls, onConfirm, onError }: Props) {
  const t = useT();
  const catalog = useModels(agent.kind, controls.account ?? task.account, true, undefined, task.id);
  const { models } = catalog;
  const terminal = agent.surface === "terminal";
  const list = useMemo(() => {
    if (!models || (terminal && !models.terminal)) return [];
    if (!controls.defaultModel) return models.models;
    return models.models.map((m) => ({ ...m, default: m.id === controls.defaultModel }));
  }, [models, terminal, controls.defaultModel]);
  const modelLocked = terminal && models?.modelOverridden;
  const effortLocked = terminal && models?.effortOverridden;
  const speedLocked = terminal && models?.speedOverridden;
  const restart = isLive(agent.status) && !controls.live;
  const [menu, setMenu] = useState<Menu | null>(null);
  const [saving, setSaving] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  const beforePersistent = useRef<{ model: string; effort: string | null } | null>(null);
  const requested = task.model ?? null;
  const id = task.modelNote ? null : requested;
  const find = (key: string | null) => list.find((m) => key ? m.id === key : m.default);
  const options = (key: string | null) => controls.supportsEffort && !effortLocked ? find(key)?.efforts ?? [] : [];
  const hasSpeed = (key: string | null) => controls.supportsSpeed && !speedLocked && !!find(key)?.fastTier;
  const defaultFast = (key: string | null) => controls.defaultFast ?? find(key)?.defaultFast ?? false;
  const nameOf = (key: string | null) => {
    const info = find(key);
    return info ? modelName(info) : key ?? controls.defaultModel ?? t("model.default");
  };
  const defaultLevel = (key: string | null) => (!key ? controls.defaultEffort : null) ?? find(key)?.defaultEffort ?? null;
  const available = options(id);
  const effort = !task.modelNote && controls.effort && available.includes(controls.effort) ? controls.effort : null;
  const fast = !task.modelNote && hasSpeed(id) ? controls.fast ?? null : null;
  const name = nameOf(id);
  const hasEffort = !modelLocked && available.length > 0;
  const hasPanel = hasEffort || hasSpeed(id);
  const current = menu && !restart && menu.model === id ? menu : { effort, fast };
  const level = current.effort;
  const accelerated = !modelLocked && hasSpeed(id) && (current.fast ?? defaultFast(id));
  const label = hasEffort ? effortName(t, level ?? defaultLevel(id)) : null;
  const title = modelLocked ? t("model.fromSettings")
    : [t(hasEffort ? "model.effort.choose" : "model.title"), name, label, accelerated && t("model.fast")].filter(Boolean).join(" · ");
  const choices = menu ? options(menu.model) : [];
  const canToggle = menu && hasSpeed(menu.model);
  const close = () => {
    setMenu(null);
    opener.current?.focus({ preventScroll: true });
  };
  const apply = (model: string | null, next: string | null, speed: boolean | null) => {
    const keepOpen = menu?.page === "effort" && !restart;
    if (!keepOpen) close();
    const before = keepOpen ? menu : controls;
    if (requested === model && before.effort === next && (before.fast ?? null) === speed) return;
    const run = () => api.setTaskModel(task.id, agent.id, model, next, speed, restart);
    if (restart) {
      onConfirm({
        title: t("permission.restartTitle", { agent: agent.name }),
        body: t("model.restartBody", { agent: agent.name }),
        action: t("permission.restart"),
        run,
      });
    } else {
      if (keepOpen) setMenu({ ...menu, effort: next, fast: speed });
      setSaving(true);
      void run().catch((error) => {
        setMenu(null);
        onError(error);
      }).finally(() => setSaving(false));
    }
  };
  const selectModel = (model: string | null) => {
    if (!menu) return;
    const supported = options(model);
    const next = menu.effort && supported.includes(menu.effort) ? menu.effort : null;
    const speed = hasSpeed(model) ? menu.fast : null;
    // Pick settings before asking to restart a running terminal.
    if ((supported.length || hasSpeed(model)) && (restart || requested === model)) {
      setMenu({ ...menu, page: "effort", model, effort: next, fast: speed });
    } else {
      apply(model, next, speed);
    }
  };

  const togglePersistent = () => {
    if (!menu) return;
    const model = find(menu.model)?.id;
    if (!model) return;
    const fallback = defaultLevel(menu.model);
    if ((menu.effort ?? fallback) !== "persistent") {
      beforePersistent.current = { model, effort: menu.effort };
      apply(menu.model, "persistent", menu.fast);
      return;
    }
    const saved = beforePersistent.current;
    const last = saved?.model === model ? saved.effort : null;
    const normal = fallback === "persistent" ? choices.find((e) => e !== "persistent") ?? null : null;
    apply(menu.model, last && choices.includes(last) ? last : normal, menu.fast);
  };

  return (
    <div
      className="task-models"
      onKeyDown={(e) => {
        if (menu?.page !== "model" || composing(e.nativeEvent)) return;
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
        const items = [...e.currentTarget.querySelectorAll<HTMLButtonElement>(".menu-list button")];
        if (!items.length) return;
        e.preventDefault();
        e.stopPropagation();
        const index = items.indexOf(document.activeElement as HTMLButtonElement);
        const next = e.key === "ArrowDown" ? index + 1 : index <= 0 ? items.length - 1 : index - 1;
        items[next % items.length].focus();
      }}
    >
      <button
        ref={opener}
        type="button"
        className="foot-model"
        title={title}
        aria-label={title}
        aria-expanded={!!menu}
        disabled={saving || modelLocked}
        onClick={(e) => {
          if (menu) return close();
          catalog.onOpen();
          const button = e.currentTarget;
          const right = button.getBoundingClientRect().right - button.closest("footer")!.getBoundingClientRect().left;
          setMenu({ page: hasPanel ? "effort" : "model", right, keyboard: !e.detail, model: id, effort, fast });
        }}
      >
        {accelerated ? <Zap className="model-fast" size={14} strokeWidth={1.8} /> : <Cpu size={14} strokeWidth={1.75} />}
        <span className="model-name ellipsis">{modelLocked ? t("model.title") : name}</span>
        {label && <span className="effort-name ellipsis">{label}</span>}
      </button>
      {menu && (
        <Popover
          onClose={close}
          style={{ left: `clamp(10px, ${menu.right}px - var(--menu-width), 100% - var(--menu-width) - 10px)` }}
        >
          {menu.page === "effort" && (choices.length || canToggle) ? (
            <EffortPanel
              name={nameOf(menu.model)}
              options={choices}
              keyboard={menu.keyboard}
              level={menu.effort ?? defaultLevel(menu.model)}
              pending={restart && menu.model !== requested}
              onModels={() => setMenu({ ...menu, page: "model" })}
              fast={canToggle ? menu.fast ?? defaultFast(menu.model) : null}
              onSpeed={(speed) => apply(menu.model, menu.effort, speed)}
              onPick={(choice) => apply(menu.model, choice, menu.fast)}
              onPersistent={togglePersistent}
              onReset={() => apply(menu.model, null, null)}
              onDone={() => apply(menu.model, menu.effort, menu.fast)}
            />
          ) : (
            <ModelOptions
              catalog={catalog}
              list={list.filter((m) => !m.hidden)}
              selected={menu.model ?? undefined}
              pick={(m) => selectModel(m?.id ?? null)}
              hint={t(effortLocked || speedLocked ? "model.fromSettings" : controls.live ? "model.nextTurn" : "model.taskHint")}
              onBack={choices.length || canToggle ? () => setMenu({ ...menu, page: "effort" }) : undefined}
            />
          )}
        </Popover>
      )}
    </div>
  );
}
