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
  | { type: "plugins"; ids: string[] };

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

export function reduce(statuses: ActionStatuses, event: ActionStatusEvent): ActionStatuses {
  const set = (task: number, id: string, change: Partial<ActionStatus>): ActionStatuses => {
    const next = { ...statusOf(statuses, task, id), ...change };
    const out = { ...statuses };
    // Keep the map small: an idle button needs no entry.
    if (next.running || next.busy || next.badge != null || next.error != null) out[key(task, id)] = next;
    else delete out[key(task, id)];
    return out;
  };
  switch (event.type) {
    case "state": {
      const { plugin, action, task, badge, busy } = event.state;
      return set(task, actionId(plugin, action), { badge: badge ?? null, busy });
    }
    case "run":
      return set(event.task, event.id, { running: true, error: null });
    case "done":
      return set(event.task, event.id, { running: false });
    case "failed":
      return set(event.task, event.id, { running: false, error: event.error });
    case "plugins": {
      const keep = new Set(event.ids);
      const out: Record<string, ActionStatus> = {};
      for (const [k, status] of Object.entries(statuses)) {
        if (keep.has(k.slice(k.indexOf("|") + 1))) out[k] = status;
      }
      return out;
    }
  }
}
