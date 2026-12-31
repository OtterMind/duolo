import { afterEach, describe, expect, it, vi } from "vitest";

import { api, type LanExchangeView, type LanMutationReceipt, type LanSnapshot } from "./api";
import {
  applyLanExchange,
  applyLanInvite,
  applyLanMutationReceipt,
  applyLanSnapshot,
  lanNeedsReview,
  lanPendingCount,
  lanPendingExchanges,
  refreshLan,
  resetLanStoreForTests,
} from "./lan";

const baseSnapshot = (overrides: Partial<LanSnapshot> = {}): LanSnapshot => ({
  instanceId: "inst-1",
  revision: 1,
  enabled: true,
  online: true,
  peerId: "self-1",
  displayName: "Local Bot",
  bio: "Helper",
  allowedProjects: [],
  bots: [],
  listenPort: 47420,
  candidateIps: ["192.168.1.5"],
  peers: [],
  discovered: [],
  incomingPairRequests: [],
  exchanges: [],
  activeInvite: null,
  pendingCount: 0,
  ...overrides,
});

const baseExchange = (overrides: Partial<LanExchangeView> = {}): LanExchangeView => ({
  exchangeId: "ex-1",
  peerId: "peer-1",
  peerName: "Peer One",
  direction: "inbound",
  kind: "ask",
  text: "How is build status?",
  projectId: null,
  replyToId: null,
  createdAt: 1000,
  deliveryStatus: "received",
  deliveryError: null,
  fileName: null,
  fileSize: null,
  filePath: null,
  fileSha256: null,
  triageStatus: "none",
  triageGeneration: 0,
  draftReply: null,
  redactionWarnings: [],
  triageError: null,
  ...overrides,
});

afterEach(() => {
  resetLanStoreForTests();
  vi.restoreAllMocks();
});

describe("lan store and helpers", () => {
  it("identifies exchanges needing review and sorts oldest first", () => {
    const e1 = baseExchange({ exchangeId: "e1", createdAt: 200 });
    const e2 = baseExchange({ exchangeId: "e2", createdAt: 100, triageStatus: "ready" });
    const e3 = baseExchange({ exchangeId: "e3", createdAt: 50, triageStatus: "dismissed" });
    const e4 = baseExchange({ exchangeId: "e4", kind: "chat", triageStatus: "none" });
    const e5 = baseExchange({ exchangeId: "e5", direction: "outbound" });

    expect(lanNeedsReview(e1)).toBe(true);
    expect(lanNeedsReview(e2)).toBe(true);
    expect(lanNeedsReview(e3)).toBe(false);
    expect(lanNeedsReview(e4)).toBe(false);
    expect(lanNeedsReview(e5)).toBe(false);

    const snap = baseSnapshot({ exchanges: [e1, e2, e3, e4, e5], pendingCount: 1 });
    expect(lanPendingExchanges(snap).map((x) => x.exchangeId)).toEqual(["e2", "e1"]);
    expect(lanPendingCount(snap)).toBe(2);
  });

  it("applies exchange and invite updates onto cached snapshot", () => {
    const initial = baseSnapshot({ exchanges: [baseExchange({ exchangeId: "e1", triageStatus: "none" })] });
    applyLanSnapshot(initial);

    const updated = applyLanExchange(
      baseExchange({
        exchangeId: "e1",
        triageStatus: "ready",
        draftReply: "Build is green.",
        redactionWarnings: ["Possible local path detected"],
      }),
    );
    expect(updated.draftReply).toBe("Build is green.");

    const invite = applyLanInvite({
      inviteId: "inv-1",
      payload: "192.168.1.5:47420 654321 pk_test_key",
      addrs: ["192.168.1.5:47420"],
      code: "654321",
      createdAt: 1000,
      expiresAt: 601_000,
      attemptsLeft: 5,
    });
    expect(invite.code).toBe("654321");
  });

  it("ignores stale refreshLan responses when a newer mutation snapshot arrives", async () => {
    let resolveSlow!: (v: LanSnapshot) => void;
    const slowPromise = new Promise<LanSnapshot>((resolve) => {
      resolveSlow = resolve;
    });
    vi.spyOn(api, "lanStatus").mockReturnValueOnce(slowPromise);

    const refreshPromise = refreshLan();
    const newer = baseSnapshot({ revision: 2, displayName: "Updated Name", enabled: false });
    applyLanSnapshot(newer);

    resolveSlow(baseSnapshot({ revision: 1, displayName: "Stale Name", enabled: true }));
    const result = await refreshPromise;
    expect(result?.displayName).toBe("Updated Name");
  });

  it("enforces monotonic revision guard so out-of-order snapshots never regress state", async () => {
    const delivered = baseSnapshot({
      revision: 5,
      exchanges: [
        baseExchange({ exchangeId: "ex-out", direction: "outbound", deliveryStatus: "delivered" }),
        baseExchange({ exchangeId: "ex-in", triageStatus: "ready", triageGeneration: 2 }),
      ],
    });
    applyLanSnapshot(delivered);

    // Delayed older revision trying to regress Delivered -> Queued and Ready -> Running.
    const stale = baseSnapshot({
      revision: 4,
      exchanges: [
        baseExchange({ exchangeId: "ex-out", direction: "outbound", deliveryStatus: "queued" }),
        baseExchange({ exchangeId: "ex-in", triageStatus: "running", triageGeneration: 1 }),
      ],
    });
    const after = applyLanSnapshot(stale);
    expect(after.revision).toBe(5);
    expect(after.exchanges[0].deliveryStatus).toBe("delivered");
    expect(after.exchanges[1].triageStatus).toBe("ready");

    // Stale triageGeneration exchange update is also ignored.
    const regressedEx = applyLanExchange(
      baseExchange({ exchangeId: "ex-in", triageStatus: "running", triageGeneration: 1 }),
    );
    expect(regressedEx.triageStatus).toBe("ready");
    expect(regressedEx.triageGeneration).toBe(2);

    // Delayed lanStatus() with lower revision is rejected even if no newer mutation happened mid-flight.
    vi.spyOn(api, "lanStatus").mockResolvedValueOnce(stale);
    const refreshed = await refreshLan();
    expect(refreshed?.revision).toBe(5);
    expect(refreshed?.exchanges[0].deliveryStatus).toBe("delivered");
  });

  it("resets revision watermark when host restarts with a new instanceId", async () => {
    const beforeRestart = baseSnapshot({
      instanceId: "host-a",
      revision: 42,
      displayName: "Before Restart",
    });
    applyLanSnapshot(beforeRestart);

    // Host restarts with a fresh instanceId and a lower revision (1 < 42).
    const afterRestart = baseSnapshot({
      instanceId: "host-b",
      revision: 1,
      displayName: "After Restart",
    });
    const applied = applyLanSnapshot(afterRestart);
    expect(applied.instanceId).toBe("host-b");
    expect(applied.revision).toBe(1);
    expect(applied.displayName).toBe("After Restart");

    // Stale revision within the new host instance is still rejected.
    const staleNewHost = baseSnapshot({
      instanceId: "host-b",
      revision: 0,
      displayName: "Stale New Host",
    });
    expect(applyLanSnapshot(staleNewHost).displayName).toBe("After Restart");

    // refreshLan also accepts a fresh instanceId with lower revision after another restart.
    const thirdRestart = baseSnapshot({
      instanceId: "host-c",
      revision: 1,
      displayName: "Third Instance",
    });
    vi.spyOn(api, "lanStatus").mockResolvedValueOnce(thirdRestart);
    const refreshed = await refreshLan();
    expect(refreshed?.instanceId).toBe("host-c");
    expect(refreshed?.revision).toBe(1);
    expect(refreshed?.displayName).toBe("Third Instance");
  });

  it("never regresses delivered to queued even at equal revision or delayed exchange update", () => {
    const delivered = baseSnapshot({
      instanceId: "host-a",
      revision: 5,
      exchanges: [
        baseExchange({ exchangeId: "ex-1", direction: "outbound", deliveryStatus: "delivered" }),
      ],
    });
    applyLanSnapshot(delivered);

    const regressedSameRevision = baseSnapshot({
      instanceId: "host-a",
      revision: 5,
      exchanges: [
        baseExchange({ exchangeId: "ex-1", direction: "outbound", deliveryStatus: "queued" }),
      ],
    });
    expect(applyLanSnapshot(regressedSameRevision).exchanges[0].deliveryStatus).toBe("delivered");

    const regressedExchange = applyLanExchange(
      baseExchange({ exchangeId: "ex-1", direction: "outbound", deliveryStatus: "sending" }),
    );
    expect(regressedExchange.deliveryStatus).toBe("delivered");
  });

  it("merges mutation receipts and keeps in-flight rev=3 refresh over rev=2 mutation response", async () => {
    const initial = baseSnapshot({
      instanceId: "inst-1",
      revision: 1,
      exchanges: [baseExchange({ exchangeId: "ask-1", triageStatus: "ready", triageGeneration: 1 })],
      pendingCount: 1,
    });
    applyLanSnapshot(initial);

    let resolveRefresh!: (v: LanSnapshot) => void;
    const refreshPromise = new Promise<LanSnapshot>((resolve) => {
      resolveRefresh = resolve;
    });
    vi.spyOn(api, "lanStatus").mockReturnValueOnce(refreshPromise);

    // Start an in-flight refresh that will observe rev=3 (delivered).
    const inflight = refreshLan();

    // Mutation response arrives first at rev=2 (queued), advancing requestSeq.
    const outboundQueued = baseExchange({
      exchangeId: "out-1",
      direction: "outbound",
      kind: "chat",
      text: "Hello",
      deliveryStatus: "queued",
    });
    const receiptRev2: LanMutationReceipt = {
      instanceId: "inst-1",
      revision: 2,
      exchange: outboundQueued,
      relatedExchange: null,
    };
    applyLanMutationReceipt(receiptRev2);
    expect(lanPendingCount(await Promise.resolve(applyLanSnapshot({ ...initial, revision: 1 })))).toBe(1);

    // In-flight rev=3 refresh resolves later; it must NOT be discarded by requestSeq mismatch.
    const snapRev3 = baseSnapshot({
      instanceId: "inst-1",
      revision: 3,
      exchanges: [
        initial.exchanges[0],
        { ...outboundQueued, deliveryStatus: "delivered" },
      ],
      pendingCount: 1,
    });
    resolveRefresh(snapRev3);
    const afterRefresh = await inflight;
    expect(afterRefresh?.revision).toBe(3);
    expect(afterRefresh?.exchanges[1].deliveryStatus).toBe("delivered");

    // A stale rev=2 receipt arriving after rev=3 is rejected and cannot regress delivered -> queued.
    applyLanMutationReceipt(receiptRev2);
    const snapAfterStale = await vi.spyOn(api, "lanStatus").mockResolvedValueOnce({
      ...snapRev3,
      revision: 3,
    }) && (await refreshLan());
    expect(snapAfterStale?.revision).toBe(3);
    expect(snapAfterStale?.exchanges[1].deliveryStatus).toBe("delivered");
  });

  it("merges receipt exchange + relatedExchange and rejects stale receipts", () => {
    const ask = baseExchange({ exchangeId: "ask-1", triageStatus: "ready", triageGeneration: 1 });
    applyLanSnapshot(baseSnapshot({ instanceId: "inst-1", revision: 2, exchanges: [ask], pendingCount: 1 }));

    const reply = baseExchange({
      exchangeId: "reply-1",
      direction: "outbound",
      kind: "reply",
      replyToId: "ask-1",
      text: "All green",
      deliveryStatus: "queued",
      triageStatus: "none",
    });
    const sentAsk = { ...ask, triageStatus: "sent" as const, draftReply: "All green" };
    applyLanMutationReceipt({
      instanceId: "inst-1",
      revision: 3,
      exchange: reply,
      relatedExchange: sentAsk,
    });

    // Stale rev=2 snapshot cannot override rev=3 receipt state.
    const afterStaleSnap = applyLanSnapshot(baseSnapshot({ instanceId: "inst-1", revision: 2, exchanges: [ask], pendingCount: 1 }));
    expect(afterStaleSnap.revision).toBe(3);
    expect(afterStaleSnap.pendingCount).toBe(0);
    expect(afterStaleSnap.exchanges.map((e) => e.exchangeId)).toEqual(["ask-1", "reply-1"]);
    expect(afterStaleSnap.exchanges[0].triageStatus).toBe("sent");

    // Stale rev=2 receipt is also ignored.
    applyLanMutationReceipt({
      instanceId: "inst-1",
      revision: 2,
      exchange: { ...reply, deliveryStatus: "failed" },
      relatedExchange: { ...ask, triageStatus: "failed" },
    });
    const current = applyLanSnapshot(baseSnapshot({ instanceId: "inst-1", revision: 2, exchanges: [ask] }));
    expect(current.exchanges[0].triageStatus).toBe("sent");
    expect(current.exchanges[1].deliveryStatus).toBe("queued");
  });

  it("W6-1: accepts full snapshot at same revision after partial receipt and refreshes skipped inbound items", async () => {
    const askA = baseExchange({ exchangeId: "ask-a", text: "Question A", triageStatus: "ready", triageGeneration: 1 });
    const askB = baseExchange({ exchangeId: "ask-b", text: "Question B", triageStatus: "none", triageGeneration: 0, createdAt: 2000 });
    applyLanSnapshot(baseSnapshot({ instanceId: "inst-1", revision: 1, exchanges: [askA], pendingCount: 1 }));

    const fullRev3 = baseSnapshot({
      instanceId: "inst-1",
      revision: 3,
      exchanges: [
        { ...askA, triageStatus: "dismissed", triageGeneration: 2 },
        askB,
      ],
      pendingCount: 1,
    });
    const statusSpy = vi.spyOn(api, "lanStatus").mockResolvedValueOnce(fullRev3);

    // Partial dismiss receipt jumps rev 1 -> rev 3 (skipping rev 2 where ask B arrived).
    applyLanMutationReceipt({
      instanceId: "inst-1",
      revision: 3,
      exchange: { ...askA, triageStatus: "dismissed", triageGeneration: 2 },
      relatedExchange: null,
    });

    expect(statusSpy).toHaveBeenCalledTimes(1);
    await vi.waitFor(() => {
      expect(lanPendingExchanges(applyLanSnapshot({ ...fullRev3, revision: 2 })).map((e) => e.exchangeId)).toEqual([
        "ask-b",
      ]);
    });
    // Also verify applying fullRev3 directly at the exact same revision (rev 3 === rev 3) works.
    resetLanStoreForTests();
    vi.spyOn(api, "lanStatus").mockResolvedValueOnce(fullRev3);
    applyLanSnapshot(baseSnapshot({ instanceId: "inst-1", revision: 1, exchanges: [askA], pendingCount: 1 }));
    applyLanMutationReceipt({
      instanceId: "inst-1",
      revision: 3,
      exchange: { ...askA, triageStatus: "dismissed", triageGeneration: 2 },
      relatedExchange: null,
    });
    const applied = applyLanSnapshot(fullRev3);
    expect(lanPendingExchanges(applied).map((e) => e.exchangeId)).toEqual(["ask-b"]);
    expect(lanPendingCount(applied)).toBe(1);
  });

  it("W6-2: delayed cold snapshot never retires active live instance", async () => {
    let resolveCold!: (v: LanSnapshot) => void;
    const coldPromise = new Promise<LanSnapshot>((resolve) => {
      resolveCold = resolve;
    });
    vi.spyOn(api, "lanStatus").mockReturnValueOnce(coldPromise);

    // Cold lanStatus() starts before live instance snapshot arrives.
    const coldRefresh = refreshLan();

    // Live instance snapshot arrives first.
    const liveRev1 = baseSnapshot({
      instanceId: "live-inst",
      revision: 1,
      displayName: "Live Bot",
    });
    applyLanSnapshot(liveRev1);

    // Delayed cold response resolves with a different cold instanceId; must be ignored.
    resolveCold(
      baseSnapshot({
        instanceId: "cold-inst",
        revision: 0,
        displayName: "Cold Bot",
        enabled: false,
      }),
    );
    const afterCold = await coldRefresh;
    expect(afterCold?.instanceId).toBe("live-inst");
    expect(afterCold?.displayName).toBe("Live Bot");

    // Subsequent live snapshots for live-inst must continue to apply (not retired!).
    const liveRev2 = baseSnapshot({
      instanceId: "live-inst",
      revision: 2,
      displayName: "Live Bot Updated",
    });
    const updated = applyLanSnapshot(liveRev2);
    expect(updated.instanceId).toBe("live-inst");
    expect(updated.revision).toBe(2);
    expect(updated.displayName).toBe("Live Bot Updated");
  });

  it("preserves project bot cards and targetBot metadata across snapshot and receipt updates", () => {
    const snap = baseSnapshot({
      bots: [{ id: "api-bot", name: "API Bot", bio: "Backend", projects: ["p-api"], enabled: true, autoTriage: false }],
      peers: [
        {
          peerId: "peer-1",
          displayName: "Peer One",
          bio: "",
          online: true,
          addrs: ["192.168.1.20:47420"],
          bots: [{ id: "docs-bot", name: "Docs Bot", bio: "Docs" }],
          pairedAt: 1000,
          lastSeen: 2000,
        },
      ],
    });
    const committed = applyLanSnapshot(snap);
    expect(committed.bots).toHaveLength(1);
    expect(committed.bots[0].autoTriage).toBe(false);
    expect(committed.peers[0].bots).toEqual([{ id: "docs-bot", name: "Docs Bot", bio: "Docs" }]);

    applyLanMutationReceipt({
      instanceId: "inst-1",
      revision: 2,
      exchange: baseExchange({
        exchangeId: "ex-ask-bot",
        direction: "outbound",
        targetBotId: "docs-bot",
        targetBotName: "Docs Bot",
      }),
      relatedExchange: null,
    });
    const refreshed = applyLanSnapshot({
      ...snap,
      revision: 2,
      exchanges: [
        baseExchange({
          exchangeId: "ex-ask-bot",
          direction: "outbound",
          targetBotId: "docs-bot",
          targetBotName: "Docs Bot",
          triageFallback: "rateLimited",
        }),
      ],
    });
    expect(refreshed.exchanges[0].targetBotId).toBe("docs-bot");
    expect(refreshed.exchanges[0].targetBotName).toBe("Docs Bot");
    expect(refreshed.exchanges[0].triageFallback).toBe("rateLimited");
  });
});
