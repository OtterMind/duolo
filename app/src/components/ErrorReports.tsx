import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Trash2 } from "lucide-react";

import { errorMessage, useI18n, useT } from "../i18n";
import { api, type DiagnosticsSent, type ErrorReportsState, type SentErrorReport } from "../lib/api";
import { useModalFocus } from "../lib/modal";
import { composing } from "../lib/platform";

/** Raised when the setting changes, for the notice about it. */
const CHANGED = "error-reports-changed";

/**
 * Says once that errors are reported, in a corner: nothing is sent before the user answers it, and nothing waits on
 * the answer (docs/error-reporting.md).
 */
export function ErrorReportsNotice({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const refresh = () => void api.errorReports().then((state) => setShown(state === "untold"), () => {});
    refresh();
    window.addEventListener(CHANGED, refresh);
    return () => window.removeEventListener(CHANGED, refresh);
  }, []);
  if (!shown) return null;
  const answer = (save: Promise<void>) => {
    setShown(false);
    save.catch(onError);
  };
  return (
    <div className="toast reports-notice" role="status">
      <p>{t("reports.notice")}</p>
      <div className="dialog-actions">
        <button className="btn small" onClick={() => answer(api.setErrorReports(false))}>{t("reports.turnOff")}</button>
        <button className="btn small primary" onClick={() => answer(api.errorReportsTold())}>{t("notice.ok")}</button>
      </div>
    </div>
  );
}

const WHY_OFF = {
  environment: "reports.environment",
  other_server: "reports.otherServer",
  development: "reports.development",
} as const;

/** Settings → About: whether errors are reported, what was sent, and the logs. */
export function ErrorReportSettings({ onError }: { onError(err: unknown): void }) {
  const { t, locale } = useI18n();
  const [state, setState] = useState<ErrorReportsState | null>(null);
  const [bundles, setBundles] = useState<DiagnosticsSent[]>([]);
  const [open, setOpen] = useState<"sent" | "logs" | null>(null);
  useEffect(() => {
    api.errorReports().then(setState, onError);
  }, [onError]);
  useEffect(() => {
    if (open === null) api.sentDiagnostics().then(setBundles, onError);
  }, [open, onError]);

  const whyOff = state && state in WHY_OFF ? WHY_OFF[state as keyof typeof WHY_OFF] : null;
  const toggle = async (on: boolean) => {
    try {
      await api.setErrorReports(on);
      setState(await api.errorReports());
      window.dispatchEvent(new Event(CHANGED));
    } catch (err) {
      onError(err);
    }
  };
  const remove = async (id: string) => {
    try {
      await api.deleteDiagnostics(id);
      setBundles((list) => list.filter((bundle) => bundle.id !== id));
    } catch (err) {
      onError(err);
    }
  };
  return (
    <div className="settings-card">
      <label className="settings-row">
        <span className="grow">
          {t("reports.toggle")}
          <span className="settings-hint">{t(whyOff ?? "reports.toggleHint")}</span>
        </span>
        <input
          type="checkbox"
          className="switch"
          checked={state === "on" || state === "untold"}
          disabled={state === null || whyOff !== null}
          onChange={(e) => void toggle(e.target.checked)}
        />
      </label>
      <div className="settings-row">
        <span className="grow">{t("reports.sent")}</span>
        <button className="btn small" onClick={() => setOpen("sent")}>{t("reports.view")}</button>
      </div>
      <div className="settings-row">
        <span className="grow">
          {t("logs.send")}
          <span className="settings-hint">{t("logs.sendHint")}</span>
        </span>
        <button className="btn small" onClick={() => setOpen("logs")}>{t("reports.view")}</button>
      </div>
      {bundles.map(({ id, at }) => (
        <div className="settings-row" key={id}>
          <span className="grow selectable">
            {t("logs.sent", { id, date: new Date(at * 1000).toLocaleDateString(locale) })}
          </span>
          <button className="icon-btn" title={t("logs.delete")} aria-label={t("logs.delete")} onClick={() => void remove(id)}>
            <Trash2 size={14} strokeWidth={1.75} />
          </button>
        </div>
      ))}
      {open === "sent" && <SentDialog onClose={() => setOpen(null)} />}
      {open === "logs" && <LogsDialog onClose={() => setOpen(null)} />}
    </div>
  );
}

/** Esc closes the dialog, and only it: the settings below stay open. */
function useEscape(close: () => void) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || composing(e)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      close();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [close]);
}

function SentDialog({ onClose }: { onClose(): void }) {
  const t = useT();
  const [sent, setSent] = useState<SentErrorReport[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  useModalFocus(button);
  useEscape(onClose);
  useEffect(() => {
    api.sentErrorReports().then(setSent, (err) => setError(errorMessage(t, err)));
  }, [t]);
  return createPortal(
    <div className="scrim">
      <div className="dialog reports-dialog" role="dialog" aria-modal="true" aria-label={t("reports.sent")}>
        <h2>{t("reports.sent")}</h2>
        <p>{error ?? (sent?.length === 0 ? t("reports.none") : t("reports.sentHint"))}</p>
        {!!sent?.length && (
          <pre className="reports-text selectable">
            {sent.map(({ at, report }) => `${at}\n${JSON.stringify(report, null, 2)}`).join("\n\n")}
          </pre>
        )}
        <div className="dialog-actions">
          <button ref={button} className="btn primary" onClick={onClose}>{t("common.done")}</button>
        </div>
      </div>
    </div>,
    document.body,
  );
}

/**
 * Duolo's logs, for the user to read, trim and send. What is sent is the text shown. Closes with the number to quote,
 * or null when nothing was sent.
 */
export function LogsDialog({ onClose }: { onClose(id: string | null): void }) {
  const t = useT();
  const [text, setText] = useState<string | null>(null);
  const [canSend, setCanSend] = useState(true);
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  useModalFocus(area);
  const close = useRef(() => {});
  close.current = () => {
    if (!busy) onClose(sent);
  };
  const [escape] = useState(() => () => close.current());
  useEscape(escape);
  useEffect(() => {
    api.diagnostics().then(
      (bundle) => {
        setText(bundle.text);
        setCanSend(bundle.canSend);
      },
      (err) => setError(errorMessage(t, err)),
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once: reading them again would undo the user's changes
  }, []);
  const send = async () => {
    if (!text?.trim()) return;
    setBusy(true);
    setError(null);
    try {
      setSent(await api.sendDiagnostics(text));
    } catch (err) {
      setError(errorMessage(t, err));
    }
    setBusy(false);
  };
  const copy = (value: string) => void navigator.clipboard.writeText(value).catch((err) => setError(String(err)));
  return createPortal(
    <div className="scrim">
      <div className="dialog reports-dialog" role="dialog" aria-modal="true" aria-label={t("logs.send")}>
        {sent ? (
          <>
            <h2 className="selectable">{t("logs.done", { id: sent })}</h2>
            <p>{t("logs.doneHint")}</p>
          </>
        ) : (
          <>
            <h2>{t("logs.send")}</h2>
            <p>{t(canSend ? "logs.intro" : "logs.otherServer")}</p>
            <textarea
              ref={area}
              className="text-input reports-text"
              value={text ?? ""}
              placeholder={text === null && !error ? t("common.pleaseWait") : undefined}
              readOnly={text === null || busy}
              spellCheck={false}
              aria-label={t("logs.send")}
              onChange={(e) => setText(e.target.value)}
            />
          </>
        )}
        {error && <p className="reports-error">{error}</p>}
        <div className="dialog-actions">
          <button className="btn" disabled={!text} onClick={() => copy(sent ?? text ?? "")}>{t("logs.copy")}</button>
          {sent ? (
            <button autoFocus className="btn primary" onClick={() => onClose(sent)}>{t("common.done")}</button>
          ) : (
            <>
              <button className="btn" disabled={busy} onClick={() => onClose(null)}>{t("common.cancel")}</button>
              {canSend && (
                <button className="btn primary" disabled={busy || !text?.trim()} onClick={() => void send()}>
                  {busy ? t("common.pleaseWait") : t("logs.action")}
                </button>
              )}
            </>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
