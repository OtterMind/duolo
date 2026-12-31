import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { api, type CatalogView } from "../lib/api";
import { PluginDiscover } from "./PluginDiscover";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
const onError = vi.fn();
const view = (name: string): CatalogView => ({
  entries: [{
    id: name, name, version: "1", description: "", author: "", catalog: "", tags: [],
    homepage: null, icon: null, execution: "data", capabilityInfo: [], installed: null,
  }],
  errors: [],
  fetchedAt: 1,
});

beforeEach(async () => {
  vi.useFakeTimers();
  onError.mockClear();
  vi.spyOn(api, "dispatchEnabled").mockResolvedValue(false);
  vi.spyOn(api, "pluginCatalog").mockImplementation(async (query) => view(query || "All"));
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<PluginDiscover onInstalled={vi.fn()} onError={onError} />));
});

afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const debounce = () => act(async () => { await vi.advanceTimersByTimeAsync(200); });
const search = (value: string) => act(async () => {
  const input = document.querySelector<HTMLInputElement>(".plugin-search input")!;
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
});
const shown = () => document.querySelector(".plugin-name")?.textContent;
const refresh = () => act(async () => document.querySelector<HTMLButtonElement>(".plugin-toolbar .icon-btn")!.click());

it.each(["result", "error"])("ignores a late %s from a previous catalog search", async (outcome) => {
  let finish!: () => void;
  vi.mocked(api.pluginCatalog).mockImplementationOnce(() => new Promise((resolve, reject) => {
    finish = () => outcome === "result" ? resolve(view("Old")) : reject(new Error("old search"));
  }));
  await debounce();
  await search("New");
  await debounce();
  expect(shown()).toBe("New");
  await act(async () => finish());
  expect(onError).not.toHaveBeenCalled();
  expect(shown()).toBe("New");
});

it("looks up the current search after an install finishes", async () => {
  let finish!: () => void;
  vi.spyOn(api, "pluginAdd").mockImplementation(() => new Promise((resolve) => {
    finish = () => resolve({ id: "All", needsConsent: false });
  }));
  await debounce();
  await act(async () => document.querySelector<HTMLButtonElement>(".plugin-install")!.click());
  await search("New");
  await debounce();
  expect(shown()).toBe("New");
  await act(async () => finish());
  expect(shown()).toBe("New");
});

it("keeps a manual refresh ahead of a previous read for the same query", async () => {
  let finish!: () => void;
  vi.mocked(api.pluginCatalog).mockImplementationOnce(() => new Promise((resolve) => {
    finish = () => resolve(view("Old"));
  }));
  await debounce();
  await refresh();
  expect(api.pluginCatalog).toHaveBeenLastCalledWith("", true);
  await act(async () => finish());
  expect(shown()).toBe("All");
  await search("New");
  expect(shown()).toBeUndefined();
});

const searchDuringRefresh = async () => {
  await debounce();
  let finish!: (result: CatalogView) => void;
  vi.mocked(api.pluginCatalog).mockImplementationOnce(() => new Promise((resolve) => {
    finish = resolve;
  }));
  await refresh();
  await search("New");
  await debounce();
  return finish;
};

it("shows refreshed catalog data for a search made during the download", async () => {
  let version = "cached";
  vi.mocked(api.pluginCatalog).mockImplementation(async (query) => view(query + " " + version));
  const finish = await searchDuringRefresh();
  expect(shown()).toBe("New cached");
  version = "fresh";
  await act(async () => finish(view("All fresh")));
  expect(api.pluginCatalog).toHaveBeenLastCalledWith("New", false);
  expect(shown()).toBe("New fresh");
});

it.each([
  { cached: 1, current: 1, warn: true },
  { cached: 1, current: 2, warn: false },
  { cached: null, current: null, warn: false },
])("warns only when the new search uses the failed refresh's cache ($cached → $current)", async ({ cached, current, warn }) => {
  const finish = await searchDuringRefresh();
  const latest = view("New");
  vi.mocked(api.pluginCatalog).mockResolvedValueOnce({ ...latest, entries: current == null ? [] : latest.entries, fetchedAt: current });
  await act(async () => finish({ ...view("Old"), errors: ["offline"], fetchedAt: cached }));
  expect(shown()).toBe(current == null ? undefined : "New");
  expect(!!document.querySelector('[role="status"]')).toBe(warn);
  expect(onError).not.toHaveBeenCalled();
});

it("drops the pending cache read and its warning when the search changes again", async () => {
  const finish = await searchDuringRefresh();
  let reply!: (result: CatalogView) => void;
  vi.mocked(api.pluginCatalog).mockImplementationOnce(() => new Promise((resolve) => {
    reply = resolve;
  }));
  await act(async () => finish({ ...view("Old"), errors: ["offline"] }));
  await search("Newest");
  await debounce();
  await act(async () => reply(view("New")));
  expect(shown()).toBe("Newest");
  expect(document.querySelector('[role="status"]')).toBeNull();
});

it("reports a rejected refresh through onError and keeps the current results", async () => {
  await debounce();
  const error = new Error("catalog command failed");
  vi.mocked(api.pluginCatalog).mockRejectedValueOnce(error);
  await refresh();
  expect(onError).toHaveBeenCalledWith(error);
  expect(shown()).toBe("All");
  expect(document.querySelector('[role="status"]')).toBeNull();
});
