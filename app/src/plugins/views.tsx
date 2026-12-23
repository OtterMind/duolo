// The one place Duolo's own UI reaches the UI of built-in plugins (docs/builtin-plugins.md). Each plugin's folder
// has an `index.tsx` exporting the windows it draws (`views`), by the names its manifest gives its native panels;
// they are found here, not listed, so a new plugin needs no change in Duolo's UI.
import type { ComponentType } from "react";
import type { PluginWindowProps, PluginTaskProps } from "../ui";

export { IssueMenu, looksLikeIssueLink } from "./github-issues/IssueMenu";
export { IssueActions } from "./github-issues/IssueActions";

type PluginUi = { taskViews?: Record<string, ComponentType<PluginTaskProps>>; views?: Record<string, ComponentType<PluginWindowProps>> };

const found = import.meta.glob<PluginUi>("./*/index.tsx", { eager: true });

/** Windows over the app, by view name: for a project (and maybe a task), or for the whole app. A map, so no name
 *  (`constructor`) finds something that isn't a window. */
export const WINDOWS: ReadonlyMap<string, ComponentType<PluginWindowProps>> = new Map(
  Object.values(found).flatMap((ui) => Object.entries(ui.views ?? {})),
);

/** Opt-in native task surfaces. Project menu entries still use their existing windows. */
export const TASK_VIEWS = new Map(
  Object.values(found).flatMap((ui) => Object.entries(ui.taskViews ?? {})),
);
