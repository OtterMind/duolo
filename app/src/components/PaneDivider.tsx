import { useEffect, useRef } from "react";
import { useT } from "../i18n";
import { beginPaneResize } from "../lib/paneResize";

/**
 * 格子之间的线：竖线拖左右宽度，横线拖上下高度，双击让两边一样大。
 * `onDrag` 收到的是指针移动了多少，占线所在那一行（或整个右侧）的比例。
 */
export function PaneDivider({
  vertical,
  onDrag,
  onEven,
}: {
  /** 竖线（左右两格之间）；否则是横线（上下两行之间）。 */
  vertical: boolean;
  onDrag(delta: number): void;
  onEven(): void;
}) {
  const t = useT();
  const stopDrag = useRef<(() => void) | null>(null);
  useEffect(() => () => stopDrag.current?.(), []);
  return (
    <div
      className={`pane-divider ${vertical ? "" : "is-row"}`}
      role="separator"
      aria-orientation={vertical ? "vertical" : "horizontal"}
      title={t("task.dividerHint")}
      onDoubleClick={onEven}
      onPointerDown={(e) => {
        const box = e.currentTarget.parentElement?.getBoundingClientRect();
        if (!box || e.button !== 0) return;
        e.preventDefault();
        stopDrag.current?.();
        const el = e.currentTarget;
        const total = vertical ? box.width : box.height;
        let last = vertical ? e.clientX : e.clientY;
        const finishPaneResize = beginPaneResize();
        let captured = false;
        if (el.setPointerCapture) {
          try {
            el.setPointerCapture(e.pointerId);
            captured = el.hasPointerCapture ? el.hasPointerCapture(e.pointerId) : true;
          } catch {}
        }
        el.classList.add("is-dragging");
        let done = false;
        let sawButtons = (e.buttons ?? 0) !== 0;
        const target: EventTarget = captured ? el : window;
        const move = (ev: Event) => {
          const pe = ev as PointerEvent;
          if (pe.buttons !== 0) sawButtons = true;
          // Recover if pointerup was missed (e.g. released outside the window).
          if (sawButtons && pe.buttons === 0) {
            up();
            return;
          }
          const at = vertical ? pe.clientX : pe.clientY;
          if (total > 0 && at !== last) onDrag((at - last) / total);
          last = at;
        };
        const up = () => {
          if (done) return;
          done = true;
          stopDrag.current = null;
          el.classList.remove("is-dragging");
          target.removeEventListener("pointermove", move);
          target.removeEventListener("pointerup", up);
          target.removeEventListener("pointercancel", up);
          if (captured) el.removeEventListener("lostpointercapture", up);
          window.removeEventListener("blur", up);
          if (captured && el.hasPointerCapture?.(e.pointerId)) {
            try { el.releasePointerCapture(e.pointerId); } catch {}
          }
          finishPaneResize();
        };
        stopDrag.current = up;
        target.addEventListener("pointermove", move);
        target.addEventListener("pointerup", up);
        target.addEventListener("pointercancel", up);
        if (captured) el.addEventListener("lostpointercapture", up);
        window.addEventListener("blur", up);
      }}
    />
  );
}
