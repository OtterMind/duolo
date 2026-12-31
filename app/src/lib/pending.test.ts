import { describe, expect, it } from "vitest";

import behavior from "../../../mobile/contract/behavior.json";
import type { BotAsk, LanExchangeView, LanPairRequestView, LanSnapshot, Plan, Task } from "./api";
import { pendingItems } from "./pending";

// The same cases the phones test (mobile/contract/behavior.json, `pending`).
const contract = behavior.pending as { cases: { name: string; plans: CasePlan[]; tasks: CaseTask[]; ask?: BotAsk; out: string[] }[] };

interface CasePlan {
  id: number;
  status: Plan["status"];
  createdAt: number;
  direct?: boolean;
  items: { created: number | null }[];
}
interface CaseTask {
  id: number;
  prompt?: boolean;
  /** Waits with only its screen to answer from. */
  screen?: boolean;
  findings?: { open: boolean; fixed: boolean; looked?: boolean }[];
}

const plan = (p: CasePlan) =>
  ({ ...p, title: `Plan ${p.id}`, direct: p.direct ?? false, automations: [], actions: [], agreement: null, conflicts: [], decidedAt: null }) as unknown as Plan;
const task = (t: CaseTask) =>
  ({
    id: t.id,
    title: `Task ${t.id}`,
    plan: null,
    state: t.prompt || t.screen ? "needs_you" : "written",
    waiting: t.prompt ? { seq: 1, question: "Keep it?", detail: "", options: ["Yes", "No"] } : null,
    review: t.findings
      ? { findings: t.findings.map((f) => ({ open: f.open, reply: { fixed: f.fixed, note: "" }, looked: f.looked ?? false })) }
      : null,
  }) as unknown as Task;

const pairReq = (requestId: string, createdAt: number): LanPairRequestView => ({
  requestId,
  peerId: `peer-${requestId}`,
  displayName: `Peer ${requestId}`,
  bio: "",
  addr: "192.168.1.20:47420",
  sasCode: "123456",
  createdAt,
  expiresAt: createdAt + 600_000,
});

const exchange = (overrides: Partial<LanExchangeView>): LanExchangeView => ({
  exchangeId: "ex-1",
  peerId: "peer-1",
  peerName: "Peer One",
  direction: "inbound",
  kind: "ask",
  text: "What tests exist?",
  projectId: "proj-a",
  replyToId: null,
  createdAt: 100,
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

const lanSnapshot = (overrides: Partial<LanSnapshot>): LanSnapshot => ({
  revision: 1,
  enabled: true,
  online: true,
  peerId: "self-peer",
  displayName: "My Duolo",
  bio: "",
  allowedProjects: [],
  bots: [],
  listenPort: 47420,
  candidateIps: ["192.168.1.10"],
  peers: [],
  discovered: [],
  incomingPairRequests: [],
  exchanges: [],
  activeInvite: null,
  pendingCount: 0,
  ...overrides,
});

describe("pendingItems", () => {
  for (const c of contract.cases) {
    it(c.name, () => {
      expect(pendingItems(c.plans.map(plan), c.tasks.map(task), c.ask ?? null).map((p) => p.key)).toEqual(c.out);
    });
  }

  it("includes incoming LAN pair requests and actionable inbound exchanges after task items", () => {
    const lan = lanSnapshot({
      incomingPairRequests: [pairReq("r2", 200), pairReq("r1", 100)],
      exchanges: [
        exchange({ exchangeId: "ask-new", kind: "ask", triageStatus: "none", createdAt: 300 }),
        exchange({ exchangeId: "ask-ready", kind: "ask", triageStatus: "ready", createdAt: 250 }),
        exchange({ exchangeId: "ask-failed", kind: "ask", triageStatus: "failed", triageError: "reply_delivery_failed: timeout", createdAt: 255 }),
        exchange({ exchangeId: "ask-sent", kind: "ask", triageStatus: "sent", createdAt: 260 }),
        exchange({ exchangeId: "ask-dismissed", kind: "ask", triageStatus: "dismissed", createdAt: 270 }),
        exchange({ exchangeId: "chat-plain", kind: "chat", triageStatus: "none", createdAt: 280 }),
        exchange({ exchangeId: "chat-triaged", kind: "chat", triageStatus: "running", createdAt: 290 }),
        exchange({ exchangeId: "ask-outbound", direction: "outbound", kind: "ask", triageStatus: "none", createdAt: 310 }),
      ],
    });

    const items = pendingItems(
      [plan({ id: 1, status: "proposed", createdAt: 10, items: [] })],
      [],
      null,
      lan,
    );

    expect(items.map((p) => p.key)).toEqual([
      "plan-1",
      "lan-pair-r1",
      "lan-pair-r2",
      "lan-exchange-ask-ready",
      "lan-exchange-ask-failed",
      "lan-exchange-chat-triaged",
      "lan-exchange-ask-new",
    ]);

    const disabledLan = lanSnapshot({ enabled: false, online: false, peers: [], exchanges: [], incomingPairRequests: [] });
    expect(pendingItems([], [], null, disabledLan)).toEqual([]);
  });
});
