// The theme: CSS variables from a theme plugin, set on top of the defaults in styles.css (see
// docs/plugin-p0.md, "Appearance"). The backend resolves every color; this file picks the theme for the
// system's light or dark mode, applies it together with the two Interface sliders, and remembers all of it
// so the next start paints the same thing before the backend answers.

import { api, type Appearance, type ThemeView } from "./api";
import { applyVisuals } from "./visuals";
import { refreshTerminalColors } from "./terminals";

import { AUTO, pickTheme } from "./themeChoice";
import { readThemeCache, writeThemeCache } from "./themeCache";
import { CONTRAST_TOKENS, DEFAULT_CONTRAST, DEFAULT_GLASS, withContrast } from "./interface";

export { AUTO, DEFAULT_DARK, DEFAULT_LIGHT, pickTheme } from "./themeChoice";

let appearance: Appearance | null = null;
let appliedVars: Record<string, string> = {};
let appearanceRequest = 0;
let savedSettingsVersion = 0;
/** The Interface sliders while they are being dragged, before they are saved. */
let interfacePreview: { contrast: number; glass: number } | null = null;
const listeners = new Set<() => void>();
const media = window.matchMedia("(prefers-color-scheme: dark)");

/** The theme on screen: the user's choice for the system's mode. */
export function shownTheme(): ThemeView | undefined {
  return appearance ? pickTheme(appearance, media.matches) : undefined;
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

/** The Interface sliders as they are on screen: the ones being dragged, else the saved ones. */
function interfaceValues() {
  return interfacePreview ?? {
    contrast: appearance?.appearanceContrast ?? DEFAULT_CONTRAST,
    glass: appearance?.glassOpacity ?? DEFAULT_GLASS,
  };
}

function paint(vars: Record<string, string>, base: string, contrast: number, glass: number) {
  setVars(withContrast(vars, base === "light" ? "light" : "dark", contrast), base);
  document.documentElement.style.setProperty("--glass-opacity", `${glass}%`);
}

/** Paints the theme remembered from the last run, synchronously, so a light theme doesn't start dark while
 *  `loadAppearance` waits for the backend. */
export function applyCachedTheme() {
  const cached = readThemeCache(media.matches);
  if (cached) paint(cached.vars, cached.base, cached.contrast ?? DEFAULT_CONTRAST, cached.glass ?? DEFAULT_GLASS);
}

function apply() {
  const theme = shownTheme();
  const { contrast, glass } = interfaceValues();
  paint(theme?.vars ?? {}, theme?.base ?? "", contrast, glass);
  // Remember the choice for the next start.
  if (appearance) writeThemeCache(appearance);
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
  apply();
}
media.addEventListener("change", () => appearance?.theme === AUTO && apply());

/** Shows the Interface sliders while they are dragged, until `saveInterface` or `endInterfacePreview`.
 *  Only the variables the sliders write are repainted, so a drag stays cheap. */
export function previewInterface(contrast: number, glass: number) {
  interfacePreview = { contrast, glass };
  const theme = shownTheme();
  const vars = withContrast(theme?.vars ?? {}, theme?.base === "light" ? "light" : "dark", contrast);
  const root = document.documentElement;
  for (const name of CONTRAST_TOKENS) {
    if (vars[name]) root.style.setProperty(`--${name}`, vars[name]);
  }
  root.style.setProperty("--glass-opacity", `${glass}%`);
}

export function endInterfacePreview() {
  if (!interfacePreview) return;
  interfacePreview = null;
  apply();
}

/** Saves the two Interface sliders and shows them. */
export async function saveInterface(contrast: number, glass: number) {
  await api.setInterface(contrast, glass);
  ++savedSettingsVersion;
  interfacePreview = null;
  if (appearance) appearance = { ...appearance, appearanceContrast: contrast, glassOpacity: glass };
  apply();
}

/** Saves a choice and shows it. */
export async function saveAppearance(theme: string, themeLight: string, themeDark: string) {
  await api.setAppearance(theme, themeLight, themeDark);
  ++savedSettingsVersion;
  if (appearance) appearance = { ...appearance, theme, themeLight, themeDark };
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
