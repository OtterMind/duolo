import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

import { api, type LanSnapshot } from "../lib/api";
import { resetLanStoreForTests } from "../lib/lan";
import { BotPanel } from "./BotPanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  resetLanStoreForTests();
  vi.restoreAllMocks();
});

it("surfaces LAN pair requests and inbound ask triage with redaction warnings in Pending", async () => {
  const now = Date.now();
  const lan: LanSnapshot = {
    revision: 1,
    enabled: true,
    online: true,
    peerId: "self-peer",
    displayName: "Local Bot",
    bio: "",
    allowedProjects: ["proj-1"],
    bots: [],
    listenPort: 47420,
    candidateIps: ["192.168.1.10"],
    peers: [],
    discovered: [],
    incomingPairRequests: [
      {
        requestId: "pair-1",
        peerId: "peer-1",
        displayName: "Peer One",
        bio: "Partner workspace",
        addr: "192.168.1.20:47420",
        sasCode: "908172",
        createdAt: now - 1000,
        expiresAt: now + 300_000,
      },
    ],
    exchanges: [
      {
        exchangeId: "ask-1",
        peerId: "peer-2",
        peerName: "Peer Two",
        direction: "inbound",
        kind: "ask",
        text: "What auth scheme is configured?",
        projectId: "proj-1",
        targetBotId: "bot-api",
        targetBotName: "API Bot",
        replyToId: null,
        createdAt: now,
        deliveryStatus: "received",
        deliveryError: null,
        fileName: null,
        fileSize: null,
        filePath: null,
        fileSha256: null,
        triageStatus: "ready",
        triageGeneration: 1,
        draftReply: "Uses bearer JWT tokens.",
        redactionWarnings: ["lan.redaction.secret"],
        triageError: null,
      },
    ],
    activeInvite: null,
    pendingCount: 2,
  };

  const respondPair = vi.spyOn(api, "lanRespondPair").mockResolvedValue({ ...lan, revision: 2, incomingPairRequests: [] });
  const sendDraft = vi.spyOn(api, "lanSendDraftReply").mockResolvedValue({
    instanceId: "inst-1",
    revision: 3,
    exchange: {
      exchangeId: "reply-1",
      peerId: "peer-2",
      peerName: "Peer Two",
      direction: "outbound",
      kind: "reply",
      text: "Uses bearer JWT tokens.",
      projectId: null,
      replyToId: "ask-1",
      createdAt: now + 100,
      deliveryStatus: "queued",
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
    },
    relatedExchange: {
      ...lan.exchanges[0],
      triageStatus: "sent",
      draftReply: "Uses bearer JWT tokens.",
    },
  });
  const dismiss = vi.spyOn(api, "lanDismissExchange").mockResolvedValue({
    instanceId: "inst-1",
    revision: 4,
    exchange: {
      ...lan.exchanges[0],
      triageStatus: "dismissed",
    },
    relatedExchange: null,
  });
  const onError = vi.fn();

  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);

  try {
    await act(async () =>
      root.render(
        <BotPanel
          bot={{ plans: [], tasks: [], ask: null, projects: 1, lan, onOpenTask: vi.fn() }}
          botTask={1}
          chat
          tab="pending"
          onError={onError}
        />,
      ),
    );

    expect(container.textContent).toContain("908 172");
    const acceptBtn = container.querySelector<HTMLButtonElement>(".lan-review-body .bot-actions button.bot-go")!;
    await act(async () => {
      acceptBtn.click();
    });
    expect(respondPair).toHaveBeenCalledWith("pair-1", true);

    const heads = container.querySelectorAll<HTMLButtonElement>(".bot-pending-head");
    await act(async () => {
      heads[1].click();
    });
    expect(container.textContent).toContain("What auth scheme is configured?");
    expect(container.textContent).toContain("@API Bot");
    expect(container.textContent).toContain("Possible API key, token, or credential detected");

    const replyBtn = container.querySelector<HTMLButtonElement>(".lan-review-body .bot-actions button.bot-go")!;
    await act(async () => {
      replyBtn.click();
    });
    expect(sendDraft).toHaveBeenCalledWith("ask-1", "Uses bearer JWT tokens.", 1);

    const dismissBtn = container.querySelector<HTMLButtonElement>(".lan-review-body .bot-actions button:not(.bot-go)")!;
    await act(async () => {
      dismissBtn.click();
    });
    expect(dismiss).toHaveBeenCalledWith("ask-1", 1);
    expect(onError).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

it("restores failed reply asks and interrupted triage into actionable Pending items and handles lazy disabled boot", async () => {
  const now = Date.now();
  const lan: LanSnapshot = {
    revision: 5,
    enabled: true,
    online: true,
    peerId: "self-peer",
    displayName: "Local Bot",
    bio: "",
    allowedProjects: ["proj-1"],
    bots: [],
    listenPort: 47420,
    candidateIps: ["192.168.1.10"],
    peers: [],
    discovered: [],
    incomingPairRequests: [],
    exchanges: [
      {
        exchangeId: "ask-failed-reply",
        peerId: "peer-2",
        peerName: "Peer Two",
        direction: "inbound",
        kind: "ask",
        text: "Does build pass?",
        projectId: "proj-1",
        replyToId: null,
        createdAt: now - 1000,
        deliveryStatus: "received",
        deliveryError: null,
        fileName: null,
        fileSize: null,
        filePath: null,
        fileSha256: null,
        triageStatus: "failed",
        triageGeneration: 1,
        draftReply: "Yes, build passes.",
        redactionWarnings: [],
        triageError: "reply_delivery_failed: connection refused",
      },
      {
        exchangeId: "ask-interrupted",
        peerId: "peer-3",
        peerName: "Peer Three",
        direction: "inbound",
        kind: "ask",
        text: "Which branch?",
        projectId: null,
        replyToId: null,
        createdAt: now,
        deliveryStatus: "received",
        deliveryError: null,
        fileName: null,
        fileSize: null,
        filePath: null,
        fileSha256: null,
        triageStatus: "failed",
        triageGeneration: 2,
        draftReply: null,
        redactionWarnings: [],
        triageError: "triage_interrupted",
      },
    ],
    activeInvite: null,
    pendingCount: 2,
  };

  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);

  try {
    await act(async () =>
      root.render(
        <BotPanel
          bot={{ plans: [], tasks: [], ask: null, projects: 1, lan, onOpenTask: vi.fn() }}
          botTask={1}
          chat
          tab="pending"
          onError={vi.fn()}
        />,
      ),
    );

    expect(container.textContent).toContain("Reply delivery failed: connection refused");
    expect(container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!.value).toBe("Yes, build passes.");

    const heads = container.querySelectorAll<HTMLButtonElement>(".bot-pending-head");
    await act(async () => {
      heads[1].click();
    });
    expect(container.textContent).toContain("Investigation was interrupted when Duolo restarted");

    // Editing draft in BotPanel Pending preserves text across card collapse/reopen and recomputes warnings.
    const textarea = container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
      setter.call(textarea, "Check ~/.duolo/config on branch main");
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(container.querySelector(".lan-redaction-banner")).not.toBeNull();
    await act(async () => {
      heads[0].click();
    });
    await act(async () => {
      heads[1].click();
    });
    expect(container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!.value).toBe(
      "Check ~/.duolo/config on branch main",
    );
    expect(container.querySelector(".lan-redaction-banner")).not.toBeNull();

    const disabledLan: LanSnapshot = {
      revision: 0,
      enabled: false,
      online: false,
      peerId: "",
      displayName: "",
      bio: "",
      allowedProjects: [],
      bots: [],
      listenPort: null,
      candidateIps: [],
      peers: [],
      discovered: [],
      incomingPairRequests: [],
      exchanges: [],
      activeInvite: null,
      pendingCount: 0,
    };
    await act(async () =>
      root.render(
        <BotPanel
          bot={{ plans: [], tasks: [], ask: null, projects: 0, lan: disabledLan, onOpenTask: vi.fn() }}
          botTask={1}
          chat
          tab="pending"
          onError={vi.fn()}
        />,
      ),
    );
    expect(container.querySelector(".bot-panel-empty")).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});
