import { useEffect, useState } from "react";
import { createPortal } from "react-dom";

import { useT } from "../i18n";

/**
 * A picture over the whole window: fitted to it, or at its own size after a click on it, to look at the detail.
 * Esc, or a click outside the picture, closes it. Drawn into `document.body` so that a panel which transforms or
 * filters itself cannot keep the picture inside its own box.
 */
export function ImageViewer({ src, alt, onClose }: { src: string; alt?: string; onClose(): void }) {
  const t = useT();
  const [zoomed, setZoomed] = useState(false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);
  const label = alt || t("chat.image");
  return createPortal(
    <div className={`scrim image-viewer ${zoomed ? "is-zoomed" : ""}`} role="dialog" aria-label={label} onMouseDown={onClose}>
      <img
        src={src}
        alt={label}
        onMouseDown={(e) => {
          e.stopPropagation();
          setZoomed((z) => !z);
        }}
      />
    </div>,
    document.body,
  );
}
