import { afterEach, describe, expect, it, vi } from "vitest";

/** What Tauri's own script (tauri/scripts/core.js) does for `convertFileSrc` on each system. */
function tauriInternals(os: "windows" | "macos" | "linux") {
  return {
    convertFileSrc(filePath: string, protocol = "asset") {
      const path = encodeURIComponent(filePath);
      return os === "windows" ? `http://${protocol}.localhost/${path}` : `${protocol}://localhost/${path}`;
    },
  };
}

async function urlOn(os: "windows" | "macos" | "linux", plugin: string, file: string) {
  vi.resetModules();
  vi.stubGlobal("window", { __TAURI_INTERNALS__: tauriInternals(os) });
  const { pluginFileUrl } = await import("./platform");
  return pluginFileUrl(plugin, file);
}

describe("plugin file URLs", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("match what the plugin file server expects on each system", async () => {
    expect(await urlOn("macos", "acme.sakura", "assets/bg one.png")).toBe("duolo-plugin://localhost/acme.sakura/assets/bg%20one.png");
    expect(await urlOn("linux", "acme.sakura", "a.png")).toBe("duolo-plugin://localhost/acme.sakura/a.png");
    expect(await urlOn("windows", "acme.sakura", "assets/a#b.mp3")).toBe("http://duolo-plugin.localhost/acme.sakura/assets/a%23b.mp3");
  });
});
