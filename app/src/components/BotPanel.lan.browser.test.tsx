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
    enabled: true,
    online: true,
    peerId: "self-peer",
    displayName: "Local Bot",
    bio: "",
    allowedProjects: ["proj-1"],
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
        replyToId: null,
        createdAt: now,
        deliveryStatus: "received",
        deliveryError: null,
        fileName: null,
        fileSize: null,
        filePath: null,
        fileSha256: null,
        triageStatus: "ready",
        draftReply: "Uses bearer JWT tokens.",
        redactionWarnings: ["Possible secret token in snippet"],
        triageError: null,
      },
    ],
    activeInvite: null,
    pendingCount: 2,
  };

  const respondPair = vi.spyOn(api, "lanRespondPair").mockResolvedValue({ ...lan, incomingPairRequests: [] });
  const sendDraft = vi.spyOn(api, "lanSendDraftReply").mockResolvedValue({
    ...lan.exchanges[0],
    triageStatus: "sent",
  });
  const dismiss = vi.spyOn(api, "lanDismissExchange").mockResolvedValue({ ...lan, exchanges: [] });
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

    // First pending card (pair request) opens automatically and displays the 6-digit SAS code.
    expect(container.textContent).toContain("908 172");
    const acceptBtn = container.querySelector<HTMLButtonElement>(".lan-review-body .bot-actions button.bot-go")!;
    await act(async () => {
      acceptBtn.click();
    });
    expect(respondPair).toHaveBeenCalledWith("pair-1", true);

    // Open the second pending card (inbound ask exchange) and verify redaction banner + send + dismiss.
    const heads = container.querySelectorAll<HTMLButtonElement>(".bot-pending-head");
    await act(async () => {
      heads[1].click();
    });
    expect(container.textContent).toContain("What auth scheme is configured?");
    expect(container.textContent).toContain("Possible secret token in snippet");

    const replyBtn = container.querySelector<HTMLButtonElement>(".lan-review-body .bot-actions button.bot-go")!;
    await act(async () => {
      replyBtn.click();
    });
    expect(sendDraft).toHaveBeenCalledWith("ask-1", "Uses bearer JWT tokens.");

    const dismissBtn = container.querySelector<HTMLButtonElement>(".lan-review-body .bot-actions button:not(.bot-go)")!;
    await act(async () => {
      dismissBtn.click();
    });
    expect(dismiss).toHaveBeenCalledWith("ask-1");
    expect(onError).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});
