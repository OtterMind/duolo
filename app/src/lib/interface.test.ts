import { describe, expect, it } from "vitest";

import { DEFAULT_CONTRAST, withContrast } from "./interface";

// A theme as a plugin sends it. The colors are the point of these tests, so they are written out here
// instead of read from a variable; every one carries the note check-colors.mjs asks for.
const vars = {
  bg: "#0a0a0c", // fixed: a test theme's own color
  text: "#e9eaee", // fixed: a test theme's own color
  muted: "#9a9ba3", // fixed: a test theme's own color
  line: "#1c1c21", // fixed: a test theme's own color
  focus: "#6e9bf5", // fixed: a test theme's own color
  "need-rgb": "210, 153, 34",
};
const luminance = (color: string) => {
  const value = Number.parseInt(color.slice(1), 16);
  const channel = (c: number) => {
    const n = c / 255;
    return n <= 0.03928 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel((value >> 16) & 255) + 0.7152 * channel((value >> 8) & 255) + 0.0722 * channel(value & 255);
};

describe("withContrast", () => {
  it("leaves the theme as it is at 100%", () => {
    expect(withContrast(vars, "dark", DEFAULT_CONTRAST)).toBe(vars);
  });

  it("fades borders and secondary text toward the background, and keeps the main text", () => {
    const low = withContrast(vars, "dark", 50);
    expect(luminance(low.muted)).toBeLessThan(luminance(vars.muted));
    expect(luminance(low.line)).toBeLessThan(luminance(vars.line));
    expect(low.text).toBe(vars.text);
    expect(low.bg).toBe(vars.bg);
  });

  it("pulls borders toward the text and text toward the far end", () => {
    const high = withContrast(vars, "dark", 200);
    expect(luminance(high.line)).toBeGreaterThan(luminance(vars.line));
    expect(luminance(high.muted)).toBeGreaterThan(luminance(vars.muted));
    expect(luminance(high.text)).toBeGreaterThan(luminance(vars.text));
    // A hairline moves a quarter as far as text does, so it stays a hairline.
    expect(luminance(high.line)).toBeLessThan(luminance(high.muted));
  });

  it("toward black on a light theme", () => {
    const light = { ...vars, bg: "#ffffff", text: "#1f2328", muted: "#59636e", line: "#e7eaee" }; // fixed: a light test theme's own colors
    const high = withContrast(light, "light", 200);
    expect(luminance(high.muted)).toBeLessThan(luminance(light.muted));
    expect(luminance(high.line)).toBeLessThan(luminance(light.line));
  });

  it("leaves alone what it cannot read", () => {
    expect(withContrast({ bg: "red", text: "blue", muted: "#9a9ba3" }, "dark", 150)).toEqual({ // fixed: what it cannot read
      bg: "red",
      text: "blue",
      muted: "#9a9ba3", // fixed: the one color it can read, unchanged
    });
    expect(withContrast(vars, "dark", 150)["need-rgb"]).toBe(vars["need-rgb"]);
    expect(withContrast(vars, "dark", 150).focus).toBe(vars.focus);
  });
});
