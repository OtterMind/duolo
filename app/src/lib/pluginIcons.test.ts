import { describe, expect, it } from "vitest";

import manifest from "../../../crates/duolo-plugin-api/src/manifest.rs?raw";
import { FALLBACK_ICON, PLUGIN_ICONS, pluginIcon } from "./pluginIcons";

/** The names in `pub const ICONS: &[&str] = &[...]`. */
function rustIcons(source: string): string[] {
  const block = source.match(/pub const ICONS: &\[&str\] = &\[([\s\S]*?)\];/);
  if (!block) throw new Error("ICONS not found in manifest.rs");
  return [...block[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
}

describe("plugin icons", () => {
  it("cover exactly the icons manifests may name", () => {
    const names = rustIcons(manifest);
    expect(names.length).toBeGreaterThan(10);
    expect(Object.keys(PLUGIN_ICONS).sort()).toEqual([...names].sort());
  });

  it("fall back for unknown names", () => {
    expect(pluginIcon("code")).toBe(PLUGIN_ICONS.code);
    expect(pluginIcon("not-an-icon")).toBe(FALLBACK_ICON);
    expect(pluginIcon(null)).toBe(FALLBACK_ICON);
  });
});
