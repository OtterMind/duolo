import { describe, expect, it } from "vitest";

import app from "../App.tsx?raw";
import manifest from "../../../crates/duolo-plugin-api/src/manifest.rs?raw";
import { pluginShortcutAllowed, RESERVED_SHORTCUTS } from "./shortcuts";

describe("plugin shortcuts", () => {
  it("follow the same rule as the manifest check", () => {
    for (const good of ["⌘⇧G", "⌘⌥1", "⇧⌘G", "⌘⌥⇧↵"]) expect(pluginShortcutAllowed(good), good).toBe(true);
    for (const bad of ["⌘C", "⌘V", "⌃C", "⌘⌃C", "⌘⇧R", "⌘⌥↓", "⌥↓", "⇧G", "⌘⇧", "⌘⇧GG", "⌘⇧g", "⌘⇧⇧G", "G⌘⇧", "", null]) {
      expect(pluginShortcutAllowed(bad), String(bad)).toBe(false);
    }
  });

  it("reserve the same keys as the Rust check", () => {
    const block = manifest.match(/pub const RESERVED_SHORTCUTS: &\[&str\] =\s*&\[([\s\S]*?)\];/);
    expect(block).toBeTruthy();
    expect([...block![1].matchAll(/"([^"]+)"/g)].map((m) => m[1])).toEqual(RESERVED_SHORTCUTS);
  });

  it("keep every shortcut of Duolo itself away from plugins", () => {
    const own = [...app.matchAll(/"(⌘[⌘⌥⇧⌃]*[^"]+)"/g)].map((m) => m[1]);
    expect(own.length).toBeGreaterThan(8);
    for (const shortcut of own) expect(pluginShortcutAllowed(shortcut), shortcut).toBe(false);
  });
});
