// Duolo Bot's side panel: whether it is open and which tab shows. One small store so the chat's entry, the toolbar
// button, ⌘⇧Y and ⌘K all drive the same panel. The open state is remembered across restarts (a per-viewer convenience).
import { useSyncExternalStore } from "react";

export type BotPanelTab = "pending" | "team" | "can";

interface PanelState {
  open: boolean;
  tab: BotPanelTab;
}

const KEY = "duolo.botPanel";
const TABS: BotPanelTab[] = ["pending", "team", "can"];
const listeners = new Set<() => void>();
let state: PanelState = read();

function read(): PanelState {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "null");
    if (saved && typeof saved.open === "boolean" && TABS.includes(saved.tab)) return saved;
  } catch {
    // Storage unavailable or unreadable: start closed.
  }
  return { open: false, tab: "pending" };
}

function set(next: PanelState) {
  state = next;
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // Not remembered this time; the panel still works.
  }
  for (const listener of listeners) listener();
}

/** Open the panel on a tab. */
export function showBotPanel(tab: BotPanelTab) {
  set({ open: true, tab });
}

export function closeBotPanel() {
  set({ ...state, open: false });
}

/** ⌘⇧Y and the toolbar button: open on "waiting for you", or close. */
export function toggleBotPanel() {
  set(state.open ? { ...state, open: false } : { open: true, tab: "pending" });
}

export function useBotPanel(): PanelState {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => state,
  );
}

// Pending items already seen in this run, so only new ones open the panel by themselves.
const seen = new Set<string>();

/** Records `keys` as seen; true when one of them is new. */
export function noticeNew(keys: string[]): boolean {
  let fresh = false;
  for (const key of keys) {
    if (!seen.has(key)) {
      seen.add(key);
      fresh = true;
    }
  }
  return fresh;
}
