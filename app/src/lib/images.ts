// Images sent with a message (docs/design/attachments.md): picked, pasted or dropped, kept on this computer by
// the backend (`attachments/`), and sent by id with the message.

import { useEffect, useRef, useState, type RefObject } from "react";

import { api, type Image } from "./api";

/** Most images in one message, as the backend takes (`Image::MAX`). */
export const MAX_IMAGES = 9;
/** Pasted images bigger than this on their long side are scaled down first; agents scale them down anyway. */
const LONG_SIDE = 2048;

const IMAGE_FILE = /\.(png|jpe?g|webp|gif)$/i;
export const isImagePath = (path: string) => IMAGE_FILE.test(path);

/** Where images dropped on the window may go: each open chat input and the new-task panel. */
interface DropTarget {
  /** The part of the window it covers. */
  zone(): Element | null;
  take(paths: string[]): void;
  /** False while it doesn't take images (a plain terminal chosen in the new-task panel). */
  accepts(): boolean;
  /** A dialog over everything else: every drop while it is open is its, taken or not. */
  modal: boolean;
}
const dropTargets: DropTarget[] = [];

/**
 * Hands image files dropped on the window at `at` (CSS pixels) to the input under it: an open dialog's, or the chat
 * pane's it was dropped on, or the only one there is. An open dialog that doesn't take images keeps them from the
 * inputs behind it. False when none is there for them or none is an image.
 */
export function dropImages(paths: string[], at?: { x: number; y: number }) {
  const images = paths.filter(isImagePath);
  const target = images.length > 0 ? dropTargetAt(at) : undefined;
  if (target?.accepts()) target.take(images);
  return !!target;
}

function dropTargetAt(at?: { x: number; y: number }) {
  const modal = [...dropTargets].reverse().find((t) => t.modal);
  if (modal) return modal;
  const open = dropTargets.filter((t) => t.accepts());
  const hit = at ? document.elementFromPoint(at.x, at.y) : null;
  const under = hit ? open.find((t) => t.zone()?.contains(hit)) : undefined;
  return under ?? (open.length === 1 ? open[0] : undefined);
}

/** An image ready to go, or one still being saved. */
export interface DraftImage {
  key: number;
  image: Image | null;
}

interface DropOptions {
  /** The pane whose drops come here; without one, only while it is the only input taking images. */
  zone?: RefObject<Element | null>;
  modal?: boolean;
  /** False while it doesn't take images (a plain terminal chosen). */
  enabled?: boolean;
}

/**
 * Images waiting to go with the message being written. `ready` is false while one is still being saved; `take`
 * hands the saved ones over and empties the list. Images dropped on the window come here as `drop` says. One taken
 * out, or left when the input goes away, is deleted (`discardImage`).
 */
export function useImageDraft(onError: (err: unknown) => void, drop: DropOptions = {}) {
  const [images, setImages] = useState<DraftImage[]>([]);
  const next = useRef(0);
  const count = useRef(0);
  count.current = images.length;
  const latest = useRef(images);
  latest.current = images;
  /** Taken out while still being saved: deleted once saved. */
  const dropped = useRef(new Set<number>());
  const alive = useRef(true);

  /** Saves at most as many as there is room for: the rest aren't saved at all. */
  const save = <T,>(inputs: T[], saving: (input: T) => Promise<Image>) => {
    const room = Math.max(MAX_IMAGES - count.current, 0);
    if (inputs.length > room) onError({ code: "tooManyImages" });
    const kept = inputs.slice(0, room);
    count.current += kept.length;
    for (const input of kept) {
      const key = next.current++;
      setImages((list) => [...list, { key, image: null }]);
      saving(input).then(
        (image) => {
          if (!alive.current || dropped.current.delete(key)) return api.discardImage(image.id);
          setImages((list) => list.map((d) => (d.key === key ? { key, image } : d)));
        },
        (err) => {
          setImages((list) => list.filter((d) => d.key !== key));
          onError(err);
        },
      );
    }
  };
  const addFiles = (files: Blob[]) => save(files, (file) => shrink(file).then(api.saveImage));
  const addPaths = (paths: string[]) => save(paths, (path) => api.saveImageFile(path));

  const addPathsRef = useRef(addPaths);
  addPathsRef.current = addPaths;
  const zone = drop.zone;
  const modal = drop.modal ?? false;
  const enabled = useRef(drop.enabled ?? true);
  enabled.current = drop.enabled ?? true;
  useEffect(() => {
    const target: DropTarget = {
      zone: () => zone?.current ?? null,
      take: (paths) => addPathsRef.current(paths),
      accepts: () => enabled.current,
      modal,
    };
    dropTargets.push(target);
    return () => {
      const at = dropTargets.indexOf(target);
      if (at >= 0) dropTargets.splice(at, 1);
    };
  }, [zone, modal]);

  // Images never sent are deleted when the input goes away.
  useEffect(
    () => () => {
      alive.current = false;
      for (const d of latest.current) if (d.image) api.discardImage(d.image.id);
    },
    [],
  );

  return {
    images,
    // Not more than a message takes (a failed send put back with others added since): some must go first.
    ready: images.every((d) => d.image) && images.length <= MAX_IMAGES,
    addFiles,
    addPaths,
    remove: (key: number) => {
      const removed = latest.current.find((d) => d.key === key);
      if (removed?.image) api.discardImage(removed.image.id);
      else if (removed) dropped.current.add(key);
      setImages((list) => list.filter((d) => d.key !== key));
    },
    /** The saved images, and the list emptied: from now on they are the message's, not the draft's. */
    take: () => {
      const taken = images.flatMap((d) => (d.image ? [d.image] : []));
      setImages([]);
      latest.current = [];
      count.current = 0;
      return taken;
    },
    /** Puts images taken for a send that failed back before those added since. */
    restore: (back: Image[]) => {
      if (back.length + count.current > MAX_IMAGES) onError({ code: "tooManyImages" });
      setImages((list) => [...back.map((image) => ({ key: next.current++, image })), ...list]);
    },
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
