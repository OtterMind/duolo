import { useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";

import { api, type LanExchangeView, type LanInviteView, type LanSnapshot } from "./api";

/** Returns true when an inbound LAN exchange requires human review in Pending or Peers. */
export function lanNeedsReview(exchange: LanExchangeView): boolean {
  if (exchange.direction !== "inbound") return false;
  if (exchange.triageStatus === "sent" || exchange.triageStatus === "dismissed") return false;
  return (
    exchange.kind === "ask" ||
    exchange.triageStatus === "running" ||
    exchange.triageStatus === "ready" ||
    exchange.triageStatus === "failed"
  );
}

/** Returns the count of actionable LAN items (incoming pair requests and exchanges needing review). */
export function lanPendingCount(lan: LanSnapshot | null | undefined): number {
  if (!lan || !Array.isArray(lan.incomingPairRequests) || !Array.isArray(lan.exchanges)) return 0;
  const computed = lan.incomingPairRequests.length + lan.exchanges.filter(lanNeedsReview).length;
  return Math.max(lan.pendingCount ?? 0, computed);
}

/** Returns the actionable LAN exchanges sorted oldest first. */
export function lanPendingExchanges(lan: LanSnapshot | null | undefined): LanExchangeView[] {
  if (!lan || !Array.isArray(lan.exchanges)) return [];
  return [...lan.exchanges].filter(lanNeedsReview).sort((a, b) => a.createdAt - b.createdAt);
}

interface LanStoreState {
  lan: LanSnapshot | null;
  loading: boolean;
}

let state: LanStoreState = { lan: null, loading: false };
const listeners = new Set<() => void>();
let requestSeq = 0;
let stopEvents: (() => void) | null = null;

function emit() {
  for (const listener of listeners) listener();
}

/** Updates the cached LAN snapshot immediately from an authoritative IPC response. */
export function applyLanSnapshot(next: LanSnapshot): LanSnapshot {
  // Invalidate any older in-flight fetch so stale status never overwrites a newer mutation.
  requestSeq++;
  state = { lan: next, loading: false };
  emit();
  return next;
}

/** Updates or inserts a single exchange in the cached snapshot and refreshes counts in the background. */
export function applyLanExchange(exchange: LanExchangeView): LanExchangeView {
  if (!state.lan) {
    void refreshLan();
    return exchange;
  }
  const idx = state.lan.exchanges.findIndex((e) => e.exchangeId === exchange.exchangeId);
  const exchanges =
    idx >= 0
      ? state.lan.exchanges.map((e, i) => (i === idx ? exchange : e))
      : [...state.lan.exchanges, exchange];
  const pendingCount = state.lan.incomingPairRequests.length + exchanges.filter(lanNeedsReview).length;
  state = { ...state, lan: { ...state.lan, exchanges, pendingCount } };
  emit();
  return exchange;
}

/** Stores a newly created invite in the cached snapshot. */
export function applyLanInvite(invite: LanInviteView): LanInviteView {
  if (!state.lan) {
    void refreshLan();
    return invite;
  }
  state = { ...state, lan: { ...state.lan, activeInvite: invite } };
  emit();
  return invite;
}

function isLanSnapshot(value: unknown): value is LanSnapshot {
  return (
    !!value &&
    typeof value === "object" &&
    Array.isArray((value as LanSnapshot).peers) &&
    Array.isArray((value as LanSnapshot).incomingPairRequests) &&
    Array.isArray((value as LanSnapshot).exchanges)
  );
}

/** Fetches the latest LAN snapshot from the backend. */
export async function refreshLan(): Promise<LanSnapshot | null> {
  const seq = ++requestSeq;
  if (!state.lan && !state.loading) {
    state = { ...state, loading: true };
    emit();
  }
  try {
    const snap = await api.lanStatus();
    if (seq === requestSeq) {
      state = { lan: isLanSnapshot(snap) ? snap : state.lan, loading: false };
      emit();
    }
    return state.lan;
  } catch {
    if (seq === requestSeq) {
      state = { ...state, loading: false };
      emit();
    }
    return state.lan;
  }
}

function safeListenLan(): Promise<() => void> {
  try {
    return listen("lan-updated", () => {
      if (stopEvents) void refreshLan();
    }).catch(() => () => {});
  } catch {
    return Promise.resolve(() => {});
  }
}

function ensureSubscribed() {
  if (stopEvents) return;
  let active = true;
  const unlistenPromise = safeListenLan();
  const onReconnect = () => {
    if (active) void refreshLan();
  };
  const onFocus = () => {
    if (active && state.lan?.enabled) void refreshLan();
  };
  window.addEventListener("duolo:reconnected", onReconnect);
  window.addEventListener("focus", onFocus);
  queueMicrotask(() => {
    if (active) void refreshLan();
  });

  stopEvents = () => {
    active = false;
    window.removeEventListener("duolo:reconnected", onReconnect);
    window.removeEventListener("focus", onFocus);
    void unlistenPromise
      .then((unlisten) => {
        try {
          unlisten();
        } catch {
          // Ignore synchronous unlisten failures when Tauri event internals are absent in tests.
        }
      })
      .catch(() => {});
    stopEvents = null;
  };
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  ensureSubscribed();
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) stopEvents?.();
  };
}

function getSnapshot(): LanStoreState {
  return state;
}

/** Subscribes to live LAN state updates driven by `"lan-updated"` events. */
export function useLan(): LanStoreState & { refresh: () => Promise<LanSnapshot | null> } {
  const snap = useSyncExternalStore(subscribe, getSnapshot);
  return { ...snap, refresh: refreshLan };
}

/** Resets store state (for isolated unit tests). */
export function resetLanStoreForTests() {
  stopEvents?.();
  requestSeq = 0;
  state = { lan: null, loading: false };
}
