import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { CircleCheck } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import { useModalFocus } from "../../lib/modal";
import { composing } from "../../lib/platform";
import type { PluginWindowProps } from "../../ui";
import { feedbackApi, issueFor, newIssueLink, type FeedbackSent, type FeedbackStatus, type Issue } from "./api";
import "./feedback.css";

/** What was written and not sent yet, kept when the window closes. `key` names its submission, the same for every
 *  try until it is filed, so it is filed once: once tried (`tried`), it may be filed although the answer didn't come
 *  back, and words changed after that are still the same submission; when an earlier try did file it, the window
 *  says so and keeps the changed words. */
let draft = blank();
/** A submission still going, kept when the window closes: the window opened again waits on it. */
let sending: Promise<FeedbackSent> | null = null;
/** Filed while the window was closed: the window opened again says so. */
let unseen: FeedbackSent | null = null;

function blank() {
  return { text: "", key: newKey(), tried: false };
}

/** A random key: `crypto.randomUUID` is newer than the WebKit of the oldest macOS Duolo runs on. */
function newKey() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
}

/** Sends the draft as `issue` with the user's `gh`; what is filed is kept even if the window closes meanwhile. */
function submit(api: ReturnType<typeof feedbackApi>, issue: Issue, account: string): Promise<FeedbackSent> {
  const again = draft.tried;
  draft = { ...draft, tried: true };
  sending = api
    .submit(issue, { account, key: draft.key, again })
    .then((filed) => {
      // Words the issue doesn't have stay, for the user to add on GitHub.
      draft = filed.changed ? { ...blank(), text: draft.text } : blank();
      unseen = filed;
      return filed;
    })
    .finally(() => {
      sending = null;
    });
  return sending;
}

/** Feature requests and bug reports (docs/feedback.md): what the user writes becomes an issue on Duolo's GitHub
 *  repository, sent with their own `gh`, or from GitHub's page in the browser without one. */
export function FeedbackDialog({ ctx, sendLogs, onDone }: Pick<PluginWindowProps, "ctx" | "sendLogs" | "onDone">) {
  const t = useT();
  const api = useMemo(() => feedbackApi(ctx), [ctx]);
  const [status, setStatus] = useState<FeedbackStatus | null>(null);
  const [text, setText] = useState(draft.text);
  const [busy, setBusy] = useState(sending !== null);
  const [sent, setSent] = useState<FeedbackSent | null>(unseen);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const live = useRef(true);
  const attaching = useRef(false);
  useModalFocus(input);
  const write = (value: string) => {
    setText(value);
    draft = { ...draft, text: value };
  };

  /** Waits on a submission, and shows how it went while the window is open. */
  const follow = async (submission: Promise<FeedbackSent>) => {
    setBusy(true);
    setError(null);
    try {
      const filed = await submission;
      if (live.current) {
        unseen = null;
        setSent(filed);
      }
    } catch (e) {
      if (live.current) setError(errorMessage(t, e));
    } finally {
      if (live.current) setBusy(false);
    }
  };

  useEffect(() => {
    live.current = true;
    unseen = null;
    if (sending) void follow(sending);
    return () => {
      live.current = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once, as the window opens
  }, []);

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
      // The logs' window above has its own Esc.
      if (e.key !== "Escape" || composing(e) || attaching.current) return;
      e.stopPropagation();
      if (!busy) onDone();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onDone, busy]);

  const send = async () => {
    if (!issue) return;
    if (!link) {
      if (status?.account) await follow(submit(api, issue, status.account));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await api.open(link);
      draft = blank();
      onDone();
    } catch (e) {
      setError(errorMessage(t, e));
      setBusy(false);
    }
  };

  /** The logs go to Duolo's server, not into the public issue, which gets their number. */
  const addLogs = async () => {
    attaching.current = true;
    const id = await sendLogs?.();
    attaching.current = false;
    if (id && live.current) write(`${draft.text.trimEnd()}\n\n${t("logs.done", { id })}`.trimStart());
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
            {sent.changed && <p className="feedback-warn">{t("feedback.earlier")}</p>}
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
              {sendLogs && (
                <button className="btn" disabled={busy} onClick={() => void addLogs()}>{t("feedback.addLogs")}</button>
              )}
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
