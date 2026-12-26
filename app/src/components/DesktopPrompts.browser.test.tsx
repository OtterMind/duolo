import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { api } from "../lib/api";
import { DesktopPrompts } from "./DesktopPrompts";

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}), emit: vi.fn(async () => {}) }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;

beforeEach(async () => {
  vi.spyOn(api, "nextDesktopPrompt").mockResolvedValueOnce({ kind: "shareUsage" }).mockResolvedValue(null);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<DesktopPrompts blocked={false} onError={(err) => { throw err; }} />));
  await vi.waitFor(() => expect(document.querySelector(".dialog")).not.toBeNull());
});

afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

it("shares usage statistics only when the user says so", async () => {
  const set = vi.spyOn(api, "setShareUsage").mockResolvedValue();
  await act(async () => document.querySelector<HTMLButtonElement>(".btn.primary")!.click());
  await vi.waitFor(() => expect(document.querySelector(".dialog")).toBeNull());
  expect(set.mock.calls).toEqual([[true]]);
});

it("takes closing the question as a no", async () => {
  const set = vi.spyOn(api, "setShareUsage").mockResolvedValue();
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
  await vi.waitFor(() => expect(document.querySelector(".dialog")).toBeNull());
  expect(set.mock.calls).toEqual([[false]]);
});
