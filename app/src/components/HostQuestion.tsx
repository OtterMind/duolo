import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";

import { useT } from "../i18n";
import { api, type HostQuestion } from "../lib/api";
import { useModalFocus } from "../lib/modal";
import { composing } from "../lib/platform";

/** What connecting to a server asks: a password, a passphrase, a one-time code, whether to trust a new server, or to
    touch a security key. */
export function HostQuestions({ onError }: { onError(err: unknown): void }) {
  const [asked, setAsked] = useState<HostQuestion[]>([]);
  useEffect(() => {
    const offs = [
      listen<HostQuestion>("host-question", ({ payload }) => setAsked((list) => [...list, payload])),
      // Answered, or the connection was given up.
      listen<number>("host-question-done", ({ payload }) => setAsked((list) => list.filter((q) => q.id !== payload))),
    ];
    return () => offs.forEach((off) => void off.then((stop) => stop()));
  }, []);
  const first = asked[0];
  if (!first) return null;
  const answer = (text: string | null) => {
    setAsked((list) => list.filter((q) => q.id !== first.id));
    void api.hostAnswer(first.id, text).catch(onError);
  };
  return <Ask key={first.id} asked={first} onAnswer={answer} />;
}

function Ask({ asked, onAnswer }: { asked: HostQuestion; onAnswer(text: string | null): void }) {
  const t = useT();
  const { name, question } = asked;
  const { kind, detail } = question;
  const trust = kind === "hostKey";
  const notice = kind === "notice";
  const typed = !trust && !notice;
  const [text, setText] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  // Trusting a server is never one stray Enter away.
  useModalFocus(typed ? input : cancel);
  const title = trust
    ? t("ssh.askTrust", { name })
    : kind === "password"
      ? t("ssh.askPassword", { detail })
      : kind === "passphrase"
        ? t("ssh.askPassphrase", { detail })
        : notice
          ? t("ssh.askTouch", { name })
          : t("ssh.askCode", { name });
  return (
    <div className="scrim">
      <form
        className="dialog host-question"
        role="dialog"
        aria-label={title}
        onSubmit={(e) => {
          e.preventDefault();
          if (!notice) onAnswer(text);
        }}
        onKeyDown={(e) => {
          if (e.key !== "Escape" || composing(e.nativeEvent)) return;
          e.preventDefault();
          e.stopPropagation();
          onAnswer(null);
        }}
      >
        <h2>{title}</h2>
        {trust && <p>{t("ssh.trustBody")}</p>}
        {(trust || notice || kind === "code") && <p className={`host-question-detail${trust ? " mono" : ""}`}>{detail}</p>}
        {typed && (
          <>
            <input
              ref={input}
              className="text-input"
              type={question.visible ? "text" : "password"}
              aria-label={title}
              autoComplete="off"
              autoCapitalize="off"
              autoCorrect="off"
              spellCheck={false}
              value={text}
              onChange={(e) => setText(e.target.value)}
            />
            <p className="settings-hint">{question.again ? t("ssh.askAgain") : t("ssh.notSaved")}</p>
          </>
        )}
        <div className="dialog-actions">
          <button ref={cancel} type="button" className="btn" onClick={() => onAnswer(null)}>
            {t("common.cancel")}
          </button>
          {!notice && (
            <button type="submit" className="btn primary">
              {t("ssh.add")}
            </button>
          )}
        </div>
      </form>
    </div>
  );
}
