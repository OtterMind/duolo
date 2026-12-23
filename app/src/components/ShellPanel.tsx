import { useState } from "react";
import { ChevronDown, PanelRight, Plus, X } from "lucide-react";
import { useT } from "../i18n";
import { closeShell } from "../lib/terminals";
import { api, type Agent, type Task } from "../lib/api";
import { isLive } from "../lib/format";
import { useShellRequests } from "../lib/shellPanel";
import { StatusIcon } from "../ui";
import { AgentTerminal } from "./AgentTerminal";

/** The task's shell panel: which shells it has, whether it is open, and the requests to open it. */
export function useShellPanel(
  task: Task,
  onError: (err: unknown) => void,
  onExternalRequest?: (
    what: "toggle" | "new" | { show: number },
    shells: Agent[],
    newShell: () => Promise<number | undefined>,
  ) => boolean,
) {
  const shells = task.agents.filter((a) => a.role === "shell");
  const [shellOpen, setShellOpen] = useState(() =>
    shells.some((s) => isLive(s.status) || (s.setupPending && s.status === "not_started")),
  );
  const [shellHeight, setShellHeight] = useState(0.4);
  const [shellPicked, setShellPicked] = useState<number | null>(null);
  const openNewShell = (): Promise<number | undefined> =>
    api.openShell(task.id).then(
      (id) => {
        setShellPicked(id);
        return id;
      },
      (err) => {
        onError(err);
        return undefined;
      },
    );
  const newShell = () => {
    setShellOpen(true);
    openNewShell();
  };
  useShellRequests(task.id, (what) => {
    if (onExternalRequest?.(what, shells, openNewShell)) {
      if (typeof what === "object") setShellPicked(what.show);
      return;
    }
    if (typeof what === "object") {
      setShellOpen(true);
      setShellPicked(what.show);
    } else if (what === "new" || (what === "toggle" && !shellOpen && shells.length === 0)) newShell();
    else setShellOpen((o) => !o);
  });
  return { shells, shellOpen, setShellOpen, shellHeight, setShellHeight, shellPicked, setShellPicked, newShell, openNewShell };
}

export function ShellPanel({
  task,
  shells,
  picked,
  height,
  onPick,
  onNew,
  onHide,
  onUndock,
  onError,
}: {
  task: Task;
  shells: Agent[];
  picked: number | null;
  height: number;
  onPick(agent: number): void;
  onNew(): void;
  onHide(): void;
  onUndock?(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const current = shells.find((s) => s.id === picked) ?? shells[shells.length - 1];
  const close = (shell: Agent) => {
    if (shells.length === 1) onHide();
    closeShell(task.id, shell.id).catch(onError);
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
        {onUndock && (
          <button className="icon-btn" title={t("sidePanel.dockRight")} onClick={onUndock}>
            <PanelRight size={14} strokeWidth={1.75} />
          </button>
        )}
        <button className="icon-btn" title={t("shell.hide")} onClick={onHide}>
          <ChevronDown size={14} strokeWidth={1.75} />
        </button>
      </div>
      {current ? (
        <AgentTerminal key={`${task.id}:${current.id}`} task={task} agent={current} onError={onError} />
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
