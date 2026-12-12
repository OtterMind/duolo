import { useEffect, useMemo, useRef, useState } from "react";
import { CircleCheck } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import { useModalFocus } from "../../lib/modal";
import type { PanelContext } from "../../ui";
import { feedbackApi, type FeedbackSent, type FeedbackStatus } from "./api";

/** The longest feedback the plugin takes (`TEXT_CHARS` in plugins/duolo.feedback/src/lib.rs). */
const MAX_CHARS = 4000;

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
  const chars = [...text].length;
  useModalFocus(input);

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
    if (!status) return;
    setBusy(true);
    setError(null);
    try {
      if (status.account) {
        setSent(await api.submit(text));
      } else {
        await api.open((await api.link(text)).url);
        onDone();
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
            {chars > MAX_CHARS && <p className="feedback-warn">{t("feedback.tooLong", { max: MAX_CHARS, count: chars })}</p>}
            {error && <p className="feedback-warn">{error}</p>}
            <div className="dialog-actions">
              <span className="grow feedback-note">
                {status && (status.account ? t("feedback.via", { login: status.account }) : t("feedback.viaBrowser"))}
              </span>
              <button className="btn" onClick={onDone}>{t("common.cancel")}</button>
              <button
                className="btn primary"
                disabled={busy || !status || !text.trim() || chars > MAX_CHARS}
                onClick={() => void send()}
              >
                {busy ? t("feedback.sending") : status && !status.account ? t("feedback.continue") : t("feedback.send")}
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
