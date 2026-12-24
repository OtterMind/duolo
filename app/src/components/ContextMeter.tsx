import { useEffect, useRef, useState } from "react";

import { useT } from "../i18n";
import type { ContextUse } from "../lib/api";

export const COMPACT = "/compact";

const count = (n: number) => (n < 1000 ? `${n}` : n < 1_000_000 ? `${Math.round(n / 1000)}k` : `${(n / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`);

/** How full the agent's context is, by the send button; opens into the numbers and compacting. */
export function ContextMeter({ use, onOpen, onCompact }: {
  use: ContextUse;
  onOpen(): void;
  /** Left out when the agent has no such command; `null` while it can't. */
  onCompact?: (() => void) | null;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const outside = (e: Event) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", outside);
    return () => window.removeEventListener("pointerdown", outside);
  }, [open]);
  const { tokens, window: size } = use;
  const percent = size > 0 ? Math.min(100, Math.round((tokens / size) * 100)) : null;
  const label = percent === null
    ? t("chat.contextTokens", { tokens: count(tokens) })
    : t("chat.context", { percent, tokens: count(tokens), window: count(size) });
  return (
    <div
      className="chat-context"
      ref={root}
      onKeyDown={(e) => {
        if (!open || e.key !== "Escape") return;
        e.stopPropagation();
        setOpen(false);
      }}
    >
      <button
        className={`icon-btn ${percent !== null && percent >= 80 ? "is-full" : ""}`}
        title={label}
        aria-label={label}
        aria-expanded={open}
        onClick={() => {
          if (!open) onOpen();
          setOpen(!open);
        }}
      >
        {percent === null ? (
          <span className="chat-context-count">{count(tokens)}</span>
        ) : (
          <svg width="15" height="15" viewBox="0 0 16 16" aria-hidden>
            <circle cx="8" cy="8" r="6" className="chat-context-track" />
            <circle cx="8" cy="8" r="6" className="chat-context-used" pathLength="100" strokeDasharray={`${percent} 100`} />
          </svg>
        )}
      </button>
      {open && (
        <div className="chat-context-menu">
          <span>{label}</span>
          {onCompact !== undefined && (
            <button
              className="btn small"
              disabled={!onCompact}
              onClick={() => {
                setOpen(false);
                onCompact?.();
              }}
            >
              {t("chat.compact")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
