import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api } from "../lib/api";
import { StorageLocation } from "./StorageLocation";

let picked: string | null = "D:\\";
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => picked }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

it("shows the folder picked, goes back to the default, and leaves it alone when nothing is picked", async () => {
  vi.spyOn(api, "storageLocation").mockResolvedValue({ dir: "C:\\Users\\me\\DuoloProjects", isDefault: true });
  const set = vi.spyOn(api, "setStorageLocation").mockImplementation(async (dir) =>
    dir ? { dir: `${dir}DuoloProjects`, isDefault: false } : { dir: "C:\\Users\\me\\DuoloProjects", isDefault: true },
  );
  const host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () => root!.render(<StorageLocation onError={(err) => { throw err; }} />));
  const buttons = () => [...host.querySelectorAll("button")];
  const where = () => host.querySelector(".storage-dir")!.textContent;
  expect(buttons()).toHaveLength(1);

  await act(async () => buttons()[0].click());
  expect(set).toHaveBeenLastCalledWith("D:\\");
  expect(where()).toBe("D:\\DuoloProjects");

  picked = null;
  await act(async () => buttons()[1].click());
  expect(set).toHaveBeenCalledTimes(1);

  await act(async () => buttons()[0].click());
  expect(set).toHaveBeenLastCalledWith(null);
  expect(buttons()).toHaveLength(1);
});
