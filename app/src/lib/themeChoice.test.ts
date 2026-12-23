import { describe, expect, it } from "vitest";

import type { ThemeView } from "./api";
import { AUTO, DEFAULT_DARK, DEFAULT_LIGHT, pickTheme } from "./themeChoice";

const theme = (id: string, base: "light" | "dark"): ThemeView => ({ id, label: id, plugin: id.split("/")[0], base, vars: {}, wallpaper: null });
const themes = [theme(DEFAULT_DARK, "dark"), theme(DEFAULT_LIGHT, "light"), theme("acme.sakura/sakura", "light")];
const choice = (theme: string, themeLight = DEFAULT_LIGHT, themeDark = DEFAULT_DARK) => ({ themes, theme, themeLight, themeDark });

// The same cases as `picks_by_choice_and_system_mode` in duolo-plugin-host/src/themes.rs.
describe("pickTheme", () => {
  it("shows a fixed theme whatever the system does", () => {
    expect(pickTheme(choice("acme.sakura/sakura"), true)?.id).toBe("acme.sakura/sakura");
    expect(pickTheme(choice("acme.sakura/sakura"), false)?.id).toBe("acme.sakura/sakura");
  });

  it("follows the system with one theme per mode", () => {
    const auto = choice(AUTO, "acme.sakura/sakura");
    expect(pickTheme(auto, false)?.id).toBe("acme.sakura/sakura");
    expect(pickTheme(auto, true)?.id).toBe(DEFAULT_DARK);
  });

  it("falls back to the built-in theme of the same mode when the chosen one is gone", () => {
    expect(pickTheme(choice(AUTO, "removed/x"), false)?.id).toBe(DEFAULT_LIGHT);
    expect(pickTheme(choice(AUTO, DEFAULT_LIGHT, "removed/x"), true)?.id).toBe(DEFAULT_DARK);
    expect(pickTheme(choice("removed/x"), false)?.id).toBe(DEFAULT_DARK);
    expect(pickTheme(choice("removed/light"), false)?.id).toBe(DEFAULT_LIGHT);
  });

  it("uses an enabled theme when the built-in fallback is off", () => {
    const enabled = [themes[2]];
    expect(pickTheme({ ...choice(DEFAULT_DARK), themes: enabled }, true)).toBe(enabled[0]);
    expect(pickTheme({ ...choice(AUTO), themes: enabled }, false)).toBe(enabled[0]);
  });

  it("returns nothing when there are no themes at all", () => {
    expect(pickTheme({ ...choice(AUTO), themes: [] }, true)).toBeUndefined();
  });
});
