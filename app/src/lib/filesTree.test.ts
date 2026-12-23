import { describe, expect, it } from "vitest";

import {
  clampTreeWidth,
  DEFAULT_TREE_WIDTH,
  FILES_TREE_WIDTH_KEY,
  loadTreeWidth,
  MAX_TREE_WIDTH,
  MIN_TREE_WIDTH,
  resizeTreeWidth,
  saveTreeWidth,
} from "./filesTree";

describe("filesTree width helpers", () => {
  it("clamps tree width to [MIN_TREE_WIDTH, MAX_TREE_WIDTH] and respects container space", () => {
    expect(clampTreeWidth(100)).toBe(MIN_TREE_WIDTH);
    expect(clampTreeWidth(600)).toBe(MAX_TREE_WIDTH);
    expect(clampTreeWidth(Number.NaN)).toBe(DEFAULT_TREE_WIDTH);

    // Narrow container keeps at least MIN_VIEWER_WIDTH (120px) for the code viewer when possible.
    expect(clampTreeWidth(360, 400)).toBe(280);
    // Very narrow container still respects MIN_TREE_WIDTH floor.
    expect(clampTreeWidth(300, 260)).toBe(MIN_TREE_WIDTH);
  });

  it("resizes in opposite directions for right-docked vs left-docked file trees", () => {
    // Right tree: dragging left (negative deltaX) widens the tree; dragging right shrinks it.
    expect(resizeTreeWidth(220, -40, "right", 640)).toBe(260);
    expect(resizeTreeWidth(220, 40, "right", 640)).toBe(180);

    // Left tree: dragging right (positive deltaX) widens the tree; dragging left shrinks it.
    expect(resizeTreeWidth(220, 40, "left", 640)).toBe(260);
    expect(resizeTreeWidth(220, -40, "left", 640)).toBe(180);
  });

  it("persists and reloads tree width safely", () => {
    const store = new Map<string, string>();
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      value: {
        getItem: (k: string) => store.get(k) ?? null,
        setItem: (k: string, v: string) => store.set(k, v),
      },
    });
    expect(loadTreeWidth()).toBe(DEFAULT_TREE_WIDTH);
    saveTreeWidth(310);
    expect(store.get(FILES_TREE_WIDTH_KEY)).toBe("310");
    expect(loadTreeWidth()).toBe(310);
  });
});
