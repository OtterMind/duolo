// The last theme the user chose, kept in localStorage so the next start can paint it before the backend
// answers (`loadAppearance` is async). Only a convenience: when storage is missing, blocked or holds junk,
// the app starts with the defaults from styles.css and the real theme follows a moment later.

import type { Appearance } from "./api";
import { pickTheme } from "./themeChoice";

const KEY = "duolo.theme";

/** CSS variables (without `--`) and the color scheme of one theme. */
export interface CachedTheme {
  vars: Record<string, string>;
  base: "light" | "dark";
  /** The Interface sliders, so the first paint matches the saved ones. Older caches have neither. */
  contrast?: number;
  glass?: number;
}

interface Cache {
  light?: CachedTheme;
  dark?: CachedTheme;
}

type Store = Pick<Storage, "getItem" | "setItem">;

function storage(): Store | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

function valid(entry: unknown): entry is CachedTheme {
  if (!entry || typeof entry !== "object") return false;
  const { vars, base, contrast, glass } = entry as Partial<CachedTheme>;
  return (base === "light" || base === "dark")
    && !!vars && typeof vars === "object" && !Array.isArray(vars)
    && Object.values(vars).every((v) => typeof v === "string")
    && (contrast === undefined || typeof contrast === "number")
    && (glass === undefined || typeof glass === "number");
}

/** Remembers the themes `appearance` shows in light and in dark mode. */
export function writeThemeCache(appearance: Appearance, store: Store | null = storage()) {
  const entry = (dark: boolean): CachedTheme | undefined => {
    const theme = pickTheme(appearance, dark);
    return theme
      ? { vars: theme.vars, base: theme.base, contrast: appearance.appearanceContrast, glass: appearance.glassOpacity }
      : undefined;
  };
  try {
    store?.setItem(KEY, JSON.stringify({ light: entry(false), dark: entry(true) } satisfies Cache));
  } catch {
    // Full or blocked storage: the next start just shows the defaults first.
  }
}

/** The remembered theme for the system's mode, if any. */
export function readThemeCache(dark: boolean, store: Store | null = storage()): CachedTheme | null {
  try {
    const raw = store?.getItem(KEY);
    if (!raw) return null;
    const cache = JSON.parse(raw) as Cache | null;
    const entry = cache && typeof cache === "object" ? (dark ? cache.dark : cache.light) : undefined;
    return valid(entry) ? entry : null;
  } catch {
    return null;
  }
}
