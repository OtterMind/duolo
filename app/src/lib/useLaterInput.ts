// Text for a terminal agent's input box, unsent. An agent that isn't running, or that shows a dialog (where a digit in
// the text would pick an option), gets it once it waits for a message.

import { useCallback, useEffect, useRef, useState } from "react";

import { api, type AgentRef, type Snapshot } from "./api";
import { allTasks } from "./format";

/** An agent that isn't ready by then (ms) doesn't get it out of the blue later: the user hears of it instead. */
const WAIT = 120_000;

export function useLaterInput(snap: Snapshot | null, onError: (err: unknown) => void) {
  const [waiting, setWaiting] = useState<{ ref: AgentRef; text: string; since: number }[]>([]);
  const latest = useRef(snap);
  latest.current = snap;
  const statusOf = (ref: AgentRef) =>
    latest.current && allTasks(latest.current).find((t) => t.id === ref.task)?.agents.find((a) => a.id === ref.agent)?.status;

  useEffect(() => {
    const ready = waiting.filter(({ ref }) => statusOf(ref) === "idle");
    // Its task was closed.
    const left = waiting.filter(({ ref }) => statusOf(ref) !== undefined && !ready.some((r) => r.ref === ref));
    if (left.length !== waiting.length) setWaiting(left);
    for (const { ref, text } of ready) void api.sendText(ref, text, false).catch(onError);
  }, [snap, waiting, onError]);

  useEffect(() => {
    if (waiting.length === 0) return;
    const timer = window.setTimeout(
      () => {
        setWaiting((all) => all.filter((w) => w !== waiting[0]));
        onError({ code: "agentNotRunning" });
      },
      Math.max(0, waiting[0].since + WAIT - Date.now()),
    );
    return () => window.clearTimeout(timer);
  }, [waiting, onError]);

  return useCallback(async (ref: AgentRef, text: string) => {
    const status = statusOf(ref);
    if (status === "idle" || status === "running") return api.sendText(ref, text, false);
    setWaiting((all) => [...all, { ref, text, since: Date.now() }]);
  }, []);
}
