import { listen } from "@tauri-apps/api/event";
import { panelContext } from "../lib/pluginContext";
import { TASK_VIEWS } from "../plugins/views";
import type { TaskSource } from "../ui";
import { useTaskContext } from "./TaskContext";
import { PaneDivider } from "./PaneDivider";
import { X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { useT } from "../i18n";
import { api, type TaskPanel } from "../lib/api";
import { pluginTabId, requestSidePanel } from "../lib/sidePanel";
import { onTaskPanel } from "../lib/taskPanels";
import { usePluginActions } from "../lib/usePluginActions";

export function PluginTaskPanel({
  task,
  project,
  enabled,
  embedded = false,
  activeOverride,
  onNative,
}: {
  project: string;
  enabled: boolean;
  task: number;
  embedded?: boolean;
  activeOverride?: string | null;
  onNative(view: NonNullable<TaskPanel["native"]>): void;
}) {
  const t = useT();
  const actions = usePluginActions();
  const { active: ctxActive, setActive } = useTaskContext();
  const active = embedded ? (activeOverride ?? null) : ctxActive;
  const [width, setWidth] = useState(0.42);
  const panel = actions.find((a) => a.id === active)?.panel;
  useEffect(
    () =>
      onTaskPanel(task, (id) => {
        const target = actions.find((a) => a.id === id)?.panel;
        if (target?.native && !TASK_VIEWS.has(target.native)) onNative(target.native);
        else if (target) {
          if (embedded) requestSidePanel(task, { type: "toggle", tab: pluginTabId(id) });
          else setActive((old) => (old === id ? null : id));
        }
      }),
    [task, actions, onNative, embedded, setActive],
  );
  useEffect(() => {
    if (!embedded && ctxActive && !panel) setActive(null);
  }, [embedded, ctxActive, panel, setActive]);
  return (
    <>
      {!embedded && panel?.native && TASK_VIEWS.has(panel.native) && (
        <PaneDivider
          vertical
          onDrag={(d) => setWidth((w) => Math.min(0.75, Math.max(0.25, w - d)))}
          onEven={() => setWidth(0.5)}
        />
      )}
      {enabled &&
        actions.map(
          (a) =>
            a.panel?.native &&
            TASK_VIEWS.has(a.panel.native) && (
              <NativeTaskSlot
                key={a.id}
                project={project}
                id={a.id}
                title={a.title}
                name={a.panel.native}
                plugin={a.plugin}
                width={width}
                embedded={embedded}
                activeId={active}
                onManage={() => onNative(a.panel!.native!)}
              />
            ),
        )}
      {panel && !panel.native && (
        <aside className={`changes-panel plugin-task-panel ${embedded ? "is-embedded" : ""}`} aria-label={panel.title}>
          <div className="review-head">
            <strong className="grow ellipsis">{panel.title}</strong>
            {!embedded && (
              <button className="icon-btn" title={t("common.collapse")} onClick={() => setActive(null)}>
                <X size={14} />
              </button>
            )}
          </div>
          <div className="plugin-task-content selectable">
            {panel.blocks.map((block, i) => {
              switch (block.type) {
                case "heading":
                  return <h3 key={i}>{block.text}</h3>;
                case "text":
                  return <p key={i}>{block.text}</p>;
                case "code":
                  return <pre key={i}>{block.text}</pre>;
              }
            })}
          </div>
        </aside>
      )}
    </>
  );
}

function NativeTaskSlot({
  id,
  title,
  name,
  project,
  plugin,
  width,
  embedded,
  activeId,
  onManage,
}: {
  id: string;
  title: string;
  name: string;
  project: string;
  plugin: string;
  width: number;
  embedded: boolean;
  activeId: string | null;
  onManage(): void;
}) {
  const { publish, attach, task, setActive } = useTaskContext();
  const register = useCallback((s: TaskSource | null) => publish(id, s && { ...s, title }), [publish, id, title]);
  useEffect(() => () => register(null), [register]);
  const [activityRevision, setActivityRevision] = useState(0);
  useEffect(() => {
    let timer: number | undefined;
    let live = true;
    const refresh = () => {
      if (!live || document.hidden || timer !== undefined) return;
      timer = window.setTimeout(() => {
        timer = undefined;
        if (live) setActivityRevision((n) => n + 1);
      }, 80);
    };
    const off = listen<[number, string]>("plugin-task-activity", ({ payload }) => {
      if (payload[0] === task.id && payload[1] === plugin) refresh();
    });
    document.addEventListener("visibilitychange", refresh);
    return () => {
      live = false;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", refresh);
      void off.then((stop) => stop());
    };
  }, [plugin, task.id]);
  const View = TASK_VIEWS.get(name)!;
  return (
    <aside
      className={`changes-panel native-task-panel ${embedded ? "is-embedded" : ""}`}
      hidden={activeId !== id}
      style={embedded ? undefined : { width: width * 100 + "%" }}
      aria-label={title}
    >
      <View
        ctx={panelContext(plugin)}
        project={project}
        task={task.id}
        activityRevision={activityRevision}
        open={activeId === id}
        onSource={register}
        exportCsv={api.exportCsv}
        onReference={attach}
        onManage={onManage}
        onClose={() => setActive(null)}
      />
    </aside>
  );
}
