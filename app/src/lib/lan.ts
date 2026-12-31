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
  error: unknown | null;
}

export interface LanDraftEntry {
  text: string;
  dirty: boolean;
}

let state: LanStoreState = { lan: null, loading: false, error: null };
const listeners = new Set<() => void>();
const exchangeDrafts = new Map<string, LanDraftEntry>();
let requestSeq = 0;
let stopEvents: (() => void) | null = null;

function emit() {
  for (const listener of listeners) listener();
}

export function getLanDraft(exchangeId: string): LanDraftEntry | undefined {
  return exchangeDrafts.get(exchangeId);
}

export function setLanDraft(exchangeId: string, text: string, dirty: boolean) {
  exchangeDrafts.set(exchangeId, { text, dirty });
}

export function clearLanDraft(exchangeId: string) {
  exchangeDrafts.delete(exchangeId);
}

function hasDeliveryRegression(next: LanSnapshot, current: LanSnapshot): boolean {
  if (current.instanceId && next.instanceId && current.instanceId !== next.instanceId) {
    return false;
  }
  const currentById = new Map(current.exchanges.map((ex) => [ex.exchangeId, ex]));
  return next.exchanges.some((ex) => {
    const prev = currentById.get(ex.exchangeId);
    return (
      prev?.deliveryStatus === "delivered" &&
      (ex.deliveryStatus === "queued" || ex.deliveryStatus === "sending")
    );
  });
}

function isStaleSnapshot(next: LanSnapshot, current: LanSnapshot | null): boolean {
  if (!current) return false;
  // Reset the revision watermark when the host restarts with a fresh instanceId.
  if (current.instanceId && next.instanceId && current.instanceId !== next.instanceId) {
    return false;
  }
  if (
    typeof current.revision === "number" &&
    typeof next.revision === "number" &&
    next.revision < current.revision
  ) {
    return true;
  }
  return hasDeliveryRegression(next, current);
}

/** Updates the cached LAN snapshot immediately from an authoritative IPC response. */
export function applyLanSnapshot(next: LanSnapshot): LanSnapshot {
  if (isStaleSnapshot(next, state.lan)) {
    return state.lan!;
  }
  requestSeq++;
  state = { lan: next, loading: false, error: null };
  emit();
  return next;
}

export function applyLanExchange(exchange: LanExchangeView): LanExchangeView {
  requestSeq++;
  if (!state.lan) {
    void refreshLan();
    return exchange;
  }
  const idx = state.lan.exchanges.findIndex((e) => e.exchangeId === exchange.exchangeId);
  const existing = idx >= 0 ? state.lan.exchanges[idx] : undefined;
  if (
    existing &&
    typeof existing.triageGeneration === "number" &&
    typeof exchange.triageGeneration === "number" &&
    exchange.triageGeneration < existing.triageGeneration
  ) {
    return existing;
  }
  if (
    existing?.deliveryStatus === "delivered" &&
    (exchange.deliveryStatus === "queued" || exchange.deliveryStatus === "sending")
  ) {
    return existing;
  }
  const exchanges =
    idx >= 0
      ? state.lan.exchanges.map((e, i) => (i === idx ? exchange : e))
      : [...state.lan.exchanges, exchange];
  const pendingCount = state.lan.incomingPairRequests.length + exchanges.filter(lanNeedsReview).length;
  state = { ...state, lan: { ...state.lan, exchanges, pendingCount } };
  emit();
  return exchange;
}

export function applyLanInvite(invite: LanInviteView): LanInviteView {
  requestSeq++;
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

export async function refreshLan(): Promise<LanSnapshot | null> {
  const seq = ++requestSeq;
  if (!state.lan && !state.loading) {
    state = { ...state, loading: true, error: null };
    emit();
  }
  try {
    const snap = await api.lanStatus();
    if (seq === requestSeq) {
      const next = isLanSnapshot(snap) && !isStaleSnapshot(snap, state.lan) ? snap : state.lan;
      state = { lan: next, loading: false, error: null };
      emit();
    }
    return state.lan;
  } catch (err) {
    if (seq === requestSeq) {
      state = { ...state, loading: false, error: err };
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

export function resetLanStoreForTests() {
  stopEvents?.();
  requestSeq = 0;
  exchangeDrafts.clear();
  state = { lan: null, loading: false, error: null };
}
