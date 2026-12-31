import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { api, type LanExchangeView, type LanSnapshot, type Snapshot } from "../lib/api";
import { resetLanStoreForTests, useLan } from "../lib/lan";
import { PeersView } from "./PeersView";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeLan(): LanSnapshot {
  const now = Date.now();
  return {
    enabled: true,
    online: true,
    peerId: "self-peer",
    displayName: "Local Agent",
    bio: "Initial bio",
    allowedProjects: [],
    listenPort: 47420,
    candidateIps: ["192.168.1.10"],
    peers: [
      {
        peerId: "peer-2",
        displayName: "Remote Peer",
        bio: "Web workspace",
        online: true,
        addrs: ["192.168.1.22:47420"],
        pairedAt: now - 60_000,
        lastSeen: now - 5_000,
      },
    ],
    discovered: [
      {
        peerId: "peer-3",
        displayName: "Nearby Peer",
        bio: "Mobile workspace",
        addrs: ["192.168.1.33"],
        port: 47420,
        lastSeen: now - 1_000,
        alreadyPaired: false,
      },
    ],
    incomingPairRequests: [
      {
        requestId: "req-9",
        peerId: "peer-4",
        displayName: "Requester Peer",
        bio: "",
        addr: "192.168.1.44:47420",
        sasCode: "314159",
        createdAt: now - 2_000,
        expiresAt: now + 300_000,
      },
    ],
    exchanges: [
      {
        exchangeId: "ex-ask-1",
        peerId: "peer-2",
        peerName: "Remote Peer",
        direction: "inbound",
        kind: "ask",
        text: "Does api-service expose healthcheck?",
        projectId: "proj-api",
        replyToId: null,
        createdAt: now - 3_000,
        deliveryStatus: "received",
        deliveryError: null,
        fileName: null,
        fileSize: null,
        filePath: null,
        fileSha256: null,
        triageStatus: "none",
        draftReply: null,
        redactionWarnings: [],
        triageError: null,
      },
    ],
    activeInvite: null,
    pendingCount: 2,
  };
}

const sampleSnap: Snapshot = {
  projects: [
    {
      id: "proj-api",
      name: "api-service",
      root: "/tmp/api-service",
      setup: null,
      tasks: [],
    },
  ],
  projectsByRecent: false,
  automations: [],
  automationsProject: null,
  bot: null,
  dispatch: true,
  botProject: null,
  plans: [],
  botAsk: null,
  running: 0,
  needsInput: 0,
};

afterEach(() => {
  resetLanStoreForTests();
  vi.restoreAllMocks();
});

describe("PeersView interactions", () => {
  it("handles toggles, bot card saves, pairing, chat, and triage review", async () => {
    const lan = makeLan();
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);

    const setEnabled = vi.spyOn(api, "lanSetEnabled").mockResolvedValue({ ...lan, enabled: false });
    const updateProfile = vi.spyOn(api, "lanUpdateProfile").mockResolvedValue({ ...lan, displayName: "Renamed Bot", allowedProjects: ["proj-api"] });
    const requestPair = vi.spyOn(api, "lanRequestPair").mockResolvedValue({
      requestId: "chal-1",
      peerId: "peer-3",
      displayName: "Nearby Peer",
      addr: "192.168.1.33:47420",
      sasCode: "654321",
      expiresAt: Date.now() + 300_000,
    });
    const respondPair = vi.spyOn(api, "lanRespondPair").mockResolvedValue(lan);
    const sendMessage = vi.spyOn(api, "lanSendMessage").mockResolvedValue({
      exchangeId: "ex-out-1",
      peerId: "peer-2",
      peerName: "Remote Peer",
      direction: "outbound",
      kind: "chat",
      text: "Hello peer",
      projectId: null,
      replyToId: null,
      createdAt: Date.now(),
      deliveryStatus: "queued",
      deliveryError: null,
      fileName: null,
      fileSize: null,
      filePath: null,
      fileSha256: null,
      triageStatus: "none",
      draftReply: null,
      redactionWarnings: [],
      triageError: null,
    });
    const investigate = vi.spyOn(api, "lanInvestigateExchange").mockResolvedValue({
      ...lan.exchanges[0],
      triageStatus: "ready",
      draftReply: "Yes, GET /healthz returns 200.",
      redactionWarnings: ["Token-like string redacted"],
    } satisfies LanExchangeView);
    const sendDraft = vi.spyOn(api, "lanSendDraftReply").mockResolvedValue({
      ...lan.exchanges[0],
      triageStatus: "sent",
      draftReply: "Yes, GET /healthz returns 200.",
    });

    const onError = vi.fn();
    const onConfirm = vi.fn();

    try {
      await act(async () =>
        root.render(
          <PeersView
            snap={sampleSnap}
            lan={lan}
            loading={false}
            onRefresh={vi.fn(async () => {})}
            onConfirm={onConfirm}
            onError={onError}
          />,
        ),
      );

      // Toggle LAN switch
      const toggle = container.querySelector<HTMLInputElement>('.peers-enable-toggle input[type="checkbox"]')!;
      await act(async () => {
        toggle.click();
      });
      expect(setEnabled).toHaveBeenCalledWith(false);

      // Update Bot Card profile
      const nameInput = container.querySelector<HTMLInputElement>('.peers-field input[type="text"]')!;
      const projCheckbox = container.querySelector<HTMLInputElement>('.peers-project-pill input[type="checkbox"]')!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(nameInput, "Renamed Bot");
        nameInput.dispatchEvent(new Event("input", { bubbles: true }));
        projCheckbox.click();
      });
      const saveBtn = container.querySelector<HTMLButtonElement>('.peers-card-actions button[type="submit"]')!;
      await act(async () => {
        saveBtn.click();
      });
      expect(updateProfile).toHaveBeenCalledWith("Renamed Bot", "Initial bio", ["proj-api"]);

      // Pair with discovered peer -> shows 6-digit SAS challenge
      const pairBtn = container.querySelector<HTMLButtonElement>(".peers-discovered-row button")!;
      await act(async () => {
        pairBtn.click();
      });
      expect(requestPair).toHaveBeenCalledWith("peer-3", "192.168.1.33:47420");
      expect(container.textContent).toContain("654 321");

      // Accept incoming pair request
      const acceptBtn = container.querySelector<HTMLButtonElement>(".lan-pair-card button.bot-go")!;
      await act(async () => {
        acceptBtn.click();
      });
      expect(respondPair).toHaveBeenCalledWith("req-9", true);

      // Trigger Ask Bot to investigate -> shows redaction banner and draft reply -> Reply & Send
      const investigateBtn = container.querySelector<HTMLButtonElement>(".lan-triage-bar button")!;
      await act(async () => {
        investigateBtn.click();
      });
      expect(investigate).toHaveBeenCalledWith("ex-ask-1");

      // Generate invite & redeem invite
      const createInvite = vi.spyOn(api, "lanCreateInvite").mockResolvedValue({
        inviteId: "inv-2",
        payload: "192.168.1.10:47420 555666",
        addrs: ["192.168.1.10:47420"],
        code: "555666",
        qrSvg: '<svg xmlns="http://www.w3.org/2000/svg"></svg>',
        createdAt: Date.now(),
        expiresAt: Date.now() + 600_000,
        attemptsLeft: 5,
      });
      const redeemInvite = vi.spyOn(api, "lanRedeemInvite").mockResolvedValue(lan);

      const inviteHeadBtn = Array.from(container.querySelectorAll<HTMLButtonElement>(".peers-subhead button")).find(Boolean)!;
      await act(async () => {
        inviteHeadBtn.click();
      });
      expect(createInvite).toHaveBeenCalledTimes(1);

      const redeemPayloadInput = container.querySelector<HTMLInputElement>(".peers-redeem-inputs input.grow")!;
      const redeemCodeInput = container.querySelector<HTMLInputElement>(".peers-redeem-inputs input.peers-redeem-code")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(redeemPayloadInput, "192.168.1.99:47420");
        redeemPayloadInput.dispatchEvent(new Event("input", { bubbles: true }));
        setter.call(redeemCodeInput, "112233");
        redeemCodeInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const redeemBtn = container.querySelector<HTMLButtonElement>('.peers-redeem-inputs button[type="submit"]')!;
      await act(async () => {
        redeemBtn.click();
      });
      expect(redeemInvite).toHaveBeenCalledWith("192.168.1.99:47420", "112233");

      // Update peer address & request unpair confirmation
      const updateAddr = vi.spyOn(api, "lanUpdatePeerAddr").mockResolvedValue(lan);
      const unpair = vi.spyOn(api, "lanUnpair").mockResolvedValue({ ...lan, peers: [] });
      const addrInput = container.querySelector<HTMLInputElement>("#peer-addr-input")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(addrInput, "192.168.1.88:47420");
        addrInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const addrBtn = container.querySelector<HTMLButtonElement>('.peers-addr-bar button[type="submit"]')!;
      await act(async () => {
        addrBtn.click();
      });
      expect(updateAddr).toHaveBeenCalledWith("peer-2", "192.168.1.88:47420");

      const unpairBtn = container.querySelector<HTMLButtonElement>(".peers-detail-head button.danger")!;
      await act(async () => {
        unpairBtn.click();
      });
      expect(onConfirm).toHaveBeenCalledTimes(1);
      await act(async () => {
        await onConfirm.mock.calls[0][0].run();
      });
      expect(unpair).toHaveBeenCalledWith("peer-2");

      // Send 1v1 chat message
      const chatBox = container.querySelector<HTMLTextAreaElement>(".peers-composer-row textarea")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(chatBox, "Hello peer");
        chatBox.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const sendChatBtn = container.querySelector<HTMLButtonElement>(".peers-composer-row button.primary")!;
      await act(async () => {
        sendChatBtn.click();
      });
      expect(sendMessage).toHaveBeenCalledWith("peer-2", "chat", "Hello peer", null, null);

      // Also verify draft reply send works when draft textarea has text
      const draftBox = container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(draftBox, "Yes, GET /healthz returns 200.");
        draftBox.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const replySendBtn = container.querySelector<HTMLButtonElement>(".lan-review-inline .bot-actions button.bot-go")!;
      await act(async () => {
        replySendBtn.click();
      });
      expect(sendDraft).toHaveBeenCalledWith("ex-ask-1", "Yes, GET /healthz returns 200.");

      expect(onError).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("subscribes and unmounts useLan cleanly even without Tauri event internals", async () => {
    vi.spyOn(api, "lanStatus").mockRejectedValue(new Error("no tauri"));
    function Probe() {
      const { lan } = useLan();
      return <span>{lan ? "loaded" : "empty"}</span>;
    }
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
    await act(async () => root.render(<Probe />));
    expect(container.textContent).toBe("empty");
    await act(async () => root.unmount());
    container.remove();
  });
});
