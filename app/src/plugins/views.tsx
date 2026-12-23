// The one place Duolo's own UI reaches the UI of built-in plugins (docs/builtin-plugins.md). Each plugin's folder
// has an `index.tsx` exporting the windows it draws (`views`), by the names its manifest gives its native panels;
// they are found here, not listed, so a new plugin needs no change in Duolo's UI.
//
// Each is loaded on its own and drawn inside a guard, so a plugin whose code fails to load or to render costs only
// its own windows, never Duolo's.
import type { ComponentProps, ComponentType } from "react";
import type { PluginWindowProps, PluginTaskProps } from "../ui";

type Issues = (typeof import("./github-issues/index"))["issues"];

export interface PluginUi {
  taskViews?: Record<string, ComponentType<PluginTaskProps>>;
  views?: Record<string, ComponentType<PluginWindowProps>>;
  issues?: Issues;
}

/** Wraps a plugin's component so that an error in it stays there. `close` closes its window; a component without one
 *  is a detail of Duolo's own page and disappears instead. */
export type Guard = <P extends object>(View: ComponentType<P>, close?: (props: P) => () => void) => ComponentType<P>;

const windows = new Map<string, ComponentType<PluginWindowProps>>();
const taskViews = new Map<string, ComponentType<PluginTaskProps>>();
let issues: Issues | undefined;

/** Windows over the app, by view name: for a project (and maybe a task), or for the whole app. A map, so no name
 *  (`constructor`) finds something that isn't a window. Filled by `loadPluginUi`, before the first render. */
export const WINDOWS: ReadonlyMap<string, ComponentType<PluginWindowProps>> = windows;

/** Opt-in native task surfaces. Project menu entries still use their existing windows. */
export const TASK_VIEWS: ReadonlyMap<string, ComponentType<PluginTaskProps>> = taskViews;

/** Loads every plugin's UI; the ones that fail are told to `report` and left out. Never rejects. */
export async function loadPluginUi(
  guard: Guard,
  report: (message: string) => void,
  sources: Record<string, () => Promise<PluginUi>> = import.meta.glob<PluginUi>("./*/index.tsx"),
): Promise<void> {
  const loaded = await Promise.all(
    Object.entries(sources).map(async ([path, load]) => {
      try {
        return await load();
      } catch (err) {
        report(`plugin UI ${path} failed to load: ${String(err)}`);
        return {};
      }
    }),
  );
  for (const ui of loaded) {
    for (const [name, View] of Object.entries(ui.views ?? {})) windows.set(name, guard(View, (p) => p.onDone));
    for (const [name, View] of Object.entries(ui.taskViews ?? {})) taskViews.set(name, guard(View, (p) => p.onClose));
    if (ui.issues) {
      issues = {
        ...ui.issues,
        IssueMenu: guard(ui.issues.IssueMenu, (p) => p.onClose),
        IssueActions: guard(ui.issues.IssueActions),
      };
    }
  }
}

export function IssueMenu(props: ComponentProps<Issues["IssueMenu"]>) {
  return issues ? <issues.IssueMenu {...props} /> : null;
}

export function IssueActions(props: ComponentProps<Issues["IssueActions"]>) {
  return issues ? <issues.IssueActions {...props} /> : null;
}

export function looksLikeIssueLink(text: string): boolean {
  return issues?.looksLikeIssueLink(text) ?? false;
}
