import type { PluginVisuals } from "./api";
import { pluginFileUrl } from "./platform";
import { setPluginTerminalFont } from "./terminals";

let sheet: HTMLStyleElement | null = null;
let applied: string | null = null;

/** Later packages win ties. A selected theme's own resources take precedence over other packages. */
export function applyVisuals(visuals: PluginVisuals[], selected?: string) {
  const sorted = [...visuals].sort((a, b) => Number(a.plugin === selected) - Number(b.plugin === selected));
  const rules: string[] = [];
  const fonts = new Map<string, string>();
  for (const contribution of sorted) {
    const url = (file: string) => `url("${pluginFileUrl(contribution.plugin, file)}")`;
    for (const font of contribution.fonts) {
      const family = `DuoloPluginFont${rules.length}`;
      rules.push(`@font-face {font-family:${family};src:${url(font.file)};font-display:swap}`);
      const mono = font.target === "monospace";
      rules.push(`:root {--${mono ? "mono" : "sans"}:${family},${mono ? "monospace" : "sans-serif"}}`);
      fonts.set(font.target, family);
    }
    for (const [name, file] of Object.entries(contribution.icons)) {
      const selector = `[data-part] svg.lucide-${CSS.escape(name)}`;
      const mask = `${url(file)} center / contain no-repeat`;
      rules.push(`${selector}{background:currentColor;mask:${mask};-webkit-mask:${mask}} ${selector} > *{visibility:hidden}`);
    }
    for (const style of contribution.styles) {
      const declarations = [
        style.radius != null && `border-radius:${style.radius}px`,
        style.font_size != null && `font-size:${style.font_size}px`,
      ].filter(Boolean).join(";");
      rules.push(`[data-part="${CSS.escape(style.part)}"]{${declarations}}`);
    }
  }
  const css = rules.join("\n");
  if (css === applied) return;
  applied = css;
  sheet?.remove();
  sheet = null;
  setPluginTerminalFont(null);
  if (!css) return;
  sheet = document.createElement("style");
  sheet.dataset.pluginVisuals = "";
  sheet.textContent = css;
  document.head.append(sheet);
  const mono = fonts.get("monospace");
  if (mono) void document.fonts.load(`13px ${mono}`).then((faces) => {
    if (applied === css && faces.length) setPluginTerminalFont(mono);
  }).catch(() => {});
}
