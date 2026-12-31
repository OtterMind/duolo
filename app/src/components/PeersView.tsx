import { useEffect, useMemo, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  Check,
  Copy,
  FileUp,
  FolderOpen,
  Globe,
  Link2,
  Paperclip,
  QrCode,
  Radio,
  RefreshCw,
  Send,
  ShieldCheck,
  Trash2,
  UserPlus,
  Users,
  X,
} from "lucide-react";

import { errorMessage, useI18n, type MessageKey, type Translate } from "../i18n";
import {
  api,
  type LanDiscoveredPeerView,
  type LanExchangeKind,
  type LanExchangeView,
  type LanInviteView,
  type LanPairingChallenge,
  type LanPeerView,
  type LanSnapshot,
  type Project,
  type Snapshot,
} from "../lib/api";
import { userProjects } from "../lib/format";
import { applyLanMutationReceipt, applyLanSnapshot, lanNeedsReview } from "../lib/lan";
import { composing } from "../lib/platform";
import { ago, clock } from "../lib/usage";
import type { ConfirmSpec } from "./Confirm";
import {
  deliveryErrorMessage,
  formatBytes,
  formatCode,
  formatCountdown,
  LanExchangeReview,
  LanPairRequestCard,
} from "./LanReview";

interface Props {
  snap: Snapshot | null;
  lan: LanSnapshot | null;
  loading: boolean;
  error?: unknown | null;
  onRefresh(): Promise<unknown>;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}

function deliveryLabelKey(status: LanExchangeView["deliveryStatus"]) {
  switch (status) {
    case "queued":
      return "peers.delivery.queued";
    case "sending":
      return "peers.delivery.sending";
    case "delivered":
      return "peers.delivery.delivered";
    case "failed":
      return "peers.delivery.failed";
    case "received":
      return "peers.delivery.received";
  }
}

function exchangeKindLabelKey(kind: string): MessageKey {
  switch (kind) {
    case "chat":
      return "peers.exchangeKind.chat";
    case "ask":
      return "peers.exchangeKind.ask";
    case "reply":
      return "peers.exchangeKind.reply";
    case "file":
      return "peers.exchangeKind.file";
    default:
      return "peers.exchangeKind.unknown";
  }
}

/** Returns the 3-field pinned-key invite string (`<ips:port> <code> <pk>`) when `payload` is present. */
export function inviteCopyString(invite: LanInviteView): string {
  return invite.payload.trim();
}

/** Formats an IP and optional port into a socket address (`ip:port` or `[ipv6]:port`). */
export function formatSocketAddr(ip: string, port: number | null): string {
  if (!port) return ip;
  return ip.includes(":") && !ip.startsWith("[") ? `[${ip}]:${port}` : `${ip}:${port}`;
}

export function PeersView({ snap, lan, loading, error = null, onRefresh, onConfirm, onError }: Props) {
  const { t, locale } = useI18n();
  const projects = useMemo(() => userProjects(snap).filter((p) => !p.host), [snap]);
  const [toggling, setToggling] = useState(false);
  const [selectedPeerId, setSelectedPeerId] = useState<string | null>(() => lan?.peers[0]?.peerId ?? null);
  const [challenge, setChallenge] = useState<LanPairingChallenge | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());

  const activeInvite = lan?.activeInvite ?? null;
  const hasCountdown =
    (activeInvite != null && activeInvite.expiresAt > nowMs) ||
    (challenge != null && challenge.expiresAt > nowMs) ||
    (lan?.incomingPairRequests.length ?? 0) > 0;

  useEffect(() => {
    if (!hasCountdown) return;
    setNowMs(Date.now());
    const id = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [hasCountdown]);

  useEffect(() => {
    const peers = lan?.peers ?? [];
    if (peers.length === 0) {
      if (selectedPeerId !== null) setSelectedPeerId(null);
      return;
    }
    if (!selectedPeerId || !peers.some((p) => p.peerId === selectedPeerId)) {
      setSelectedPeerId(peers[0].peerId);
    }
  }, [lan?.peers, selectedPeerId]);

  const copyText = (key: string, text: string) => {
    void navigator.clipboard
      .writeText(text)
      .then(() => {
        setCopiedKey(key);
        window.setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 1600);
      })
      .catch(onError);
  };

  const toggleEnabled = (enabled: boolean) => {
    setToggling(true);
    void api
      .lanSetEnabled(enabled)
      .then(applyLanSnapshot, onError)
      .finally(() => setToggling(false));
  };

  const selectedPeer = lan?.peers.find((p) => p.peerId === selectedPeerId) ?? lan?.peers[0] ?? null;

  return (
    <div className="peers-page">
      <div className="topbar" data-tauri-drag-region />
      <div className="peers-scroll">
        <div className="peers-body">
          <div className="peers-head">
            <div className="grow">
              <div className="peers-title-row">
                <h1>{t("peers.title")}</h1>
                {lan && (
                  <span className={`peers-status-pill ${lan.online ? "is-online" : lan.enabled ? "is-waiting" : ""}`}>
                    <span className="peers-status-dot" />
                    {lan.online
                      ? t("peers.statusOnline")
                      : lan.enabled
                        ? t("peers.statusOffline")
                        : t("peers.statusDisabled")}
                  </span>
                )}
              </div>
              {lan && (
                <div className="peers-endpoint-meta">
                  <span className="peers-meta-item">
                    {t("peers.peerId")}: <code className="lan-code-pill">{lan.peerId || "—"}</code>
                    {lan.peerId && (
                      <button
                        type="button"
                        className="icon-btn"
                        title={t("peers.copy")}
                        aria-label={t("peers.copy")}
                        onClick={() => copyText("self-id", lan.peerId)}
                      >
                        {copiedKey === "self-id" ? <Check size={12} /> : <Copy size={12} />}
                      </button>
                    )}
                  </span>
                  <span className="peers-meta-item">
                    {t("peers.listenPort")}: <code>{lan.listenPort ?? "—"}</code>
                  </span>
                  <span className="peers-meta-item">
                    {t("peers.candidateIps")}:{" "}
                    {lan.candidateIps.length > 0 ? (
                      lan.candidateIps.map((ip) => (
                        <button
                          key={ip}
                          type="button"
                          className="lan-ip-chip"
                          title={t("peers.copy")}
                          onClick={() => copyText(`ip-${ip}`, formatSocketAddr(ip, lan.listenPort))}
                        >
                          {ip}
                          {copiedKey === `ip-${ip}` && <Check size={11} />}
                        </button>
                      ))
                    ) : (
                      <span className="dim">{t("peers.noCandidateIps")}</span>
                    )}
                  </span>
                </div>
              )}
            </div>

            <button
              type="button"
              className="icon-btn"
              title={t("peers.refresh")}
              aria-label={t("peers.refresh")}
              disabled={loading}
              onClick={() => void onRefresh()}
            >
              <RefreshCw size={14} strokeWidth={1.75} className={loading ? "spin" : undefined} />
            </button>

            <label className="peers-enable-toggle">
              <span>{t("peers.enableToggle")}</span>
              <input
                type="checkbox"
                className="switch"
                aria-label={t("peers.enableToggle")}
                checked={lan?.enabled ?? false}
                disabled={!lan || toggling}
                onChange={(e) => toggleEnabled(e.target.checked)}
              />
            </label>
          </div>

          {!lan ? (
            error != null && !loading ? (
              <div className="peers-error-card" role="alert">
                <span>{t("peers.loadFailed", { message: errorMessage(t, error) })}</span>
                <button type="button" className="btn small" onClick={() => void onRefresh()}>
                  {t("peers.retry")}
                </button>
              </div>
            ) : (
              <div className="automations-empty">{t("common.pleaseWait")}</div>
            )
          ) : (
            <>
              <div className="peers-top-grid">
                <BotCardEditor lan={lan} projects={projects} onError={onError} />
                <PairingSection
                  lan={lan}
                  challenge={challenge}
                  nowMs={nowMs}
                  copiedKey={copiedKey}
                  onCopy={copyText}
                  onChallenge={setChallenge}
                  onError={onError}
                />
              </div>

              <section className="peers-workspace">
                <div className="peers-section-head">
                  <Users size={15} strokeWidth={1.75} />
                  <h2>{t("peers.pairedListTitle", { count: lan.peers.length })}</h2>
                </div>

                {lan.peers.length === 0 ? (
                  <div className="peers-empty-card">{t("peers.noPairedPeers")}</div>
                ) : (
                  <div className="peers-split">
                    <div className="peers-list" role="listbox" aria-label={t("peers.pairedListTitle", { count: lan.peers.length })}>
                      {lan.peers.map((peer) => {
                        const pending = lan.exchanges.filter(
                          (ex) => ex.peerId === peer.peerId && lanNeedsReview(ex),
                        ).length;
                        const active = peer.peerId === selectedPeer?.peerId;
                        return (
                          <button
                            key={peer.peerId}
                            type="button"
                            role="option"
                            aria-selected={active}
                            className={`peers-list-item ${active ? "is-active" : ""}`}
                            onClick={() => setSelectedPeerId(peer.peerId)}
                          >
                            <span className={`peers-dot ${peer.online ? "is-online" : ""}`} />
                            <div className="grow peers-list-main">
                              <div className="peers-list-name ellipsis">{peer.displayName || peer.peerId}</div>
                              <div className="peers-list-sub ellipsis">
                                {peer.online
                                  ? t("peers.peerOnline")
                                  : peer.lastSeen
                                    ? t("peers.lastSeen", { when: ago(Math.floor(peer.lastSeen / 1000), locale) })
                                    : t("peers.peerOffline")}
                              </div>
                            </div>
                            {pending > 0 && <span className="bot-panel-count">{pending}</span>}
                          </button>
                        );
                      })}
                    </div>

                    {selectedPeer && (
                      <PeerDetailPane
                        key={selectedPeer.peerId}
                        peer={selectedPeer}
                        exchanges={lan.exchanges.filter((ex) => ex.peerId === selectedPeer.peerId)}
                        copiedKey={copiedKey}
                        onCopy={copyText}
                        onConfirm={onConfirm}
                        onError={onError}
                        t={t}
                        locale={locale}
                      />
                    )}
                  </div>
                )}
              </section>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

function BotCardEditor({
  lan,
  projects,
  onError,
}: {
  lan: LanSnapshot;
  projects: Project[];
  onError(err: unknown): void;
}) {
  const { t } = useI18n();
  const [displayName, setDisplayName] = useState(lan.displayName);
  const [bio, setBio] = useState(lan.bio);
  const [allowedProjects, setAllowedProjects] = useState<string[]>(lan.allowedProjects);
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (dirty) return;
    setDisplayName(lan.displayName);
    setBio(lan.bio);
    setAllowedProjects(lan.allowedProjects);
  }, [lan.displayName, lan.bio, lan.allowedProjects, dirty]);

  const toggleProject = (id: string) => {
    setDirty(true);
    setAllowedProjects((prev) => (prev.includes(id) ? prev.filter((p) => p !== id) : [...prev, id]));
  };

  const save = (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    void api
      .lanUpdateProfile(displayName.trim(), bio.trim(), allowedProjects)
      .then((next) => {
        setDirty(false);
        applyLanSnapshot(next);
      }, onError)
      .finally(() => setSaving(false));
  };

  return (
    <form className="peers-card" onSubmit={save}>
      <div className="peers-card-head">
        <Globe size={15} strokeWidth={1.75} />
        <h2>{t("peers.botCardTitle")}</h2>
      </div>
      <p className="peers-card-hint">{t("peers.botCardHint")}</p>

      <label className="peers-field">
        <span>{t("peers.displayName")}</span>
        <input
          type="text"
          value={displayName}
          placeholder={t("peers.displayNamePlaceholder")}
          onChange={(e) => {
            setDisplayName(e.target.value);
            setDirty(true);
          }}
        />
      </label>

      <label className="peers-field">
        <span>{t("peers.bio")}</span>
        <textarea
          rows={2}
          value={bio}
          placeholder={t("peers.bioPlaceholder")}
          onChange={(e) => {
            setBio(e.target.value);
            setDirty(true);
          }}
        />
      </label>

      <div className="peers-field">
        <span>{t("peers.allowedProjects")}</span>
        <span className="peers-field-hint">{t("peers.allowedProjectsHint")}</span>
        {projects.length === 0 ? (
          <div className="peers-empty-inline">{t("peers.noProjectsToShare")}</div>
        ) : (
          <div className="peers-project-pills">
            {projects.map((p) => {
              const checked = allowedProjects.includes(p.id);
              return (
                <label key={p.id} className={`peers-project-pill ${checked ? "is-selected" : ""}`} title={p.root}>
                  <input type="checkbox" checked={checked} onChange={() => toggleProject(p.id)} />
                  <span className="ellipsis">{p.name}</span>
                </label>
              );
            })}
          </div>
        )}
      </div>

      <div className="peers-card-actions">
        <button type="submit" className="btn primary small" disabled={saving || !dirty}>
          {saving ? t("common.pleaseWait") : t("peers.saveProfile")}
        </button>
      </div>
    </form>
  );
}

function PairingSection({
  lan,
  challenge,
  nowMs,
  copiedKey,
  onCopy,
  onChallenge,
  onError,
}: {
  lan: LanSnapshot;
  challenge: LanPairingChallenge | null;
  nowMs: number;
  copiedKey: string | null;
  onCopy(key: string, text: string): void;
  onChallenge(next: LanPairingChallenge | null): void;
  onError(err: unknown): void;
}) {
  const { t } = useI18n();
  const [pairingPeerId, setPairingPeerId] = useState<string | null>(null);
  const [creatingInvite, setCreatingInvite] = useState(false);
  const [redeemPayload, setRedeemPayload] = useState("");
  const [redeemCode, setRedeemCode] = useState("");
  const [redeeming, setRedeeming] = useState(false);

  const invite = lan.activeInvite;
  const inviteExpired = invite != null && invite.expiresAt <= nowMs;

  const startPair = (peer: LanDiscoveredPeerView) => {
    const addr = peer.addrs[0];
    if (!addr) return;
    setPairingPeerId(peer.peerId);
    void api
      .lanRequestPair(peer.peerId, addr)
      .then(onChallenge, onError)
      .finally(() => setPairingPeerId(null));
  };

  const createInvite = () => {
    setCreatingInvite(true);
    void api
      .lanCreateInvite()
      .then(applyLanSnapshot, onError)
      .finally(() => setCreatingInvite(false));
  };

  const redeemInvite = (e: React.FormEvent) => {
    e.preventDefault();
    const payload = redeemPayload.trim();
    if (!payload) return;
    setRedeeming(true);
    void api
      .lanRedeemInvite(payload, redeemCode.trim() || undefined)
      .then((next) => {
        setRedeemPayload("");
        setRedeemCode("");
        applyLanSnapshot(next);
      }, onError)
      .finally(() => setRedeeming(false));
  };

  return (
    <div className="peers-card">
      <div className="peers-card-head">
        <Link2 size={15} strokeWidth={1.75} />
        <h2>{t("peers.pairingTitle")}</h2>
      </div>

      {lan.incomingPairRequests.length > 0 && (
        <div className="peers-subblock">
          <div className="peers-subhead">
            <ShieldCheck size={13} strokeWidth={1.9} />
            <span>{t("peers.incomingRequests", { count: lan.incomingPairRequests.length })}</span>
          </div>
          <div className="peers-stack">
            {lan.incomingPairRequests.map((req) => (
              <LanPairRequestCard key={req.requestId} request={req} onError={onError} />
            ))}
          </div>
        </div>
      )}

      {challenge && challenge.expiresAt > nowMs && (
        <div className="lan-pair-card is-challenge">
          <div className="peers-challenge-head">
            <strong className="ellipsis">
              {t("peers.challengeTitle", { name: challenge.displayName || challenge.peerId })}
            </strong>
            <button
              type="button"
              className="icon-btn"
              title={t("common.collapse")}
              aria-label={t("common.collapse")}
              onClick={() => onChallenge(null)}
            >
              <X size={13} />
            </button>
          </div>
          <div className="lan-sas-box">
            <span className="lan-sas-label">{t("lan.sasLabel")}</span>
            <code className="lan-sas-code">{formatCode(challenge.sasCode)}</code>
            <span className="lan-sas-hint">
              {t("peers.challengeHint", { ttl: formatCountdown(challenge.expiresAt, nowMs) })}
            </span>
          </div>
        </div>
      )}

      <div className="peers-subblock">
        <div className="peers-subhead">
          <Radio size={13} strokeWidth={1.75} />
          <span>{t("peers.discoveredTitle")}</span>
        </div>
        {lan.discovered.length === 0 ? (
          <div className="peers-empty-inline">
            {lan.enabled ? t("peers.noDiscoveredPeers") : t("peers.enableToDiscover")}
          </div>
        ) : (
          <div className="peers-discovered-list">
            {lan.discovered.map((peer) => (
              <div key={peer.peerId} className="peers-discovered-row">
                <div className="grow peers-list-main">
                  <div className="peers-list-name ellipsis">{peer.displayName || peer.peerId}</div>
                  <div className="peers-list-sub ellipsis">
                    {peer.addrs[0] || peer.peerId}
                    {peer.bio ? ` · ${peer.bio}` : ""}
                  </div>
                </div>
                {peer.alreadyPaired ? (
                  <span className="peers-badge">{t("peers.alreadyPaired")}</span>
                ) : (
                  <button
                    type="button"
                    className="btn small"
                    disabled={pairingPeerId === peer.peerId || peer.addrs.length === 0}
                    onClick={() => startPair(peer)}
                  >
                    <UserPlus size={12} strokeWidth={1.9} />
                    {pairingPeerId === peer.peerId ? t("common.pleaseWait") : t("peers.pairButton")}
                  </button>
                )}
              </div>
            ))}
          </div>
        )}
      </div>

      <div className="peers-subblock">
        <div className="peers-subhead">
          <QrCode size={13} strokeWidth={1.75} />
          <span className="grow">{t("peers.inviteTitle")}</span>
          <button
            type="button"
            className="btn small"
            disabled={!lan.enabled || creatingInvite}
            onClick={createInvite}
          >
            <QrCode size={12} strokeWidth={1.75} />
            {creatingInvite
              ? t("common.pleaseWait")
              : invite && !inviteExpired
                ? t("peers.newInvite")
                : t("peers.generateInvite")}
          </button>
        </div>

        {invite && !inviteExpired && (
          <div className="peers-invite-box">
            {invite.qrSvg && (
              <img
                className="peers-qr"
                src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(invite.qrSvg)}`}
                alt={t("peers.inviteQrAlt")}
                width={148}
                height={148}
              />
            )}
            <div className="grow peers-invite-details">
              <div className="peers-invite-code-row">
                <span className="dim">{t("peers.inviteCode")}:</span>
                <code className="lan-sas-code">{formatCode(invite.code)}</code>
              </div>
              {inviteCopyString(invite) && (
                <div className="peers-invite-payload-row">
                  <code className="lan-code-pill ellipsis grow" title={inviteCopyString(invite)}>
                    {inviteCopyString(invite)}
                  </code>
                  <button
                    type="button"
                    className="btn small"
                    onClick={() => onCopy("invite", inviteCopyString(invite))}
                  >
                    {copiedKey === "invite" ? <Check size={12} /> : <Copy size={12} />}
                    {t("peers.copy")}
                  </button>
                </div>
              )}
              <div className="peers-invite-meta">
                <span>{t("peers.inviteExpires", { ttl: formatCountdown(invite.expiresAt, nowMs) })}</span>
                <span>{t("peers.inviteAttempts", { n: invite.attemptsLeft })}</span>
              </div>
            </div>
          </div>
        )}
      </div>

      <form className="peers-subblock peers-redeem-form" onSubmit={redeemInvite}>
        <div className="peers-subhead">
          <span>{t("peers.redeemTitle")}</span>
        </div>
        <div className="peers-redeem-inputs">
          <input
            type="text"
            className="grow"
            value={redeemPayload}
            placeholder={t("peers.redeemPayloadPlaceholder")}
            onChange={(e) => setRedeemPayload(e.target.value)}
          />
          <input
            type="text"
            className="peers-redeem-code"
            value={redeemCode}
            placeholder={t("peers.redeemCodePlaceholder")}
            maxLength={12}
            onChange={(e) => setRedeemCode(e.target.value)}
          />
          <button
            type="submit"
            className="btn primary small"
            disabled={redeeming || !redeemPayload.trim()}
          >
            {redeeming ? t("common.pleaseWait") : t("peers.redeemButton")}
          </button>
        </div>
      </form>
    </div>
  );
}

function PeerDetailPane({
  peer,
  exchanges,
  copiedKey,
  onCopy,
  onConfirm,
  onError,
  t,
  locale,
}: {
  peer: LanPeerView;
  exchanges: LanExchangeView[];
  copiedKey: string | null;
  onCopy(key: string, text: string): void;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
  t: Translate;
  locale: string;
}) {
  const serverAddr = peer.addrs[0] ?? "";
  const [addrInput, setAddrInput] = useState(serverAddr);
  const [addrDirty, setAddrDirty] = useState(false);
  const [updatingAddr, setUpdatingAddr] = useState(false);
  const [kind, setKind] = useState<LanExchangeKind>("chat");
  const [projectHint, setProjectHint] = useState<string>("");
  const [messageText, setMessageText] = useState("");
  const [sending, setSending] = useState(false);
  const [sendingFile, setSendingFile] = useState(false);
  const [manualFilePath, setManualFilePath] = useState("");
  const [showManualPath, setShowManualPath] = useState(false);

  useEffect(() => {
    setAddrDirty(false);
  }, [peer.peerId]);

  useEffect(() => {
    if (!addrDirty) {
      setAddrInput(serverAddr);
    }
  }, [peer.peerId, serverAddr, addrDirty]);

  const sortedExchanges = useMemo(
    () => [...exchanges].sort((a, b) => a.createdAt - b.createdAt),
    [exchanges],
  );

  const hasManualAddr = (peer.manualAddrs?.length ?? 0) > 0;

  const saveAddr = (e: React.FormEvent) => {
    e.preventDefault();
    const addr = addrInput.trim();
    if (!addr) return;
    setUpdatingAddr(true);
    void api
      .lanUpdatePeerAddr(peer.peerId, addr)
      .then((next) => {
        setAddrDirty(false);
        applyLanSnapshot(next);
      }, onError)
      .finally(() => setUpdatingAddr(false));
  };

  const resetAddr = () => {
    setUpdatingAddr(true);
    void api
      .lanUpdatePeerAddr(peer.peerId, "")
      .then((next) => {
        setAddrDirty(false);
        applyLanSnapshot(next);
      }, onError)
      .finally(() => setUpdatingAddr(false));
  };

  const requestUnpair = () => {
    onConfirm({
      title: t("peers.unpairTitle", { name: peer.displayName || peer.peerId }),
      body: t("peers.unpairBody"),
      action: t("peers.unpairAction"),
      danger: true,
      run: async () => {
        const next = await api.lanUnpair(peer.peerId);
        applyLanSnapshot(next);
      },
    });
  };

  const sendMessage = () => {
    const trimmed = messageText.trim();
    if (!trimmed || sending) return;
    const hint = kind === "ask" ? projectHint.trim() : "";
    setSending(true);
    void api
      .lanSendMessage(peer.peerId, kind, trimmed, hint || null, null)
      .then((receipt) => {
        setMessageText("");
        if (kind === "ask") setProjectHint("");
        applyLanMutationReceipt(receipt);
      }, onError)
      .finally(() => setSending(false));
  };

  const sendFilePath = (path: string) => {
    const trimmed = path.trim();
    if (!trimmed || sendingFile) return;
    setSendingFile(true);
    void api
      .lanSendFile(peer.peerId, trimmed)
      .then((receipt) => {
        setManualFilePath("");
        setShowManualPath(false);
        applyLanMutationReceipt(receipt);
      }, onError)
      .finally(() => setSendingFile(false));
  };

  const pickAndSendFile = async () => {
    try {
      const picked = await openDialog({ multiple: false, directory: false });
      if (typeof picked === "string" && picked) {
        sendFilePath(picked);
      }
    } catch {
      setShowManualPath(true);
    }
  };

  return (
    <div className="peers-detail">
      <div className="peers-detail-head">
        <div className="grow peers-detail-who">
          <div className="peers-detail-name-row">
            <span className={`peers-dot ${peer.online ? "is-online" : ""}`} />
            <h3>{peer.displayName || peer.peerId}</h3>
            <code className="lan-code-pill" title={peer.peerId}>
              {peer.peerId}
            </code>
          </div>
          {peer.bio && <p className="peers-detail-bio">{peer.bio}</p>}
          <div className="peers-detail-meta">
            <span>{t("peers.pairedOn", { date: clock(Math.floor(peer.pairedAt / 1000), locale) })}</span>
            {peer.lastSeen != null && (
              <span>{t("peers.lastSeen", { when: ago(Math.floor(peer.lastSeen / 1000), locale) })}</span>
            )}
          </div>
        </div>
        <button type="button" className="btn small danger" onClick={requestUnpair}>
          <Trash2 size={13} strokeWidth={1.75} />
          {t("peers.unpairButton")}
        </button>
      </div>

      <form className="peers-addr-bar" onSubmit={saveAddr}>
        <label className="peers-addr-label" htmlFor="peer-addr-input">
          {t("peers.peerAddr")}
        </label>
        <input
          id="peer-addr-input"
          type="text"
          className="grow"
          value={addrInput}
          placeholder="192.168.1.20:47420"
          onChange={(e) => {
            setAddrInput(e.target.value);
            setAddrDirty(true);
          }}
        />
        <button type="submit" className="btn small" disabled={updatingAddr || !addrInput.trim()}>
          {updatingAddr ? t("common.pleaseWait") : t("peers.updateAddr")}
        </button>
        {hasManualAddr && (
          <button type="button" className="btn small" disabled={updatingAddr} onClick={resetAddr}>
            {t("peers.resetAddr")}
          </button>
        )}
      </form>

      <div className="peers-timeline">
        {sortedExchanges.length === 0 ? (
          <div className="peers-empty-inline">{t("peers.noExchanges")}</div>
        ) : (
          sortedExchanges.map((ex) => {
            const outbound = ex.direction === "outbound";
            const needsReview = lanNeedsReview(ex);
            return (
              <div key={ex.exchangeId} className={`peers-exchange ${outbound ? "is-outbound" : "is-inbound"}`}>
                <div className="peers-exchange-head">
                  <strong>{outbound ? t("peers.you") : ex.peerName || peer.displayName}</strong>
                  <span className="peers-kind-pill">{t(exchangeKindLabelKey(ex.kind))}</span>
                  {ex.projectId && <span className="lan-project-pill">{ex.projectId}</span>}
                  <span className="grow" />
                  <span className="dim">{clock(Math.floor(ex.createdAt / 1000), locale)}</span>
                  <span className={`peers-delivery is-${ex.deliveryStatus}`}>
                    {t(deliveryLabelKey(ex.deliveryStatus))}
                  </span>
                </div>

                {ex.deliveryStatus === "failed" && (() => {
                  const err = deliveryErrorMessage(t, ex);
                  return err ? <div className="lan-error-banner">{err}</div> : null;
                })()}

                {ex.kind === "file" ? (
                  <div className="peers-file-card">
                    <Paperclip size={14} strokeWidth={1.75} />
                    <div className="grow peers-file-info">
                      <div className="ellipsis">
                        <strong>{ex.fileName ?? t("peers.unnamedFile")}</strong>
                        {ex.fileSize != null && <span className="dim"> · {formatBytes(ex.fileSize)}</span>}
                      </div>
                      {ex.fileSha256 && (
                        <div className="dim ellipsis">SHA-256: {ex.fileSha256.slice(0, 16)}…</div>
                      )}
                      {ex.filePath && (
                        <div className="peers-file-path-row">
                          <code className="lan-code-pill ellipsis grow" title={ex.filePath}>
                            {ex.filePath}
                          </code>
                          <button
                            type="button"
                            className="icon-btn"
                            title={t("peers.copy")}
                            aria-label={t("peers.copy")}
                            onClick={() => onCopy(`file-${ex.exchangeId}`, ex.filePath!)}
                          >
                            {copiedKey === `file-${ex.exchangeId}` ? <Check size={12} /> : <Copy size={12} />}
                          </button>
                          {!__WEB__ && (
                            <button
                              type="button"
                              className="icon-btn"
                              title={t("peers.revealFile")}
                              aria-label={t("peers.revealFile")}
                              onClick={() => void api.reveal(ex.filePath!).catch(onError)}
                            >
                              <FolderOpen size={12} />
                            </button>
                          )}
                        </div>
                      )}
                    </div>
                  </div>
                ) : needsReview ? (
                  <LanExchangeReview exchange={ex} onError={onError} />
                ) : (
                  <>
                    {ex.text && <p className="peers-exchange-text lan-selectable">{ex.text}</p>}
                    {ex.draftReply && ex.triageStatus === "sent" && (
                      <div className="peers-sent-reply">
                        <span className="dim">{t("peers.repliedPrefix")}:</span> {ex.draftReply}
                      </div>
                    )}
                  </>
                )}
              </div>
            );
          })
        )}
      </div>

      <div className="peers-composer">
        <div className="peers-composer-bar">
          <div className="settings-segmented" role="tablist" aria-label={t("peers.messageKind")}>
            {(["chat", "ask"] as const).map((k) => (
              <button
                key={k}
                type="button"
                role="tab"
                aria-selected={kind === k}
                className={kind === k ? "is-on" : ""}
                onClick={() => setKind(k)}
              >
                {k === "chat" ? t("peers.kindChat") : t("peers.kindAsk")}
              </button>
            ))}
          </div>

          {kind === "ask" && (
            <input
              type="text"
              className="peers-project-hint"
              aria-label={t("peers.targetProject")}
              placeholder={t("peers.projectHintPlaceholder")}
              value={projectHint}
              onChange={(e) => setProjectHint(e.target.value)}
            />
          )}

          <span className="grow" />

          <button
            type="button"
            className="btn small"
            disabled={sendingFile}
            onClick={() => void pickAndSendFile()}
          >
            <FileUp size={13} strokeWidth={1.75} />
            {sendingFile ? t("common.pleaseWait") : t("peers.sendFile")}
          </button>
          {__WEB__ && (
            <button
              type="button"
              className="link-btn"
              onClick={() => setShowManualPath((s) => !s)}
            >
              {t("peers.enterPath")}
            </button>
          )}
        </div>

        {showManualPath && (
          <form
            className="peers-manual-file"
            onSubmit={(e) => {
              e.preventDefault();
              sendFilePath(manualFilePath);
            }}
          >
            <input
              type="text"
              className="grow"
              value={manualFilePath}
              placeholder={t("peers.filePathPlaceholder")}
              onChange={(e) => setManualFilePath(e.target.value)}
            />
            <button type="submit" className="btn small primary" disabled={sendingFile || !manualFilePath.trim()}>
              {t("peers.send")}
            </button>
          </form>
        )}

        <div className="peers-composer-row">
          <textarea
            rows={2}
            className="grow"
            value={messageText}
            placeholder={kind === "ask" ? t("peers.askPlaceholder") : t("peers.chatPlaceholder")}
            disabled={sending}
            onChange={(e) => setMessageText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey && !composing(e.nativeEvent)) {
                e.preventDefault();
                sendMessage();
              }
            }}
          />
          <button
            type="button"
            className="btn primary"
            disabled={sending || !messageText.trim()}
            onClick={sendMessage}
          >
            <Send size={13} strokeWidth={1.9} />
            {sending ? t("lan.sending") : t("peers.send")}
          </button>
        </div>
      </div>
    </div>
  );
}
