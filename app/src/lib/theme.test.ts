import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { api, type Appearance } from "./api";
import { DEFAULT_DARK, DEFAULT_LIGHT } from "./themeChoice";

vi.mock("./api", () => ({ api: { appearance: vi.fn(), setAppearance: vi.fn(), setSound: vi.fn() } }));
vi.mock("./visuals", () => ({ applyVisuals: vi.fn() }));
vi.mock("./terminals", () => ({ refreshTerminalColors: vi.fn() }));

const dark = { id: DEFAULT_DARK, label: "Night", plugin: "duolo.dark", base: "dark" as const, vars: {}, wallpaper: null };
const initial: Appearance = {
  themes: [dark], theme: DEFAULT_DARK, themeDark: DEFAULT_DARK, themeLight: DEFAULT_LIGHT,
  problems: [], pluginsDir: "", sounds: [], soundVolume: 100, soundMuted: false,
};

let theme: typeof import("./theme");
beforeEach(async () => {
  vi.resetModules();
  vi.resetAllMocks();
  vi.stubGlobal("window", { matchMedia: () => ({ matches: true, addEventListener() {} }) });
  vi.stubGlobal("document", { documentElement: { style: { setProperty() {}, removeProperty() {} } } });
  theme = await import("./theme");
  vi.mocked(api.appearance).mockResolvedValueOnce(initial);
  await theme.loadAppearance();
});
afterEach(() => vi.unstubAllGlobals());

function delayedSnapshot() {
  let resolve!: (a: Appearance) => void;
  vi.mocked(api.appearance).mockImplementationOnce(() => new Promise(done => { resolve = done; }));
  const loaded = theme.loadAppearance();
  return { resolve, loaded };
}

it("preserves saved theme and volume when a previous registry read finishes late", async () => {
  const stale = delayedSnapshot();
  await theme.saveAppearance("auto", DEFAULT_LIGHT, DEFAULT_DARK);
  await theme.saveSound(20, true);
  const latest = { ...initial, theme: "auto", soundVolume: 20, soundMuted: true, themes: [] };
  vi.mocked(api.appearance).mockResolvedValueOnce(latest);
  stale.resolve(initial);
  await stale.loaded;
  expect(theme.currentAppearance()).toEqual(latest);
});

it("keeps the latest registry snapshot when two reloads finish out of order", async () => {
  const older = delayedSnapshot();
  const newer = delayedSnapshot();
  newer.resolve({ ...initial, themes: [] });
  await newer.loaded;
  older.resolve(initial);
  await older.loaded;
  expect(theme.shownTheme()).toBeUndefined();
});
