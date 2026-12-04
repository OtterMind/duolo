import { useState } from "react";
import { ChevronDown, Plus, X } from "lucide-react";
import { useT } from "../../i18n";
import type { Agent, Task } from "../../lib/api";
import { isLive } from "../../lib/format";
import { useShellRequests } from "../../lib/shellPanel";
import { StatusIcon, type PanelContext } from "../../ui";

/** The task's shell panel; `ctx` is null while no plugin draws the terminal view (the panel stays shut). */
export function useShellPanel(ctx: PanelContext | null, task: Task, onError: (err: unknown) => void) {
  const enabled = ctx != null;
  const shells = task.agents.filter((a) => a.role === "shell");
  const [open, setShellOpen] = useState(() =>
    shells.some((s) => isLive(s.status) || (s.setupPending && s.status === "not_started")),
  );
  const shellOpen = enabled && open;
  const [shellHeight, setShellHeight] = useState(0.4);
  const [shellPicked, setShellPicked] = useState<number | null>(null);
  const newShell = () => {
    if (!ctx) return;
    setShellOpen(true);
    ctx.openShell(task.id).then(setShellPicked, onError);
  };
  useShellRequests(task.id, (what) => {
    if (!enabled) return;
    if (typeof what === "object") {
      setShellOpen(true);
      setShellPicked(what.show);
    } else if (what === "new" || (what === "toggle" && !shellOpen && shells.length === 0)) newShell();
    else setShellOpen((o) => !o);
  });
  return { shells, shellOpen, setShellOpen, shellHeight, setShellHeight, shellPicked, setShellPicked, newShell };
}

export function ShellPanel({
  ctx,
  task,
  shells,
  picked,
  height,
  onPick,
  onNew,
  onHide,
  onError,
}: {
  ctx: PanelContext;
  task: Task;
  shells: Agent[];
  picked: number | null;
  height: number;
  onPick(agent: number): void;
  onNew(): void;
  onHide(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const current = shells.find((s) => s.id === picked) ?? shells[shells.length - 1];
  const close = (shell: Agent) => {
    if (shells.length === 1) onHide();
    ctx.closeShell(task.id, shell.id).catch(onError);
  };
  return (
    <div className="shell-panel" style={{ flex: `${height} 1 0` }}>
      <div className="shell-tabs" role="tablist">
        {shells.map((shell, i) => (
          <div
            key={shell.id}
            role="tab"
            tabIndex={0}
            aria-selected={shell === current}
            className={`shell-tab ${shell === current ? "is-on" : ""}`}
            onClick={() => onPick(shell.id)}
            onKeyDown={(e) => e.key === "Enter" && onPick(shell.id)}
          >
            <StatusIcon status={shell.status} size={12} />
            <span>{shell.setup ? t("shell.setupTab") : t("shell.tab", { n: i + 1 })}</span>
            <button
              className="icon-btn shell-close"
              title={t("shell.close")}
              onClick={(e) => {
                e.stopPropagation();
                close(shell);
              }}
            >
              <X size={12} strokeWidth={1.75} />
            </button>
          </div>
        ))}
        <button className="icon-btn" title={t("shell.new")} onClick={onNew}>
          <Plus size={14} strokeWidth={1.75} />
        </button>
        <span className="grow" />
        <button className="icon-btn" title={t("shell.hide")} onClick={onHide}>
          <ChevronDown size={14} strokeWidth={1.75} />
        </button>
      </div>
      {current ? (
        <ctx.components.Terminal key={`${task.id}:${current.id}`} task={task} agent={current} onError={onError} />
      ) : (
        <div className="shell-empty">
          <button className="btn" onClick={onNew}>
            {t("shell.new")}
          </button>
        </div>
      )}
    </div>
  );
}
