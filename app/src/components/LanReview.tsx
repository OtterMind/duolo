import { useEffect, useRef, useState } from "react";
import { Check, Loader2, Send, ShieldAlert, ShieldCheck, Sparkles, TriangleAlert, X } from "lucide-react";

import { useT } from "../i18n";
import { api, type LanExchangeView, type LanPairRequestView } from "../lib/api";
import { applyLanExchange, applyLanSnapshot } from "../lib/lan";

/** Formats a 6-digit SAS or invite code as `123 456` for readability. */
export function formatCode(code: string): string {
  const clean = code.replace(/\s+/g, "");
  return clean.length === 6 ? `${clean.slice(0, 3)} ${clean.slice(3)}` : code;
}

/** Formats remaining milliseconds until `expiresAt` as `mm:ss` (or `0:00` if expired). */
export function formatCountdown(expiresAt: number, nowMs: number): string {
  const secs = Math.max(0, Math.floor((expiresAt - nowMs) / 1000));
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

/** Formats a byte count cleanly for file transfers. */
export function formatBytes(bytes: number | null): string {
  if (bytes == null || bytes < 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** Incoming Track A pair request card with 6-digit SAS verification and Accept / Reject actions. */
export function LanPairRequestCard({
  request,
  onError,
  compact = false,
}: {
  request: LanPairRequestView;
  onError(err: unknown): void;
  compact?: boolean;
}) {
  const t = useT();
  const [busy, setBusy] = useState<"accept" | "reject" | null>(null);

  const respond = (accept: boolean) => {
    setBusy(accept ? "accept" : "reject");
    void api
      .lanRespondPair(request.requestId, accept)
      .then(applyLanSnapshot, onError)
      .finally(() => setBusy(null));
  };

  return (
    <div className={compact ? "bot-pending-body lan-review-body" : "lan-pair-card"}>
      <div className="lan-pair-meta">
        <div className="lan-pair-identity">
          <ShieldCheck size={14} strokeWidth={1.9} className="lan-accent-icon" />
          <strong className="ellipsis">{request.displayName || request.peerId}</strong>
          <code className="lan-code-pill ellipsis" title={request.peerId}>
            {request.peerId}
          </code>
        </div>
        {request.addr && <div className="lan-subtext ellipsis">{request.addr}</div>}
        {request.bio && <p className="bot-pending-text">{request.bio}</p>}
      </div>

      <div className="lan-sas-box">
        <span className="lan-sas-label">{t("lan.sasLabel")}</span>
        <code className="lan-sas-code">{formatCode(request.sasCode)}</code>
        <span className="lan-sas-hint">{t("lan.sasHint")}</span>
      </div>

      <div className="bot-actions">
        <button className="btn" disabled={busy !== null} onClick={() => respond(false)}>
          <X size={13} strokeWidth={2} />
          {t("lan.rejectPair")}
        </button>
        <button className="btn bot-go grow" disabled={busy !== null} onClick={() => respond(true)}>
          <Check size={13} strokeWidth={2} />
          {t("lan.acceptPair")}
        </button>
      </div>
    </div>
  );
}

/**
 * Review and triage controls for an inbound LAN peer message/ask:
 * displays untrusted peer input, triggers isolated read-only Bot investigation,
 * shows redaction warnings when sensitive data is detected, and lets the user edit & send or dismiss.
 */
export function LanExchangeReview({
  exchange,
  onError,
  compact = false,
}: {
  exchange: LanExchangeView;
  onError(err: unknown): void;
  compact?: boolean;
}) {
  const t = useT();
  const [draft, setDraft] = useState(exchange.draftReply ?? "");
  const [dirty, setDirty] = useState(false);
  const [investigating, setInvestigating] = useState(false);
  const [sending, setSending] = useState(false);
  const [dismissing, setDismissing] = useState(false);
  const lastServerDraft = useRef(exchange.draftReply);

  useEffect(() => {
    if (exchange.draftReply !== lastServerDraft.current) {
      lastServerDraft.current = exchange.draftReply;
      if (!dirty || !draft.trim()) {
        setDraft(exchange.draftReply ?? "");
        setDirty(false);
      }
    }
  }, [exchange.draftReply, dirty, draft]);

  const triageRunning = investigating || exchange.triageStatus === "running";
  const busy = sending || dismissing;

  const investigate = () => {
    setInvestigating(true);
    void api
      .lanInvestigateExchange(exchange.exchangeId)
      .then(applyLanExchange, onError)
      .finally(() => setInvestigating(false));
  };

  const sendReply = () => {
    const trimmed = draft.trim();
    if (!trimmed) return;
    setSending(true);
    void api
      .lanSendDraftReply(exchange.exchangeId, trimmed)
      .then((updated) => {
        setDirty(false);
        applyLanExchange(updated);
      }, onError)
      .finally(() => setSending(false));
  };

  const dismiss = () => {
    setDismissing(true);
    void api
      .lanDismissExchange(exchange.exchangeId)
      .then(applyLanSnapshot, onError)
      .finally(() => setDismissing(false));
  };

  return (
    <div className={compact ? "bot-pending-body lan-review-body" : "lan-review-inline"}>
      <div className="lan-untrusted-box">
        <div className="lan-untrusted-head">
          <span className="lan-untrusted-tag">
            <ShieldAlert size={12} strokeWidth={2} />
            {t("lan.untrustedMessage")}
          </span>
          {exchange.projectId && <span className="lan-project-pill">{exchange.projectId}</span>}
        </div>
        <p className="bot-pending-text lan-selectable">{exchange.text}</p>
      </div>

      <div className="lan-triage-bar">
        <button
          type="button"
          className="btn small"
          disabled={triageRunning || busy}
          onClick={investigate}
        >
          {triageRunning ? (
            <Loader2 size={13} strokeWidth={2} className="spin" />
          ) : (
            <Sparkles size={13} strokeWidth={1.9} />
          )}
          {triageRunning ? t("lan.investigating") : t("lan.investigate")}
        </button>
        {exchange.triageStatus === "ready" && (
          <span className="lan-subtext">{t("lan.draftReady")}</span>
        )}
      </div>

      {exchange.triageStatus === "failed" && exchange.triageError && (
        <div className="lan-error-banner" role="alert">
          <TriangleAlert size={13} strokeWidth={2} />
          <span>{exchange.triageError}</span>
        </div>
      )}

      {exchange.redactionWarnings.length > 0 && (
        <div className="lan-redaction-banner" role="alert">
          <div className="lan-redaction-head">
            <TriangleAlert size={14} strokeWidth={2} />
            <strong>{t("lan.redactionBannerTitle")}</strong>
          </div>
          <ul className="lan-redaction-list">
            {exchange.redactionWarnings.map((warning, i) => (
              <li key={i}>{warning}</li>
            ))}
          </ul>
        </div>
      )}

      <label className="lan-draft-field">
        <span className="lan-draft-label">{t("lan.draftReplyLabel")}</span>
        <textarea
          className="lan-draft-textarea"
          rows={3}
          value={draft}
          placeholder={t("lan.draftReplyPlaceholder")}
          disabled={busy}
          onChange={(e) => {
            setDraft(e.target.value);
            setDirty(true);
          }}
        />
      </label>

      <div className="bot-actions">
        <button type="button" className="btn" disabled={busy} onClick={dismiss}>
          {t("lan.dismiss")}
        </button>
        <button
          type="button"
          className="btn bot-go grow"
          disabled={busy || !draft.trim()}
          onClick={sendReply}
        >
          <Send size={13} strokeWidth={1.9} />
          {sending ? t("lan.sending") : t("lan.replyAndSend")}
        </button>
      </div>
    </div>
  );
}
