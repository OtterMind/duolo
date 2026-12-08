import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { api, type Image } from "./api";
import { dropImages, MAX_IMAGES, useImageDraft } from "./images";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type Draft = ReturnType<typeof useImageDraft>;

const image = (n: number): Image => ({ id: `image-${String(n).padStart(12, "0")}`, mime: "image/png" }) as Image;

/** Each saved file waits until the test answers it. */
function pendingSaves() {
  const calls: { resolve(i: Image): void }[] = [];
  vi.spyOn(api, "saveImageFile").mockImplementation(() => new Promise((resolve) => calls.push({ resolve })));
  return calls;
}

let roots: Root[] = [];
const errors: unknown[] = [];

function mount(options: Parameters<typeof useImageDraft>[1] = {}) {
  const draft: { current: Draft } = { current: null as unknown as Draft };
  function Probe() {
    draft.current = useImageDraft((err) => errors.push(err), options);
    return null;
  }
  const root = createRoot(document.body.appendChild(document.createElement("div")));
  roots.push(root);
  act(() => root.render(<Probe />));
  return { draft, unmount: () => act(() => root.unmount()) };
}

const settle = () => act(async () => {});

afterEach(() => {
  for (const root of roots) act(() => root.unmount());
  roots = [];
  errors.length = 0;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("useImageDraft", () => {
  it("doesn't delete images it handed over when the input closes at once", async () => {
    const saves = pendingSaves();
    const discard = vi.spyOn(api, "discardImage").mockImplementation(() => {});
    const { draft, unmount } = mount();
    act(() => draft.current.addPaths(["/a.png"]));
    saves[0].resolve(image(1));
    await settle();
    // The new-task panel takes the images and closes in the same update.
    let taken: Image[] = [];
    act(() => {
      taken = draft.current.take();
    });
    unmount();
    expect(taken).toEqual([image(1)]);
    expect(discard).not.toHaveBeenCalled();
  });

  it("deletes an image taken out while it was still being saved", async () => {
    const saves = pendingSaves();
    const discard = vi.spyOn(api, "discardImage").mockImplementation(() => {});
    const { draft } = mount();
    act(() => draft.current.addPaths(["/a.png"]));
    act(() => draft.current.remove(draft.current.images[0].key));
    saves[0].resolve(image(1));
    await settle();
    expect(draft.current.images).toEqual([]);
    expect(discard).toHaveBeenCalledWith(image(1).id);
  });

  it("isn't ready with more than a message takes after a failed send", async () => {
    const saves = pendingSaves();
    const { draft } = mount();
    act(() => draft.current.addPaths(["/a.png"]));
    saves[0].resolve(image(1));
    await settle();
    const failed = Array.from({ length: MAX_IMAGES }, (_, i) => image(i + 2));
    act(() => draft.current.restore(failed));
    expect(draft.current.images).toHaveLength(MAX_IMAGES + 1);
    expect(draft.current.ready).toBe(false);
    expect(errors).toEqual([{ code: "tooManyImages" }]);
  });

  it("keeps images dropped on a dialog that doesn't take them from the input behind it", () => {
    pendingSaves();
    const chat = mount();
    const dialog = mount({ modal: true, enabled: false });
    expect(dropImages(["/a.png"])).toBe(true);
    expect(chat.draft.current.images).toEqual([]);
    expect(dialog.draft.current.images).toEqual([]);
    dialog.unmount();
    let dropped = false;
    act(() => {
      dropped = dropImages(["/a.png"]);
    });
    expect(dropped).toBe(true);
    expect(chat.draft.current.images).toHaveLength(1);
  });
});
