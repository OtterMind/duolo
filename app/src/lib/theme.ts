// The theme: CSS variables from a theme plugin, set on top of the defaults in styles.css (see
// docs/plugin-p0.md, "Appearance"). The backend resolves every color; this file picks the theme for the
// system's light or dark mode, applies it, and handles previews from Settings → Appearance.

import { api, type Appearance, type ThemeView } from "./api";
import { applyVisuals } from "./visuals";
import { refreshTerminalColors } from "./terminals";

import { AUTO, pickTheme } from "./themeChoice";
import { readThemeCache, writeThemeCache } from "./themeCache";

export { AUTO, DEFAULT_DARK, DEFAULT_LIGHT, pickTheme } from "./themeChoice";

let appearance: Appearance | null = null;
let preview: ThemeView | null = null;
let appliedVars: Record<string, string> = {};
let appearanceRequest = 0;
let savedSettingsVersion = 0;
const listeners = new Set<() => void>();
const media = window.matchMedia("(prefers-color-scheme: dark)");

/** The theme on screen: the one being previewed, or the user's choice. */
export function shownTheme(): ThemeView | undefined {
  return preview ?? (appearance ? pickTheme(appearance, media.matches) : undefined);
}

export function currentAppearance() {
  return appearance;
}

function setVars(vars: Record<string, string>, base: string) {
  const root = document.documentElement;
  for (const name of Object.keys(appliedVars)) {
    if (!(name in vars)) root.style.removeProperty(`--${name}`);
  }
  for (const [name, value] of Object.entries(vars)) root.style.setProperty(`--${name}`, value);
  appliedVars = vars;
  root.style.colorScheme = base;
}

/** Paints the theme remembered from the last run, synchronously, so a light theme doesn't start dark while
 *  `loadAppearance` waits for the backend. */
export function applyCachedTheme() {
  const cached = readThemeCache(media.matches);
  if (cached) setVars(cached.vars, cached.base);
}

function apply() {
  const theme = shownTheme();
  setVars(theme?.vars ?? {}, theme?.base ?? "");
  // Remember the choice, not a preview, for the next start.
  if (appearance && !preview) writeThemeCache(appearance);
  applyVisuals(appearance?.visuals ?? [], theme?.plugin);
  refreshTerminalColors();
  listeners.forEach((listener) => listener());
}

/** Loads the themes and applies the chosen one. Call before the first render so the app doesn't flash. */
export async function loadAppearance(): Promise<void> {
  const request = ++appearanceRequest;
  const version = savedSettingsVersion;
  const next = await api.appearance();
  if (request !== appearanceRequest) return;
  // A plugin change can overlap a settings write. Read both together after the write.
  if (version !== savedSettingsVersion) return loadAppearance();
  appearance = next;
  if (preview) preview = next.themes.find((t) => t.id === preview?.id) ?? null;
  apply();
}
media.addEventListener("change", () => appearance?.theme === AUTO && apply());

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
  ++savedSettingsVersion;
  if (appearance) appearance = { ...appearance, theme, themeLight, themeDark };
  preview = null;
  apply();
}

/** Saves the volume (0–100) and mute switch of plugin sounds. */
export async function saveSound(volume: number, muted: boolean) {
  await api.setSound(volume, muted);
  ++savedSettingsVersion;
  if (appearance) appearance = { ...appearance, soundVolume: volume, soundMuted: muted };
}

/** Called whenever the shown theme or the choice changes. */
export function onAppearanceChange(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}
