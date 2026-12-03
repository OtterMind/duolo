// The theme: CSS variables from a theme plugin, set on top of the defaults in styles.css (see
// docs/plugin-p0.md, "Appearance"). The backend resolves every color; this file picks the theme for the
// system's light or dark mode, applies it, and handles previews from Settings → Appearance.

import { api, type Appearance, type ThemeView } from "./api";
import { refreshTerminalColors } from "./terminals";

/** What settings store to follow the system. */
export const AUTO = "auto";
/** The built-in themes, used when the chosen one is gone (same as duolo_plugin_host::themes). */
export const DEFAULT_DARK = "duolo.theme-dark/dark";
export const DEFAULT_LIGHT = "duolo.theme-light/light";

let appearance: Appearance | null = null;
let preview: ThemeView | null = null;
const listeners = new Set<() => void>();
const media = window.matchMedia("(prefers-color-scheme: dark)");

/** The theme to show for a choice and the system's mode; a missing one falls back to the built-in. */
export function pickTheme(a: Pick<Appearance, "themes" | "theme" | "themeLight" | "themeDark">, systemDark: boolean) {
  const [wanted, fallback] =
    a.theme === AUTO ? (systemDark ? [a.themeDark, DEFAULT_DARK] : [a.themeLight, DEFAULT_LIGHT]) : [a.theme, DEFAULT_DARK];
  return a.themes.find((t) => t.id === wanted) ?? a.themes.find((t) => t.id === fallback);
}

/** The theme on screen: the one being previewed, or the user's choice. */
export function shownTheme(): ThemeView | undefined {
  return preview ?? (appearance ? pickTheme(appearance, media.matches) : undefined);
}

export function currentAppearance() {
  return appearance;
}

function apply() {
  const theme = shownTheme();
  if (theme) {
    const root = document.documentElement;
    for (const [name, value] of Object.entries(theme.vars)) root.style.setProperty(`--${name}`, value);
    root.style.colorScheme = theme.base;
    refreshTerminalColors();
  }
  listeners.forEach((listener) => listener());
}

/** Loads the themes and applies the chosen one. Call before the first render so the app doesn't flash. */
export async function loadAppearance() {
  appearance = await api.appearance();
  apply();
}
media.addEventListener("change", () => appearance?.theme === AUTO && apply());

/** Reads the themes again (a plugin may have been added) and applies the choice. */
export async function reloadAppearance() {
  await loadAppearance();
  return appearance!;
}

/** Shows a theme without saving it, until `keepPreview` or `endPreview`. */
export function previewTheme(theme: ThemeView) {
  preview = theme;
  apply();
}

export function endPreview() {
  if (!preview) return;
  preview = null;
  apply();
}

/** Saves a choice and shows it. */
export async function saveAppearance(theme: string, themeLight: string, themeDark: string) {
  await api.setAppearance(theme, themeLight, themeDark);
  if (appearance) appearance = { ...appearance, theme, themeLight, themeDark };
  preview = null;
  apply();
}

/** Saves the volume (0–100) and mute switch of plugin sounds. */
export async function saveSound(volume: number, muted: boolean) {
  await api.setSound(volume, muted);
  if (appearance) appearance = { ...appearance, soundVolume: volume, soundMuted: muted };
}

/** Called whenever the shown theme or the choice changes. */
export function onAppearanceChange(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}
