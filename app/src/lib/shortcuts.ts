// Which shortcuts a plugin's button may claim. The same rule as `valid_shortcut` in
// crates/duolo-plugin-api/src/manifest.rs, which refuses the others when the plugin is checked; the UI follows
// it again so a plugin can never take the terminal's Ctrl keys or Duolo's own shortcuts.

/** Duolo's own and the system's, the macOS way with modifiers in the order ⌘⌥⇧ (`RESERVED_SHORTCUTS`). */
export const RESERVED_SHORTCUTS = ["⌘⇧R", "⌘⌥↑", "⌘⌥↓", "⌘⇧F", "⌘⇧W", "⌘⇧↵", "⌘⌥←", "⌘⌥→", "⌘⇧Z", "⌘⇧N", "⌘⇧T", "⌘⌥I", "⌘⌥J", "⌘⇧Y", "⌘⇧U", "⌘⌥N", "⌘⌥B", "⌘⇧E", "⌘⇧M"];

const MODIFIERS = "⌘⌥⇧⌃";

/** ⌘ with ⌥ and/or ⇧, then one letter, digit, arrow or ↵; never ⌃, never a reserved one. */
export function pluginShortcutAllowed(shortcut: string | null | undefined): shortcut is string {
  if (!shortcut) return false;
  const chars = [...shortcut];
  const mods = chars.filter((c) => MODIFIERS.includes(c));
  const key = chars.filter((c) => !MODIFIERS.includes(c)).join("");
  if (!/^[A-Z0-9↵↑↓←→]$/u.test(key) || !shortcut.endsWith(key)) return false;
  if (!mods.includes("⌘") || mods.includes("⌃") || !(mods.includes("⌥") || mods.includes("⇧"))) return false;
  const normal = ["⌘", "⌥", "⇧"].filter((m) => mods.includes(m)).join("") + key;
  return mods.length === [...normal].length - 1 && !RESERVED_SHORTCUTS.includes(normal);
}
