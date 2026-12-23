// Which theme to show: pure, so it can be unit-tested without a browser (lib/theme.ts applies it).

import type { Appearance } from "./api";

/** What settings store to follow the system. */
export const AUTO = "auto";
/** The built-in themes, used when the chosen one is gone (same as duolo_plugin_host::themes). */
export const DEFAULT_DARK = "duolo.theme-dark/dark";
export const DEFAULT_LIGHT = "duolo.theme-light/light";

/** The built-in theme a gone choice falls back to: the mode its id names (`…/light` or `…/dark`). */
function builtInFor(id: string): string {
  return id.endsWith("/light") ? DEFAULT_LIGHT : DEFAULT_DARK;
}

/** The theme to show for a choice and the system's mode; a missing one falls back to the built-in. */
export function pickTheme(a: Pick<Appearance, "themes" | "theme" | "themeLight" | "themeDark">, systemDark: boolean) {
  const [wanted, fallback] =
    a.theme === AUTO ? (systemDark ? [a.themeDark, DEFAULT_DARK] : [a.themeLight, DEFAULT_LIGHT]) : [a.theme, builtInFor(a.theme)];
  const base = fallback === DEFAULT_LIGHT ? "light" : "dark";
  return a.themes.find((t) => t.id === wanted) ?? a.themes.find((t) => t.id === fallback)
    ?? a.themes.find((t) => t.base === base) ?? a.themes[0];
}
