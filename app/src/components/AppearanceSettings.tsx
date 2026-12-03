// Settings → Appearance: pick a theme, or follow the system with one theme for light and one for dark mode.
// Clicking a theme previews it for PREVIEW_SECONDS; "Keep" saves it, otherwise it switches back.

import { useEffect, useState } from "react";
import { Check } from "lucide-react";

import { useI18n } from "../i18n";
import type { Appearance, ThemeView } from "../lib/api";
import {
  AUTO,
  DEFAULT_DARK,
  DEFAULT_LIGHT,
  endPreview,
  onAppearanceChange,
  previewTheme,
  reloadAppearance,
  saveAppearance,
  shownTheme,
} from "../lib/theme";

const PREVIEW_SECONDS = 30;

export function AppearanceSettings({ onError }: { onError(err: unknown): void }) {
  const { t } = useI18n();
  const [appearance, setAppearance] = useState<Appearance | null>(null);
  const [shown, setShown] = useState(shownTheme()?.id);
  const [preview, setPreview] = useState<{ theme: ThemeView; left: number } | null>(null);

  useEffect(() => {
    reloadAppearance().then(setAppearance, onError);
    const off = onAppearanceChange(() => setShown(shownTheme()?.id));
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
      <div className="settings-card">
        <label className="settings-row">
          <span className="grow">{t("appearance.theme")}</span>
          <select value={theme} onChange={(e) => save({ theme: e.target.value })}>
            <option value={AUTO}>{t("appearance.matchSystem")}</option>
            {options(themes)}
          </select>
        </label>
        {theme === AUTO && (
          <>
            <label className="settings-row">
              <span className="grow">{t("appearance.lightMode")}</span>
              <select value={themeLight} onChange={(e) => save({ themeLight: e.target.value })}>
                {options(themes)}
              </select>
            </label>
            <label className="settings-row">
              <span className="grow">{t("appearance.darkMode")}</span>
              <select value={themeDark} onChange={(e) => save({ themeDark: e.target.value })}>
                {options(themes)}
              </select>
            </label>
          </>
        )}
      </div>

      <div className="settings-group-title">{t("appearance.themes")}</div>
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
