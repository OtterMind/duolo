// Moves the source maps `vite build` wrote from dist/ to sourcemaps/, with their folders kept. Tauri builds all of
// dist/ into the app, where they would only add size; the release workflow keeps sourcemaps/ with the other symbol
// files (docs/error-reporting.md). Run by `pnpm build`, after `vite build`.
import { mkdirSync, readdirSync, renameSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dist = fileURLToPath(new URL("../dist/", import.meta.url));
const out = fileURLToPath(new URL("../sourcemaps/", import.meta.url));

rmSync(out, { recursive: true, force: true });
const maps = readdirSync(dist, { recursive: true }).filter((file) => file.endsWith(".map"));
for (const file of maps) {
  mkdirSync(dirname(join(out, file)), { recursive: true });
  renameSync(join(dist, file), join(out, file));
}
if (maps.length === 0) {
  console.error("vite build wrote no source maps (vite.config.ts `build.sourcemap`)");
  process.exit(1);
}
