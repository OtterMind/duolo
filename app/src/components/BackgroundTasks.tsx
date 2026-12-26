import { useState } from "react";
import { Bot, ChevronDown, ChevronRight, Square, SquareTerminal } from "lucide-react";

import { useT } from "../i18n";
import { api, type Agent } from "../lib/api";
import { elapsed } from "../lib/format";
import { CallDetail } from "./ToolCall";

/** The subagents and commands the agent runs beside its turn: what each does, and a way to stop just that one. */
export function BackgroundTasks({ task, agent, onError }: { task: number; agent: Agent; onError(err: unknown): void }) {
  const t = useT();
  const [open, setOpen] = useState(true);
  const [shown, setShown] = useState<string | null>(null);
  const [stopping, setStopping] = useState<string[]>([]);
  const running = agent.background ?? [];
  if (running.length === 0) return null;
  const ref = { task, agent: agent.id };
  const stop = (id: string) => {
    setStopping((all) => [...all, id]);
    // Gone from the list once it stopped; false: it had ended by itself.
    api.stopBackground(ref, id).catch((err: unknown) => {
      setStopping((all) => all.filter((other) => other !== id));
      onError(err);
    });
  };
  const arrow = (on: boolean) => (on ? <ChevronDown size={13} strokeWidth={1.75} /> : <ChevronRight size={13} strokeWidth={1.75} />);
  return (
    <div className="chat-background">
      <button className="chat-background-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        {t("chat.background", { count: running.length })}
        {arrow(open)}
      </button>
      {open &&
        running.map((one) => {
          const Icon = one.command ? SquareTerminal : Bot;
          return (
            <div key={one.id} className="chat-background-task">
              <div className="chat-background-row">
                <button className="chat-tool" aria-expanded={shown === one.id} onClick={() => setShown(shown === one.id ? null : one.id)}>
                  <Icon size={13} strokeWidth={1.75} className="chat-tool-icon" />
                  <span className="chat-background-name">{one.name}</span>
                  {one.doing && <span className="chat-tool-target">{one.doing}</span>}
                  {arrow(shown === one.id)}
                </button>
                {one.startedAt > 0 && <span className="dim">{elapsed(one.startedAt / 1000)}</span>}
                {one.stoppable && (
                  <button
                    className="icon-btn"
                    title={t("chat.stopBackground")}
                    aria-label={t("chat.stopBackground")}
                    disabled={stopping.includes(one.id)}
                    onClick={() => stop(one.id)}
                  >
                    <Square size={10} strokeWidth={2.5} fill="currentColor" />
                  </button>
                )}
              </div>
              {shown === one.id && <CallDetail {...ref} call={one.call} version={`${one.tools} ${one.doing}`} />}
            </div>
          );
        })}
    </div>
  );
}
