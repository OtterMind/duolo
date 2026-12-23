import { useState } from "react";
import { X } from "lucide-react";

import { useT } from "../i18n";
import type { Image } from "../lib/api";
import type { DraftImage } from "../lib/images";
import { imageUrl } from "../lib/platform";
import { ImageViewer } from "./ImageViewer";

/** The images waiting to go with the message being written, each with a button to take it out. */
export function DraftImages({ images, onRemove }: { images: DraftImage[]; onRemove(key: number): void }) {
  const t = useT();
  if (images.length === 0) return null;
  return (
    <div className="draft-images">
      {images.map((d) => (
        <div key={d.key} className={`draft-image ${d.image ? "" : "is-saving"}`}>
          {d.image && <img src={imageUrl(d.image)} alt={t("chat.image")} />}
          <button className="draft-image-remove" title={t("chat.removeImage")} aria-label={t("chat.removeImage")} onClick={() => onRemove(d.key)}>
            <X size={11} strokeWidth={2.5} />
          </button>
        </div>
      ))}
    </div>
  );
}

/** The images sent with a message; one opens bigger on click. */
export function MessageImages({ images }: { images: Image[] }) {
  const t = useT();
  const [open, setOpen] = useState<Image | null>(null);
  return (
    <>
      <div className="message-images">
        {images.map((image) => (
          <button key={image.id} className="message-image" title={t("chat.openImage")} onClick={() => setOpen(image)}>
            <img src={imageUrl(image)} alt={t("chat.image")} loading="lazy" />
          </button>
        ))}
      </div>
      {open && <ImageViewer src={imageUrl(open)} alt={t("chat.image")} onClose={() => setOpen(null)} />}
    </>
  );
}
