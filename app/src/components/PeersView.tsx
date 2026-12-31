import { useEffect, useMemo, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  Bot,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  FileUp,
  FolderOpen,
  Link2,
  Paperclip,
  Pencil,
  Plus,
  RefreshCw,
  Send,
  ShieldCheck,
  Trash2,
  Users,
  X,
} from "lucide-react";

import { errorMessage, useI18n, type MessageKey, type Translate } from "../i18n";
import {
  api,
  type ExposedBotCard,
  type LanExchangeKind,
  type LanExchangeView,
  type LanInviteView,
  type LanPeerView,
  type LanSnapshot,
  type LocalBotCard,
  type Project,
  type Snapshot,
} from "../lib/api";
import { applyLanMutationReceipt, applyLanSnapshot, lanNeedsReview } from "../lib/lan";
import { userProjects } from "../lib/format";
import { composing } from "../lib/platform";
import { ago, clock } from "../lib/usage";
import type { ConfirmSpec } from "./Confirm";
import {
  deliveryErrorMessage,
  formatBytes,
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

export function inviteCopyString(invite: LanInviteView): string {
  return invite.payload.trim();
}

/** Formats an IP and optional port into a socket address (`ip:port` or `[ipv6]:port`). */
export function formatSocketAddr(ip: string, port: number | null): string {
  if (!port) return ip;
  return ip.includes(":") && !ip.startsWith("[") ? `[${ip}]:${port}` : `${ip}:${port}`;
}

function createBotId(name: string, existing: LocalBotCard[]): string {
  const slug =
    name
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 24) || "bot";
  const used = new Set(existing.map((b) => b.id));
  if (!used.has(slug)) return slug;
  let i = 2;
  while (used.has(`${slug}-${i}`)) i += 1;
  return `${slug}-${i}`;
}

export function PeersView({ snap, lan, loading, error = null, onRefresh, onConfirm, onError }: Props) {
  const { t, locale } = useI18n();
  const projects = useMemo(() => userProjects(snap).filter((p) => !p.host), [snap]);
  const [toggling, setToggling] = useState(false);
  const [selectedPeerId, setSelectedPeerId] = useState<string | null>(() => lan?.peers[0]?.peerId ?? null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [copyingPairing, setCopyingPairing] = useState(false);
  const [pairingCopied, setPairingCopied] = useState(false);
  const [showPaste, setShowPaste] = useState(false);
  const [redeemPayload, setRedeemPayload] = useState("");
  const [redeeming, setRedeeming] = useState(false);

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

  const copyPairingString = async () => {
    if (!lan || !lan.enabled || copyingPairing) return;
    setCopyingPairing(true);
    try {
      const now = Date.now();
      const active = lan.activeInvite;
      const existing =
        active && active.expiresAt > now && active.attemptsLeft > 0 ? inviteCopyString(active) : "";
      let pairingText = existing;
      if (!pairingText) {
        const next = await api.lanCreateInvite();
        applyLanSnapshot(next);
        pairingText = next.activeInvite ? inviteCopyString(next.activeInvite) : "";
      }
      if (pairingText) {
        await navigator.clipboard.writeText(pairingText);
        setPairingCopied(true);
        window.setTimeout(() => setPairingCopied(false), 3000);
      }
    } catch (err) {
      onError(err);
    } finally {
      setCopyingPairing(false);
    }
  };

  const redeemInvite = (e: React.FormEvent) => {
    e.preventDefault();
    const payload = redeemPayload.trim();
    if (!payload || redeeming) return;
    setRedeeming(true);
    void api
      .lanRedeemInvite(payload)
      .then((next) => {
        setRedeemPayload("");
        setShowPaste(false);
        applyLanSnapshot(next);
      }, onError)
      .finally(() => setRedeeming(false));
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
            <div className="peers-title-row grow">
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
              <button
                type="button"
                className="btn primary small peers-copy-pairing-btn"
                disabled={!lan.enabled || copyingPairing}
                onClick={() => void copyPairingString()}
              >
                {pairingCopied ? <Check size={13} strokeWidth={2} /> : <Copy size={13} strokeWidth={1.75} />}
                {copyingPairing
                  ? t("common.pleaseWait")
                  : pairingCopied
                    ? t("peers.pairingCopied")
                    : t("peers.copyPairing")}
              </button>
            )}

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

          {lan && (
            <div className="peers-pairing-strip">
              <div className="peers-pairing-strip-row">
                <button
                  type="button"
                  className="link-btn peers-paste-toggle"
                  aria-expanded={showPaste}
                  onClick={() => setShowPaste((v) => !v)}
                >
                  {showPaste ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                  <Link2 size={12} strokeWidth={1.75} />
                  <span>{t("peers.pastePairingToggle")}</span>
                </button>
                {pairingCopied && (
                  <span className="peers-pairing-hint" role="status">
                    {t("peers.copyPairingHint")}
                  </span>
                )}
              </div>

              {showPaste && (
                <form className="peers-redeem-form" onSubmit={redeemInvite}>
                  <div className="peers-redeem-inputs">
                    <input
                      id="peers-redeem-input"
                      type="text"
                      className="grow"
                      aria-label={t("peers.pastePairingToggle")}
                      value={redeemPayload}
                      placeholder={t("peers.redeemPayloadPlaceholder")}
                      onChange={(e) => setRedeemPayload(e.target.value)}
                    />
                    <button
                      type="submit"
                      className="btn primary small"
                      disabled={redeeming || !redeemPayload.trim()}
                    >
                      {redeeming ? t("common.pleaseWait") : t("peers.pairButton")}
                    </button>
                  </div>
                </form>
              )}
            </div>
          )}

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
              {lan.incomingPairRequests.length > 0 && (
                <section className="peers-card peers-incoming-card">
                  <div className="peers-subhead">
                    <ShieldCheck size={13} strokeWidth={1.9} />
                    <span>{t("peers.incomingRequests", { count: lan.incomingPairRequests.length })}</span>
                  </div>
                  <div className="peers-stack">
                    {lan.incomingPairRequests.map((req) => (
                      <LanPairRequestCard key={req.requestId} request={req} onError={onError} />
                    ))}
                  </div>
                </section>
              )}

              <ProjectBotsSection lan={lan} projects={projects} hasSnap={snap !== null} onError={onError} />

              <section className="peers-workspace">
                <div className="peers-section-head">
                  <Users size={15} strokeWidth={1.75} />
                  <h2>{t("peers.pairedListTitle", { count: lan.peers.length })}</h2>
                </div>

                {lan.peers.length === 0 ? (
                  <div className="peers-empty-card">{t("peers.noPairedPeers")}</div>
                ) : (
                  <div className="peers-split">
                    <div
                      className="peers-list"
                      role="listbox"
                      aria-label={t("peers.pairedListTitle", { count: lan.peers.length })}
                    >
                      {lan.peers.map((peer) => {
                        const pending = lan.exchanges.filter(
                          (ex) => ex.peerId === peer.peerId && lanNeedsReview(ex),
                        ).length;
                        const active = peer.peerId === selectedPeer?.peerId;
                        const peerBots = peer.bots ?? [];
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
                                {peerBots.length > 0
                                  ? peerBots.map((b) => `@${b.name}`).join(" ")
                                  : peer.online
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

interface BotDraft {
  id: string | null;
  name: string;
  bio: string;
  projects: string[];
  enabled: boolean;
  autoTriage: boolean;
}

function ProjectBotsSection({
  lan,
  projects,
  hasSnap,
  onError,
}: {
  lan: LanSnapshot;
  projects: Project[];
  hasSnap: boolean;
  onError(err: unknown): void;
}) {
  const { t } = useI18n();
  const bots = lan.bots ?? [];
  const [displayName, setDisplayName] = useState(lan.displayName);
  const [nameDirty, setNameDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [editing, setEditing] = useState<BotDraft | null>(null);

  useEffect(() => {
    if (!nameDirty) setDisplayName(lan.displayName);
  }, [lan.displayName, nameDirty]);

  const projectNames = useMemo(() => new Map(projects.map((p) => [p.id, p.name])), [projects]);
  const validProjectIds = useMemo(() => new Set(projects.map((p) => p.id)), [projects]);
  const cleanBots = (list: LocalBotCard[]) =>
    hasSnap
      ? list.map((b) => ({ ...b, projects: b.projects.filter((pid) => validProjectIds.has(pid)) }))
      : list;

  const saveBots = (nextBots: LocalBotCard[], nextName = lan.displayName) => {
    setSaving(true);
    return api
      .lanUpdateProfile(nextName.trim(), lan.bio, lan.allowedProjects, cleanBots(nextBots))
      .then((next) => {
        applyLanSnapshot(next);
        return next;
      }, onError)
      .finally(() => setSaving(false));
  };

  const saveNodeName = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = displayName.trim();
    if (!trimmed || saving) return;
    setSaving(true);
    void api
      .lanUpdateProfile(trimmed, lan.bio, lan.allowedProjects, cleanBots(bots))
      .then((next) => {
        setNameDirty(false);
        applyLanSnapshot(next);
      }, onError)
      .finally(() => setSaving(false));
  };

  const startAdd = () => {
    setEditing({ id: null, name: "", bio: "", projects: [], enabled: false, autoTriage: true });
  };

  const startEdit = (bot: LocalBotCard) => {
    setEditing({
      id: bot.id,
      name: bot.name,
      bio: bot.bio,
      projects: [...bot.projects],
      enabled: bot.enabled,
      autoTriage: bot.autoTriage ?? true,
    });
  };

  const toggleCardEnabled = (bot: LocalBotCard) => {
    if (saving) return;
    const nextBots = bots.map((b) => (b.id === bot.id ? { ...b, enabled: !b.enabled } : b));
    void saveBots(nextBots);
  };

  const toggleCardAutoTriage = (bot: LocalBotCard) => {
    if (saving) return;
    const current = bot.autoTriage ?? true;
    const nextBots = bots.map((b) => (b.id === bot.id ? { ...b, autoTriage: !current } : b));
    void saveBots(nextBots);
  };

  const deleteBot = (botId: string) => {
    if (saving) return;
    const nextBots = bots.filter((b) => b.id !== botId);
    void saveBots(nextBots).then((next) => {
      if (next && editing?.id === botId) setEditing(null);
    });
  };

  const saveDraft = (e: React.FormEvent) => {
    e.preventDefault();
    if (!editing || saving) return;
    const trimmedName = editing.name.trim();
    if (!trimmedName) return;
    const id = editing.id ?? createBotId(trimmedName, bots);
    const validIds = new Set(projects.map((p) => p.id));
    const card: LocalBotCard = {
      id,
      name: trimmedName,
      bio: editing.bio.trim(),
      projects: editing.projects.filter((pid) => validIds.has(pid)),
      enabled: editing.enabled,
      autoTriage: editing.autoTriage,
    };
    const nextBots = editing.id
      ? bots.map((b) => (b.id === editing.id ? card : b))
      : [...bots, card];
    void saveBots(nextBots).then((next) => {
      if (next) setEditing(null);
    });
  };

  const toggleDraftProject = (projectId: string) => {
    setEditing((cur) => {
      if (!cur) return cur;
      const exists = cur.projects.includes(projectId);
      return {
        ...cur,
        projects: exists ? cur.projects.filter((p) => p !== projectId) : [...cur.projects, projectId],
      };
    });
  };

  return (
    <section className="peers-card peers-bots-section">
      <div className="peers-bots-header">
        <div className="grow">
          <div className="peers-card-head">
            <Bot size={15} strokeWidth={1.75} />
            <h2>{t("peers.myBotsTitle")}</h2>
          </div>
          <p className="peers-card-hint">{t("peers.myBotsHint")}</p>
        </div>

        <form className="peers-node-name-form" onSubmit={saveNodeName}>
          <label className="peers-node-name-label" htmlFor="peers-node-name-input">
            {t("peers.displayName")}
          </label>
          <input
            id="peers-node-name-input"
            type="text"
            value={displayName}
            placeholder={t("peers.displayNamePlaceholder")}
            onChange={(e) => {
              setDisplayName(e.target.value);
              setNameDirty(true);
            }}
          />
          {nameDirty && (
            <button
              type="submit"
              className="btn small primary"
              disabled={saving || !displayName.trim()}
            >
              {t("peers.saveNodeName")}
            </button>
          )}
        </form>

        {!editing && (
          <button type="button" className="btn small" onClick={startAdd}>
            <Plus size={13} strokeWidth={1.9} />
            {t("peers.addBot")}
          </button>
        )}
      </div>

      {editing && (
        <form className="peers-bot-editor" onSubmit={saveDraft}>
          <div className="peers-bot-editor-row">
            <label className="peers-field grow">
              <span>{t("peers.botName")}</span>
              <input
                type="text"
                value={editing.name}
                placeholder={t("peers.botNamePlaceholder")}
                onChange={(e) => setEditing((cur) => (cur ? { ...cur, name: e.target.value } : cur))}
              />
            </label>
            <label className="peers-bot-enable-check">
              <input
                type="checkbox"
                checked={editing.enabled}
                onChange={(e) => setEditing((cur) => (cur ? { ...cur, enabled: e.target.checked } : cur))}
              />
              <span>{t("peers.botEnableOnSave")}</span>
            </label>
          </div>

          <label className="peers-bot-auto-triage-check" title={t("peers.botAutoTriageHint")}>
            <input
              type="checkbox"
              checked={editing.autoTriage}
              onChange={(e) => setEditing((cur) => (cur ? { ...cur, autoTriage: e.target.checked } : cur))}
            />
            <span className="peers-bot-auto-triage-copy">
              <span>{t("peers.botAutoTriage")}</span>
              <span className="peers-field-hint">{t("peers.botAutoTriageHint")}</span>
            </span>
          </label>

          <label className="peers-field">
            <span>{t("peers.bio")}</span>
            <textarea
              rows={2}
              value={editing.bio}
              placeholder={t("peers.botBioPlaceholder")}
              onChange={(e) => setEditing((cur) => (cur ? { ...cur, bio: e.target.value } : cur))}
            />
          </label>

          <div className="peers-field">
            <span>{t("peers.boundProjects")}</span>
            <span className="peers-field-hint">{t("peers.boundProjectsHint")}</span>
            {projects.length === 0 ? (
              <div className="peers-empty-inline">{t("peers.noProjectsToShare")}</div>
            ) : (
              <div className="peers-project-pills">
                {projects.map((p) => {
                  const checked = editing.projects.includes(p.id);
                  return (
                    <label
                      key={p.id}
                      className={`peers-project-pill ${checked ? "is-selected" : ""}`}
                      title={p.root}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => toggleDraftProject(p.id)}
                      />
                      <span className="ellipsis">{p.name}</span>
                    </label>
                  );
                })}
              </div>
            )}
          </div>

          <div className="peers-bot-editor-actions">
            <button type="button" className="btn small" onClick={() => setEditing(null)}>
              {t("common.cancel")}
            </button>
            <button
              type="submit"
              className="btn primary small"
              disabled={saving || !editing.name.trim()}
            >
              {saving ? t("common.pleaseWait") : t("peers.saveBot")}
            </button>
          </div>
        </form>
      )}

      {bots.length === 0 ? (
        !editing && <div className="peers-empty-inline">{t("peers.noBotsYet")}</div>
      ) : (
        <div className="peers-bot-grid">
          {bots.map((bot) => (
            <div
              key={bot.id}
              className={`peers-bot-card ${bot.enabled ? "is-enabled" : "is-hidden"}`}
            >
              <div className="peers-bot-card-head">
                <span className="peers-bot-handle ellipsis">@{bot.name}</span>
                <span className={`peers-bot-state ${bot.enabled ? "is-enabled" : ""}`}>
                  {bot.enabled ? t("peers.botEnabled") : t("peers.botHidden")}
                </span>
                <input
                  type="checkbox"
                  className="switch"
                  aria-label={`@${bot.name}`}
                  checked={bot.enabled}
                  disabled={saving}
                  onChange={() => toggleCardEnabled(bot)}
                />
              </div>

              {bot.bio && <p className="peers-bot-card-bio">{bot.bio}</p>}

              <div className="peers-bot-card-projects">
                {bot.projects.length === 0 ? (
                  <span className="dim">{t("peers.botNoProjects")}</span>
                ) : (
                  bot.projects.map((pid) => (
                    <span key={pid} className="lan-project-pill">
                      {projectNames.get(pid) ?? pid}
                    </span>
                  ))
                )}
              </div>

              <label className="peers-bot-card-triage" title={t("peers.botAutoTriageHint")}>
                <span className="peers-bot-card-triage-label">
                  {bot.autoTriage ?? true ? t("peers.botAutoTriageOn") : t("peers.botAutoTriageOff")}
                </span>
                <input
                  type="checkbox"
                  className="switch"
                  aria-label={`${t("peers.botAutoTriage")} @${bot.name}`}
                  checked={bot.autoTriage ?? true}
                  disabled={saving}
                  onChange={() => toggleCardAutoTriage(bot)}
                />
              </label>

              <div className="peers-bot-card-actions">
                <button
                  type="button"
                  className="icon-btn"
                  title={t("peers.editBot")}
                  aria-label={t("peers.editBot")}
                  disabled={saving}
                  onClick={() => startEdit(bot)}
                >
                  <Pencil size={12} strokeWidth={1.75} />
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  title={t("peers.deleteBot")}
                  aria-label={t("peers.deleteBot")}
                  disabled={saving}
                  onClick={() => deleteBot(bot.id)}
                >
                  <Trash2 size={12} strokeWidth={1.75} />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}
    </section>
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
  const peerBots = peer.bots ?? [];
  const serverAddr = peer.addrs[0] ?? "";
  const [addrInput, setAddrInput] = useState(serverAddr);
  const [addrDirty, setAddrDirty] = useState(false);
  const [updatingAddr, setUpdatingAddr] = useState(false);
  const [kind, setKind] = useState<LanExchangeKind>("chat");
  const [selectedBotId, setSelectedBotId] = useState<string | null>(null);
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

  useEffect(() => {
    if (selectedBotId && !peerBots.some((b) => b.id === selectedBotId)) {
      setSelectedBotId(null);
    }
  }, [peerBots, selectedBotId]);

  const selectedBot: ExposedBotCard | null =
    peerBots.find((b) => b.id === selectedBotId) ?? null;

  const sortedExchanges = useMemo(
    () => [...exchanges].sort((a, b) => a.createdAt - b.createdAt),
    [exchanges],
  );

  const hasManualAddr = (peer.manualAddrs?.length ?? 0) > 0;

  const selectBotPill = (bot: ExposedBotCard) => {
    if (selectedBotId === bot.id) {
      setSelectedBotId(null);
      return;
    }
    setSelectedBotId(bot.id);
    setKind("ask");
  };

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
    const isAsk = kind === "ask";
    const hint = isAsk && !selectedBot ? projectHint.trim() : "";
    const targetBotId = isAsk && selectedBot ? selectedBot.id : null;
    const targetBotName = isAsk && selectedBot ? selectedBot.name : null;
    setSending(true);
    void api
      .lanSendMessage(
        peer.peerId,
        kind,
        trimmed,
        hint || null,
        null,
        targetBotId,
        targetBotName,
      )
      .then((receipt) => {
        setMessageText("");
        if (isAsk && !selectedBot) setProjectHint("");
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

      <div className="peers-peer-bots">
        <span className="peers-peer-bots-label">{t("peers.peerBotsLabel")}:</span>
        {peerBots.length === 0 ? (
          <span className="dim">{t("peers.noPeerBots")}</span>
        ) : (
          <div className="peers-bot-pills">
            {peerBots.map((bot) => {
              const active = selectedBot?.id === bot.id && kind === "ask";
              return (
                <button
                  key={bot.id}
                  type="button"
                  className={`peers-bot-pill ${active ? "is-selected" : ""}`}
                  title={bot.bio || `@${bot.name}`}
                  aria-pressed={active}
                  onClick={() => selectBotPill(bot)}
                >
                  @{bot.name}
                </button>
              );
            })}
          </div>
        )}
        {selectedBot?.bio && kind === "ask" && (
          <div className="peers-selected-bot-bio">
            <strong>@{selectedBot.name}</strong> · {selectedBot.bio}
          </div>
        )}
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
                  {ex.targetBotName && <span className="lan-bot-pill">@{ex.targetBotName}</span>}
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

          {kind === "ask" && selectedBot && (
            <span className="lan-bot-pill">
              @{selectedBot.name}
              <button
                type="button"
                className="peers-pill-clear"
                title={t("common.collapse")}
                aria-label={t("common.collapse")}
                onClick={() => setSelectedBotId(null)}
              >
                <X size={11} />
              </button>
            </span>
          )}

          {kind === "ask" && !selectedBot && (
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
            placeholder={
              kind === "ask"
                ? selectedBot
                  ? t("peers.askBotPlaceholder", { bot: selectedBot.name })
                  : t("peers.askPlaceholder")
                : t("peers.chatPlaceholder")
            }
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
