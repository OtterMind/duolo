import { describe, expect, it } from "vitest";

import { placeMenu } from "./placement";

describe("placeMenu", () => {
  const window = { top: 0, bottom: 800 };

  it("opens upward when the menu fits above", () => {
    expect(placeMenu({ top: 740, bottom: 800 }, window, 300)).toEqual({ up: true, maxHeight: 740 });
  });

  it("opens downward when it doesn't fit above and there is more room below", () => {
    expect(placeMenu({ top: 100, bottom: 160 }, window, 300)).toEqual({ up: false, maxHeight: 640 });
  });

  it("takes the larger side and caps to it when neither fits", () => {
    expect(placeMenu({ top: 180, bottom: 240 }, { top: 0, bottom: 300 }, 400)).toEqual({ up: true, maxHeight: 180 });
  });

  it("never asks for a negative height", () => {
    expect(placeMenu({ top: -20, bottom: 820 }, window, 100).maxHeight).toBe(0);
  });
});
