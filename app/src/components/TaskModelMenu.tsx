import { useMemo, useRef, useState } from "react";
import { Cpu, Zap } from "lucide-react";

import { useT } from "../i18n";
import { api, type Agent, type Task } from "../lib/api";
import { isLive } from "../lib/format";
import { composing } from "../lib/platform";
import { Popover } from "./AgentMenu";
import { EffortPanel, effortName, usePersistentToggle } from "./EffortPanel";
import type { ConfirmSpec } from "./Confirm";
import { ModelOptions, modelName, useModels } from "./ModelMenu";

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
  const lastSave = useRef<Promise<void> | null>(null);
  const opener = useRef<HTMLButtonElement>(null);
  const toggle = usePersistentToggle();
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
  const effort = !task.modelNote && controls.effort && options(id).includes(controls.effort) ? controls.effort : null;
  const fast = !task.modelNote && hasSpeed(id) ? controls.fast ?? null : null;
  const current = menu && !restart ? menu : { model: id, effort, fast };
  const name = nameOf(current.model);
  const hasEffort = !modelLocked && options(current.model).length > 0;
  const hasPanel = hasEffort || hasSpeed(current.model);
  const level = current.effort;
  const accelerated = !modelLocked && hasSpeed(current.model) && (current.fast ?? defaultFast(current.model));
  const label = hasEffort ? effortName(t, level ?? defaultLevel(current.model)) : null;
  const title = modelLocked ? t("model.fromSettings")
    : [t(hasEffort ? "model.effort.choose" : "model.title"), name, label, accelerated && t("model.fast")].filter(Boolean).join(" · ");
  const choices = menu ? options(menu.model) : [];
  const canToggle = menu && hasSpeed(menu.model);
  const close = () => {
    setMenu(null);
    opener.current?.focus({ preventScroll: true });
  };
  const apply = (model: string | null, next: string | null, speed: boolean | null) => {
    if (!menu) return;
    if (!restart) setMenu({ ...menu, page: "effort", model, effort: next, fast: speed });
    const before = restart ? { model: requested, ...controls } : menu;
    if (before.model === model && before.effort === next && (before.fast ?? null) === speed && !task.modelNote) return;
    const run = () => api.setTaskModel(task.id, agent.id, model, next, speed, restart);
    if (restart) {
      close();
      onConfirm({
        title: t("permission.restartTitle", { agent: agent.name }),
        body: t("model.restartBody", { agent: agent.name }),
        action: t("permission.restart"),
        run,
      });
    } else {
      setSaving(true);
      // A second edit may arrive while the host is still applying the model switch.
      const save = lastSave.current ? lastSave.current.then(run) : run();
      lastSave.current = save;
      void save.catch((error) => {
        if (lastSave.current === save) {
          setMenu(null);
          onError(error);
        }
      }).finally(() => {
        if (lastSave.current === save) {
          lastSave.current = null;
          setSaving(false);
        }
      });
    }
  };
  const selectModel = (model: string | null) => {
    if (!menu) return;
    const supported = options(model);
    const next = menu.effort && supported.includes(menu.effort) ? menu.effort : null;
    const speed = hasSpeed(model) ? menu.fast : null;
    // Pick settings before asking to restart a running terminal.
    if (restart) setMenu({ ...menu, page: "effort", model, effort: next, fast: speed });
    else apply(model, next, speed);
  };

  const togglePersistent = () => {
    if (!menu) return;
    const model = find(menu.model)?.id;
    if (!model) return;
    apply(menu.model, toggle(model, menu.effort, defaultLevel(menu.model), choices), menu.fast);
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
        disabled={(!menu && saving) || modelLocked}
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
              onDone={restart && menu.model !== requested ? () => apply(menu.model, menu.effort, menu.fast) : undefined}
            />
          )}
        </Popover>
      )}
    </div>
  );
}
