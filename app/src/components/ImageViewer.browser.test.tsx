import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";

import "../styles.css";
import { ImageViewer } from "./ImageViewer";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

/** A picture of a given size, as a data address. */
const picture = (w: number, h: number) =>
  `data:image/svg+xml;utf8,${encodeURIComponent(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><rect width="${w}" height="${h}"/></svg>`,
  )}`;

async function open(src: string) {
  const host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () => root!.render(<ImageViewer src={src} alt="a.png" onClose={() => act(() => root?.unmount())} />));
  const img = document.querySelector<HTMLImageElement>(".image-viewer img")!;
  await act(async () => {
    if (img.complete) return;
    await new Promise((resolve) => img.addEventListener("load", resolve, { once: true }));
  });
  return { viewer: document.querySelector<HTMLElement>(".image-viewer")!, img };
}

it("shows a picture over the whole window, fitted to it", async () => {
  const { viewer, img } = await open(picture(3000, 2000));
  // Over everything, and inside the window: nothing of it is cut off.
  expect(viewer.getBoundingClientRect().width).toBe(window.innerWidth);
  expect(viewer.getBoundingClientRect().height).toBe(window.innerHeight);
  const box = img.getBoundingClientRect();
  expect(box.width).toBeLessThanOrEqual(window.innerWidth);
  expect(box.height).toBeLessThanOrEqual(window.innerHeight);
  expect(box.left).toBeGreaterThanOrEqual(0);
  expect(box.top).toBeGreaterThanOrEqual(0);
});

it("shows a zoomed picture from its top left corner, so that all of it can be scrolled to", async () => {
  const { viewer, img } = await open(picture(3000, 2000));
  await act(async () => img.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
  expect(viewer.className).toContain("is-zoomed");
  // At its own size, starting where the padding starts: a centred one would hide its left and top for good.
  expect(img.getBoundingClientRect().left).toBeGreaterThanOrEqual(viewer.getBoundingClientRect().left);
  expect(img.getBoundingClientRect().top).toBeGreaterThanOrEqual(viewer.getBoundingClientRect().top);
  expect(viewer.scrollWidth).toBeGreaterThan(viewer.clientWidth);
  expect(viewer.scrollHeight).toBeGreaterThan(viewer.clientHeight);
});

it("closes on Escape and on a click outside the picture", async () => {
  await open(picture(400, 300));
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  expect(document.querySelector(".image-viewer")).toBeNull();

  const { viewer } = await open(picture(400, 300));
  // What a click in the corner lands on. Not a driven click: the driver gives up on one after a second, too little
  // while the other test files run alongside.
  const corner = document.elementFromPoint(2, 2)!;
  expect(corner).toBe(viewer);
  await act(async () => corner.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
  expect(document.querySelector(".image-viewer")).toBeNull();
});
