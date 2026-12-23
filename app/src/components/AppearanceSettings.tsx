// Settings → Appearance: the color scheme (system, light or dark), one card per theme with its light and dark
// variants, the two Interface sliders, and the plugin sounds. A choice applies right away.

import { useEffect, useState } from "react";
import { Moon, Play, RotateCcw, Sun } from "lucide-react";

import { useI18n } from "../i18n";
import type { Appearance, ThemeView } from "../lib/api";
import { pickSound, playSound } from "../lib/sounds";
import {
  AUTO,
  DEFAULT_DARK,
  DEFAULT_LIGHT,
  currentAppearance,
  endInterfacePreview,
  loadAppearance,
  onAppearanceChange,
  pickTheme,
  previewInterface,
  saveAppearance,
  saveInterface,
  saveSound,
  shownTheme,
} from "../lib/theme";
import {
  DEFAULT_CONTRAST,
  DEFAULT_GLASS,
  MAX_CONTRAST,
  MAX_GLASS,
  MIN_CONTRAST,
  MIN_GLASS,
} from "../lib/interface";
import { ThemePreviewCircle, previewColorsOf } from "./ThemePreviewCircles";
import { ThemeWireframe } from "./ThemeWireframe";

type Mode = "light" | "dark";

/** One card: the variants of one look. A theme names its family; without one, its plugin groups them. */
interface Family {
  key: string;
  label: string;
  plugin: string;
  light?: ThemeView;
  dark?: ThemeView;
}

function familiesOf(themes: ThemeView[]): Family[] {
  const byKey = new Map<string, Family>();
  for (const theme of themes) {
    const key = theme.family || theme.plugin;
    let family = byKey.get(key);
    if (!family) {
      family = { key, label: theme.label, plugin: theme.plugin };
      byKey.set(key, family);
    }
    if (theme.base === "light") family.light = theme;
    else family.dark = theme;
  }
  return [...byKey.values()];
}

export function AppearanceSettings({ onError }: { onError(err: unknown): void }) {
  const { t } = useI18n();
  const [appearance, setAppearance] = useState<Appearance | null>(currentAppearance);
  const [contrast, setContrast] = useState(appearance?.appearanceContrast ?? DEFAULT_CONTRAST);
  const [glass, setGlass] = useState(appearance?.glassOpacity ?? DEFAULT_GLASS);

  useEffect(() => {
    void loadAppearance().catch(onError);
    const off = onAppearanceChange(() => setAppearance(currentAppearance()));
    // Closing settings while a slider is being dragged puts the saved values back.
    return () => {
      off();
      endInterfacePreview();
    };
  }, [onError]);

  // The sliders follow what was saved, also when a plugin reload or another window changed it.
  const savedContrast = appearance?.appearanceContrast ?? DEFAULT_CONTRAST;
  const savedGlass = appearance?.glassOpacity ?? DEFAULT_GLASS;
  useEffect(() => {
    setContrast(savedContrast);
    setGlass(savedGlass);
  }, [savedContrast, savedGlass]);

  if (!appearance) return null;
  const { themes, theme, themeLight, themeDark } = appearance;
  const saveVolume = (soundVolume: number, soundMuted: boolean) => {
    setAppearance({ ...appearance, soundVolume, soundMuted });
    saveSound(soundVolume, soundMuted).catch(onError);
  };
  // A sample to hear the volume with: the "done" sound, or whatever there is.
  const sample =
    pickSound(appearance.sounds, "done", shownTheme()?.plugin) ?? pickSound(appearance.sounds, "needs_you", shownTheme()?.plugin);

  const save = (next: { theme?: string; themeLight?: string; themeDark?: string }) => {
    const choice = { theme, themeLight, themeDark, ...next };
    setAppearance({ ...appearance, ...choice });
    saveAppearance(choice.theme, choice.themeLight, choice.themeDark).catch(onError);
  };
  // A fixed theme is one the app shows whatever the system does; `auto` follows it with one theme per mode.
  const fixed = theme === AUTO ? undefined : themes.find((x) => x.id === theme);
  const scheme: "system" | Mode = fixed ? fixed.base : "system";
  const auto = { ...appearance, theme: AUTO };
  const lightPick = pickTheme(auto, false);
  const darkPick = pickTheme(auto, true);
  const setScheme = (next: "system" | Mode) => {
    if (next === "system") save({ theme: AUTO });
    else save({ theme: (next === "light" ? lightPick : darkPick)?.id ?? theme });
  };
  const useBoth = (family: Family) => {
    if (family.light && family.dark) save({ theme: AUTO, themeLight: family.light.id, themeDark: family.dark.id });
    else save({ theme: (family.light ?? family.dark)?.id ?? theme });
  };
  const useMode = (variant: ThemeView) => {
    if (scheme === "system") save(variant.base === "light" ? { themeLight: variant.id } : { themeDark: variant.id });
    else save({ theme: variant.id });
  };
  const isPicked = (variant: ThemeView) => {
    const shown = fixed ?? (variant.base === "light" ? lightPick : darkPick);
    return shown?.id === variant.id;
  };
  const drag = (nextContrast: number, nextGlass: number) => {
    setContrast(nextContrast);
    setGlass(nextGlass);
    previewInterface(nextContrast, nextGlass);
  };
  const commit = (nextContrast: number, nextGlass: number) => {
    setContrast(nextContrast);
    setGlass(nextGlass);
    saveInterface(nextContrast, nextGlass).catch(onError);
  };
  const families = familiesOf(themes);
  const shownId = shownTheme()?.id;

  return (
    <>
      {themes.length === 0 ? (
        <p className="settings-hint">{t("appearance.noThemes")}</p>
      ) : (
        <>
          <div className="settings-group-title">{t("appearance.colorScheme")}</div>
          <div className="scheme-grid" role="group" aria-label={t("appearance.colorScheme")}>
            {(["system", "light", "dark"] as const).map((mode) => (
              <button
                key={mode}
                className={scheme === mode ? "scheme-card is-on" : "scheme-card"}
                aria-pressed={scheme === mode}
                onClick={() => setScheme(mode)}
              >
                <ThemeWireframe
                  panes={
                    mode === "system"
                      ? [
                          { colors: previewColorsOf(lightPick!), clip: "left" },
                          { colors: previewColorsOf(darkPick!), clip: "right" },
                        ]
                      : [{ colors: previewColorsOf((mode === "light" ? lightPick : darkPick)!) }]
                  }
                />
                <span className="scheme-name">
                  {mode === "system"
                    ? t("appearance.schemeSystem")
                    : mode === "light"
                      ? t("appearance.schemeLight")
                      : t("appearance.schemeDark")}
                </span>
              </button>
            ))}
          </div>

          <div className="settings-group-title">{t("appearance.themes")}</div>
          <div className="theme-grid">
            {families.map((family) => {
              const variants = [family.light, family.dark].filter((x): x is ThemeView => !!x);
              const isOn = variants.some((x) => x.id === shownId);
              return (
                <div key={family.key} className={isOn ? "theme-card is-on" : "theme-card"}>
                  <div className="theme-circles">
                    {variants.map((variant) => (
                      <button
                        key={variant.id}
                        className="theme-circle-btn"
                        aria-pressed={isPicked(variant)}
                        title={t(variant.base === "light" ? "appearance.useLight" : "appearance.useDark", {
                          name: family.label,
                        })}
                        onClick={() => useMode(variant)}
                      >
                        <ThemePreviewCircle colors={previewColorsOf(variant)} mode={variant.base} />
                        {isPicked(variant) && (
                          <span className="theme-circle-badge" aria-hidden>
                            {variant.base === "light" ? <Sun size={10} strokeWidth={2} /> : <Moon size={10} strokeWidth={2} />}
                          </span>
                        )}
                      </button>
                    ))}
                  </div>
                  <button
                    className="theme-card-name"
                    title={
                      family.plugin.startsWith("duolo.")
                        ? t("appearance.useBoth", { name: family.label })
                        : t("appearance.byPlugin", { plugin: family.plugin })
                    }
                    onClick={() => useBoth(family)}
                  >
                    <span className="ellipsis">{family.label}</span>
                  </button>
                </div>
              );
            })}
          </div>
          <p className="settings-hint">{t("appearance.more", { dir: appearance.pluginsDir })}</p>
        </>
      )}

      <div className="settings-group-title">{t("appearance.interface")}</div>
      <div className="settings-card">
        <div className="settings-row iface-row">
          <div className="grow">
            <div className="iface-title">{t("appearance.contrast")}</div>
            <div className="settings-hint">{t("appearance.contrastHint")}</div>
          </div>
          <button
            className="icon-btn iface-reset"
            title={t("appearance.resetSlider")}
            aria-label={t("appearance.resetSlider")}
            disabled={contrast === DEFAULT_CONTRAST}
            onClick={() => commit(DEFAULT_CONTRAST, glass)}
          >
            <RotateCcw size={13} strokeWidth={1.75} />
          </button>
          <span className="iface-value">{contrast}%</span>
          <input
            type="range"
            className="iface-slider"
            min={MIN_CONTRAST}
            max={MAX_CONTRAST}
            step={5}
            value={contrast}
            aria-label={t("appearance.contrast")}
            onChange={(e) => drag(Number(e.target.value), glass)}
            onPointerUp={(e) => commit(Number(e.currentTarget.value), glass)}
            onKeyUp={(e) => commit(Number(e.currentTarget.value), glass)}
          />
        </div>
        <div className="settings-row iface-row">
          <div className="grow">
            <div className="iface-title">{t("appearance.glass")}</div>
            <div className="settings-hint">{t("appearance.glassHint")}</div>
          </div>
          <button
            className="icon-btn iface-reset"
            title={t("appearance.resetSlider")}
            aria-label={t("appearance.resetSlider")}
            disabled={glass === DEFAULT_GLASS}
            onClick={() => commit(contrast, DEFAULT_GLASS)}
          >
            <RotateCcw size={13} strokeWidth={1.75} />
          </button>
          <span className="iface-value">{glass}%</span>
          <input
            type="range"
            className="iface-slider"
            min={MIN_GLASS}
            max={MAX_GLASS}
            step={5}
            value={glass}
            aria-label={t("appearance.glass")}
            onChange={(e) => drag(contrast, Number(e.target.value))}
            onPointerUp={(e) => commit(contrast, Number(e.currentTarget.value))}
            onKeyUp={(e) => commit(contrast, Number(e.currentTarget.value))}
          />
        </div>
      </div>

      <div className="settings-group-title">{t("appearance.sounds")}</div>
      <div className="settings-card">
        {appearance.sounds.length === 0 && (
          <div className="settings-row">
            <span className="grow settings-hint">{t("appearance.noSounds")}</span>
          </div>
        )}
        <label className="settings-row">
          <span className="grow">{t("appearance.volume")}</span>
          <input
            type="range"
            className="sound-volume"
            min={0}
            max={100}
            step={5}
            value={appearance.soundVolume}
            disabled={appearance.soundMuted}
            onChange={(e) => setAppearance({ ...appearance, soundVolume: Number(e.target.value) })}
            onPointerUp={(e) => saveVolume(Number(e.currentTarget.value), appearance.soundMuted)}
            onKeyUp={(e) => saveVolume(Number(e.currentTarget.value), appearance.soundMuted)}
          />
          <button
            className="icon-btn"
            title={t("appearance.playSound")}
            aria-label={t("appearance.playSound")}
            disabled={!sample || appearance.soundMuted}
            onClick={() => sample && playSound(sample, appearance.soundVolume)}
          >
            <Play size={14} strokeWidth={1.75} />
          </button>
        </label>
        <label className="settings-row">
          <span className="grow">{t("appearance.mute")}</span>
          <input
            type="checkbox"
            className="switch"
            checked={appearance.soundMuted}
            onChange={(e) => saveVolume(appearance.soundVolume, e.target.checked)}
          />
        </label>
      </div>

      {appearance.problems.length > 0 && (
        <>
          <div className="settings-group-title">{t("appearance.problems")}</div>
          <div className="settings-card theme-problems">
            {appearance.problems.map((p, i) => (
              <div key={i} className={p.error ? "settings-row is-error" : "settings-row is-warning"}>
                <span className="theme-problem-plugin">{p.plugin}</span>
                <span className="grow">{p.message}</span>
              </div>
            ))}
          </div>
        </>
      )}

      <div>
        <button
          className="btn small"
          onClick={() => {
            commit(DEFAULT_CONTRAST, DEFAULT_GLASS);
            save({ theme: DEFAULT_DARK, themeLight: DEFAULT_LIGHT, themeDark: DEFAULT_DARK });
          }}
        >
          {t("appearance.reset")}
        </button>
      </div>
    </>
  );
}
