// The little window on a color-scheme card: a sidebar, a few rows, a message, an input and a floating card,
// drawn in the colors of the theme variant it stands for. The system card shows the light variant on the left
// and the dark one on the right.

import type { CSSProperties } from "react";

import type { PreviewColors } from "./ThemePreviewCircles";

function Pane({ colors, clip }: { colors: PreviewColors; clip?: "left" | "right" }) {
  const style: CSSProperties | undefined = clip
    ? {
        clipPath:
          clip === "left"
            ? "polygon(0 0, calc(50% - 1px) 0, calc(50% - 1px) 100%, 0 100%)"
            : "polygon(calc(50% + 1px) 0, 100% 0, 100% 100%, calc(50% + 1px) 100%)",
      }
    : undefined;
  return (
    <span className="theme-wire-pane" style={style}>
      <span className="theme-wire-canvas" style={{ background: colors.canvas }} />
      <span className="theme-wire-side" style={{ background: colors.side }} />
      <span className="theme-wire-chip" style={{ background: colors.surface }} />
      <span className="theme-wire-row is-accent" style={{ background: colors.accent }} />
      <span className="theme-wire-row" style={{ background: colors.surface }} />
      <span className="theme-wire-row is-faint" style={{ background: colors.surface }} />
      <span className="theme-wire-bubble" style={{ background: colors.surface }} />
      <span className="theme-wire-line is-long" />
      <span className="theme-wire-line is-short" />
      <span className="theme-wire-input" style={{ background: colors.surface }}>
        <span className="theme-wire-line is-pill" />
        <span className="theme-wire-send" style={{ background: colors.action }} />
      </span>
      <span className="theme-wire-card" style={{ background: colors.surface }}>
        {[0, 1, 2].map((row) => (
          <span className="theme-wire-card-row" key={row}>
            <span
              className={row === 0 ? "theme-wire-dot is-pass" : row === 1 ? "theme-wire-dot" : "theme-wire-dot is-need"}
              style={row === 1 ? { background: colors.action } : undefined}
            />
            <span className="theme-wire-line is-half" />
          </span>
        ))}
      </span>
    </span>
  );
}

export function ThemeWireframe({ panes }: { panes: { colors: PreviewColors; clip?: "left" | "right" }[] }) {
  return (
    <span aria-hidden className="theme-wire">
      {panes.map((pane, index) => (
        <Pane key={pane.clip ?? index} colors={pane.colors} clip={pane.clip} />
      ))}
    </span>
  );
}
