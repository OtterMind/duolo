// The two sliders of Settings → Appearance → Interface: how strongly borders and secondary text stand out
// (contrast) and how solid floating surfaces are (glass). Pure, so it can be unit-tested without a browser;
// lib/theme.ts applies the result and writes the glass percentage to `--glass-opacity`.

export const DEFAULT_CONTRAST = 100;
export const MIN_CONTRAST = 50;
export const MAX_CONTRAST = 200;
export const DEFAULT_GLASS = 80;
export const MIN_GLASS = 40;
export const MAX_GLASS = 100;

/** Hairlines and other quiet separators. */
const BORDERS = [
  "line", "border", "picker-border", "menu-divider", "chip-border", "line-strong", "control-track",
  "line-focus", "scroll-thumb",
];
/** Text that is not the main text: it fades toward the background when the slider goes down. */
const SECONDARY = ["chip-text", "text-soft", "muted", "dim", "placeholder", "voice-hint", "faint"];
/** The main text never fades: it only moves toward the far end when the slider goes up. */
const PRIMARY = ["text", "text-strong", "term-foreground", "term-cursor"];
/** The same hairlines and quiet text inside the panels beside the canvas: they fade toward the panel, not the canvas. */
const SIDE_BORDERS = BORDERS.map((name) => `side-${name}`);
const SIDE_SECONDARY = ["side-muted", "side-dim", "side-placeholder", "side-voice-hint", "side-faint"];

/** Every variable the slider writes, so a drag can repaint just these. */
export const CONTRAST_TOKENS = [...BORDERS, ...SIDE_BORDERS, ...SECONDARY, ...SIDE_SECONDARY, ...PRIMARY];

type Rgb = [number, number, number];

function parse(color: string): Rgb | null {
  const hex = /^#([0-9a-f]{6})$/i.exec(color.trim())?.[1];
  if (!hex) return null;
  const value = Number.parseInt(hex, 16);
  return [(value >> 16) & 255, (value >> 8) & 255, value & 255];
}

function format([r, g, b]: Rgb): string {
  const channel = (value: number) => Math.round(Math.min(255, Math.max(0, value))).toString(16).padStart(2, "0");
  return `#${channel(r)}${channel(g)}${channel(b)}`;
}

function mix(from: Rgb, to: Rgb, amount: number): Rgb {
  return [from[0] + (to[0] - from[0]) * amount, from[1] + (to[1] - from[1]) * amount, from[2] + (to[2] - from[2]) * amount];
}

/**
 * `vars` with the contrast slider applied. 100% is the theme as it is. Lower fades borders and secondary text
 * toward the background (halfway at 50%; toward the panel in the panels beside the canvas); higher pulls borders
 * toward the text a quarter as far, so hairlines stay hairlines, and text toward the far end (white on a dark
 * theme, black on a light one). Colors the function cannot read, and themes without a background or text, are
 * left alone.
 */
export function withContrast(
  vars: Record<string, string>,
  base: "light" | "dark",
  contrast: number,
): Record<string, string> {
  if (contrast === DEFAULT_CONTRAST) return vars;
  const bg = parse(vars.bg ?? "");
  const text = parse(vars.text ?? "");
  if (!bg || !text) return vars;
  const fade = Math.min(0.5, Math.max(0, (DEFAULT_CONTRAST - contrast) / 100));
  const boost = Math.min(1, Math.max(0, (contrast - DEFAULT_CONTRAST) / 100));
  const side = parse(vars.side ?? "");
  const far: Rgb = base === "dark" ? [255, 255, 255] : [0, 0, 0];
  const out = { ...vars };
  const adjust = (name: string, towards: Rgb, amount: number, fades: boolean, fadeTo: Rgb = bg) => {
    const from = parse(vars[name] ?? "");
    if (!from) return;
    const faded = fades ? mix(from, fadeTo, fade) : from;
    out[name] = format(mix(faded, towards, amount));
  };
  for (const name of BORDERS) adjust(name, text, boost / 4, true);
  for (const name of SECONDARY) adjust(name, far, boost * 0.6, true);
  for (const name of PRIMARY) adjust(name, far, boost * 0.6, false);
  if (side) {
    for (const name of SIDE_BORDERS) adjust(name, text, boost / 4, true, side);
    for (const name of SIDE_SECONDARY) adjust(name, far, boost * 0.6, true, side);
  }
  return out;
}
