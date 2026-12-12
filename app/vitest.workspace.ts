import { configDefaults, defineWorkspace } from "vitest/config";

/** Tests that need a real layout engine: named `*.browser.test.*` (or `.spec.`). */
const BROWSER = "src/**/*.browser.{test,spec}.?(c|m)[jt]s?(x)";

export default defineWorkspace([
  // Vitest's own rules find the rest, so a new `*.test.tsx` or `*.spec.ts` isn't silently skipped.
  {
    extends: "./vite.config.ts",
    test: { name: "unit", exclude: [...configDefaults.exclude, BROWSER] },
  },
  // Layout needs a real engine: WebKit, as in the macOS app. Once per machine: `pnpm exec playwright install webkit`.
  {
    extends: "./vite.config.ts",
    test: {
      name: "browser",
      include: [BROWSER],
      // Without this vitest hands the tests an empty stylesheet: Duolo's, and the built-in plugins' own.
      css: { include: [/styles\.css/, /src\/plugins\/[^/]+\/[^/]+\.css/] },
      browser: { enabled: true, provider: "playwright", name: "webkit", headless: true, viewport: { width: 1280, height: 800 } },
    },
  },
]);
