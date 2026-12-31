import { afterEach, describe, expect, it, vi } from "vitest";

import { api, type LanExchangeView, type LanSnapshot } from "./api";
import {
  applyLanExchange,
  applyLanInvite,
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
      qrSvg: "<svg/>",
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
});
