// The circles on a theme card: one for the light variant, one for the dark one, each painted with that
// variant's own colors (its canvas, its accent and its second accent) instead of a screenshot of the app.

import type { CSSProperties } from "react";

import type { ThemeView } from "../lib/api";

/** What a preview is painted with, read from one theme variant's variables. */
export interface PreviewColors {
  canvas: string;
  side: string;
  surface: string;
  accent: string;
  action: string;
}

export function previewColorsOf(theme: ThemeView): PreviewColors {
  const vars = theme.vars;
  return { canvas: vars.bg, side: vars.side, surface: vars.raised, accent: vars.focus, action: vars.review };
}

/** The circle's fill: the canvas, a soft bloom of the accent in one corner and of the second accent in the
 *  other, on a clean end of the variant's own mode (see .theme-circle in styles.css). */
function fill(colors: PreviewColors, mode: "light" | "dark"): CSSProperties {
  const end = mode === "light" ? "var(--preview-light)" : "var(--preview-dark)";
  return {
    backgroundColor: `color-mix(in oklab, ${colors.canvas} 80%, ${end})`,
    backgroundImage: [
      `radial-gradient(circle at 72% 22% in oklab, ${colors.accent} 0%, color-mix(in oklab, ${colors.accent} 70%, transparent) 28%, transparent 58%)`,
      `radial-gradient(circle at 18% 82% in oklab, color-mix(in oklab, ${colors.action} 45%, transparent) 0%, transparent 55%)`,
    ].join(", "),
  };
}

export function ThemePreviewCircle({ colors, mode }: { colors: PreviewColors; mode: "light" | "dark" }) {
  return (
    <span aria-hidden className={mode === "light" ? "theme-circle is-light" : "theme-circle is-dark"}>
      <span className="theme-circle-fill" style={fill(colors, mode)} />
    </span>
  );
}
