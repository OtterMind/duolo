import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { useT } from "../i18n";
import { api, type AgentRef, type RewindPoint } from "../lib/api";
import { useModalFocus } from "../lib/modal";

/** The messages the chat can go back to before, by event. Asked for whenever a turn ends: the last message joins them. */
export function useRewindPoints(ref: AgentRef, idle: boolean, version: number) {
  const [points, setPoints] = useState<Map<number, RewindPoint>>(new Map());
  useEffect(() => {
    if (!idle) return;
    let alive = true;
    api.rewindPoints(ref).then(
      (found) => alive && setPoints(new Map(found?.map((p) => [p.seq, p]))),
      // An older host: nothing to go back to.
      () => {},
    );
    return () => void (alive = false);
  }, [ref.task, ref.agent, idle, version]);
  // It can't go back while it works.
  return idle ? points : null;
}

/** Asks how far to go back: the files too, or the conversation alone. */
export function RewindDialog({ agent, point, onRewind, onDone, onError }: {
  agent: string;
  point: RewindPoint;
  onRewind(files: boolean): Promise<void>;
  onDone(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const cancel = useRef<HTMLButtonElement>(null);
  useModalFocus(cancel);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      // Under way it can't be called off.
      if (!busy) onDone();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onDone, busy]);
  const go = (files: boolean) => {
    setBusy(true);
    onRewind(files).catch(onError).finally(onDone);
  };
  return createPortal(
    <div className="scrim" onMouseDown={busy ? undefined : onDone}>
      <div className="dialog" role="dialog" aria-modal="true" onMouseDown={(e) => e.stopPropagation()}>
        <h2>{t("chat.rewindTitle")}</h2>
        <p>{t("chat.rewindBody", { agent })}</p>
        {point.files && <p>{t("chat.rewindFilesBody")}</p>}
        <div className="dialog-actions">
          <button ref={cancel} className="btn" disabled={busy} onClick={onDone}>
            {t("common.cancel")}
          </button>
          <button className={`btn ${point.files ? "" : "primary"}`} disabled={busy} onClick={() => go(false)}>
            {t("chat.rewindChat")}
          </button>
          {point.files && (
            <button className="btn primary danger" disabled={busy} onClick={() => go(true)}>
              {busy ? t("common.pleaseWait") : t("chat.rewindBoth")}
            </button>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
