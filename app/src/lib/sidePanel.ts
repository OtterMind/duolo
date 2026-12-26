// Pure state transitions and per-task event bus for the unified task right side panel
// (Changes, Files, Terminal, Review, and plugin task panels).

import { useEffect } from "react";

import { isUnder } from "./filePaths";

export type BuiltinSideTab = "changes" | "files" | "terminal" | "review";
export type SideTabId = BuiltinSideTab | `shell:${number}` | `plugin:${string}`;

export function shellTabId(agentId: number): `shell:${number}` {
  return `shell:${agentId}`;
}

export function shellAgentId(tab: SideTabId | null): number | null {
  if (!tab?.startsWith("shell:")) return null;
  const id = Number(tab.slice("shell:".length));
  return Number.isInteger(id) ? id : null;
}

export function isShellTab(tab: SideTabId | null): boolean {
  return tab === "terminal" || shellAgentId(tab) !== null;
}

export interface SidePanelState {
  open: boolean;
  expanded: boolean;
  tabs: SideTabId[];
  active: SideTabId | null;
  /** When true, the shell panel is docked below the main agent terminal instead of inside the side panel. */
  terminalDocked: boolean;
  /** The file shown in the Files tab. */
  file?: OpenFile | null;
  /** Every file open there, in the order of their tabs. */
  files?: string[];
  /** The one of them that gives its place to the next file opened: it was only looked at, not edited or kept. */
  passing?: string | null;
}

export interface OpenFile {
  /** As in `DocumentView.path`. */
  path: string;
  line?: number;
  /** Counts the times a file was opened from outside the tab: opening the same one again goes to its line again. */
  opened: number;
  /** Picked in the tab's own file tree. */
  picked?: boolean;
}

/** Shows a file in the Files tab, opening the panel. */
export function openFileTab(state: SidePanelState, path: string, line?: number): SidePanelState {
  return { ...addFile(openTab(state, "files"), path), file: { path, line, opened: (state.file?.opened ?? 0) + 1 } };
}

function addFile(state: SidePanelState, path: string): SidePanelState {
  const files = state.files ?? [];
  if (files.includes(path)) return state;
  const at = state.passing ? files.indexOf(state.passing) : -1;
  return { ...state, files: at < 0 ? [...files, path] : files.map((f, i) => (i === at ? path : f)), passing: path };
}

/** The user edited a file or double-clicked it: its tab stays. */
export function keepFile(state: SidePanelState, path: string): SidePanelState {
  const files = state.files ?? [];
  if (files.includes(path) && state.passing !== path) return state;
  return { ...state, files: files.includes(path) ? files : [...files, path], passing: state.passing === path ? null : state.passing };
}

/** Closes a file's tab, or those of a folder's files; the one shown then is its neighbor. */
export function closeFiles(state: SidePanelState, path: string): SidePanelState {
  const files = state.files ?? [];
  const left = files.filter((f) => !isUnder(f, path));
  const passing = state.passing && isUnder(state.passing, path) ? null : state.passing;
  const next = { ...state, files: left, passing };
  if (!state.file || !isUnder(state.file.path, path)) return next;
  const at = files.slice(0, files.indexOf(state.file.path)).filter((f) => left.includes(f)).length;
  return pickFile(next, left[Math.min(at, left.length - 1)] ?? null);
}

/** A file or folder got another name. */
export function renameFiles(state: SidePanelState, from: string, to: string): SidePanelState {
  const renamed = (path: string) => (isUnder(path, from) ? to + path.slice(from.length) : path);
  return {
    ...state,
    files: state.files?.map(renamed),
    passing: state.passing && renamed(state.passing),
    file: state.file && { ...state.file, path: renamed(state.file.path) },
  };
}

/** The user picked another file inside the tab, or none. */
export function pickFile(state: SidePanelState, path: string | null): SidePanelState {
  if (path === null) return { ...state, file: null };
  return { ...addFile(state, path), file: { path, opened: state.file?.opened ?? 0, picked: true } };
}

export function initialSidePanelState(hasLiveShell = false): SidePanelState {
  return {
    open: false,
    expanded: false,
    tabs: [],
    active: null,
    terminalDocked: hasLiveShell,
  };
}

export function openTab(state: SidePanelState, tab: SideTabId): SidePanelState {
  const tabs = state.tabs.includes(tab) ? state.tabs : [...state.tabs, tab];
  return {
    ...state,
    open: true,
    tabs,
    active: tab,
    terminalDocked: isShellTab(tab) ? false : state.terminalDocked,
  };
}

export function toggleTab(state: SidePanelState, tab: SideTabId): SidePanelState {
  if (state.open && state.active === tab) {
    return { ...state, open: false };
  }
  return openTab(state, tab);
}

export function closeTab(state: SidePanelState, tab: SideTabId): SidePanelState {
  const idx = state.tabs.indexOf(tab);
  if (idx < 0) return state;
  const tabs = state.tabs.filter((t) => t !== tab);
  const active =
    state.active === tab ? (tabs[Math.min(idx, tabs.length - 1)] ?? null) : state.active;
  return { ...state, tabs, active, ...(tab === "files" && state.file && { file: null }) };
}

export function togglePanel(state: SidePanelState): SidePanelState {
  return { ...state, open: !state.open };
}

export function toggleExpand(state: SidePanelState): SidePanelState {
  return { ...state, expanded: !state.expanded };
}

export function dockTerminalToBottom(state: SidePanelState): SidePanelState {
  const tabs = state.tabs.filter((t) => !isShellTab(t));
  const active = isShellTab(state.active) ? (tabs[tabs.length - 1] ?? null) : state.active;
  return { ...state, tabs, active, terminalDocked: true };
}

export function undockTerminalToSide(
  state: SidePanelState,
  shellIds: number[] = [],
  activeShellId?: number | null,
): SidePanelState {
  if (shellIds.length === 0) {
    return openTab({ ...state, terminalDocked: false }, "terminal");
  }
  const base = state.tabs.filter((t) => !isShellTab(t));
  const shellTabs = shellIds.map(shellTabId);
  const target =
    activeShellId != null && shellIds.includes(activeShellId)
      ? shellTabId(activeShellId)
      : shellTabs[shellTabs.length - 1];
  return {
    ...state,
    open: true,
    terminalDocked: false,
    tabs: [...base, ...shellTabs],
    active: target,
  };
}

/** Drops closed shell tabs and promotes a pending "terminal" placeholder once a shell exists. */
export function reconcileShellTabs(state: SidePanelState, shellIds: number[]): SidePanelState {
  const alive = new Set(shellIds);
  let changed = false;
  const tabs: SideTabId[] = [];
  for (const tab of state.tabs) {
    if (tab === "terminal") {
      if (shellIds.length > 0) {
        const promoted = shellTabId(shellIds[shellIds.length - 1]);
        if (!tabs.includes(promoted)) tabs.push(promoted);
        changed = true;
      } else {
        tabs.push(tab);
      }
      continue;
    }
    const id = shellAgentId(tab);
    if (id !== null && !alive.has(id)) {
      changed = true;
      continue;
    }
    if (!tabs.includes(tab)) tabs.push(tab);
  }
  if (!changed) return state;
  let active = state.active;
  if (active === "terminal" && shellIds.length > 0) {
    active = shellTabId(shellIds[shellIds.length - 1]);
  } else if (active && !tabs.includes(active)) {
    active = tabs[tabs.length - 1] ?? null;
  }
  return { ...state, tabs, active };
}

/** Replaces a pending "terminal" placeholder with the real shell tab, or drops it if opening failed. */
export function resolveTerminalTab(state: SidePanelState, shellId: number | undefined): SidePanelState {
  if (shellId == null) {
    return closeTab(state, "terminal");
  }
  const target = shellTabId(shellId);
  const tabs: SideTabId[] = [];
  let replaced = false;
  for (const tab of state.tabs) {
    const next = tab === "terminal" ? target : tab;
    if (tab === "terminal") replaced = true;
    if (!tabs.includes(next)) tabs.push(next);
  }
  if (!replaced && !tabs.includes(target)) {
    tabs.push(target);
  }
  return {
    ...state,
    open: true,
    tabs,
    active: target,
    terminalDocked: false,
  };
}

export function pluginTabId(actionId: string): `plugin:${string}` {
  return `plugin:${actionId}`;
}

export function pluginActionId(tab: SideTabId | null): string | null {
  return tab?.startsWith("plugin:") ? tab.slice("plugin:".length) : null;
}

// Per-task state cache kept across task switches in memory.
const saved = new Map<number, SidePanelState>();

export function loadSidePanelState(task: number, hasLiveShell = false): SidePanelState {
  return saved.get(task) ?? initialSidePanelState(hasLiveShell);
}

export function saveSidePanelState(task: number, state: SidePanelState) {
  saved.set(task, state);
}

export function forgetSidePanelState(task: number) {
  saved.delete(task);
}

export type SidePanelRequest =
  | { type: "toggle-panel" }
  | { type: "open"; tab: SideTabId }
  | { type: "toggle"; tab: SideTabId };

const EVENT = "duolo:side-panel";
const pending = new Map<number, SidePanelRequest>();

export function requestSidePanel(task: number, req: SidePanelRequest) {
  pending.set(task, req);
  window.dispatchEvent(new CustomEvent(EVENT, { detail: task }));
}

export function useSidePanelRequests(task: number, handle: (req: SidePanelRequest) => void) {
  useEffect(() => {
    const take = () => {
      const req = pending.get(task);
      if (!req) return;
      pending.delete(task);
      handle(req);
    };
    take();
    const onEvent = (e: Event) => (e as CustomEvent<number>).detail === task && take();
    window.addEventListener(EVENT, onEvent);
    return () => window.removeEventListener(EVENT, onEvent);
  });
}
