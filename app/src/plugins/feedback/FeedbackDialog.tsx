import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { CircleCheck } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import { useModalFocus } from "../../lib/modal";
import type { PanelContext } from "../../ui";
import { feedbackApi, issueFor, newIssueLink, type FeedbackSent, type FeedbackStatus } from "./api";
import "./feedback.css";

/** What was written and not sent yet, kept when the window closes; `key` is the same for every try of sending it,
 *  so it is filed once (`tried`: sent before, and maybe filed although the answer didn't come back). */
let draft = { text: "", key: newKey(), tried: false };

/** A random key: `crypto.randomUUID` is newer than the WebKit of the oldest macOS Duolo runs on. */
function newKey() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
}

/** Feature requests and bug reports (docs/feedback.md): what the user writes becomes an issue on Duolo's GitHub
 *  repository, sent with their own `gh`, or from GitHub's page in the browser without one. */
export function FeedbackDialog({ ctx, onDone }: { ctx: PanelContext; onDone(): void }) {
  const t = useT();
  const api = useMemo(() => feedbackApi(ctx), [ctx]);
  const [status, setStatus] = useState<FeedbackStatus | null>(null);
  const [text, setText] = useState(draft.text);
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState<FeedbackSent | null>(null);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  useModalFocus(input);
  const write = (value: string) => {
    setText(value);
    // Different words are a different issue.
    draft = value.trim() === draft.text.trim() ? { ...draft, text: value } : { text: value, key: newKey(), tried: false };
  };
  const sentAll = () => {
    draft = { text: "", key: newKey(), tried: false };
  };

  const issue = status && text.trim() ? issueFor(text, status.about) : null;
  // Without `gh`, the issue goes in the address of GitHub's page.
  const browser = status !== null && !status.account;
  const link = browser && issue ? newIssueLink(status.repo, issue) : null;
  const tooLong = browser && issue !== null && link === null;

  useEffect(() => {
    let live = true;
    api.status().then(
      (s) => live && setStatus(s),
      (e) => live && setError(errorMessage(t, e)),
    );
    return () => { live = false; };
  }, [api, t]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Esc while composing with an input method only ends the composition; while sending, the window stays.
      if (e.key !== "Escape" || e.isComposing) return;
      e.stopPropagation();
      if (!busy) onDone();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onDone, busy]);

  const send = async () => {
    if (!issue) return;
    setBusy(true);
    setError(null);
    try {
      if (link) {
        await api.open(link);
        sentAll();
        onDone();
      } else if (status?.account) {
        const again = draft.tried;
        draft = { ...draft, tried: true };
        setSent(await api.submit(issue, { account: status.account, key: draft.key, again }));
        sentAll();
      }
    } catch (e) {
      setError(errorMessage(t, e));
    } finally {
      setBusy(false);
    }
  };

  const openSent = async (url: string) => {
    setError(null);
    try {
      await api.open(url);
    } catch (e) {
      setError(errorMessage(t, e));
    }
  };

  return createPortal(
    <div className="scrim">
      <div className="dialog feedback-dialog" role="dialog" aria-modal="true" aria-labelledby="feedback-title">
        {sent ? (
          <>
            <CircleCheck className="feedback-done-icon" size={22} strokeWidth={1.75} aria-hidden />
            <h2 id="feedback-title">{t("feedback.sent", { number: sent.number })}</h2>
            <p>{t("feedback.follow")}</p>
            {error && <p className="feedback-warn">{error}</p>}
            <div className="dialog-actions">
              <button className="btn" onClick={() => void openSent(sent.url)}>{t("feedback.openGithub")}</button>
              <button className="btn primary" onClick={onDone}>{t("feedback.done")}</button>
            </div>
          </>
        ) : (
          <>
            <h2 id="feedback-title">{t("feedback.title")}</h2>
            <textarea
              ref={input}
              className="text-input feedback-text"
              value={text}
              // What is being sent is what was written: words added meanwhile would be lost with the sent draft.
              readOnly={busy}
              placeholder={t("feedback.placeholder")}
              aria-label={t("feedback.title")}
              onChange={(e) => write(e.target.value)}
            />
            {status && <p className="feedback-note selectable">{t("feedback.attached", { about: status.about })}</p>}
            {tooLong && <p className="feedback-warn">{t("feedback.tooLongForBrowser")}</p>}
            {error && <p className="feedback-warn">{error}</p>}
            <div className="dialog-actions">
              <span className="grow feedback-note">
                {status && (status.account ? t("feedback.via", { login: status.account }) : t("feedback.viaBrowser"))}
              </span>
              <button className="btn" disabled={busy} onClick={onDone}>{t("common.cancel")}</button>
              <button className="btn primary" disabled={busy || !issue || tooLong} onClick={() => void send()}>
                {busy ? t("feedback.sending") : browser ? t("feedback.continue") : t("feedback.send")}
              </button>
            </div>
          </>
        )}
      </div>
    </div>,
    document.body,
  );
}
