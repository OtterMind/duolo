import { useLayoutEffect, useRef, useState } from "react";
import { ChevronRight, Infinity as InfinityIcon, RotateCcw, Zap } from "lucide-react";

import { useT, type MessageKey, type Translate } from "../i18n";

const levels = new Map<string, MessageKey>([
  ["none", "model.effort.none"],
  ["minimal", "model.effort.minimal"],
  ["low", "model.effort.low"],
  ["medium", "model.effort.medium"],
  ["high", "model.effort.high"],
  ["xhigh", "model.effort.xhigh"],
  ["max", "model.effort.max"],
  ["ultra", "model.effort.ultra"],
  ["persistent", "model.effort.persistent"],
]);

export function effortName(t: Translate, level?: string | null) {
  if (!level) return t("model.default");
  const key = levels.get(level);
  return key ? t(key) : level;
}

interface PanelProps {
  name: string;
  options: string[];
  level: string | null;
  fast: boolean | null;
  onSpeed(fast: boolean): void;
  onReset(): void;
  onPersistent(): void;
  keyboard: boolean;
  pending: boolean;
  onModels(): void;
  onPick(level: string): void;
  onDone(): void;
}

export function EffortPanel({
  name, options, level, fast, keyboard, pending, onModels, onPick, onSpeed, onReset, onPersistent, onDone,
}: PanelProps) {
  const t = useT();
  const [showFocus, setShowFocus] = useState(keyboard);
  const [preview, setPreview] = useState<string | null>(null);
  const range = useRef<HTMLInputElement>(null);
  const moved = useRef(false);
  const steps = options.filter((option) => option !== "persistent");
  const shown = preview ?? level;
  const persistent = shown === "persistent";
  const index = steps.indexOf(shown ?? "");
  const last = steps.length - 1;
  const position = persistent ? last : Math.max(index, 0);
  const label = effortName(t, shown);

  // React's onChange fires on each input. The native change event commits a drag just once.
  useLayoutEffect(() => {
    const input = range.current;
    if (!input) return;
    const commit = () => {
      moved.current = true;
      setPreview(null);
      onPick(steps[input.valueAsNumber]);
    };
    input.addEventListener("change", commit);
    return () => input.removeEventListener("change", commit);
  }, [steps, onPick]);

  return (
    <div
      className="effort-panel"
      data-keyboard={showFocus}
      onPointerDownCapture={() => setShowFocus(false)}
      onKeyDownCapture={() => setShowFocus(true)}
      onClick={() => {
        // WebKit drops focus on pointer clicks. Keep the next arrow key and Escape in the picker.
        if (document.activeElement === document.body) range.current?.focus({ preventScroll: true });
      }}
    >
      <div className="effort-heading">
        {fast !== null && (
          <button
            type="button"
            className="effort-fast"
            aria-pressed={fast}
            title={t("model.fastHint")}
            onClick={() => onSpeed(!fast)}
          >
            <Zap size={13} strokeWidth={1.8} />
            {t("model.fast")}
          </button>
        )}
        <div className="effort-center">
          {options.length > 0 && <div className="effort-value ellipsis" title={label}>{label}</div>}
          <button
            type="button"
            className="effort-model"
            title={t("model.title")}
            aria-label={[t("model.title"), name].join(" · ")}
            autoFocus={last < 1}
            onClick={onModels}
          >
            <span className="ellipsis">{name}</span>
            <ChevronRight size={12} strokeWidth={1.65} />
          </button>
        </div>
        <button
          type="button"
          className="effort-reset"
          aria-label={t("model.effort.reset")}
          title={t("model.effort.reset")}
          onClick={onReset}
        >
          <RotateCcw size={15} strokeWidth={1.7} />
        </button>
      </div>
      <div className="effort-controls">
        {last > 0 && (
          <div className="effort-track" data-selected={index >= 0}>
            <div className="effort-rail" aria-hidden="true">
              {(index >= 0 || persistent) && (
                <span className="effort-fill" style={{ width: persistent ? "100%" : `calc(14px + (100% - 28px) * ${index / last})` }} />
              )}
              <div className="effort-dots">
                {steps.map((step, i) => <i key={step} className={persistent || i <= index ? "filled" : undefined} />)}
              </div>
            </div>
            <input
              ref={range}
              autoFocus
              type="range"
              min={0}
              max={last}
              step={1}
              value={position}
              aria-label={t("model.effort")}
              aria-valuetext={label}
              onInput={(e) => setPreview(steps[e.currentTarget.valueAsNumber])}
              onPointerDown={() => { moved.current = false; }}
              onPointerCancel={() => setPreview(null)}
              onClick={(e) => {
                // A click on the existing thumb emits no change, including the end stop beside infinity.
                if (!moved.current && (index < 0 || pending)) onPick(steps[e.currentTarget.valueAsNumber]);
              }}
            />
          </div>
        )}
        {last === 0 && (
          <button type="button" className="effort-only" aria-pressed={index === 0} onClick={() => onPick(steps[0])}>
            {effortName(t, steps[0])}
          </button>
        )}
        {options.includes("persistent") && (
          <button
            type="button"
            className="effort-persistent"
            title={t("model.effort.persistent")}
            aria-label={t("model.effort.persistent")}
            aria-pressed={persistent}
            onClick={onPersistent}
          >
            <InfinityIcon size={17} strokeWidth={1.6} />
          </button>
        )}
      </div>
      {pending && <button className="effort-done" type="button" onClick={onDone}>{t("common.done")}</button>}
    </div>
  );
}

/** Remember an explicit level separately from an inherited one while the picker is closed. */
export function usePersistentToggle() {
  const previous = useRef<{ model: string; effort: string | null } | null>(null);
  return (model: string, effort: string | null, fallback: string | null, choices: string[]) => {
    if ((effort ?? fallback) !== "persistent") {
      previous.current = { model, effort };
      return "persistent";
    }
    const last = previous.current?.model === model ? previous.current.effort : null;
    if (last && choices.includes(last)) return last;
    return fallback === "persistent" ? choices.find((e) => e !== "persistent") ?? null : null;
  };
}
