import { useEffect, useMemo, useRef, useState } from "react";
import { CircleCheck } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import { useModalFocus } from "../../lib/modal";
import type { PanelContext } from "../../ui";
import { feedbackApi, issueFor, newIssueLink, type FeedbackSent, type FeedbackStatus } from "./api";

/** Feature requests and bug reports (docs/feedback.md): what the user writes becomes an issue on Duolo's GitHub
 *  repository, sent with their own `gh`, or from GitHub's page in the browser without one. */
export function FeedbackDialog({ ctx, onDone }: { ctx: PanelContext; onDone(): void }) {
  const t = useT();
  const api = useMemo(() => feedbackApi(ctx), [ctx]);
  const [status, setStatus] = useState<FeedbackStatus | null>(null);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState<FeedbackSent | null>(null);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  useModalFocus(input);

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
      if (e.key !== "Escape") return;
      e.stopPropagation();
      onDone();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onDone]);

  const send = async () => {
    if (!issue) return;
    setBusy(true);
    setError(null);
    try {
      if (link) {
        await api.open(link);
        onDone();
      } else {
        setSent(await api.submit(issue));
      }
    } catch (e) {
      setError(errorMessage(t, e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="scrim" onMouseDown={onDone}>
      <div className="dialog feedback-dialog" role="dialog" aria-labelledby="feedback-title" onMouseDown={(e) => e.stopPropagation()}>
        {sent ? (
          <>
            <CircleCheck className="feedback-done-icon" size={22} strokeWidth={1.75} aria-hidden />
            <h2 id="feedback-title">{t("feedback.sent", { number: sent.number })}</h2>
            <p>{t("feedback.follow")}</p>
            <div className="dialog-actions">
              <button className="btn" onClick={() => void api.open(sent.url).catch(() => {})}>{t("feedback.openGithub")}</button>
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
              placeholder={t("feedback.placeholder")}
              aria-label={t("feedback.title")}
              onChange={(e) => setText(e.target.value)}
            />
            {status && <p className="feedback-note selectable">{t("feedback.attached", { about: status.about })}</p>}
            {tooLong && <p className="feedback-warn">{t("feedback.tooLongForBrowser")}</p>}
            {error && <p className="feedback-warn">{error}</p>}
            <div className="dialog-actions">
              <span className="grow feedback-note">
                {status && (status.account ? t("feedback.via", { login: status.account }) : t("feedback.viaBrowser"))}
              </span>
              <button className="btn" onClick={onDone}>{t("common.cancel")}</button>
              <button className="btn primary" disabled={busy || !issue || tooLong} onClick={() => void send()}>
                {busy ? t("feedback.sending") : browser ? t("feedback.continue") : t("feedback.send")}
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
