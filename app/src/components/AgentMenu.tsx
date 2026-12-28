import { useEffect, useRef, useState } from "react";
import { Check, ChevronRight, Copy, Download, LogIn, ShieldAlert } from "lucide-react";

import { useT } from "../i18n";
import { canSetUp, type AgentOption } from "../lib/agents";
import { composing } from "../lib/platform";
import { pluginOf } from "../lib/plugins";
import { requestSetup } from "../lib/setup";
import { AgentIcon } from "./AgentIcon";

/** Fewer agents than this not installed are listed right away; more are folded behind one row. */
export const FOLD_MISSING = 4;

/**
 * Lists every agent: those not installed can't be picked and show how to install them (folded when many). Those whose
 * desktop app is installed come first among them and stay in view: the user has that account already.
 */
export function AgentList({
  title,
  agents,
  selected,
  reviewing = false,
  onPick,
}: {
  /** Left out where the text around the list already says what it is for. */
  title?: string;
  agents: AgentOption[];
  selected: string;
  /** Picking a reviewer: those that can't be limited to reading are marked. */
  reviewing?: boolean;
  onPick(id: string): void;
}) {
  const t = useT();
  const [expanded, setExpanded] = useState(false);
  // Folded behind one row: those not installed, except the one picked and those whose app is installed.
  const kept = (a: AgentOption) => a.installed || a.id === selected || !!a.app;
  const folded = agents.filter((a) => !kept(a)).length;
  // With none installed, every one is shown: picking one to install is the only thing to do here.
  const showMissing = expanded || folded < FOLD_MISSING || agents.every((a) => !a.installed);
  const rank = (a: AgentOption) => (a.installed ? 0 : a.app ? 1 : 2);
  const ordered = [...agents].sort((a, b) => rank(a) - rank(b));
  const shown = showMissing ? ordered : ordered.filter(kept);
  return (
    <>
      {title && <div className="menu-title">{title}</div>}
      <div className="menu-list">
        {shown.map((a) =>
          a.installed ? (
            <button key={a.id} className="menu-item" onClick={() => onPick(a.id)}>
              <AgentIcon kind={a.id} size={14} />
              <span>{a.name}</span>
              {a.signedIn === false && <span className="meta">{t("setup.notSignedIn")}</span>}
              <span className="grow" />
              {reviewing && pluginOf(a.id)?.reviewsReadOnly === false && (
                <span className="dim" title={t("review.notReadOnly", { agent: a.name })}>
                  <ShieldAlert size={13} strokeWidth={1.75} />
                </span>
              )}
              {a.signedIn === false && a.canSignIn && <SetupButton agent={a} />}
              {a.id === selected && <Check size={13} strokeWidth={2} />}
            </button>
          ) : (
            <div key={a.id} className="menu-item is-disabled" title={t("newTask.notInstalled")}>
              <AgentIcon kind={a.id} size={14} />
              <span>{a.name}</span>
              <span className="meta">
                {a.tooOld
                  ? t("newTask.tooOld", a.tooOld)
                  : a.app
                    ? t("newTask.appInstalled", { app: a.app })
                    : a.part
                      ? t("env.partInstalled", a.part)
                      : t("newTask.notInstalled")}
              </span>
              <span className="grow" />
              {a.install && <CopyCommand command={a.install} />}
              {canSetUp(a) && <SetupButton agent={a} />}
            </div>
          ),
        )}
        {!showMissing && (
          <button className="menu-item" onClick={() => setExpanded(true)}>
            <ChevronRight size={14} strokeWidth={1.75} className="dim" />
            <span>{t("newTask.moreAgents", { count: folded })}</span>
          </button>
        )}
      </div>
    </>
  );
}

/** 一键安装（没装时）、升级（太旧时）或登录（没登录时）。 */
export function SetupButton({ agent }: { agent: AgentOption }) {
  const t = useT();
  const signIn = agent.installed;
  const title = t(signIn ? "setup.signInTitle" : agent.tooOld ? "setup.updateTitle" : "setup.installTitle", {
    agent: agent.name,
  });
  return (
    <span
      role="button"
      tabIndex={-1}
      className="icon-btn"
      title={title}
      aria-label={title}
      onClick={(e) => {
        e.stopPropagation();
        requestSetup(agent.id);
      }}
    >
      {signIn ? <LogIn size={13} strokeWidth={1.75} /> : <Download size={13} strokeWidth={1.75} />}
    </span>
  );
}

export function CopyCommand({ command }: { command: string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  return (
    <button
      className="icon-btn"
      title={copied ? t("newTask.copied") : t("newTask.copyInstall", { command })}
      onClick={(e) => {
        e.stopPropagation();
        void navigator.clipboard.writeText(command).then(() => setCopied(true));
      }}
    >
      {copied ? <Check size={13} strokeWidth={2} /> : <Copy size={13} strokeWidth={1.75} />}
    </button>
  );
}

/** 挂在按钮下面的下拉框，点别处或按 Esc 关闭。 */
export function Popover({
  children,
  style,
  onClose,
}: {
  children: React.ReactNode;
  /** Placement measured by the caller, e.g. which way to open and how tall it may grow. */
  style?: React.CSSProperties;
  onClose(): void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const close = (e: MouseEvent) => !ref.current?.parentElement?.contains(e.target as Node) && onClose();
    window.addEventListener("mousedown", close, true);
    return () => window.removeEventListener("mousedown", close, true);
  }, [onClose]);
  return (
    <div
      ref={ref}
      className="menu dropdown"
      style={style}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          // An input method's Esc only drops its composition, and goes no further either.
          if (!composing(e.nativeEvent)) onClose();
        }
      }}
    >
      {children}
    </div>
  );
}
