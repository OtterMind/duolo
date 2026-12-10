import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronLeft, CircleCheck } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import { useModalFocus } from "../../lib/modal";
import type { PanelContext } from "../../ui";
import {
  feedbackApi,
  type FeedbackMine,
  type FeedbackSimilar,
  type FeedbackState,
  type FeedbackStatus,
  type FeedbackVia,
} from "./api";

/** How long typing has to pause before looking for similar issues. */
const SEARCH_DELAY_MS = 600;
/** The longest feedback the plugin takes (`TEXT_CHARS` in plugins/duolo.feedback/src/lib.rs). */
const MAX_CHARS = 4000;

type Done = { number: number; url: string; joined: boolean };

/** Where an issue stands, in words. */
const STATE_TEXT = {
  open: "feedback.state.open",
  done: "feedback.state.done",
  declined: "feedback.state.declined",
  duplicate: "feedback.state.duplicate",
} as const satisfies Record<FeedbackState, string>;

/** Feature requests and bug reports (docs/feedback.md): a sentence becomes an issue on Duolo's GitHub repository,
 *  sent with the user's own `gh`, or by Duolo's feedback service without one. "My feedback" lists what was sent or
 *  joined from this computer. */
export function FeedbackDialog({ ctx, onDone }: { ctx: PanelContext; onDone(): void }) {
  const t = useT();
  const api = useMemo(() => feedbackApi(ctx), [ctx]);
  const [view, setView] = useState<"compose" | "mine">("compose");
  const [status, setStatus] = useState<FeedbackStatus | null>(null);
  const [text, setText] = useState("");
  const [similar, setSimilar] = useState<FeedbackSimilar[]>([]);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<Done | null>(null);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  // Closing the window (Cancel, Esc, a click outside) while the title is being written sends nothing.
  const closed = useRef(false);
  useEffect(() => () => void (closed.current = true), []);
  // One key for every try of this submission: a retry after a timeout doesn't file it twice.
  const submission = useRef(crypto.randomUUID());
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

  // Similar issues for what is typed so far, once typing pauses; a later search replaces an earlier one.
  useEffect(() => {
    const via = status?.via;
    if (!via || text.trim().length < 4) {
      setSimilar([]);
      return;
    }
    let live = true;
    const timer = window.setTimeout(() => {
      api.search(via, text).then((found) => live && setSimilar(found), () => live && setSimilar([]));
    }, SEARCH_DELAY_MS);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [api, status?.via, text]);

  const send = async () => {
    if (!status?.via) return;
    setBusy(true);
    setError(null);
    try {
      const draft = await api.draft(text);
      if (closed.current) return;
      const sent = await api.submit(status.via, text, draft, submission.current);
      setDone({ number: sent.number, url: sent.url, joined: false });
    } catch (e) {
      setError(errorMessage(t, e));
    } finally {
      setBusy(false);
    }
  };

  const join = async (issue: FeedbackSimilar) => {
    if (!status?.via) return;
    setBusy(true);
    setError(null);
    try {
      await api.join(status.via, issue);
      setDone({ number: issue.number, url: issue.url, joined: true });
    } catch (e) {
      setError(errorMessage(t, e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="scrim" onMouseDown={onDone}>
      <div className="dialog feedback-dialog" role="dialog" aria-labelledby="feedback-title" onMouseDown={(e) => e.stopPropagation()}>
        {view === "mine" ? (
          <Mine api={api} via={status?.via ?? "gh"} onBack={() => setView("compose")} />
        ) : done ? (
          <>
            <CircleCheck className="feedback-done-icon" size={22} strokeWidth={1.75} aria-hidden />
            <h2 id="feedback-title">{t(done.joined ? "feedback.joined" : "feedback.sent", { number: done.number })}</h2>
            <p>{t("feedback.follow")}</p>
            <div className="dialog-actions">
              <button className="btn" onClick={() => void api.open(done.url).catch(() => {})}>{t("feedback.openGithub")}</button>
              <button className="btn primary" onClick={onDone}>{t("feedback.done")}</button>
            </div>
          </>
        ) : (
          <>
            <header className="feedback-head">
              <h2 id="feedback-title">{t("feedback.title")}</h2>
              <button className="btn small" onClick={() => setView("mine")}>{t("feedback.mine")}</button>
            </header>
            <textarea
              ref={input}
              className="text-input feedback-text"
              value={text}
              placeholder={t("feedback.placeholder")}
              aria-label={t("feedback.title")}
              onChange={(e) => setText(e.target.value)}
            />
            {similar.length > 0 && (
              <div className="feedback-similar">
                <p className="feedback-note">{t("feedback.similar")}</p>
                {similar.map((issue) => (
                  <div key={issue.number} className="feedback-row">
                    <span className="feedback-num">#{issue.number}</span>
                    <span className="grow">{issue.title}</span>
                    <button className="btn small" disabled={busy} onClick={() => void join(issue)}>{t("feedback.same")}</button>
                  </div>
                ))}
              </div>
            )}
            {status && <p className="feedback-note selectable">{t("feedback.attached", { about: status.about })}</p>}
            {chars > MAX_CHARS && <p className="feedback-warn">{t("feedback.tooLong", { max: MAX_CHARS, count: chars })}</p>}
            {status && !status.via && status.problem && <p className="feedback-warn">{status.problem}</p>}
            {error && <p className="feedback-warn">{error}</p>}
            <div className="dialog-actions">
              <span className="grow feedback-note">
                {status?.via === "gh" && status.account && t("feedback.via", { login: status.account })}
                {status?.via === "duolo" && t("feedback.viaDuolo")}
              </span>
              <button className="btn" onClick={onDone}>{t("common.cancel")}</button>
              <button
                className="btn primary"
                disabled={busy || !status?.via || !text.trim() || chars > MAX_CHARS}
                onClick={() => void send()}
              >
                {busy ? t("feedback.sending") : t("feedback.send")}
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

/** What was sent or joined from this computer, newest first, with where each stands on GitHub. */
function Mine({ api, via, onBack }: { api: ReturnType<typeof feedbackApi>; via: FeedbackVia; onBack(): void }) {
  const t = useT();
  const [list, setList] = useState<FeedbackMine[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    api.mine(via).then(
      (found) => live && setList(found),
      (e) => live && setError(errorMessage(t, e)),
    );
    return () => { live = false; };
  }, [api, via, t]);

  return (
    <>
      <header className="feedback-head">
        <button className="icon-btn" title={t("feedback.back")} aria-label={t("feedback.back")} onClick={onBack}>
          <ChevronLeft size={16} strokeWidth={1.75} />
        </button>
        <h2 id="feedback-title" className="grow">{t("feedback.mine")}</h2>
      </header>
      {error && <p className="feedback-warn">{error}</p>}
      {!list && !error && <p className="feedback-note">{t("common.pleaseWait")}</p>}
      {list?.length === 0 && <p className="feedback-note">{t("feedback.mineEmpty")}</p>}
      {list && list.length > 0 && (
        <ul className="feedback-list">
          {list.map((item) => (
            <li key={item.number}>
              <button className="feedback-item" onClick={() => void api.open(item.url).catch(() => {})}>
                <span className="feedback-item-title">{item.title}</span>
                <span className={`feedback-state ${item.fixedIn ? "done" : (item.state ?? "")}`}>
                  #{item.number}
                  {item.fixedIn
                    ? ` · ${t("feedback.state.fixed", { version: item.fixedIn })}`
                    : item.state && ` · ${t(STATE_TEXT[item.state])}`}
                  {!item.mine && ` · ${t("feedback.metoo")}`}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
