import { useEffect, useRef, useState } from "react";

import { useT } from "../i18n";
import type { AgentOption } from "../lib/agents";
import type { Task } from "../lib/api";
import { writerOf } from "../lib/format";
import { useModalFocus } from "../lib/modal";
import { AgentIcon } from "./AgentIcon";

export interface Handoff {
  kind: "relay" | "fork";
  agent: string;
  request: string;
}

/** Continue in the current folder or copy the work to a new task. */
export function HandoffDialog({
  task,
  agents,
  onRun,
  onDone,
  onError,
}: {
  task: Task;
  agents: AgentOption[];
  onRun(handoff: Handoff): Promise<void>;
  onDone(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const writer = writerOf(task) ?? task.agents[0];
  const installed = agents.filter((a) => a.installed);
  const [selectedAgent, setAgent] = useState<string>();
  const picked = installed.find((a) => a.id === selectedAgent) ?? installed.find((a) => a.id !== writer.kind) ?? installed[0];
  const agent = picked?.id ?? "";
  const [where, setWhere] = useState<Handoff["kind"]>("fork");
  const kind = task.inPlace ? "relay" : where;
  const [request, setRequest] = useState("");
  const [running, setRunning] = useState(false);
  const first = useRef<HTMLButtonElement>(null);
  useModalFocus(first);

  const name = picked?.name ?? agent;
  const blocked = !picked
    ? t("agentSettings.noneAvailable")
    : kind === "relay" && agent === writer.kind
      ? t("handoff.alreadyWriting", { agent: name })
      : null;
  const foot =
    blocked ??
    (kind === "relay"
      ? t(task.resumable.includes(agent) ? "handoff.relayBackFoot" : "handoff.relayFoot", { from: writer.name, to: name })
      : t("handoff.forkFoot", { from: writer.name }));
  const action = kind === "relay" ? t("handoff.relayAction", { agent: name }) : t("handoff.forkAction");

  const run = async () => {
    if (blocked || running) return;
    setRunning(true);
    try {
      await onRun({ kind, agent, request: request.trim() });
    } catch (err) {
      onError(err);
    }
    onDone();
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onDone();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onDone]);

  return (
    <div className="scrim" onMouseDown={onDone}>
      <div className="dialog handoff" role="dialog" aria-labelledby="handoff-title" onMouseDown={(e) => e.stopPropagation()}>
        <h2 id="handoff-title">{t("handoff.title")}</h2>

        <div className="handoff-field">
          <span className="handoff-label">{t("handoff.who")}</span>
          <div className="handoff-agents">
            {installed.map((a, i) => (
              <button
                key={a.id}
                ref={i === 0 ? first : undefined}
                className={`chip ${a.id === agent ? "is-open" : ""}`}
                aria-pressed={a.id === agent}
                onClick={() => setAgent(a.id)}
              >
                <AgentIcon kind={a.id} size={13} />
                {a.name}
              </button>
            ))}
          </div>
        </div>

        {!task.inPlace && (
          <div className="handoff-field">
            <span className="handoff-label">{t("handoff.where")}</span>
            <div className="handoff-choices">
              <Choice
                on={where === "fork"}
                title={t("handoff.fork")}
                note={t("handoff.forkNote", { agent: writer.name })}
                onPick={() => setWhere("fork")}
              />
              <Choice
                on={where === "relay"}
                title={t("handoff.relay")}
                note={t("handoff.relayNote", { agent: writer.name })}
                onPick={() => setWhere("relay")}
              />
            </div>
          </div>
        )}
        <label className="handoff-field">
          <span className="handoff-label">{t("handoff.request")}</span>
          <input
            className="text-input"
            value={request}
            placeholder={t("handoff.requestPlaceholder")}
            onChange={(e) => setRequest(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) void run();
            }}
          />
        </label>
        <p className="handoff-carries">{t("handoff.carries")}</p>

        <p className={`handoff-foot ${blocked ? "is-blocked" : ""}`}>{foot}</p>
        <div className="dialog-actions">
          <button className="btn" onClick={onDone}>
            {t("common.cancel")}
          </button>
          <button className="btn primary" disabled={running || blocked != null} onClick={() => void run()}>
            {running ? t("common.pleaseWait") : action}
          </button>
        </div>
      </div>
    </div>
  );
}

function Choice({ on, title, note, onPick }: { on: boolean; title: string; note: string; onPick(): void }) {
  return (
    <button className={`handoff-choice ${on ? "is-on" : ""}`} aria-pressed={on} onClick={onPick}>
      <span className="handoff-choice-title">{title}</span>
      <span className="handoff-choice-note">{note}</span>
    </button>
  );
}
