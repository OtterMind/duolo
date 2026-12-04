// What a plugin's toolbar button looks like on one task right now (docs/plugin-p0.md, "Task toolbar"): running
// while its command runs, busy and badged as the plugin says (`taskActions/setState`), failed after a run that
// went wrong. Pure functions only, tested in pluginActions.test.ts; the store that feeds them lives in
// lib/usePluginActions.ts.

import type { PluginActionState } from "./api";

export interface ActionStatus {
  /** A click's command is running: the button is disabled until it answers. */
  running: boolean;
  /** The plugin says it is working on something (`busy`): disabled too. */
  busy: boolean;
  /** A short text in the corner of the button. */
  badge: string | null;
  /** The last run failed: the message, already in the user's language. Cleared by the next run. */
  error: string | null;
}

export const IDLE: ActionStatus = { running: false, busy: false, badge: null, error: null };

/** Statuses by task and toolbar id (`plugin:<plugin>:<action>`); missing means [`IDLE`]. */
export type ActionStatuses = Readonly<Record<string, ActionStatus>>;

export type ActionStatusEvent =
  /** The host's `plugin-action-state` event. */
  | { type: "state"; state: PluginActionState }
  | { type: "run"; task: number; id: string }
  | { type: "done"; task: number; id: string }
  | { type: "failed"; task: number; id: string; error: string }
  /** The plugins changed: forget the buttons that are gone (`ids` are the ones still registered). */
  | { type: "plugins"; ids: string[] }
  /** The tasks that exist now: forget the buttons of the others. */
  | { type: "tasks"; ids: number[] };

/** At most this many buttons keep a state; the ones changed longest ago are dropped first. */
export const MAX_STATUSES = 200;

/** The toolbar id of a plugin's action. */
export function actionId(plugin: string, action: string): string {
  return `plugin:${plugin}:${action}`;
}

/** Whether a toolbar id belongs to a plugin. */
export function isPluginId(id: string): boolean {
  return id.startsWith("plugin:");
}

const key = (task: number, id: string) => `${task}|${id}`;

export function statusOf(statuses: ActionStatuses, task: number, id: string): ActionStatus {
  return statuses[key(task, id)] ?? IDLE;
}

/** A button can be clicked unless its command is running or the plugin says it is busy. */
export function clickable(status: ActionStatus): boolean {
  return !status.running && !status.busy;
}

/** Applies an event. `registered` are the toolbar ids of the buttons that exist, once they are known: the host's
 *  state for any other id (a button that was removed, or never declared) is ignored. */
export function reduce(statuses: ActionStatuses, event: ActionStatusEvent, registered?: ReadonlySet<string>): ActionStatuses {
  const set = (task: number, id: string, change: Partial<ActionStatus>): ActionStatuses => {
    const next = { ...statusOf(statuses, task, id), ...change };
    const out: Record<string, ActionStatus> = { ...statuses };
    const k = key(task, id);
    // Keep the map small: an idle button needs no entry. A changed one moves to the end, so the oldest
    // entries come first when the map is over the limit.
    delete out[k];
    if (next.running || next.busy || next.badge != null || next.error != null) out[k] = next;
    const keys = Object.keys(out);
    for (const old of keys.slice(0, Math.max(0, keys.length - MAX_STATUSES))) delete out[old];
    return out;
  };
  const keep = (wanted: (k: string) => boolean): ActionStatuses => {
    const entries = Object.entries(statuses);
    const kept = entries.filter(([k]) => wanted(k));
    return kept.length === entries.length ? statuses : Object.fromEntries(kept);
  };
  switch (event.type) {
    case "state": {
      const { plugin, action, task, badge, busy } = event.state;
      const id = actionId(plugin, action);
      if (registered && !registered.has(id)) return statuses;
      return set(task, id, { badge: badge ?? null, busy });
    }
    case "run":
      return set(event.task, event.id, { running: true, error: null });
    case "done":
      return set(event.task, event.id, { running: false });
    case "failed":
      return set(event.task, event.id, { running: false, error: event.error });
    case "plugins": {
      const ids = new Set(event.ids);
      return keep((k) => ids.has(k.slice(k.indexOf("|") + 1)));
    }
    case "tasks": {
      const tasks = new Set(event.ids);
      return keep((k) => tasks.has(Number(k.slice(0, k.indexOf("|")))));
    }
  }
}
