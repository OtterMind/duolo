import { describe, expect, it } from "vitest";

import type { Appearance, ThemeView } from "./api";
import { readThemeCache, writeThemeCache } from "./themeCache";
import { DEFAULT_DARK, DEFAULT_LIGHT } from "./themeChoice";

function memory() {
  const items = new Map<string, string>();
  return { getItem: (k: string) => items.get(k) ?? null, setItem: (k: string, v: string) => void items.set(k, v), items };
}

const theme = (id: string, base: "light" | "dark", bg: string): ThemeView =>
  ({ id, label: id, plugin: id.split("/")[0], base, vars: { bg }, wallpaper: null });
const appearance: Appearance = {
  themes: [theme(DEFAULT_DARK, "dark", "#161616"), theme(DEFAULT_LIGHT, "light", "#ffffff"), theme("acme.sakura/sakura", "light", "#fff5f7")],
  theme: "auto", themeLight: "acme.sakura/sakura", themeDark: DEFAULT_DARK,
  problems: [], pluginsDir: "", sounds: [], soundVolume: 100, soundMuted: false,
};

describe("theme cache", () => {
  it("remembers the theme for each system mode", () => {
    const store = memory();
    writeThemeCache(appearance, store);
    expect(readThemeCache(false, store)).toEqual({ vars: { bg: "#fff5f7" }, base: "light" });
    expect(readThemeCache(true, store)).toEqual({ vars: { bg: "#161616" }, base: "dark" });
  });

  it("uses one theme for both modes when the user fixed it", () => {
    const store = memory();
    writeThemeCache({ ...appearance, theme: "acme.sakura/sakura" }, store);
    expect(readThemeCache(true, store)?.vars.bg).toBe("#fff5f7");
  });

  it("starts with the defaults when there is nothing usable", () => {
    expect(readThemeCache(true, memory())).toBeNull();
    expect(readThemeCache(true, null)).toBeNull();
    for (const junk of ["{", "null", "3", JSON.stringify({ dark: { vars: { bg: 1 }, base: "dark" } }),
      JSON.stringify({ dark: { vars: {}, base: "sepia" } }), JSON.stringify({ dark: { vars: [], base: "dark" } })]) {
      const store = memory();
      store.setItem("duolo.theme", junk);
      expect(readThemeCache(true, store)).toBeNull();
    }
  });

  it("never throws when storage is blocked", () => {
    const blocked = { getItem: () => { throw new Error("denied"); }, setItem: () => { throw new Error("quota"); } };
    expect(() => writeThemeCache(appearance, blocked)).not.toThrow();
    expect(readThemeCache(true, blocked)).toBeNull();
  });
});
