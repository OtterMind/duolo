// The task toolbar as a slot (docs/plugin-p0.md, "Task toolbar"): every button above the terminal is a
// registered entry, and which ones show, in which order, is decided here from the entries, the task, and what
// the user hid or moved. Pure functions only, so the rules are tested without a DOM (toolbar.test.ts).
//
// Built-in buttons and plugins' `task_actions` are the same kind of entry; a plugin entry adds
// `source: { plugin }` and the action from the host, and is drawn as a plain icon button that runs the plugin's
// command. Plugins' `task_menu` items go into the "More" menu (`pluginMenu`).

import type { MessageKey } from "../i18n";
import type { TaskAction, TaskToolbar } from "./api";
import { When, type WhenContext } from "./when";

export type ToolbarGroup = "agent" | "git" | "view" | "layout";

/** Groups from left to right; entries of one group stay together. */
export const GROUPS: ToolbarGroup[] = ["agent", "git", "view", "layout"];

export interface ToolbarEntry {
  id: string;
  group: ToolbarGroup;
  /** Position inside the group, smaller first. */
  order: number;
  /** When to show it (see lib/when.ts); always when absent. An expression that does not parse hides it. */
  when?: string;
  /** Duolo's own layout buttons: always where Duolo puts them, the user can neither hide nor move them. */
  fixed?: boolean;
  /** Built into Duolo, or a plugin's `task_actions` entry. */
  source?: "builtin" | { plugin: string };
}

/** What the user changed (right-click on the toolbar); saved as `Settings.task_toolbar`. In `order`, entries
 *  not listed come after the listed ones, in default order. */
export type ToolbarPrefs = TaskToolbar;

export const NO_PREFS: ToolbarPrefs = { hidden: [], order: [] };

/** The built-in buttons, in the order they were before the toolbar became a slot. `label` names the button in
 *  the customize menu. */
const builtin: (Omit<ToolbarEntry, "source"> & { label: MessageKey })[] = [
  // `bot.home` toggles the bot's side panel (it was the button back to the bot's home, which now lives in the panel).
  { id: "bot.home", group: "agent", order: 5, when: "task.isBot", label: "bot.panel" },
  { id: "bot.new", group: "agent", order: 15, when: "task.isBot", label: "bot.newConversation" },
  { id: "bot.archive", group: "agent", order: 20, when: "task.isBot", label: "bot.archive" },
  {
    id: "agent.permission",
    group: "agent",
    order: 40,
    when: "agent.surface == 'terminal' && agent.role == 'writer' && !agent.isShell",
    label: "toolbar.permission",
  },
  { id: "agent.surface", group: "agent", order: 50, when: "agent.chat", label: "toolbar.surface" },
  { id: "handoff", group: "agent", order: 60, when: "!task.isBot", label: "handoff.button" },
  // Review, changes and the terminal were plugin buttons for a while; their ids (in saved preferences) stayed.
  { id: "review", group: "git", order: 10, when: "!task.inPlace", label: "menu.review" },
  { id: "changes", group: "git", order: 20, when: "!task.inPlace", label: "changes.title" },
  { id: "layout.split", group: "view", order: 10, when: "view.canSplit", fixed: true, label: "task.split" },
  { id: "shell", group: "view", order: 20, label: "shell.toggle" },
  { id: "layout.zoom", group: "layout", order: 10, when: "view.inPane", fixed: true, label: "pane.zoom" },
  { id: "layout.unsplit", group: "layout", order: 20, when: "view.inPane", fixed: true, label: "task.unsplit" },
];

export const BUILTIN: (ToolbarEntry & { label: MessageKey })[] = builtin.map((entry) => ({ ...entry, source: "builtin" }));

/** Group, then order; equal ones keep the order they were registered in. */
export function defaultOrder<T extends ToolbarEntry>(entries: T[]): T[] {
  const rank = (e: T) => GROUPS.indexOf(e.group);
  return entries
    .map((entry, index) => ({ entry, index }))
    .sort((a, b) => rank(a.entry) - rank(b.entry) || a.entry.order - b.entry.order || a.index - b.index)
    .map((x) => x.entry);
}

/** All entries in display order with the user's order applied, hidden ones included (the customize menu lists
 *  them). Fixed entries keep their default places; movable ones fill the other places in the user's order. */
export function arrange<T extends ToolbarEntry>(entries: T[], prefs: ToolbarPrefs): T[] {
  const ordered = defaultOrder(entries);
  const position = (e: T) => {
    const i = prefs.order.indexOf(e.id);
    return i < 0 ? Number.MAX_SAFE_INTEGER : i;
  };
  const movable = ordered
    .filter((e) => !e.fixed)
    .map((entry, index) => ({ entry, index }))
    .sort((a, b) => position(a.entry) - position(b.entry) || a.index - b.index)
    .map((x) => x.entry);
  let next = 0;
  return ordered.map((e) => (e.fixed ? e : movable[next++]));
}

const parsed = new Map<string, When | null>();

/** Parses each expression once; `null` when it is not valid. */
function compiled(text: string): When | null {
  if (!parsed.has(text)) {
    try {
      parsed.set(text, When.parse(text));
    } catch {
      parsed.set(text, null);
    }
  }
  return parsed.get(text) ?? null;
}

/** How many resources of each plugin the task may use (`Task.grants`). */
export type Grants = Record<string, number>;

/** `task.grants` (and its older name `task.databases`) count the resources of the entry's own plugin. */
export function shows(entry: ToolbarEntry, context: WhenContext, grants: Grants = {}): boolean {
  if (!entry.when) return true;
  const plugin = typeof entry.source === "object" ? entry.source.plugin : null;
  const count = plugin ? (grants[plugin] ?? 0) : 0;
  return compiled(entry.when)?.eval({ ...context, "task.grants": count, "task.databases": count }) ?? false;
}

/** The entries to draw for one task, left to right. */
export function visible<T extends ToolbarEntry>(entries: T[], context: WhenContext, prefs: ToolbarPrefs, grants: Grants = {}): T[] {
  return arrange(entries, prefs).filter((e) => (e.fixed || !prefs.hidden.includes(e.id)) && shows(e, context, grants));
}

/** Entries the user may hide or move. */
export function adjustable<T extends ToolbarEntry>(entries: T[], prefs: ToolbarPrefs): T[] {
  return arrange(entries, prefs).filter((e) => !e.fixed);
}

export function toggleHidden(prefs: ToolbarPrefs, id: string): ToolbarPrefs {
  const hidden = prefs.hidden.includes(id) ? prefs.hidden.filter((x) => x !== id) : [...prefs.hidden, id];
  return { ...prefs, hidden };
}

/** Moves a movable entry one place left (`-1`) or right (`1`) among the movable ones. Ids in `prefs.order`
 *  that are not registered now (a plugin that was removed) are kept at the end, so they come back where they
 *  were. */
export function move<T extends ToolbarEntry>(entries: T[], prefs: ToolbarPrefs, id: string, delta: -1 | 1): ToolbarPrefs {
  const ids = adjustable(entries, prefs).map((e) => e.id);
  const from = ids.indexOf(id);
  const to = from + delta;
  if (from < 0 || to < 0 || to >= ids.length) return prefs;
  [ids[from], ids[to]] = [ids[to], ids[from]];
  const gone = prefs.order.filter((x) => !ids.includes(x));
  return { ...prefs, order: [...ids, ...gone] };
}

// ---- Plugin entries (step 7) ----

/** A plugin's `task_actions` entry as a toolbar entry. */
export interface PluginToolbarEntry extends ToolbarEntry {
  source: { plugin: string };
  action: TaskAction;
}

export type BuiltinToolbarEntry = (typeof BUILTIN)[number];
export type AnyToolbarEntry = BuiltinToolbarEntry | PluginToolbarEntry;

export function isPluginEntry(entry: ToolbarEntry): entry is PluginToolbarEntry {
  return typeof entry.source === "object";
}

/** The toolbar buttons of the plugins that are on. The host only sends checked entries; the group check keeps
 *  Duolo's layout group to itself even so. */
export function pluginEntries(actions: TaskAction[]): PluginToolbarEntry[] {
  return actions
    .filter((a) => !a.menu && GROUPS.includes(a.group) && (a.group as ToolbarGroup) !== "layout")
    .map((a) => ({ id: a.id, group: a.group, order: a.order, when: a.when ?? undefined, source: { plugin: a.plugin }, action: a }));
}

/** Every registered entry: the built-ins, then the plugins' buttons. Ids are unique (plugin ids start with
 *  `plugin:`). Preferences of plugins that are not there now stay saved but match nothing. */
export function registered(actions: TaskAction[]): AnyToolbarEntry[] {
  return [...BUILTIN, ...pluginEntries(actions)];
}

/** The plugins' "More" menu items to show for one task, in the order the host sent them. */
export function pluginMenu(actions: TaskAction[], context: WhenContext, grants: Grants = {}): TaskAction[] {
  const entry = (a: TaskAction): ToolbarEntry => ({ id: a.id, group: a.group, order: a.order, when: a.when ?? undefined, source: { plugin: a.plugin } });
  return actions.filter((a) => a.menu && shows(entry(a), context, grants));
}

/** Keep layout controls in place, fitting other buttons in their configured order. */
export function overflowIds(items: { id: string; fixed: boolean; width: number }[], available: number, gap: number): string[] {
  let room = available;
  for (const item of items) {
    if (item.fixed && item.width > 0) room -= item.width + gap;
  }
  const hidden: string[] = [];
  for (const item of items) {
    if (item.fixed || !item.width) continue;
    const width = item.width + gap;
    if (width > room || hidden.length) hidden.push(item.id);
    else room -= width;
  }
  return hidden;
}
