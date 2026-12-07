import { defineWorkspace } from "vitest/config";

export default defineWorkspace([
  {
    extends: "./vite.config.ts",
    test: { name: "unit", include: ["src/**/*.test.ts"] },
  },
  // Layout needs a real engine: WebKit, as in the macOS app. Once per machine: `pnpm exec playwright install webkit`.
  {
    extends: "./vite.config.ts",
    test: {
      name: "browser",
      include: ["src/**/*.browser.test.tsx"],
      // Without this vitest hands the tests an empty stylesheet.
      css: { include: [/styles\.css/] },
      browser: { enabled: true, provider: "playwright", name: "webkit", headless: true, viewport: { width: 1280, height: 800 } },
    },
  },
]);
