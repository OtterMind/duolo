import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { CircleArrowUp, X } from "lucide-react";
import { useT } from "../i18n";
import type { AppUpdate } from "../lib/api";
import { requestAgentUpdate, type AgentUpdate } from "../lib/agentUpdates";
import { useFreshEnv } from "../lib/useEnvironment";
import { AgentIcon } from "./AgentIcon";
import { DuoloMark } from "./DuoloMark";

const ICON = { size: 14, strokeWidth: 1.75 } as const;

/**
 * The one place at the foot of the sidebar that says something can be updated: Duolo itself and the installed
 * agents. Shown only when there is something; with only Duolo's update it installs at once, as it always did.
 */
export function UpdatesButton(props: {
  appUpdate: AppUpdate | null;
  updating: boolean;
  onInstallUpdate(): void;
  agents: AgentUpdate[];
  onDismiss(agent: string, version: string): void;
  /** How many live tasks use this agent now: they keep the version they started with. */
  liveUsing(agent: string): number;
  onOpenAbout(): void;
  onRefreshEnv(): void;
}) {
  const t = useT();
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const count = props.agents.length + (props.appUpdate ? 1 : 0);
  // The list is only for agents: once the last one is updated or skipped, the button goes back to installing Duolo.
  useEffect(() => {
    if (props.agents.length === 0) setOpen(false);
  }, [props.agents.length]);
  if (count === 0) return null;

  const title = props.updating
    ? t("update.installing")
    : props.agents.length === 0
      ? t("update.available", { version: props.appUpdate!.version })
      : t("update.count", { count });
  return (
    <>
      <button
        ref={button}
        className={`icon-btn update-btn ${open ? "is-on" : ""}`}
        title={title}
        aria-label={title}
        aria-expanded={props.agents.length > 0 ? open : undefined}
        disabled={props.updating && props.agents.length === 0}
        onClick={() => {
          const action = buttonAction(open, props.agents.length);
          if (action === "install") props.onInstallUpdate();
          else setOpen(action === "open");
        }}
      >
        <CircleArrowUp {...ICON} />
        {props.agents.length > 0 && <span className="update-count">{count}</span>}
      </button>
      {open && <UpdatesPanel {...props} anchor={button.current} onClose={() => setOpen(false)} />}
    </>
  );
}

/**
 * What a click on the button does. An open list closes first, whatever is in it now: a click meant to close it must
 * never install Duolo. With no agent to list, it installs Duolo's update, as it always did.
 */
export function buttonAction(open: boolean, agents: number): "close" | "install" | "open" {
  if (open) return "close";
  return agents === 0 ? "install" : "open";
}

function UpdatesPanel(props: {
  appUpdate: AppUpdate | null;
  updating: boolean;
  onInstallUpdate(): void;
  agents: AgentUpdate[];
  onDismiss(agent: string, version: string): void;
  liveUsing(agent: string): number;
  onOpenAbout(): void;
  onRefreshEnv(): void;
  anchor: HTMLElement | null;
  onClose(): void;
}) {
  const t = useT();
  const { anchor, onClose } = props;
  // One updated outside Duolo since the last check drops out of the list.
  useFreshEnv(props.onRefreshEnv);
  const panel = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ left: number; bottom: number } | null>(null);

  // Above its button, kept inside the window.
  useLayoutEffect(() => {
    if (!anchor || !panel.current) return;
    const update = () => {
      const rect = anchor.getBoundingClientRect();
      const width = panel.current!.offsetWidth;
      setPlace({ left: Math.max(8, Math.min(rect.left, window.innerWidth - width - 8)), bottom: window.innerHeight - rect.top + 6 });
    };
    update();
    window.addEventListener("resize", update);
    return () => window.removeEventListener("resize", update);
  }, [anchor]);

  useEffect(() => {
    const close = (e: MouseEvent) => {
      const target = e.target as Node;
      if (!panel.current?.contains(target) && !anchor?.contains(target)) onClose();
    };
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("mousedown", close, true);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("mousedown", close, true);
      window.removeEventListener("keydown", key);
    };
  }, [anchor, onClose]);

  return createPortal(
    <div
      ref={panel}
      className="usage-panel updates-panel"
      role="dialog"
      aria-label={t("update.title")}
      style={place ? { left: place.left, bottom: place.bottom } : { visibility: "hidden" }}
    >
      <div className="updates-head">{t("update.title")}</div>
      {props.appUpdate && (
        <div className="updates-row">
          <DuoloMark size={14} />
          <span className="grow updates-main">
            <span className="ellipsis">Duolo</span>
            <span className="meta">{props.appUpdate.version}</span>
          </span>
          <button
            className="btn small primary"
            disabled={props.updating}
            onClick={() => {
              onClose();
              props.onInstallUpdate();
            }}
          >
            {props.updating ? t("update.installing") : t("update.install")}
          </button>
        </div>
      )}
      {props.agents.map(({ check, latest }) => {
        const live = props.liveUsing(check.agent);
        return (
          <div key={check.agent} className="updates-row">
            <AgentIcon kind={check.agent} size={14} />
            <span className="grow updates-main">
              <span className="ellipsis">{check.name}</span>
              <span className="meta">
                {t("update.agentVersions", { version: check.version, latest })}
                {live > 0 && <span className="updates-live"> · {t("update.agentInUse", { count: live })}</span>}
              </span>
            </span>
            <button
              className="btn small"
              onClick={() => {
                onClose();
                requestAgentUpdate(check.agent);
              }}
            >
              {t("setup.update")}
            </button>
            <button
              className="icon-btn"
              title={t("update.skipVersion")}
              aria-label={t("update.skipVersion")}
              onClick={() => props.onDismiss(check.agent, latest)}
            >
              <X size={13} strokeWidth={1.75} />
            </button>
          </div>
        );
      })}
      <button
        className="updates-foot"
        onClick={() => {
          onClose();
          props.onOpenAbout();
        }}
      >
        {t("update.openSettings")}
      </button>
    </div>,
    document.body,
  );
}
