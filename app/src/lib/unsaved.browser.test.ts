import { beforeEach, expect, it, vi } from "vitest";

import { openedFiles, placeOf, saveOpenedFiles } from "./notes";

import { dropAllUnsaved, dropUnsaved, isKept, moveUnsaved, resetUnsaved, setUnsaved, unsavedIn, unsavedOf, watchUnsaved } from "./unsaved";

const task = { worktree: "/work/a" };
const other = { worktree: "/work/a", host: "wsl:Ubuntu" };

beforeEach(() => resetUnsaved());

it("keeps what isn't saved across a restart, apart for each folder and host", () => {
  setUnsaved(task, "src/a.ts", { content: "one", version: "v1" });
  setUnsaved(task, "src/a.ts", { content: "two", version: "v1" });
  setUnsaved(other, "src/a.ts", { content: "theirs", version: null });
  resetUnsaved({ reload: true });
  expect(unsavedOf(task, "src/a.ts")).toEqual({ content: "two", version: "v1" });
  expect(unsavedOf(other, "src/a.ts")).toEqual({ content: "theirs", version: null });
  dropUnsaved(task, "src/a.ts");
  resetUnsaved({ reload: true });
  expect(unsavedIn(task)).toEqual([]);
  expect(unsavedIn(other)).toEqual(["src/a.ts"]);
});

it("follows a renamed folder and forgets a removed one", () => {
  for (const path of ["src/a.ts", "src/deep/b.ts", "src2/c.ts"]) setUnsaved(task, path, { content: path, version: "v" });
  moveUnsaved(task, "src", "lib");
  expect(unsavedIn(task).sort()).toEqual(["lib/a.ts", "lib/deep/b.ts", "src2/c.ts"]);
  expect(unsavedOf(task, "lib/deep/b.ts")?.content).toBe("src/deep/b.ts");
  dropAllUnsaved(task, "lib");
  expect(unsavedIn(task)).toEqual(["src2/c.ts"]);
  dropAllUnsaved(task);
  expect(unsavedIn(task)).toEqual([]);
});

it("says when changes are too large to keep, and never brings back older ones", () => {
  setUnsaved(task, "small.txt", { content: "small", version: "v" });
  setUnsaved(task, "big.json", { content: "old", version: "v" });
  setUnsaved(task, "big.json", { content: "x".repeat(4_000_000), version: "v" });
  resetUnsaved({ reload: true });
  expect(unsavedIn(task)).toEqual(["small.txt"]);
  setUnsaved(task, "big.json", { content: "x".repeat(4_000_000), version: "v" });
  expect(isKept(task, "big.json")).toBe(false);
  expect(isKept(task, "small.txt")).toBe(true);
  dropUnsaved(task, "big.json");
  expect(isKept(task, "big.json")).toBe(true);
});

it("tells the other panes showing a file of each change, not the one that made it", () => {
  const one = vi.fn();
  const two = vi.fn();
  watchUnsaved(task, "a.ts", one);
  const stop = watchUnsaved(task, "a.ts", two);
  setUnsaved(task, "a.ts", { content: "1", version: "v" }, one);
  one.mockClear();
  two.mockClear();
  setUnsaved(task, "a.ts", { content: "12", version: "v" }, one);
  setUnsaved(task, "b.ts", { content: "12", version: "v" }, one);
  expect([one.mock.calls.length, two.mock.calls.length]).toEqual([0, 1]);
  stop();
  setUnsaved(task, "a.ts", { content: "123", version: "v" }, one);
  expect(two).toHaveBeenCalledTimes(1);
});

it("keeps an opened file with unsaved changes in the list, however old", () => {
  const paths = Array.from({ length: 30 }, (_, i) => `/etc/${i}.conf`);
  setUnsaved(placeOf("/etc/25.conf"), "/etc/25.conf", { content: "x", version: "v" });
  saveOpenedFiles(paths);
  expect(openedFiles()).toEqual([...paths.slice(0, 20), "/etc/25.conf"]);
});
