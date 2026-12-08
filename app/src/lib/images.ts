// Images sent with a message (docs/design/attachments.md): picked, pasted or dropped, kept on this computer by
// the backend (`attachments/`), and sent by id with the message.

import { useEffect, useRef, useState } from "react";

import { api, type Image } from "./api";

/** Most images in one message, as the backend takes (`Image::MAX`). */
export const MAX_IMAGES = 9;
/** Pasted images bigger than this on their long side are scaled down first; agents scale them down anyway. */
const LONG_SIDE = 2048;

const IMAGE_FILE = /\.(png|jpe?g|webp|gif)$/i;
export const isImagePath = (path: string) => IMAGE_FILE.test(path);

/** Who takes images dropped on the window now (the open chat or new-task panel); the last to ask wins. */
let dropTarget: ((paths: string[]) => void) | null = null;

/** Hands paths dropped on the window to the open input; false when none takes images or none is an image. */
export function dropImages(paths: string[]) {
  const images = paths.filter(isImagePath);
  if (!dropTarget || images.length === 0) return false;
  dropTarget(images);
  return true;
}

/** An image ready to go, or one still being saved. */
export interface DraftImage {
  key: number;
  image: Image | null;
}

/**
 * Images waiting to go with the message being written. `ready` is false while one is still being saved; `take`
 * hands the saved ones over and empties the list. While `dropping` is true, images dropped on the window come here.
 */
export function useImageDraft(onError: (err: unknown) => void, dropping = true) {
  const [images, setImages] = useState<DraftImage[]>([]);
  const next = useRef(0);
  const count = useRef(0);
  count.current = images.length;

  const save = (saving: Promise<Image>[]) => {
    const room = MAX_IMAGES - count.current;
    if (saving.length > room) onError({ code: "tooManyImages" });
    const kept = saving.slice(0, Math.max(room, 0));
    for (const promise of kept) {
      const key = next.current++;
      setImages((list) => [...list, { key, image: null }]);
      promise.then(
        (image) => setImages((list) => list.map((d) => (d.key === key ? { key, image } : d))),
        (err) => {
          setImages((list) => list.filter((d) => d.key !== key));
          onError(err);
        },
      );
    }
    count.current += kept.length;
  };
  const addFiles = (files: Blob[]) => save(files.map((file) => shrink(file).then(api.saveImage)));
  const addPaths = (paths: string[]) => save(paths.map((path) => api.saveImageFile(path)));

  const addPathsRef = useRef(addPaths);
  addPathsRef.current = addPaths;
  useEffect(() => {
    if (!dropping) return;
    const target = (paths: string[]) => addPathsRef.current(paths);
    const before = dropTarget;
    dropTarget = target;
    return () => {
      if (dropTarget === target) dropTarget = before;
    };
  }, [dropping]);

  return {
    images,
    ready: images.every((d) => d.image),
    addFiles,
    addPaths,
    remove: (key: number) => setImages((list) => list.filter((d) => d.key !== key)),
    /** The saved images, and the list emptied. */
    take: () => {
      const taken = images.flatMap((d) => (d.image ? [d.image] : []));
      setImages([]);
      return taken;
    },
    /** Puts images back (a send that failed). */
    restore: (back: Image[]) => setImages(back.map((image) => ({ key: next.current++, image }))),
  };
}

/** The image files on the clipboard of a paste. */
export function pastedImages(data: DataTransfer) {
  return Array.from(data.items)
    .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
    .flatMap((item) => item.getAsFile() ?? []);
}

/** `blob` scaled down to `LONG_SIDE`, as PNG when it was one (screenshots stay sharp) and JPEG otherwise. */
async function shrink(blob: Blob): Promise<Uint8Array> {
  try {
    const bitmap = await createImageBitmap(blob);
    const scale = LONG_SIDE / Math.max(bitmap.width, bitmap.height);
    if (scale >= 1) {
      bitmap.close();
      return new Uint8Array(await blob.arrayBuffer());
    }
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(bitmap.width * scale);
    canvas.height = Math.round(bitmap.height * scale);
    canvas.getContext("2d")?.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    bitmap.close();
    const type = blob.type === "image/png" ? "image/png" : "image/jpeg";
    const scaled = await new Promise<Blob | null>((done) => canvas.toBlob(done, type, 0.85));
    return new Uint8Array(await (scaled ?? blob).arrayBuffer());
  } catch {
    return new Uint8Array(await blob.arrayBuffer());
  }
}
