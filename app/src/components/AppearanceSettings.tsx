// Settings → Appearance: pick a theme, or follow the system with one theme for light and one for dark mode.
// Clicking a theme previews it for PREVIEW_SECONDS; "Keep" saves it, otherwise it switches back.

import { useEffect, useState } from "react";
import { Check, Play } from "lucide-react";

import { useI18n } from "../i18n";
import type { Appearance, ThemeView } from "../lib/api";
import { pickSound, playSound } from "../lib/sounds";
import {
  AUTO,
  DEFAULT_DARK,
  DEFAULT_LIGHT,
  endPreview,
  currentAppearance,
  onAppearanceChange,
  pickTheme,
  previewTheme,
  loadAppearance,
  saveAppearance,
  saveSound,
  shownTheme,
} from "../lib/theme";

const PREVIEW_SECONDS = 30;

export function AppearanceSettings({ onError }: { onError(err: unknown): void }) {
  const { t } = useI18n();
  const [appearance, setAppearance] = useState<Appearance | null>(currentAppearance);
  const [shown, setShown] = useState(shownTheme()?.id);
  const [preview, setPreview] = useState<{ theme: ThemeView; left: number } | null>(null);

  useEffect(() => {
    void loadAppearance().catch(onError);
    const off = onAppearanceChange(() => {
      setShown(shownTheme()?.id);
      const next = currentAppearance();
      setAppearance(next);
      setPreview((p) => p && next?.themes.some((x) => x.id === p.theme.id) ? p : null);
    });
    // Closing settings during a preview switches back.
    return () => {
      off();
      endPreview();
    };
  }, [onError]);

  useEffect(() => {
    if (!preview) return;
    if (preview.left <= 0) {
      endPreview();
      setPreview(null);
      return;
    }
    const timer = window.setTimeout(() => setPreview((p) => p && { ...p, left: p.left - 1 }), 1000);
    return () => window.clearTimeout(timer);
  }, [preview]);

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
    setPreview(null);
    saveAppearance(choice.theme, choice.themeLight, choice.themeDark).catch(onError);
  };
  // Keeping a previewed theme: when following the system, it becomes the theme for its own mode.
  const keep = (picked: ThemeView) =>
    save(theme === AUTO ? (picked.base === "light" ? { themeLight: picked.id } : { themeDark: picked.id }) : { theme: picked.id });
  const options = (list: ThemeView[]) =>
    list.map((x) => (
      <option key={x.id} value={x.id}>
        {x.label}
      </option>
    ));

  return (
    <>
      {preview && (
        <div className="theme-preview-bar" role="status">
          <span className="grow">{t("appearance.previewing", { name: preview.theme.label, seconds: preview.left })}</span>
          <button className="btn small primary" onClick={() => keep(preview.theme)}>
            {t("appearance.keep")}
          </button>
          <button
            className="btn small"
            onClick={() => {
              endPreview();
              setPreview(null);
            }}
          >
            {t("appearance.goBack")}
          </button>
        </div>
      )}
      {themes.length === 0 ? <p className="settings-hint">{t("appearance.noThemes")}</p> : (
        <div className="settings-card">
          <label className="settings-row">
            <span className="grow">{t("appearance.theme")}</span>
            <select value={theme === AUTO ? AUTO : pickTheme(appearance, false)?.id} onChange={(e) => save({ theme: e.target.value })}>
              <option value={AUTO}>{t("appearance.matchSystem")}</option>
              {options(themes)}
            </select>
          </label>
          {theme === AUTO && (
            <>
              <label className="settings-row">
                <span className="grow">{t("appearance.lightMode")}</span>
                <select value={pickTheme(appearance, false)?.id} onChange={(e) => save({ themeLight: e.target.value })}>
                  {options(themes)}
                </select>
              </label>
              <label className="settings-row">
                <span className="grow">{t("appearance.darkMode")}</span>
                <select value={pickTheme(appearance, true)?.id} onChange={(e) => save({ themeDark: e.target.value })}>
                  {options(themes)}
                </select>
              </label>
            </>
          )}
        </div>
      )}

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

      {themes.length > 0 && <div className="settings-group-title">{t("appearance.themes")}</div>}
      <div className="theme-grid">
        {themes.map((x) => (
          <button
            key={x.id}
            className={x.id === shown ? "theme-card is-on" : "theme-card"}
            title={x.plugin.startsWith("duolo.") ? x.label : t("appearance.byPlugin", { plugin: x.plugin })}
            onClick={() => {
              previewTheme(x);
              setPreview({ theme: x, left: PREVIEW_SECONDS });
            }}
          >
            <ThemeThumb theme={x} />
            <span className="theme-card-name">
              {x.id === shown && <Check size={12} strokeWidth={2} />}
              <span className="ellipsis">{x.label}</span>
            </span>
          </button>
        ))}
      </div>
      <p className="settings-hint">{t("appearance.more", { dir: appearance.pluginsDir })}</p>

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
        <button className="btn small" onClick={() => save({ theme: DEFAULT_DARK, themeLight: DEFAULT_LIGHT, themeDark: DEFAULT_DARK })}>
          {t("appearance.reset")}
        </button>
      </div>
    </>
  );
}

/** A tiny window drawn in the theme's own colors: sidebar, two lines of text, the accent, "needs you", and the input. */
function ThemeThumb({ theme }: { theme: ThemeView }) {
  const v = theme.vars;
  return (
    <span className="theme-thumb" style={{ background: v.bg, borderColor: v.line }}>
      <span className="theme-thumb-side" style={{ background: v.side, borderColor: v.line }}>
        <i style={{ background: v.focus }} />
        <i style={{ background: v.muted }} />
        <i style={{ background: v.need }} />
      </span>
      <span className="theme-thumb-main">
        <i style={{ background: v.text, width: "70%" }} />
        <i style={{ background: v.muted, width: "45%" }} />
        <i style={{ background: v.ins, width: "30%" }} />
        <span className="theme-thumb-input" style={{ background: v.input, borderColor: v.border }} />
      </span>
    </span>
  );
}
