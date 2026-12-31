import { useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";

import {
  api,
  type LanExchangeView,
  type LanInviteView,
  type LanMutationReceipt,
  type LanSnapshot,
} from "./api";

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
const retiredInstances = new Set<string>();
let requestSeq = 0;
let latestAcceptedSeq = 0;
let lastFullRevision: number | null = null;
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

type VersionRelation = "new_instance" | "newer" | "equal" | "stale";

function compareLanVersion(
  nextInstanceId: string | undefined,
  nextRevision: number | undefined,
  current: LanSnapshot | null,
): VersionRelation {
  if (!current) return "newer";
  if (nextInstanceId && retiredInstances.has(nextInstanceId)) {
    return "stale";
  }
  // Reset the revision watermark when the host restarts with a fresh instanceId.
  if (current.instanceId && nextInstanceId && current.instanceId !== nextInstanceId) {
    return "new_instance";
  }
  if (typeof current.revision === "number" && typeof nextRevision === "number") {
    if (nextRevision > current.revision) return "newer";
    if (nextRevision === current.revision) return "equal";
    return "stale";
  }
  return "newer";
}

function isStaleExchangeUpdate(
  existing: LanExchangeView | undefined,
  incoming: LanExchangeView,
): boolean {
  if (!existing) return false;
  if (
    typeof existing.triageGeneration === "number" &&
    typeof incoming.triageGeneration === "number" &&
    incoming.triageGeneration < existing.triageGeneration
  ) {
    return true;
  }
  if (
    existing.deliveryStatus === "delivered" &&
    (incoming.deliveryStatus === "queued" || incoming.deliveryStatus === "sending")
  ) {
    return true;
  }
  return false;
}

function isStaleSnapshot(next: LanSnapshot, current: LanSnapshot | null): boolean {
  const rel = compareLanVersion(next.instanceId, next.revision, current);
  if (rel === "stale") {
    return true;
  }
  if (rel === "new_instance") {
    return false;
  }
  if (rel === "equal") {
    const hasUnflushedPartialRevision =
      typeof next.revision === "number" && (lastFullRevision === null || next.revision > lastFullRevision);
    if (!hasUnflushedPartialRevision) {
      return true;
    }
  }
  return current ? hasDeliveryRegression(next, current) : false;
}

function canAcceptRefreshSnapshot(
  next: LanSnapshot,
  seq: number,
  current: LanSnapshot | null,
): boolean {
  if (isStaleSnapshot(next, current)) {
    return false;
  }
  if (
    current &&
    current.instanceId &&
    next.instanceId &&
    current.instanceId !== next.instanceId &&
    seq < latestAcceptedSeq
  ) {
    return false;
  }
  return true;
}

function commitLanSnapshot(next: LanSnapshot, sourceSeq?: number): LanSnapshot {
  if (isStaleSnapshot(next, state.lan)) {
    return state.lan!;
  }
  if (state.lan?.instanceId && next.instanceId && state.lan.instanceId !== next.instanceId) {
    retiredInstances.add(state.lan.instanceId);
  }
  if (sourceSeq === undefined) {
    const seq = ++requestSeq;
    latestAcceptedSeq = seq;
  } else {
    latestAcceptedSeq = Math.max(latestAcceptedSeq, sourceSeq);
  }
  lastFullRevision = typeof next.revision === "number" ? next.revision : null;
  state = { lan: next, loading: false, error: null };
  emit();
  return next;
}

/** Updates the cached LAN snapshot immediately from an authoritative IPC response. */
export function applyLanSnapshot(next: LanSnapshot): LanSnapshot {
  return commitLanSnapshot(next);
}

/** Merges a compact versioned mutation receipt into the cached LAN snapshot. */
export function applyLanMutationReceipt(receipt: LanMutationReceipt): LanMutationReceipt {
  if (!state.lan) {
    void refreshLan();
    return receipt;
  }
  const rel = compareLanVersion(receipt.instanceId, receipt.revision, state.lan);
  if (rel === "stale") {
    return receipt;
  }
  if (rel === "new_instance") {
    if (state.lan.instanceId) {
      retiredInstances.add(state.lan.instanceId);
    }
    // A fresh host instance may have new peers, keys, or config; fetch the full snapshot.
    void refreshLan();
    return receipt;
  }

  const updates = receipt.relatedExchange
    ? [receipt.exchange, receipt.relatedExchange]
    : [receipt.exchange];
  const nextById = new Map(state.lan.exchanges.map((ex) => [ex.exchangeId, ex]));
  let changed = false;
  for (const incoming of updates) {
    const existing = nextById.get(incoming.exchangeId);
    if (isStaleExchangeUpdate(existing, incoming)) {
      continue;
    }
    nextById.set(incoming.exchangeId, incoming);
    changed = true;
  }

  if (!changed && rel === "equal") {
    return receipt;
  }

  // Preserve existing order while updating in place and appending newly created exchanges.
  const seenIds = new Set<string>();
  const exchanges = state.lan.exchanges.map((ex) => {
    seenIds.add(ex.exchangeId);
    return nextById.get(ex.exchangeId) ?? ex;
  });
  for (const incoming of updates) {
    if (!seenIds.has(incoming.exchangeId) && nextById.has(incoming.exchangeId)) {
      exchanges.push(nextById.get(incoming.exchangeId)!);
      seenIds.add(incoming.exchangeId);
    }
  }

  const pendingCount =
    state.lan.incomingPairRequests.length + exchanges.filter(lanNeedsReview).length;
  const seq = ++requestSeq;
  latestAcceptedSeq = seq;
  const nextRevision = Math.max(state.lan.revision, receipt.revision);
  state = {
    lan: {
      ...state.lan,
      instanceId: receipt.instanceId || state.lan.instanceId,
      revision: nextRevision,
      exchanges,
      pendingCount,
    },
    loading: false,
    error: null,
  };
  emit();
  if (lastFullRevision !== null && receipt.revision > lastFullRevision + 1) {
    void refreshLan();
  }
  return receipt;
}

export function applyLanExchange(exchange: LanExchangeView): LanExchangeView {
  const seq = ++requestSeq;
  latestAcceptedSeq = seq;
  if (!state.lan) {
    void refreshLan();
    return exchange;
  }
  const idx = state.lan.exchanges.findIndex((e) => e.exchangeId === exchange.exchangeId);
  const existing = idx >= 0 ? state.lan.exchanges[idx] : undefined;
  if (isStaleExchangeUpdate(existing, exchange)) {
    return existing!;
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
  const seq = ++requestSeq;
  latestAcceptedSeq = seq;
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
    if (isLanSnapshot(snap)) {
      // Within the same instance, accept any strictly newer revision (or full snapshot
      // catching up to a partial receipt) regardless of requestSeq. Across different
      // instances, require seq >= latestAcceptedSeq so stale cold responses never retire
      // an active live instance.
      if (canAcceptRefreshSnapshot(snap, seq, state.lan)) {
        commitLanSnapshot(snap, seq);
      } else if (seq === requestSeq && (state.loading || state.error !== null)) {
        state = { ...state, loading: false, error: null };
        emit();
      }
    } else if (seq === requestSeq && state.loading) {
      state = { ...state, loading: false };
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
  latestAcceptedSeq = 0;
  lastFullRevision = null;
  exchangeDrafts.clear();
  retiredInstances.clear();
  state = { lan: null, loading: false, error: null };
}
