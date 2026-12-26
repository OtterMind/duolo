import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type AgentUpdates, type Check } from "./api";
import { agentEnabled } from "./plugins";
import { onSetupReady, requestUpdate } from "./setup";

// Newer releases of the installed agents: the background check (twice a day, `agent_updates.rs`) says what the
// newest release is, and the environment check says what is installed, so a finished update drops out at once.

/** An installed agent with a newer release it can update itself to. */
export interface AgentUpdate {
  check: Check;
  latest: string;
}

/** Version numbers compared part by part, as numbers (like `duolo_core::text::is_older` in Rust). */
export function isOlder(version: string, than: string) {
  const parse = (v: string) => v.match(/\d+(\.\d+)*/)?.[0].split(".").map(Number);
  const [a, b] = [parse(version), parse(than)];
  if (!a || !b) return false;
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const [x, y] = [a[i] ?? 0, b[i] ?? 0];
    if (x !== y) return x < y;
  }
  return false;
}

/**
 * The version recorded for `agent` in a map keyed by plugin id. Only the map's own string values: a custom agent may
 * be called `constructor` or `__proto__`, which a plain lookup finds on the object's prototype.
 */
export function versionFor(map: Record<string, string> | undefined, agent: string): string | undefined {
  if (!map || !Object.prototype.hasOwnProperty.call(map, agent)) return undefined;
  const version = map[agent];
  return typeof version === "string" ? version : undefined;
}

/** The newest release of `agent` to offer in the settings: also one the user skipped, not one an update just couldn't reach. */
export function offeredRelease(info: AgentUpdates, agent: string): string | undefined {
  const latest = info.enabled ? versionFor(info.latest, agent) : undefined;
  return latest === versionFor(info.unreachable, agent) ? undefined : latest;
}

/** Agents whose update the user started here, until it ends. */
const started = new Set<string>();

/** Runs the agent's own update in the setup window; an update that leaves it behind is no longer hinted. */
export function requestAgentUpdate(agent: string) {
  started.add(agent);
  requestUpdate(agent);
}

/**
 * The setup window closed. An update that succeeded was told before (`onSetupReady`); one that failed or was closed
 * half way is forgotten, so a later sign-in for the same agent is not taken for the end of that update.
 */
export function endAgentUpdate(agent: string) {
  started.delete(agent);
}

/**
 * The updates to hint about. Only the ones Duolo can run (`updatable`): a hint the user cannot act on would just
 * sit there. `onUnreachable` hears of an update that ended with the agent still behind (an install channel such
 * as Homebrew that is not there yet): that release is dismissed, or the hint would never go away.
 */
export function useAgentUpdates(env: Check[] | null, onUnreachable: (check: Check, latest: string) => void) {
  const [info, setInfo] = useState<AgentUpdates | null>(null);
  useEffect(() => {
    const unlisten = listen<AgentUpdates>("agent-updates", (e) => setInfo(e.payload));
    void api.agentUpdates().then(setInfo, () => {});
    return () => void unlisten.then((f) => f());
  }, []);

  // Updates started here that have ended, as the check right after found each: a check started since (coming back to
  // the window) keeps that answer out of `env`, which would still say the old version.
  const [finished, setFinished] = useState<Check[]>([]);
  useEffect(
    () =>
      onSetupReady((agent, check) => {
        if (started.delete(agent) && check) setFinished((list) => [...list, check]);
      }),
    [],
  );
  const unreachable = useRef(onUnreachable);
  unreachable.current = onUnreachable;
  useEffect(() => {
    if (finished.length === 0 || !info) return;
    setFinished([]);
    for (const check of finished) {
      const latest = versionFor(info.latest, check.agent);
      if (!check.version || !latest || !isOlder(check.version, latest)) continue;
      void api.dismissAgentUpdate(check.agent, latest, true).catch(() => {});
      unreachable.current(check, latest);
    }
  }, [finished, info]);

  const dismiss = useCallback((agent: string, version: string) => {
    setInfo((i) => i && { ...i, dismissed: { ...i.dismissed, [agent]: version } });
    void api.dismissAgentUpdate(agent, version).catch(() => {});
  }, []);

  const updates: AgentUpdate[] = [];
  if (info?.enabled) {
    for (const check of env ?? []) {
      const latest = check.kind === "agent" && check.agent ? versionFor(info.latest, check.agent) : undefined;
      if (!latest || !check.version || !check.updatable || !agentEnabled(check.agent)) continue;
      if (!isOlder(check.version, latest) || versionFor(info.dismissed, check.agent) === latest) continue;
      updates.push({ check, latest });
    }
  }
  return { updates, dismiss };
}
