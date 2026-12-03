import { X } from "lucide-react";
import { useEffect, useState } from "react";
import { useT } from "../i18n";
import type { TaskPanel } from "../lib/api";
import { onTaskPanel } from "../lib/taskPanels";
import { usePluginActions } from "../lib/usePluginActions";

export function PluginTaskPanel({ task, onNative }: {
  task: number;
  onNative(view: NonNullable<TaskPanel["native"]>): void;
}) {
  const t = useT();
  const actions = usePluginActions();
  const [active, setActive] = useState<string | null>(null);
  const panel = actions.find((a) => a.id === active)?.panel;
  useEffect(() => onTaskPanel(task, (id) => {
    const target = actions.find((a) => a.id === id)?.panel;
    if (target?.native) onNative(target.native);
    else if (target) setActive((old) => old === id ? null : id);
  }), [task, actions, onNative]);
  useEffect(() => {
    if (active && !panel) setActive(null);
  }, [active, panel]);
  if (!panel) return null;
  return (
    <aside className="changes-panel plugin-task-panel" aria-label={panel.title}>
      <div className="review-head">
        <strong className="grow ellipsis">{panel.title}</strong>
        <button className="icon-btn" title={t("common.collapse")} onClick={() => setActive(null)}>
          <X size={14} />
        </button>
      </div>
      <div className="plugin-task-content selectable">
        {panel.blocks.map((block, i) => {
          switch (block.type) {
            case "heading": return <h3 key={i}>{block.text}</h3>;
            case "text": return <p key={i}>{block.text}</p>;
            case "code": return <pre key={i}>{block.text}</pre>;
          }
        })}
      </div>
    </aside>
  );
}
