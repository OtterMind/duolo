// Every native panel a built-in plugin's manifest names has its window in that plugin's UI (`index.tsx`), and no
// name is used twice: the manifest check can't see the UI, and a clash would open one plugin's window as another.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";
import { WINDOWS } from "./views";

const manifests = fileURLToPath(new URL("../../../plugins/", import.meta.url));

/** Native panel name → the plugin folders whose manifests name it. */
function nativePanels(): Map<string, string[]> {
  const found = new Map<string, string[]>();
  for (const folder of readdirSync(manifests)) {
    let text: string;
    try {
      text = readFileSync(join(manifests, folder, "duolo-plugin.toml"), "utf8");
    } catch {
      continue;
    }
    for (const match of text.matchAll(/^native\s*=\s*"([^"]+)"/gm)) {
      // `native` also names task sources and naming providers; only panels are windows.
      const before = text.slice(0, match.index);
      if (before.slice(before.lastIndexOf("[[contributes.")).startsWith("[[contributes.panels]]")) {
        found.set(match[1], [...(found.get(match[1]) ?? []), folder]);
      }
    }
  }
  return found;
}

it("draws every native panel the built-in plugins name, each name once", () => {
  const panels = nativePanels();
  expect([...panels.keys()].sort()).toEqual(expect.arrayContaining(["database", "feedback"]));
  for (const [name, folders] of panels) {
    expect(folders, `"${name}" is named by more than one plugin`).toHaveLength(1);
    expect(WINDOWS.get(name), `"${name}" (${folders[0]}) has no window in its index.tsx`).toBeTypeOf("function");
  }
});

it("takes each window from one plugin's UI only", () => {
  const found = import.meta.glob<{ views?: Record<string, unknown> }>("./*/index.tsx", { eager: true });
  const names = Object.values(found).flatMap((ui) => Object.keys(ui.views ?? {}));
  expect(new Set(names).size).toBe(names.length);
});
