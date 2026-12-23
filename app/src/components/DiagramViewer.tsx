import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Download, Maximize, Minus, Plus, X } from "lucide-react";
import { useT } from "../i18n";
import { api } from "../lib/api";
import { useModalFocus } from "../lib/modal";

/** Rasterize the complete isolated image at up to 2x, within WebKit's canvas size limits. */
async function saveDiagram(image: HTMLImageElement) {
  await image.decode();
  const { naturalWidth: width, naturalHeight: height } = image;
  const scale = Math.min(2, 16384 / Math.max(width, height), Math.sqrt(16_000_000 / (width * height)));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.floor(width * scale));
  canvas.height = Math.max(1, Math.floor(height * scale));
  const ctx = canvas.getContext("2d")!;
  ctx.fillStyle = getComputedStyle(image).getPropertyValue("--code-block").trim();
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
  const png = await new Promise<Blob>((resolve, reject) => canvas.toBlob((blob) => blob ? resolve(blob) : reject(), "image/png"));
  canvas.width = canvas.height = 0;
  await api.exportDiagram(new Uint8Array(await png.arrayBuffer()));
}

/** Offer the same native save action in the chat toolbar and the enlarged viewer. */
export function DiagramDownload({ image, iconOnly = false }: { image: HTMLImageElement | null; iconOnly?: boolean }) {
  const t = useT();
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState(false);
  const label = t("chat.diagramDownload");
  return (
    <>
      {failed && <span className="diagram-error" role="alert">{t("chat.diagramSaveFailed")}</span>}
      <button type="button" className={iconOnly ? "icon-btn" : "btn small"} title={label} aria-label={label} disabled={!image || saving} onClick={() => {
        if (!image) return;
        setSaving(true);
        setFailed(false);
        void saveDiagram(image).catch(() => setFailed(true)).finally(() => setSaving(false));
      }}>
        {iconOnly ? <Download size={15} /> : label}
      </button>
    </>
  );
}

/** Fit the diagram on entry and keep the visible center fixed when changing magnification. */
export function DiagramViewer({ image, onClose }: { image: HTMLImageElement; onClose(): void }) {
  const t = useT();
  const viewport = useRef<HTMLDivElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const [fit, setFit] = useState(1);
  const [zoom, setZoom] = useState<number | null>(null);
  const scale = zoom ?? fit;
  const center = useRef({ x: 0.5, y: 0.5 });
  const drag = useRef<{ x: number; y: number }>();
  useModalFocus(close);
  useLayoutEffect(() => {
    const pane = viewport.current!;
    const resize = () => setFit(Math.min(2, pane.clientWidth / image.naturalWidth, pane.clientHeight / image.naturalHeight));
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(pane);
    return () => observer.disconnect();
  }, [image]);
  useLayoutEffect(() => {
    const pane = viewport.current!;
    pane.scrollTo(center.current.x * pane.scrollWidth - pane.clientWidth / 2, center.current.y * pane.scrollHeight - pane.clientHeight / 2);
  }, [scale]);
  useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", escape, true);
    return () => window.removeEventListener("keydown", escape, true);
  }, [onClose]);

  const adjust = (next: number | null) => {
    const pane = viewport.current!;
    center.current = {
      x: (pane.scrollLeft + pane.clientWidth / 2) / pane.scrollWidth,
      y: (pane.scrollTop + pane.clientHeight / 2) / pane.scrollHeight,
    };
    setZoom(next);
  };
  const minimum = Math.min(0.1, fit);
  return createPortal(
    <div className="scrim diagram-scrim" role="dialog" aria-modal="true" aria-label={t("chat.diagramPreview")}
      onMouseDown={(event) => { if (event.target === event.currentTarget) onClose(); }}>
      <div className="diagram-dialog">
        <div className="diagram-tools">
          <button className="icon-btn" title={t("chat.diagramZoomOut")} aria-label={t("chat.diagramZoomOut")} disabled={scale <= minimum}
            onClick={() => adjust(Math.max(minimum, scale / 1.25))}><Minus size={16} /></button>
          <button className="diagram-percent" title={t("chat.diagramActualSize")} onClick={() => adjust(1)}>{Math.round(scale * 100)}%</button>
          <button className="icon-btn" title={t("chat.diagramZoomIn")} aria-label={t("chat.diagramZoomIn")} disabled={scale >= 4}
            onClick={() => adjust(Math.min(4, scale * 1.25))}><Plus size={16} /></button>
          <button className="icon-btn" title={t("chat.diagramFit")} aria-label={t("chat.diagramFit")} onClick={() => adjust(null)}>
            <Maximize size={15} />
          </button>
          <DiagramDownload image={image} iconOnly />
          <button ref={close} className="icon-btn" title={t("common.collapse")} aria-label={t("common.collapse")} onClick={onClose}>
            <X size={17} />
          </button>
        </div>
        <div className="diagram-viewport" ref={viewport}
          onPointerDown={(event) => {
            if (event.button !== 0) return;
            const pane = event.currentTarget;
            pane.setPointerCapture(event.pointerId);
            drag.current = { x: event.clientX + pane.scrollLeft, y: event.clientY + pane.scrollTop };
          }}
          onPointerMove={(event) => {
            if (drag.current) event.currentTarget.scrollTo(drag.current.x - event.clientX, drag.current.y - event.clientY);
          }}
          onLostPointerCapture={() => { drag.current = undefined; }}>
          <img src={image.src} alt={image.alt} draggable={false} style={{ width: image.naturalWidth * scale }} />
        </div>
      </div>
    </div>, document.body,
  );
}
