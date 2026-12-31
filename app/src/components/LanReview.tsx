import { useEffect, useMemo, useRef, useState } from "react";
import { Check, Loader2, MessageSquare, Send, ShieldAlert, ShieldCheck, Sparkles, TriangleAlert, X } from "lucide-react";

import { useT, type MessageKey, type Translate } from "../i18n";
import { api, type LanExchangeView, type LanPairRequestView } from "../lib/api";
import { prefillBot } from "../lib/botHome";
import {
  applyLanMutationReceipt,
  applyLanSnapshot,
  clearLanDraft,
  getLanDraft,
  setLanDraft,
} from "../lib/lan";

const DELIVERY_ERROR_KEYS: Record<string, MessageKey> = {
  peer_unpaired: "peers.deliveryError.peerUnpaired",
  interrupted_before_queue: "peers.deliveryError.interruptedBeforeQueue",
  max_retries_exceeded: "peers.deliveryError.maxRetriesExceeded",
  file_missing: "peers.deliveryError.fileMissing",
  file_too_large: "peers.deliveryError.fileTooLarge",
  peer_unreachable: "peers.deliveryError.peerUnreachable",
  peer_revoked: "peers.deliveryError.peerRevoked",
  checksum_mismatch: "peers.deliveryError.checksumMismatch",
  signature_invalid: "peers.deliveryError.signatureInvalid",
  timeout: "peers.deliveryError.timeout",
  transport_error: "peers.deliveryError.transportError",
  rejected: "peers.deliveryError.rejected",
  io_error: "peers.deliveryError.ioError",
};

/** Resolves a localized delivery error message, preferring structured `deliveryErrorCode` over `deliveryError`. */
export function deliveryErrorMessage(
  t: Translate,
  exchange: Pick<LanExchangeView, "deliveryErrorCode" | "deliveryError">,
): string | null {
  const code = exchange.deliveryErrorCode?.trim();
  if (code) {
    const key = DELIVERY_ERROR_KEYS[code];
    if (key) return t(key);
    return exchange.deliveryError || code;
  }
  return exchange.deliveryError || null;
}

const REDACTION_KEYS = new Set<string>([
  "lan.redaction.privateKey",
  "lan.redaction.secret",
  "lan.redaction.sensitiveDir",
  "lan.redaction.dotenv",
  "lan.redaction.homePath",
]);

const SECRET_PATTERNS: RegExp[] = [
  /-----BEGIN [A-Z ]*PRIVATE KEY/,
  /\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_\w{20,}|glpat-[\w-]{20,}|sk-[\w-]{20,}|npm_[A-Za-z0-9]{30,}|xox[a-z]-[\w-]{10,}|AKIA[0-9A-Z]{16}|AIza[\w-]{35}|eyJ[\w-]{10,}\.[\w-]{10,}\.[\w-]*)\b/,
  /\b(?:bearer|basic)\s+[\w.~+/=-]{12,}/i,
  /:\/\/[^/\s@]+@/,
  /\b[\w-]*(?:token|secret|password|passwd|api[_-]?key|access[_-]?key|private[_-]?key|authorization|cookie)\\?["']?\s*[:=]\s*(?:\\?"[^"\n]*"?|'[^'\n]*'?|[^\s"',;&}]+)/i,
];
const SENSITIVE_DOTDIR_RE = /(?:~[/\\]|[/\\]|^|\s)\.(?:ssh|duolo)(?:[/\\]|$|\b)/i;
const DOTENV_REF_RE = /(?:^|[\s"'`/\\])\.env(?:\.[\w-]+)?\b/i;
const DOTENV_ASSIGN_RE =
  /^[ \t]*(?:export[ \t]+)?[A-Z][A-Z0-9_]{2,}(?:KEY|TOKEN|SECRET|PASSWORD|PASSWD|AUTH|CREDENTIAL|DSN|URI)[A-Z0-9_]*=[^\s#]+/m;
const HOME_PATH_RE =
  /(?:\/Users\/[^\s"'`<>|)\],;]+|\/home\/[^\s"'`<>|)\],;]+|[A-Za-z]:[/\\]Users[/\\][^\s"'`<>|)\],;]+)/i;

/** Scans draft reply text locally for potential secrets, sensitive directories, or home paths. */
export function computeLanRedactionWarnings(text: string): string[] {
  const warnings: string[] = [];
  if (!text) return warnings;
  if (text.includes("PRIVATE KEY-----") || SECRET_PATTERNS[0].test(text)) {
    warnings.push("lan.redaction.privateKey");
  }
  if (SECRET_PATTERNS.some((re) => re.test(text))) {
    warnings.push("lan.redaction.secret");
  }
  if (SENSITIVE_DOTDIR_RE.test(text)) {
    warnings.push("lan.redaction.sensitiveDir");
  }
  if (DOTENV_REF_RE.test(text) || DOTENV_ASSIGN_RE.test(text)) {
    warnings.push("lan.redaction.dotenv");
  }
  if (HOME_PATH_RE.test(text)) {
    warnings.push("lan.redaction.homePath");
  }
  return warnings;
}

export function formatRedactionWarning(t: Translate, warning: string): string {
  return REDACTION_KEYS.has(warning) ? t(warning as MessageKey) : warning;
}

const TRIAGE_ERROR_KEYS: Record<string, MessageKey> = {
  triage_interrupted: "lan.triageInterrupted",
  triage_timed_out: "lan.triageError.timedOut",
  lan_triage_timed_out: "lan.triageError.timedOut",
  no_allowed_projects: "error.lanNoAllowedProjects",
  lan_no_allowed_projects: "error.lanNoAllowedProjects",
  project_not_allowed: "lan.triageError.projectNotAllowed",
  lan_project_not_allowed: "lan.triageError.projectNotAllowed",
  allowed_projects_missing: "error.lanAllowedProjectsMissing",
  lan_allowed_projects_missing: "error.lanAllowedProjectsMissing",
  no_read_only_agent: "error.lanNoReadOnlyAgent",
  lan_no_read_only_agent: "error.lanNoReadOnlyAgent",
};

function formatReplyDeliveryFailure(t: Translate, raw: string): string {
  const reason = raw.startsWith("reply_delivery_failed:")
    ? raw.slice("reply_delivery_failed:".length).trim()
    : raw;
  const mapped = reason && DELIVERY_ERROR_KEYS[reason] ? t(DELIVERY_ERROR_KEYS[reason]) : reason;
  return t("lan.replyDeliveryFailed", { reason: mapped || t("peers.delivery.failed") });
}

function formatLegacyTriageError(t: Translate, raw: string): string {
  if (raw === "triage_interrupted") return t("lan.triageInterrupted");
  if (raw.startsWith("reply_delivery_failed:")) {
    return formatReplyDeliveryFailure(t, raw);
  }
  return t("error.lanTriageFailed", { detail: raw });
}

/** Resolves a localized triage error message, preferring canonical `triageErrorCode` over legacy `triageError`. */
export function triageErrorMessage(
  t: Translate,
  exchange: Pick<LanExchangeView, "triageErrorCode" | "triageError">,
): string | null {
  const code = exchange.triageErrorCode?.trim();
  const raw = exchange.triageError?.trim() ?? "";

  if (code) {
    if (code in TRIAGE_ERROR_KEYS) {
      return t(TRIAGE_ERROR_KEYS[code]);
    }
    if (code === "reply_delivery_failed") {
      return formatReplyDeliveryFailure(t, raw);
    }
    if (code.startsWith("reply_delivery_failed:")) {
      const subcode = code.slice("reply_delivery_failed:".length).trim();
      const mapped = subcode && DELIVERY_ERROR_KEYS[subcode] ? t(DELIVERY_ERROR_KEYS[subcode]) : "";
      if (mapped) return t("lan.replyDeliveryFailed", { reason: mapped });
      return formatReplyDeliveryFailure(t, raw || subcode);
    }
    if (code in DELIVERY_ERROR_KEYS) {
      return t("lan.replyDeliveryFailed", { reason: t(DELIVERY_ERROR_KEYS[code]) });
    }
    if (code === "triage_failed" || code === "lan_triage_failed") {
      return raw ? t("error.lanTriageFailed", { detail: raw }) : t("lan.triageError.failed");
    }
  }

  if (raw) {
    return formatLegacyTriageError(t, raw);
  }
  if (code) {
    return t("lan.triageError.failed");
  }
  return null;
}

export function formatTriageError(
  t: Translate,
  rawOrExchange: string | Pick<LanExchangeView, "triageErrorCode" | "triageError">,
): string {
  if (typeof rawOrExchange === "string") {
    return formatLegacyTriageError(t, rawOrExchange);
  }
  return triageErrorMessage(t, rawOrExchange) ?? "";
}

const TRIAGE_FALLBACK_KEYS: Record<string, MessageKey> = {
  rateLimited: "lan.triageFallback.rateLimited",
  concurrencyCapped: "lan.triageFallback.concurrencyCapped",
  disabled: "lan.triageFallback.disabled",
  noProjects: "lan.triageFallback.noProjects",
  failed: "lan.triageFallback.failed",
  unknown: "lan.triageFallback.unknown",
};

export function triageFallbackMessage(
  t: Translate,
  exchange: Pick<LanExchangeView, "triageFallback">,
): string | null {
  const reason = exchange.triageFallback?.trim();
  if (!reason) return null;
  const key = TRIAGE_FALLBACK_KEYS[reason] ?? "lan.triageFallback.unknown";
  return t(key);
}

function escapeUntrustedDelimiters(text: string): string {
  return text.replace(/<\/?untrusted_peer_message/gi, (match) => `&lt;${match.slice(1)}`);
}

export function buildLanDiscussPrompt(
  t: Translate,
  exchange: Pick<LanExchangeView, "peerName" | "peerId" | "targetBotName" | "text">,
  draft: string,
): string {
  const peer = (exchange.peerName || exchange.peerId).replace(/[\r\n]+/g, " ").trim();
  const botName = exchange.targetBotName?.replace(/[\r\n]+/g, " ").trim();
  const bot = botName ? ` (@${botName})` : "";
  const question = escapeUntrustedDelimiters(exchange.text);
  const draftText = draft.trim() || t("lan.discussDraftEmpty");
  return t("lan.discussPrompt", { peer, bot, question, draft: draftText });
}

const CITATION_BACKTICK_RE = /`([a-zA-Z0-9_.-]+(?:\/[a-zA-Z0-9_.-]+)+\.[a-zA-Z0-9]{1,10}(?::\d+(?:-\d+)?)?)`/g;
const CITATION_PATH_RE = /(?:^|[\s(])([a-zA-Z0-9_.-]+(?:\/[a-zA-Z0-9_.-]+)+\.[a-zA-Z0-9]{1,10}(?::\d+(?:-\d+)?)?)/g;

export function extractDraftCitations(draft: string): string[] {
  if (!draft) return [];
  const seen = new Set<string>();
  const add = (candidate: string) => {
    const clean = candidate.trim();
    if (!clean || clean.startsWith("Users/") || clean.startsWith("home/") || clean.includes(".env")) return;
    if (!seen.has(clean) && seen.size < 8) seen.add(clean);
  };
  for (const m of draft.matchAll(CITATION_BACKTICK_RE)) add(m[1]);
  for (const m of draft.matchAll(CITATION_PATH_RE)) add(m[1]);
  return Array.from(seen);
}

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

export function formatBytes(bytes: number | null): string {
  if (bytes == null || bytes < 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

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

export function LanExchangeReview({
  exchange,
  onError,
  onDiscuss,
  compact = false,
}: {
  exchange: LanExchangeView;
  onError(err: unknown): void;
  onDiscuss?(prompt: string): void;
  compact?: boolean;
}) {
  const t = useT();
  const [draft, setDraft] = useState(() => {
    const saved = getLanDraft(exchange.exchangeId);
    return saved?.dirty ? saved.text : (exchange.draftReply ?? "");
  });
  const [dirty, setDirty] = useState(() => Boolean(getLanDraft(exchange.exchangeId)?.dirty));
  const [investigating, setInvestigating] = useState(false);
  const [sending, setSending] = useState(false);
  const [dismissing, setDismissing] = useState(false);
  const lastServerDraft = useRef(exchange.draftReply);
  const activeExchangeId = useRef(exchange.exchangeId);
  activeExchangeId.current = exchange.exchangeId;

  useEffect(() => () => {
    activeExchangeId.current = "";
  }, []);

  useEffect(() => {
    activeExchangeId.current = exchange.exchangeId;
    lastServerDraft.current = exchange.draftReply;
    setInvestigating(false);
    setSending(false);
    setDismissing(false);
    const saved = getLanDraft(exchange.exchangeId);
    if (saved?.dirty) {
      setDraft(saved.text);
      setDirty(true);
    } else {
      setDraft(exchange.draftReply ?? "");
      setDirty(false);
    }
  }, [exchange.exchangeId]);

  useEffect(() => {
    if (exchange.draftReply !== lastServerDraft.current) {
      lastServerDraft.current = exchange.draftReply;
      if (!dirty || !draft.trim()) {
        const next = exchange.draftReply ?? "";
        setDraft(next);
        setDirty(false);
        clearLanDraft(exchange.exchangeId);
      }
    }
  }, [exchange.exchangeId, exchange.draftReply, dirty, draft]);

  const triageRunning = investigating || exchange.triageStatus === "running";
  const busy = sending || dismissing;
  const citations = useMemo(
    () => (exchange.triageStatus === "ready" ? extractDraftCitations(draft) : []),
    [draft, exchange.triageStatus],
  );
  const warnings = useMemo(() => {
    const local = computeLanRedactionWarnings(draft);
    if (dirty || exchange.redactionWarnings.length === 0) return local;
    return draft.trim() ? Array.from(new Set([...exchange.redactionWarnings, ...local])) : [];
  }, [dirty, draft, exchange.redactionWarnings]);

  const handleDiscuss = () => {
    const prompt = buildLanDiscussPrompt(t, exchange, draft);
    if (onDiscuss) {
      onDiscuss(prompt);
      return;
    }
    prefillBot(prompt, t("lan.discussCue"));
  };

  const investigate = () => {
    const reqId = exchange.exchangeId;
    setInvestigating(true);
    void api
      .lanInvestigateExchange(reqId)
      .then(applyLanSnapshot, onError)
      .finally(() => {
        if (activeExchangeId.current === reqId) setInvestigating(false);
      });
  };

  const sendReply = () => {
    const trimmed = draft.trim();
    if (!trimmed) return;
    const reqId = exchange.exchangeId;
    setSending(true);
    void api
      .lanSendDraftReply(reqId, trimmed, exchange.triageGeneration)
      .then((receipt) => {
        clearLanDraft(reqId);
        if (activeExchangeId.current === reqId) setDirty(false);
        applyLanMutationReceipt(receipt);
      }, onError)
      .finally(() => {
        if (activeExchangeId.current === reqId) setSending(false);
      });
  };

  const dismiss = () => {
    const reqId = exchange.exchangeId;
    setDismissing(true);
    void api
      .lanDismissExchange(reqId, exchange.triageGeneration)
      .then((receipt) => {
        clearLanDraft(reqId);
        if (activeExchangeId.current === reqId) setDirty(false);
        applyLanMutationReceipt(receipt);
      }, onError)
      .finally(() => {
        if (activeExchangeId.current === reqId) setDismissing(false);
      });
  };

  return (
    <div className={compact ? "bot-pending-body lan-review-body" : "lan-review-inline"}>
      <div className="lan-untrusted-box">
        <div className="lan-untrusted-head">
          <span className="lan-untrusted-tag">
            <ShieldAlert size={12} strokeWidth={2} />
            {t("lan.untrustedMessage")}
          </span>
          {exchange.targetBotName && (
            <span className="lan-bot-pill">@{exchange.targetBotName}</span>
          )}
          {exchange.projectId && <span className="lan-project-pill">{exchange.projectId}</span>}
        </div>
        <p className="bot-pending-text lan-selectable">{exchange.text}</p>
      </div>

      {triageRunning ? (
        <>
          <div className="lan-triage-status is-running" role="status">
            <Loader2 size={13} strokeWidth={2} className="spin" />
            <span>{t("lan.investigating")}</span>
            <span className="lan-subtext">{t("lan.investigatingHint")}</span>
          </div>
          <div className="bot-actions">
            <button
              type="button"
              className="btn lan-action-dismiss"
              disabled={dismissing}
              onClick={dismiss}
            >
              <X size={13} strokeWidth={2} />
              {t("lan.dismiss")}
            </button>
          </div>
        </>
      ) : exchange.triageStatus === "ready" ? (
        <>
          <div className="lan-triage-bar">
            <span className="lan-subtext">{t("lan.draftReady")}</span>
          </div>

          {citations.length > 0 && (
            <div className="lan-citations">
              <span className="lan-citations-label">{t("lan.citationsLabel")}</span>
              <div className="lan-citations-list">
                {citations.map((cite) => (
                  <code key={cite} className="lan-citation-pill">
                    {cite}
                  </code>
                ))}
              </div>
            </div>
          )}

          {warnings.length > 0 && (
            <div className="lan-redaction-banner" role="alert">
              <div className="lan-redaction-head">
                <TriangleAlert size={14} strokeWidth={2} />
                <strong>{t("lan.redactionBannerTitle")}</strong>
              </div>
              <ul className="lan-redaction-list">
                {warnings.map((warning, i) => (
                  <li key={i}>{formatRedactionWarning(t, warning)}</li>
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
                const next = e.target.value;
                setDraft(next);
                setDirty(true);
                setLanDraft(exchange.exchangeId, next, true);
              }}
            />
          </label>

          <div className="bot-actions">
            <button
              type="button"
              className="btn lan-action-dismiss"
              disabled={busy}
              onClick={dismiss}
            >
              {t("lan.dismiss")}
            </button>
            <button
              type="button"
              className="btn lan-action-discuss"
              disabled={busy}
              onClick={handleDiscuss}
            >
              <MessageSquare size={13} strokeWidth={1.9} />
              {t("lan.discussWithBot")}
            </button>
            <button
              type="button"
              className="btn bot-go grow lan-action-send"
              disabled={busy || !draft.trim()}
              onClick={sendReply}
            >
              <Send size={13} strokeWidth={1.9} />
              {sending ? t("lan.sending") : t("lan.replyAndSend")}
            </button>
          </div>
        </>
      ) : (
        <>
          <div className="lan-triage-bar">
            <button
              type="button"
              className="btn small"
              disabled={busy}
              onClick={investigate}
            >
              <Sparkles size={13} strokeWidth={1.9} />
              {t("lan.investigate")}
            </button>
          </div>

          {(() => {
            const err = triageErrorMessage(t, exchange);
            if (err) {
              return (
                <div className="lan-error-banner" role="alert">
                  <TriangleAlert size={13} strokeWidth={2} />
                  <span>{err}</span>
                </div>
              );
            }
            const fallback = triageFallbackMessage(t, exchange);
            return fallback ? (
              <div className="lan-fallback-hint" role="status">
                <span>{fallback}</span>
              </div>
            ) : null;
          })()}

          {warnings.length > 0 && (
            <div className="lan-redaction-banner" role="alert">
              <div className="lan-redaction-head">
                <TriangleAlert size={14} strokeWidth={2} />
                <strong>{t("lan.redactionBannerTitle")}</strong>
              </div>
              <ul className="lan-redaction-list">
                {warnings.map((warning, i) => (
                  <li key={i}>{formatRedactionWarning(t, warning)}</li>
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
                const next = e.target.value;
                setDraft(next);
                setDirty(true);
                setLanDraft(exchange.exchangeId, next, true);
              }}
            />
          </label>

          <div className="bot-actions">
            <button
              type="button"
              className="btn lan-action-dismiss"
              disabled={busy}
              onClick={dismiss}
            >
              {t("lan.dismiss")}
            </button>
            <button
              type="button"
              className="btn bot-go grow lan-action-send"
              disabled={busy || !draft.trim()}
              onClick={sendReply}
            >
              <Send size={13} strokeWidth={1.9} />
              {sending ? t("lan.sending") : t("lan.replyAndSend")}
            </button>
          </div>
        </>
      )}
    </div>
  );
}
