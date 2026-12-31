import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { LanSnapshot, Snapshot } from "../lib/api";
import { deliveryErrorMessage, formatBytes, formatCode, formatCountdown, triageErrorMessage } from "./LanReview";
import { formatSocketAddr, inviteCopyString, PeersView } from "./PeersView";

const sampleLan: LanSnapshot = {
  revision: 1,
  enabled: true,
  online: true,
  peerId: "peer-local-01",
  displayName: "Workspace Alpha",
  bio: "Backend and API builds",
  allowedProjects: ["p-api"],
  listenPort: 47420,
  candidateIps: ["192.168.1.12"],
  peers: [
    {
      peerId: "peer-remote-02",
      displayName: "Workspace Beta",
      bio: "Frontend client",
      online: true,
      addrs: ["192.168.1.33:47420"],
      pairedAt: 1_700_000_000_000,
      lastSeen: 1_700_000_100_000,
    },
  ],
  discovered: [
    {
      peerId: "peer-nearby-03",
      displayName: "Workspace Gamma",
      bio: "Docs",
      addrs: ["192.168.1.44:47420"],
      port: 47420,
      lastSeen: 1_700_000_120_000,
      alreadyPaired: false,
    },
    {
      peerId: "peer-nearby-v6",
      displayName: "Workspace Delta",
      bio: "IPv6",
      addrs: ["[fe80::1]:47420"],
      port: 47420,
      lastSeen: 1_700_000_120_000,
      alreadyPaired: false,
    },
  ],
  incomingPairRequests: [
    {
      requestId: "req-1",
      peerId: "peer-nearby-03",
      displayName: "Workspace Gamma",
      bio: "Docs",
      addr: "192.168.1.44:47420",
      sasCode: "742910",
      createdAt: 1_700_000_120_000,
      expiresAt: 1_700_000_720_000,
    },
  ],
  exchanges: [
    {
      exchangeId: "ex-file",
      peerId: "peer-remote-02",
      peerName: "Workspace Beta",
      direction: "inbound",
      kind: "file",
      text: "",
      projectId: null,
      replyToId: null,
      createdAt: 1_700_000_110_000,
      deliveryStatus: "received",
      deliveryError: null,
      fileName: "schema.json",
      fileSize: 2048,
      filePath: "/tmp/downloads/schema.json",
      fileSha256: "abcdef0123456789abcdef0123456789",
      triageStatus: "none",
      triageGeneration: 0,
      draftReply: null,
      redactionWarnings: [],
      triageError: null,
    },
    {
      exchangeId: "ex-ask",
      peerId: "peer-remote-02",
      peerName: "Workspace Beta",
      direction: "inbound",
      kind: "ask",
      text: "Which port does the local server use?",
      projectId: "p-api",
      replyToId: null,
      createdAt: 1_700_000_120_000,
      deliveryStatus: "received",
      deliveryError: null,
      fileName: null,
      fileSize: null,
      filePath: null,
      fileSha256: null,
      triageStatus: "ready",
      triageGeneration: 1,
      draftReply: "It listens on port 8787.",
      redactionWarnings: ["lan.redaction.homePath"],
      triageError: null,
    },
  ],
  activeInvite: {
    inviteId: "inv-1",
    payload: "192.168.1.12:47420 481920 pk_test_key",
    addrs: ["192.168.1.12:47420"],
    code: "481920",
    qrSvg: '<svg xmlns="http://www.w3.org/2000/svg"></svg>',
    createdAt: Date.now() - 10_000,
    expiresAt: Date.now() + 590_000,
    attemptsLeft: 4,
  },
  pendingCount: 2,
};

const sampleSnap: Snapshot = {
  projects: [
    {
      id: "p-api",
      name: "api-service",
      root: "/tmp/api-service",
      setup: null,
      tasks: [],
    },
    {
      id: "ssh:box\u001fp-remote",
      name: "remote-only-repo",
      root: "/srv/remote-only-repo",
      host: "ssh:box",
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

describe("PeersView formatting and static rendering", () => {
  it("formats SAS codes, countdowns, byte sizes, socket addresses, and invite copy strings", () => {
    expect(formatCode("123456")).toBe("123 456");
    expect(formatCountdown(125_000, 0)).toBe("2:05");
    expect(formatCountdown(0, 5_000)).toBe("0:00");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(2048)).toBe("2.0 KB");
    expect(formatSocketAddr("192.168.1.10", 47420)).toBe("192.168.1.10:47420");
    expect(formatSocketAddr("fe80::1", 47420)).toBe("[fe80::1]:47420");
    expect(formatSocketAddr("[fe80::1]", 47420)).toBe("[fe80::1]:47420");
    expect(
      inviteCopyString({
        inviteId: "i",
        payload: "",
        addrs: ["192.168.1.10:47420"],
        code: "112233",
        qrSvg: "",
        createdAt: 0,
        expiresAt: 1000,
        attemptsLeft: 5,
      }),
    ).toBe("");
    expect(
      inviteCopyString({
        inviteId: "i",
        payload: "192.168.1.10:47420 112233 pk_abc",
        addrs: ["192.168.1.10:47420"],
        code: "112233",
        qrSvg: "",
        createdAt: 0,
        expiresAt: 1000,
        attemptsLeft: 5,
      }),
    ).toBe("192.168.1.10:47420 112233 pk_abc");
  });

  it("renders status, bot card, pairing, and peer exchanges without leaking remote projects or double ports", () => {
    const html = renderToStaticMarkup(
      <PeersView
        snap={sampleSnap}
        lan={sampleLan}
        loading={false}
        onRefresh={vi.fn()}
        onConfirm={vi.fn()}
        onError={vi.fn()}
      />,
    );

    expect(html).toContain("Workspace Alpha");
    expect(html).toContain("47420");
    expect(html).toContain("192.168.1.12");
    expect(html).toContain("api-service");
    expect(html).not.toContain("remote-only-repo");
    expect(html).toContain("Workspace Gamma");
    expect(html).toContain("192.168.1.44:47420");
    expect(html).not.toContain("192.168.1.44:47420:47420");
    expect(html).toContain("[fe80::1]:47420");
    expect(html).not.toContain("[fe80::1]:47420:47420");
    expect(html).toContain("742 910");
    expect(html).toContain("481 920");
    expect(html).toContain("schema.json");
    expect(html).toContain("/tmp/downloads/schema.json");
    expect(html).toContain("Absolute local user home path detected");
    expect(html).toContain("It listens on port 8787.");
  });

  it("renders initial load error and retry action when lan snapshot fails to load", () => {
    const html = renderToStaticMarkup(
      <PeersView
        snap={sampleSnap}
        lan={null}
        loading={false}
        error={new Error("socket down")}
        onRefresh={vi.fn()}
        onConfirm={vi.fn()}
        onError={vi.fn()}
      />,
    );
    expect(html).toContain("socket down");
    expect(html).toContain("Retry");
  });

  it("translates exchange kinds and structured deliveryErrorCode values", () => {
    const failedLan: LanSnapshot = {
      ...sampleLan,
      exchanges: [
        {
          ...sampleLan.exchanges[0],
          exchangeId: "ex-chat",
          kind: "chat",
          direction: "outbound",
          text: "Ping",
          deliveryStatus: "failed",
          deliveryErrorCode: "peer_unreachable",
          deliveryError: "Raw English error that should be overridden",
        },
        {
          ...sampleLan.exchanges[0],
          exchangeId: "ex-reply",
          kind: "reply",
          direction: "outbound",
          text: "Pong",
          deliveryStatus: "failed",
          deliveryErrorCode: null,
          deliveryError: "Fallback raw message",
        },
        {
          ...sampleLan.exchanges[0],
          exchangeId: "ex-unknown",
          kind: "custom_kind" as LanSnapshot["exchanges"][number]["kind"],
          direction: "inbound",
          text: "Unknown kind message",
          triageStatus: "none",
        },
      ],
    };

    const html = renderToStaticMarkup(
      <PeersView
        snap={sampleSnap}
        lan={failedLan}
        loading={false}
        onRefresh={vi.fn()}
        onConfirm={vi.fn()}
        onError={vi.fn()}
      />,
    );

    expect(html).toContain("Chat");
    expect(html).toContain("Reply");
    expect(html).toContain("Message");
    expect(html).toContain("Could not reach the peer on the network.");
    expect(html).not.toContain("Raw English error that should be overridden");
    expect(html).toContain("Fallback raw message");
    expect(html).toContain("Paste &lt;ip:port&gt; &lt;code&gt; &lt;pk&gt; or duolo-lan://invite…");
    expect(html).not.toContain("6-digit code");

    const fakeT = (key: string) => `t:${key}`;
    const codes = [
      "peer_unpaired",
      "interrupted_before_queue",
      "max_retries_exceeded",
      "file_missing",
      "file_too_large",
      "peer_unreachable",
      "peer_revoked",
      "checksum_mismatch",
      "signature_invalid",
      "timeout",
      "transport_error",
      "rejected",
      "io_error",
    ];
    for (const code of codes) {
      expect(
        deliveryErrorMessage(fakeT as never, { deliveryErrorCode: code, deliveryError: "raw" }),
      ).toMatch(/^t:peers\.deliveryError\./);
    }
  });

  it("prefers canonical triageErrorCode over legacy triageError and localizes fallbacks", () => {
    const failedLan: LanSnapshot = {
      ...sampleLan,
      exchanges: [
        {
          ...sampleLan.exchanges[0],
          exchangeId: "ex-code-delivery",
          kind: "ask",
          direction: "inbound",
          triageStatus: "failed",
          triageErrorCode: "peer_unreachable",
          triageError: "reply_delivery_failed: raw English error",
        },
        {
          ...sampleLan.exchanges[0],
          exchangeId: "ex-code-agent",
          kind: "ask",
          direction: "inbound",
          triageStatus: "failed",
          triageErrorCode: "no_read_only_agent",
          triageError: "Raw agent missing",
        },
        {
          ...sampleLan.exchanges[0],
          exchangeId: "ex-legacy-unknown",
          kind: "ask",
          direction: "inbound",
          triageStatus: "failed",
          triageErrorCode: null,
          triageError: "Agent exited with status 2",
        },
      ],
    };

    const html = renderToStaticMarkup(
      <PeersView
        snap={sampleSnap}
        lan={failedLan}
        loading={false}
        onRefresh={vi.fn()}
        onConfirm={vi.fn()}
        onError={vi.fn()}
      />,
    );

    expect(html).toContain("Reply delivery failed: Could not reach the peer on the network.");
    expect(html).not.toContain("raw English error");
    expect(html).toContain("No read-only agent CLI is installed to investigate this message.");
    expect(html).toContain("LAN investigation failed: Agent exited with status 2");

    const fakeT = (key: string, vars?: Record<string, string | number>) =>
      vars ? `${key}:${JSON.stringify(vars)}` : key;
    expect(
      triageErrorMessage(fakeT as never, { triageErrorCode: "triage_interrupted", triageError: "raw" }),
    ).toBe("lan.triageInterrupted");
    expect(
      triageErrorMessage(fakeT as never, { triageErrorCode: "triage_timed_out", triageError: "raw" }),
    ).toBe("lan.triageError.timedOut");
    expect(
      triageErrorMessage(fakeT as never, { triageErrorCode: "project_not_allowed", triageError: "raw" }),
    ).toBe("lan.triageError.projectNotAllowed");
    expect(
      triageErrorMessage(fakeT as never, { triageErrorCode: "unknown_future_code", triageError: null }),
    ).toBe("lan.triageError.failed");
  });
});
