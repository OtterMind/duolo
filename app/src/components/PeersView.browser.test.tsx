import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { api, type LanMutationReceipt, type LanSnapshot, type Snapshot } from "../lib/api";
import { applyLanSnapshot, resetLanStoreForTests, useLan } from "../lib/lan";
import { PeersView } from "./PeersView";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeLan(): LanSnapshot {
  const now = Date.now();
  return {
    revision: 1,
    enabled: true,
    online: true,
    peerId: "self-peer",
    displayName: "Local Agent",
    bio: "Initial bio",
    allowedProjects: [],
    listenPort: 47420,
    candidateIps: ["192.168.1.10", "fe80::1"],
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
        addrs: ["192.168.1.33:47420"],
        port: 47420,
        lastSeen: now - 1_000,
        alreadyPaired: false,
      },
      {
        peerId: "peer-v6",
        displayName: "Nearby IPv6 Peer",
        bio: "IPv6 workspace",
        addrs: ["[fe80::1]:47420"],
        port: 47420,
        lastSeen: now - 500,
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
        triageGeneration: 0,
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
    {
      id: "ssh:remote\u001fproj-secret",
      name: "remote-secret",
      root: "/srv/remote-secret",
      host: "ssh:remote",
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
      instanceId: "inst-1",
      revision: 3,
      exchange: {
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
        triageGeneration: 0,
        draftReply: null,
        redactionWarnings: [],
        triageError: null,
      },
      relatedExchange: null,
    });
    const investigate = vi.spyOn(api, "lanInvestigateExchange").mockResolvedValue({
      ...lan,
      revision: 2,
      exchanges: [
        {
          ...lan.exchanges[0],
          triageStatus: "ready",
          triageGeneration: 1,
          draftReply: "Yes, GET /healthz returns 200.",
          redactionWarnings: ["lan.redaction.secret"],
        },
      ],
    });
    const sendDraft = vi.spyOn(api, "lanSendDraftReply").mockResolvedValue({
      instanceId: "inst-1",
      revision: 2,
      exchange: {
        exchangeId: "ex-reply-1",
        peerId: "peer-2",
        peerName: "Remote Peer",
        direction: "outbound",
        kind: "reply",
        text: "Yes, GET /healthz returns 200.",
        projectId: null,
        replyToId: "ex-ask-1",
        createdAt: Date.now(),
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
        draftReply: "Yes, GET /healthz returns 200.",
      },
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

      const toggle = container.querySelector<HTMLInputElement>('.peers-enable-toggle input[type="checkbox"]')!;
      await act(async () => {
        toggle.click();
      });
      expect(setEnabled).toHaveBeenCalledWith(false);

      const projCheckboxes = container.querySelectorAll<HTMLInputElement>('.peers-project-pill input[type="checkbox"]');
      expect(projCheckboxes.length).toBe(1);
      expect(container.textContent).not.toContain("remote-secret");

      const nameInput = container.querySelector<HTMLInputElement>('.peers-field input[type="text"]')!;
      const projCheckbox = projCheckboxes[0]!;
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

      const pairBtns = container.querySelectorAll<HTMLButtonElement>(".peers-discovered-row button");
      await act(async () => {
        pairBtns[0].click();
      });
      expect(requestPair).toHaveBeenCalledWith("peer-3", "192.168.1.33:47420");
      expect(container.textContent).toContain("654 321");

      await act(async () => {
        pairBtns[1].click();
      });
      expect(requestPair).toHaveBeenCalledWith("peer-v6", "[fe80::1]:47420");

      const acceptBtn = container.querySelector<HTMLButtonElement>(".lan-pair-card button.bot-go")!;
      await act(async () => {
        acceptBtn.click();
      });
      expect(respondPair).toHaveBeenCalledWith("req-9", true);

      const investigateBtn = container.querySelector<HTMLButtonElement>(".lan-triage-bar button")!;
      await act(async () => {
        investigateBtn.click();
      });
      expect(investigate).toHaveBeenCalledWith("ex-ask-1");

      const createInvite = vi.spyOn(api, "lanCreateInvite").mockResolvedValue({
        ...lan,
        revision: 2,
        activeInvite: {
          inviteId: "inv-2",
          payload: "192.168.1.10:47420 555666 pk_test_key",
          addrs: ["192.168.1.10:47420"],
          code: "555666",
          qrSvg: '<svg xmlns="http://www.w3.org/2000/svg"></svg>',
          createdAt: Date.now(),
          expiresAt: Date.now() + 600_000,
          attemptsLeft: 5,
        },
      });
      const redeemInvite = vi.spyOn(api, "lanRedeemInvite").mockResolvedValue(lan);

      const inviteHeadBtn = Array.from(container.querySelectorAll<HTMLButtonElement>(".peers-subhead button")).find(Boolean)!;
      await act(async () => {
        inviteHeadBtn.click();
      });
      expect(createInvite).toHaveBeenCalledTimes(1);

      expect(container.querySelector(".peers-redeem-code")).toBeNull();
      const redeemPayloadInput = container.querySelector<HTMLInputElement>("#peers-redeem-input")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(redeemPayloadInput, "192.168.1.99:47420 112233 pk_invite_key");
        redeemPayloadInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const redeemBtn = container.querySelector<HTMLButtonElement>('.peers-redeem-inputs button[type="submit"]')!;
      await act(async () => {
        redeemBtn.click();
      });
      expect(redeemInvite).toHaveBeenCalledWith("192.168.1.99:47420 112233 pk_invite_key");
      expect(redeemPayloadInput.value).toBe("");

      const inviteUri = "duolo-lan://invite?addrs=192.168.1.99:47420&code=112233&pk=pk_invite_key";
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(redeemPayloadInput, inviteUri);
        redeemPayloadInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        redeemBtn.click();
      });
      expect(redeemInvite).toHaveBeenCalledWith(inviteUri);
      expect(redeemPayloadInput.value).toBe("");

      redeemInvite.mockRejectedValueOnce(new Error("invalid invite"));
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(redeemPayloadInput, "bad-invite");
        redeemPayloadInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        redeemBtn.click();
      });
      expect(onError).toHaveBeenCalledTimes(1);
      expect(redeemPayloadInput.value).toBe("bad-invite");
      onError.mockClear();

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
      expect(sendDraft).toHaveBeenCalledWith("ex-ask-1", "Yes, GET /healthz returns 200.", 0);

      expect(onError).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("subscribes and unmounts useLan cleanly even without Tauri event internals", async () => {
    vi.spyOn(api, "lanStatus").mockRejectedValue(new Error("no tauri"));
    function Probe() {
      const { lan, error } = useLan();
      return <span>{lan ? "loaded" : error ? "error" : "empty"}</span>;
    }
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
    await act(async () => root.render(<Probe />));
    expect(container.textContent).toBe("error");
    await act(async () => root.unmount());
    container.remove();
  });

  it("brackets IPv6 copy addresses, uses freeform ask hint, preserves dirty addr/drafts, recomputes warnings, and retries errors", async () => {
    const lan = makeLan();
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const sendMessage = vi.spyOn(api, "lanSendMessage").mockResolvedValue({
      instanceId: "inst-1",
      revision: 2,
      exchange: {
        ...lan.exchanges[0],
        exchangeId: "ex-ask-out",
        direction: "outbound",
      },
      relatedExchange: null,
    });
    const onRefresh = vi.fn(async () => {});

    try {
      // Initial error state with retry button.
      await act(async () =>
        root.render(
          <PeersView
            snap={sampleSnap}
            lan={null}
            loading={false}
            error={new Error("daemon unavailable")}
            onRefresh={onRefresh}
            onConfirm={vi.fn()}
            onError={vi.fn()}
          />,
        ),
      );
      expect(container.textContent).toContain("daemon unavailable");
      const retryBtn = container.querySelector<HTMLButtonElement>(".peers-error-card button")!;
      await act(async () => {
        retryBtn.click();
      });
      expect(onRefresh).toHaveBeenCalledTimes(1);

      await act(async () =>
        root.render(
          <PeersView
            snap={sampleSnap}
            lan={lan}
            loading={false}
            onRefresh={onRefresh}
            onConfirm={vi.fn()}
            onError={vi.fn()}
          />,
        ),
      );

      // Candidate IP copy button brackets IPv6.
      const ipChips = container.querySelectorAll<HTMLButtonElement>(".lan-ip-chip");
      await act(async () => {
        ipChips[1].click();
      });
      expect(writeText).toHaveBeenCalledWith("[fe80::1]:47420");

      // Outbound ask has no sender-local <select>, accepts freeform hint.
      expect(container.querySelector(".peers-composer-bar select")).toBeNull();
      const askTab = container.querySelectorAll<HTMLButtonElement>('.peers-composer-bar [role="tab"]')[1];
      await act(async () => {
        askTab.click();
      });
      const hintInput = container.querySelector<HTMLInputElement>(".peers-project-hint")!;
      const chatBox = container.querySelector<HTMLTextAreaElement>(".peers-composer-row textarea")!;
      await act(async () => {
        const inputSet = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        inputSet.call(hintInput, "backend-api");
        hintInput.dispatchEvent(new Event("input", { bubbles: true }));
        const areaSet = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        areaSet.call(chatBox, "What auth scheme?");
        chatBox.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>(".peers-composer-row button.primary")!.click();
      });
      expect(sendMessage).toHaveBeenCalledWith("peer-2", "ask", "What auth scheme?", "backend-api", null);

      // Dirty addrInput survives beacon refreshes.
      const addrInput = container.querySelector<HTMLInputElement>("#peer-addr-input")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(addrInput, "192.168.1.77:47420");
        addrInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const refreshedLan: LanSnapshot = {
        ...lan,
        revision: 2,
        peers: [{ ...lan.peers[0], addrs: ["192.168.1.22:47420"] }],
      };
      await act(async () =>
        root.render(
          <PeersView
            snap={sampleSnap}
            lan={refreshedLan}
            loading={false}
            onRefresh={onRefresh}
            onConfirm={vi.fn()}
            onError={vi.fn()}
          />,
        ),
      );
      expect(container.querySelector<HTMLInputElement>("#peer-addr-input")!.value).toBe("192.168.1.77:47420");

      // Editing draft recomputes redaction warnings dynamically and persists across unmount/remount.
      const draftBox = container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(draftBox, "See /Users/alice/.ssh/id_rsa and ghp_0123456789abcdefghij012345");
        draftBox.dispatchEvent(new Event("input", { bubbles: true }));
      });
      expect(container.querySelector(".lan-redaction-banner")).not.toBeNull();
      expect(container.textContent).toContain("API key, token, or credential");
      expect(container.textContent).toContain("~/.ssh or ~/.duolo");

      // Unmount and remount retains edited draft and recomputes warnings.
      await act(async () => root.render(<div />));
      await act(async () =>
        root.render(
          <PeersView
            snap={sampleSnap}
            lan={refreshedLan}
            loading={false}
            onRefresh={onRefresh}
            onConfirm={vi.fn()}
            onError={vi.fn()}
          />,
        ),
      );
      expect(container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!.value).toBe(
        "See /Users/alice/.ssh/id_rsa and ghp_0123456789abcdefghij012345",
      );

      // Removing sensitive text clears redaction banner.
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!, "Auth uses JWT tokens.");
        container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!.dispatchEvent(new Event("input", { bubbles: true }));
      });
      expect(container.querySelector(".lan-redaction-banner")).toBeNull();
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("recomputes redaction warnings on restored drafts and keeps delivered state across delayed mutations", async () => {
    const base = makeLan();
    const initial: LanSnapshot = {
      ...base,
      instanceId: "inst-browser-1",
      revision: 1,
      exchanges: [
        {
          ...base.exchanges[0],
          triageStatus: "failed",
          triageGeneration: 1,
          draftReply: "Check /Users/alice/.ssh/id_rsa for keys",
          redactionWarnings: [],
          triageError: "reply_delivery_failed: timeout",
        },
      ],
    };

    let resolveSend!: (receipt: LanMutationReceipt) => void;
    const sendPromise = new Promise<LanMutationReceipt>((resolve) => {
      resolveSend = resolve;
    });
    vi.spyOn(api, "lanStatus").mockResolvedValue(initial);
    vi.spyOn(api, "lanSendMessage").mockReturnValueOnce(sendPromise);

    function Harness() {
      const { lan, refresh } = useLan();
      return (
        <PeersView
          snap={sampleSnap}
          lan={lan}
          loading={false}
          onRefresh={refresh}
          onConfirm={vi.fn()}
          onError={vi.fn()}
        />
      );
    }

    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);

    try {
      applyLanSnapshot(initial);
      await act(async () => root.render(<Harness />));

      // N9: Restored draft with empty server redactionWarnings still surfaces local warnings immediately.
      expect(container.querySelector(".lan-redaction-banner")).not.toBeNull();
      expect(container.textContent).toContain("~/.ssh or ~/.duolo");
      expect(container.textContent).toContain("Absolute local user home path detected");
      expect(container.textContent).toContain("Reply delivery failed: Delivery timed out.");

      // N9: Server-updated draft without manual edits also recomputes warnings.
      await act(async () => {
        applyLanSnapshot({
          ...initial,
          revision: 2,
          exchanges: [
            {
              ...initial.exchanges[0],
              triageStatus: "ready",
              triageGeneration: 2,
              draftReply: "All checks passed cleanly.",
              redactionWarnings: [],
              triageError: null,
            },
          ],
        });
      });
      expect(container.querySelector(".lan-redaction-banner")).toBeNull();

      // P1-15: Delayed lanSendMessage response with queued status cannot regress delivered -> queued.
      const chatBox = container.querySelector<HTMLTextAreaElement>(".peers-composer-row textarea")!;
      await act(async () => {
        const areaSet = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        areaSet.call(chatBox, "Ping");
        chatBox.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>(".peers-composer-row button.primary")!.click();
      });

      const deliveredSnap: LanSnapshot = {
        ...initial,
        revision: 4,
        exchanges: [
          initial.exchanges[0],
          {
            ...initial.exchanges[0],
            exchangeId: "ex-out-race",
            direction: "outbound",
            kind: "chat",
            text: "Ping",
            deliveryStatus: "delivered",
            triageStatus: "none",
            draftReply: null,
            triageError: null,
          },
        ],
      };
      await act(async () => {
        applyLanSnapshot(deliveredSnap);
      });
      expect(container.textContent).toContain("Delivered");

      await act(async () => {
        resolveSend({
          instanceId: "inst-browser-1",
          revision: 3,
          exchange: { ...deliveredSnap.exchanges[1], deliveryStatus: "queued" },
          relatedExchange: null,
        });
        await sendPromise;
      });
      expect(container.textContent).toContain("Delivered");
      expect(container.textContent).not.toContain("Queued");
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("shows manual route reset button only when manualAddrs is non-empty and resets via lanUpdatePeerAddr", async () => {
    const base = makeLan();
    const manualLan: LanSnapshot = {
      ...base,
      instanceId: "inst-manual-1",
      revision: 1,
      peers: [
        {
          ...base.peers[0],
          addrs: ["192.168.1.99:47420"],
          manualAddrs: ["192.168.1.99:47420"],
        },
      ],
    };
    const autoLan: LanSnapshot = {
      ...manualLan,
      revision: 2,
      peers: [
        {
          ...base.peers[0],
          addrs: ["192.168.1.22:47420"],
          manualAddrs: [],
        },
      ],
    };

    vi.spyOn(api, "lanStatus").mockResolvedValue(manualLan);
    const updateAddr = vi.spyOn(api, "lanUpdatePeerAddr").mockResolvedValue(autoLan);

    function Harness() {
      const { lan, refresh } = useLan();
      return (
        <PeersView
          snap={sampleSnap}
          lan={lan}
          loading={false}
          onRefresh={refresh}
          onConfirm={vi.fn()}
          onError={vi.fn()}
        />
      );
    }

    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);

    try {
      applyLanSnapshot(manualLan);
      await act(async () => root.render(<Harness />));

      const resetBtn = Array.from(container.querySelectorAll<HTMLButtonElement>(".peers-addr-bar button")).find(
        (b) => b.textContent?.includes("Reset to automatic"),
      );
      expect(resetBtn).toBeTruthy();

      await act(async () => {
        resetBtn!.click();
      });
      expect(updateAddr).toHaveBeenCalledWith("peer-2", "");

      // After reset applies the returned snapshot, manualAddrs is empty and button disappears.
      expect(container.querySelector<HTMLInputElement>("#peer-addr-input")!.value).toBe("192.168.1.22:47420");
      const resetAfter = Array.from(container.querySelectorAll<HTMLButtonElement>(".peers-addr-bar button")).find(
        (b) => b.textContent?.includes("Reset to automatic"),
      );
      expect(resetAfter).toBeUndefined();
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });
});
