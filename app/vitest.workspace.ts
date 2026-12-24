import type { Plugin } from "vite";
import { configDefaults, defineWorkspace } from "vitest/config";

/** Tests that need a real layout engine: named `*.browser.test.*` (or `.spec.`). */
const BROWSER = "src/**/*.browser.{test,spec}.?(c|m)[jt]s?(x)";

/**
 * Vitest 2 drops a `vi.mock`ed module from the dev server as a hot update, which stamps it and every module importing
 * it, up to `lib/api`, with a new `?t=` in their URLs. That graph is shared: a test file still importing then, the one
 * mocking or another running alongside, loads some modules at the old URL and some at the new, gets two `lib/api`s,
 * and its spies miss the one its components call. Each test file gets a fresh page anyway, so a plain invalidation,
 * which keeps the URLs, is all a mock needs.
 */
const stableModuleUrls: Plugin = {
  name: "duolo:stable-module-urls",
  configureServer(server) {
    const graph = server.moduleGraph;
    // Vite passes a fifth argument (soft invalidation) when it walks up to importers; it isn't in the typings.
    const invalidate = graph.invalidateModule.bind(graph) as (...args: unknown[]) => void;
    graph.invalidateModule = (mod, seen, timestamp, _hmr, ...rest: unknown[]) => invalidate(mod, seen, timestamp, false, ...rest);
  },
};

export default defineWorkspace([
  // Vitest's own rules find the rest, so a new `*.test.tsx` or `*.spec.ts` isn't silently skipped.
  {
    extends: "./vite.config.ts",
    test: { name: "unit", exclude: [...configDefaults.exclude, BROWSER] },
  },
  // Layout needs a real engine: WebKit, as in the macOS app. Once per machine: `pnpm exec playwright install webkit`.
  {
    extends: "./vite.config.ts",
    plugins: [stableModuleUrls],
    test: {
      name: "browser",
      include: [BROWSER],
      setupFiles: ["./src/browserTestSetup.ts"],
      // `expect.poll` gives up after a second by default: on a busy machine a click and a render can take longer.
      expect: { poll: { timeout: 10_000 } },
      testTimeout: 30_000,
      // Without this vitest hands the tests an empty stylesheet: Duolo's, and the built-in plugins' own.
      css: { include: [/styles\.css/, /src\/plugins\/[^/]+\/[^/]+\.css/] },
      browser: { enabled: true, provider: "playwright", name: "webkit", headless: true, viewport: { width: 1280, height: 800 } },
    },
  },
]);
