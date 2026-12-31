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
    bots: [],
    listenPort: 47420,
    candidateIps: ["192.168.1.10", "fe80::1"],
    peers: [
      {
        peerId: "peer-2",
        displayName: "Remote Peer",
        bio: "Web workspace",
        online: true,
        addrs: ["192.168.1.22:47420"],
        bots: [
          {
            id: "bot-web",
            name: "Web Bot",
            bio: "Frontend client & routing",
          },
        ],
        pairedAt: now - 60_000,
        lastSeen: now - 5_000,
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
        targetBotId: "api-bot",
        targetBotName: "API Bot",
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
  it("handles one-click pairing copy, paste fallback, project bot CRUD, peer @Bot asks, and triage review", async () => {
    const lan = makeLan();
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);

    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });

    let nextRev = 1;
    const setEnabled = vi.spyOn(api, "lanSetEnabled").mockImplementation(async (enabled) => ({
      ...lan,
      revision: ++nextRev,
      enabled,
    }));
    const createInvite = vi.spyOn(api, "lanCreateInvite").mockImplementation(async () => ({
      ...lan,
      revision: ++nextRev,
      activeInvite: {
        inviteId: "inv-2",
        payload: "192.168.1.10:47420 555666 pk_test_key",
        addrs: ["192.168.1.10:47420"],
        code: "555666",
        createdAt: Date.now(),
        expiresAt: Date.now() + 600_000,
        attemptsLeft: 5,
      },
    }));
    const redeemInvite = vi.spyOn(api, "lanRedeemInvite").mockImplementation(async () => ({
      ...lan,
      revision: ++nextRev,
    }));
    let currentBots = lan.bots;
    let currentName = lan.displayName;
    const updateProfile = vi.spyOn(api, "lanUpdateProfile").mockImplementation(async (displayName, bio, allowedProjects, bots) => {
      currentName = displayName;
      currentBots = bots ?? [];
      return {
        ...lan,
        revision: ++nextRev,
        displayName,
        bio,
        allowedProjects,
        bots: currentBots,
      };
    });
    const respondPair = vi.spyOn(api, "lanRespondPair").mockImplementation(async () => ({
      ...lan,
      revision: ++nextRev,
      displayName: currentName,
      bots: currentBots,
    }));
    const sendMessage = vi.spyOn(api, "lanSendMessage").mockImplementation(async (peerId, kind, text, projectId, replyToId, targetBotId, targetBotName) => ({
      instanceId: "inst-1",
      revision: ++nextRev,
      exchange: {
        exchangeId: `ex-out-${nextRev}`,
        peerId,
        peerName: "Remote Peer",
        direction: "outbound",
        kind,
        text,
        projectId: projectId ?? null,
        targetBotId: targetBotId ?? null,
        targetBotName: targetBotName ?? null,
        replyToId: replyToId ?? null,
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
    }));
    const investigate = vi.spyOn(api, "lanInvestigateExchange").mockImplementation(async () => ({
      ...lan,
      revision: ++nextRev,
      displayName: currentName,
      bots: currentBots,
      exchanges: [
        {
          ...lan.exchanges[0],
          triageStatus: "ready",
          triageGeneration: 1,
          draftReply: "Yes, GET /healthz returns 200.",
          redactionWarnings: ["lan.redaction.secret"],
        },
      ],
    }));
    const sendDraft = vi.spyOn(api, "lanSendDraftReply").mockImplementation(async () => ({
      instanceId: "inst-1",
      revision: ++nextRev,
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
    }));

    const onError = vi.fn();
    const onConfirm = vi.fn();

    function Harness() {
      const { lan: currentLan, refresh } = useLan();
      return (
        <PeersView
          snap={sampleSnap}
          lan={currentLan}
          loading={false}
          onRefresh={refresh}
          onConfirm={onConfirm}
          onError={onError}
        />
      );
    }

    try {
      vi.spyOn(api, "lanStatus").mockResolvedValue(lan);
      applyLanSnapshot(lan);
      await act(async () => root.render(<Harness />));

      expect(container.querySelector(".peers-qr")).toBeNull();
      expect(container.querySelector(".peers-discovered-list")).toBeNull();
      expect(container.querySelector("#peers-redeem-input")).toBeNull();

      const copyBtn = container.querySelector<HTMLButtonElement>(".peers-copy-pairing-btn")!;
      await act(async () => {
        copyBtn.click();
      });
      expect(createInvite).toHaveBeenCalledTimes(1);
      expect(writeText).toHaveBeenCalledWith("192.168.1.10:47420 555666 pk_test_key");
      expect(container.querySelector(".peers-pairing-hint")).not.toBeNull();

      await act(async () => {
        copyBtn.click();
      });
      expect(createInvite).toHaveBeenCalledTimes(1);
      expect(writeText).toHaveBeenCalledTimes(2);

      const pasteToggle = container.querySelector<HTMLButtonElement>(".peers-paste-toggle")!;
      await act(async () => {
        pasteToggle.click();
      });
      const redeemInput = container.querySelector<HTMLInputElement>("#peers-redeem-input")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(redeemInput, "192.168.1.99:47420 112233 pk_invite_key");
        redeemInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const redeemSubmit = container.querySelector<HTMLButtonElement>('.peers-redeem-inputs button[type="submit"]')!;
      await act(async () => {
        redeemSubmit.click();
      });
      expect(redeemInvite).toHaveBeenCalledWith("192.168.1.99:47420 112233 pk_invite_key");
      expect(container.querySelector("#peers-redeem-input")).toBeNull();

      await act(async () => {
        pasteToggle.click();
      });
      redeemInvite.mockRejectedValueOnce(new Error("invalid invite"));
      const redeemRetryInput = container.querySelector<HTMLInputElement>("#peers-redeem-input")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(redeemRetryInput, "bad-invite");
        redeemRetryInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>('.peers-redeem-inputs button[type="submit"]')!.click();
      });
      expect(onError).toHaveBeenCalledTimes(1);
      expect(container.querySelector<HTMLInputElement>("#peers-redeem-input")!.value).toBe("bad-invite");
      onError.mockClear();

      const nodeNameInput = container.querySelector<HTMLInputElement>("#peers-node-name-input")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(nodeNameInput, "Renamed Node");
        nodeNameInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>('.peers-node-name-form button[type="submit"]')!.click();
      });
      expect(updateProfile).toHaveBeenCalledWith("Renamed Node", "Initial bio", [], []);

      const addBotBtn = container.querySelector<HTMLButtonElement>(".peers-bots-header > button")!;
      await act(async () => {
        addBotBtn.click();
      });
      const projCheckboxes = container.querySelectorAll<HTMLInputElement>('.peers-project-pill input[type="checkbox"]');
      expect(projCheckboxes.length).toBe(1);
      expect(container.textContent).not.toContain("remote-secret");

      const enableNewCheck = container.querySelector<HTMLInputElement>('.peers-bot-enable-check input[type="checkbox"]')!;
      expect(enableNewCheck.checked).toBe(false);

      const autoTriageNewCheck = container.querySelector<HTMLInputElement>(
        '.peers-bot-auto-triage-check input[type="checkbox"]',
      )!;
      expect(autoTriageNewCheck.checked).toBe(true);

      const botNameInput = container.querySelector<HTMLInputElement>('.peers-bot-editor input[type="text"]')!;
      const botBioInput = container.querySelector<HTMLTextAreaElement>(".peers-bot-editor textarea")!;
      await act(async () => {
        const inSet = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        inSet.call(botNameInput, "API Bot");
        botNameInput.dispatchEvent(new Event("input", { bubbles: true }));
        const areaSet = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        areaSet.call(botBioInput, "Backend routes");
        botBioInput.dispatchEvent(new Event("input", { bubbles: true }));
        projCheckboxes[0]!.click();
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>('.peers-bot-editor-actions button[type="submit"]')!.click();
      });
      expect(updateProfile).toHaveBeenLastCalledWith("Renamed Node", "Initial bio", [], [
        {
          id: "api-bot",
          name: "API Bot",
          bio: "Backend routes",
          projects: ["proj-api"],
          enabled: false,
          autoTriage: true,
        },
      ]);

      const cardSwitch = container.querySelector<HTMLInputElement>('.peers-bot-card input[type="checkbox"]')!;
      await act(async () => {
        cardSwitch.click();
      });
      expect(updateProfile).toHaveBeenLastCalledWith("Renamed Node", "Initial bio", [], [
        {
          id: "api-bot",
          name: "API Bot",
          bio: "Backend routes",
          projects: ["proj-api"],
          enabled: true,
          autoTriage: true,
        },
      ]);

      const cardAutoTriageSwitch = container.querySelector<HTMLInputElement>(
        '.peers-bot-card-triage input[type="checkbox"]',
      )!;
      await act(async () => {
        cardAutoTriageSwitch.click();
      });
      expect(updateProfile).toHaveBeenLastCalledWith("Renamed Node", "Initial bio", [], [
        {
          id: "api-bot",
          name: "API Bot",
          bio: "Backend routes",
          projects: ["proj-api"],
          enabled: true,
          autoTriage: false,
        },
      ]);
      await act(async () => {
        container.querySelector<HTMLInputElement>('.peers-bot-card-triage input[type="checkbox"]')!.click();
      });

      const editBotBtn = container.querySelectorAll<HTMLButtonElement>(".peers-bot-card-actions button")[0]!;
      await act(async () => {
        editBotBtn.click();
      });
      const editBioInput = container.querySelector<HTMLTextAreaElement>(".peers-bot-editor textarea")!;
      await act(async () => {
        const areaSet = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        areaSet.call(editBioInput, "Backend & GraphQL routes");
        editBioInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>('.peers-bot-editor-actions button[type="submit"]')!.click();
      });
      expect(updateProfile).toHaveBeenLastCalledWith("Renamed Node", "Initial bio", [], [
        {
          id: "api-bot",
          name: "API Bot",
          bio: "Backend & GraphQL routes",
          projects: ["proj-api"],
          enabled: true,
          autoTriage: true,
        },
      ]);

      const deleteBotBtn = container.querySelectorAll<HTMLButtonElement>(".peers-bot-card-actions button")[1]!;
      await act(async () => {
        deleteBotBtn.click();
      });
      expect(updateProfile).toHaveBeenLastCalledWith("Renamed Node", "Initial bio", [], []);

      const acceptBtn = container.querySelector<HTMLButtonElement>(".lan-pair-card button.bot-go")!;
      await act(async () => {
        acceptBtn.click();
      });
      expect(respondPair).toHaveBeenCalledWith("req-9", true);
      expect(container.textContent).toContain("@API Bot");

      const investigateBtn = container.querySelector<HTMLButtonElement>(".lan-triage-bar button")!;
      await act(async () => {
        investigateBtn.click();
      });
      expect(investigate).toHaveBeenCalledWith("ex-ask-1");

      const webBotPill = container.querySelector<HTMLButtonElement>(".peers-bot-pill")!;
      await act(async () => {
        webBotPill.click();
      });
      expect(container.textContent).toContain("Frontend client & routing");

      const chatBox = container.querySelector<HTMLTextAreaElement>(".peers-composer-row textarea")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(chatBox, "Which router?");
        chatBox.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>(".peers-composer-row button.primary")!.click();
      });
      expect(sendMessage).toHaveBeenCalledWith(
        "peer-2",
        "ask",
        "Which router?",
        null,
        null,
        "bot-web",
        "Web Bot",
      );

      const chatTab = container.querySelectorAll<HTMLButtonElement>('.peers-composer-bar [role="tab"]')[0]!;
      await act(async () => {
        chatTab.click();
      });
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(chatBox, "Hello peer");
        chatBox.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>(".peers-composer-row button.primary")!.click();
      });
      expect(sendMessage).toHaveBeenLastCalledWith("peer-2", "chat", "Hello peer", null, null, null, null);

      const draftBox = container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(draftBox, "Yes, GET /healthz returns 200.");
        draftBox.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>(".lan-review-inline .bot-actions button.bot-go")!.click();
      });
      expect(sendDraft).toHaveBeenCalledWith("ex-ask-1", "Yes, GET /healthz returns 200.", 1);

      const updateAddr = vi.spyOn(api, "lanUpdatePeerAddr").mockImplementation(async () => ({
        ...lan,
        revision: ++nextRev,
      }));
      const unpair = vi.spyOn(api, "lanUnpair").mockImplementation(async () => ({
        ...lan,
        revision: ++nextRev,
        peers: [],
      }));
      const addrInput = container.querySelector<HTMLInputElement>("#peer-addr-input")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(addrInput, "192.168.1.88:47420");
        addrInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>('.peers-addr-bar button[type="submit"]')!.click();
      });
      expect(updateAddr).toHaveBeenCalledWith("peer-2", "192.168.1.88:47420");

      await act(async () => {
        container.querySelector<HTMLButtonElement>(".peers-detail-head button.danger")!.click();
      });
      expect(onConfirm).toHaveBeenCalledTimes(1);
      await act(async () => {
        await onConfirm.mock.calls[0][0].run();
      });
      expect(unpair).toHaveBeenCalledWith("peer-2");

      const toggle = container.querySelector<HTMLInputElement>('.peers-enable-toggle input[type="checkbox"]')!;
      await act(async () => {
        toggle.click();
      });
      expect(setEnabled).toHaveBeenCalledWith(false);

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

  it("uses freeform ask hint when no bot selected, preserves dirty addr/drafts, recomputes warnings, and retries errors", async () => {
    const lan = makeLan();
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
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
      await act(async () => {
        container.querySelector<HTMLButtonElement>(".peers-error-card button")!.click();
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
      expect(sendMessage).toHaveBeenCalledWith("peer-2", "ask", "What auth scheme?", "backend-api", null, null, null);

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

      const draftBox = container.querySelector<HTMLTextAreaElement>(".lan-draft-textarea")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(draftBox, "See /Users/alice/.ssh/id_rsa and ghp_0123456789abcdefghij012345");
        draftBox.dispatchEvent(new Event("input", { bubbles: true }));
      });
      expect(container.querySelector(".lan-redaction-banner")).not.toBeNull();
      expect(container.textContent).toContain("API key, token, or credential");
      expect(container.textContent).toContain("~/.ssh or ~/.duolo");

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

      expect(container.querySelector(".lan-redaction-banner")).not.toBeNull();
      expect(container.textContent).toContain("~/.ssh or ~/.duolo");
      expect(container.textContent).toContain("Absolute local user home path detected");
      expect(container.textContent).toContain("Reply delivery failed: Delivery timed out.");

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

  it("filters stale project IDs from other cards on toggle/rename when snap is loaded, and preserves projects when snap is null", async () => {
    const base = makeLan();
    const lanWithStale: LanSnapshot = {
      ...base,
      bots: [
        {
          id: "bot-a",
          name: "Bot A",
          bio: "Has stale project",
          projects: ["proj-api", "proj-deleted"],
          enabled: true,
          autoTriage: true,
        },
        {
          id: "bot-b",
          name: "Bot B",
          bio: "Clean card",
          projects: ["proj-api"],
          enabled: false,
          autoTriage: true,
        },
      ],
    };

    const updateProfile = vi.spyOn(api, "lanUpdateProfile").mockImplementation(async (displayName, bio, allowedProjects, bots) => ({
      ...lanWithStale,
      revision: lanWithStale.revision + 1,
      displayName,
      bio,
      allowedProjects,
      bots: bots ?? [],
    }));

    function Harness({ snap }: { snap: Snapshot | null }) {
      const { lan, refresh } = useLan();
      return (
        <PeersView
          snap={snap}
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
      applyLanSnapshot(lanWithStale);
      await act(async () => root.render(<Harness snap={sampleSnap} />));

      const botBToggle = container.querySelector<HTMLInputElement>('input[aria-label="@Bot B"]')!;
      await act(async () => {
        botBToggle.click();
      });
      expect(updateProfile).toHaveBeenCalledTimes(1);
      const sentAfterToggle = updateProfile.mock.calls[0][3]!;
      expect(sentAfterToggle.find((b) => b.id === "bot-a")?.projects).toEqual(["proj-api"]);
      expect(sentAfterToggle.find((b) => b.id === "bot-b")).toMatchObject({ enabled: true, projects: ["proj-api"] });

      await act(async () => {
        resetLanStoreForTests();
        applyLanSnapshot(lanWithStale);
      });
      const nameInput = container.querySelector<HTMLInputElement>("#peers-node-name-input")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        setter.call(nameInput, "Renamed Node");
        nameInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const saveNameBtn = container.querySelector<HTMLButtonElement>(".peers-node-name-form button[type='submit']")!;
      await act(async () => {
        saveNameBtn.click();
      });
      expect(updateProfile).toHaveBeenCalledTimes(2);
      expect(updateProfile.mock.calls[1][0]).toBe("Renamed Node");
      expect(updateProfile.mock.calls[1][3]!.find((b) => b.id === "bot-a")?.projects).toEqual(["proj-api"]);

      await act(async () => {
        resetLanStoreForTests();
        applyLanSnapshot(lanWithStale);
        root.render(<Harness snap={null} />);
      });
      const botBToggleNoSnap = container.querySelector<HTMLInputElement>('input[aria-label="@Bot B"]')!;
      await act(async () => {
        botBToggleNoSnap.click();
      });
      expect(updateProfile).toHaveBeenCalledTimes(3);
      expect(updateProfile.mock.calls[2][3]!.find((b) => b.id === "bot-a")?.projects).toEqual([
        "proj-api",
        "proj-deleted",
      ]);
      expect(updateProfile.mock.calls[2][3]!.find((b) => b.id === "bot-b")?.projects).toEqual(["proj-api"]);
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });
});
