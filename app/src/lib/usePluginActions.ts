// The plugins' toolbar buttons and their state, shared by every pane: read from the host once, again whenever
// the plugins change (`plugins-changed`), and updated by the host's `plugin-action-state` events. The rules
// for the state are in lib/pluginActions.ts.

import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";

import { api, type PluginActionState, type TaskAction } from "./api";
import { toggleTaskPanel } from "./taskPanels";
import { reduce, type ActionStatusEvent, type ActionStatuses } from "./pluginActions";

let actions: TaskAction[] = [];
let statuses: ActionStatuses = {};
let started = false;
let revision = 0;
const listeners = new Set<() => void>();

function changed() {
  listeners.forEach((listener) => listener());
}

function dispatch(event: ActionStatusEvent) {
  statuses = reduce(statuses, event);
  changed();
}

/** Reads the buttons again. Failing to read just means no plugin buttons; nothing to tell the user. */
function load() {
  const request = ++revision;
  api.taskActions().then(
    (list) => {
      if (request !== revision) return;
      actions = list;
      dispatch({ type: "plugins", ids: list.map((a) => a.id) });
    },
    () => {},
  );
}

function start() {
  if (started) return;
  started = true;
  void listen("plugins-changed", load).then(load, load);
  void listen<PluginActionState>("plugin-action-state", (e) => dispatch({ type: "state", state: e.payload }));
}

function subscribe(listener: () => void) {
  start();
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

export function usePluginActions(): TaskAction[] {
  return useSyncExternalStore(subscribe, () => actions);
}

export function useActionStatuses(): ActionStatuses {
  return useSyncExternalStore(subscribe, () => statuses);
}

/** Runs a plugin button's or menu item's command on a task. A failure marks the button and is shown to the user
 *  through `onError` (a toast with the localized `error.plugin*` text). */
export async function runPluginAction(
  task: number,
  agent: number,
  action: TaskAction,
  describe: (err: unknown) => string,
  onError: (err: unknown) => void,
) {
  if (action.widget) {
    window.dispatchEvent(new CustomEvent("duolo:open-widget", { detail: action.widget }));
    return;
  }
  if (action.panel) {
    toggleTaskPanel(task, action.id);
    return;
  }
  dispatch({ type: "run", task, id: action.id });
  try {
    await api.pluginRun(action.plugin, action.command, task, agent);
    dispatch({ type: "done", task, id: action.id });
  } catch (err) {
    dispatch({ type: "failed", task, id: action.id, error: describe(err) });
    onError(err);
  }
}
