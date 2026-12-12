// Checks that the UI has no hard-coded colors. Run by `pnpm build` and `pnpm check`.
//
// Every color is a variable in the `:root` block at the top of styles.css; theme plugins replace those
// (see docs/plugin-p0.md, "Appearance"):
// 1. styles.css has no color literals (#fff, rgb(…), hsl(…)) outside `:root`; translucent colors are
//    written as rgba(var(--x-rgb), 0.1). A built-in plugin's own stylesheet (plugins/<folder>/*.css) has none
//    at all, and no `:root` of its own;
// 2. TypeScript under app/src has no color strings; read a variable instead (cssColor in lib/terminals.ts).
// Colors that must not follow the theme (the QR code's white background, the Duolo mark) carry a
// `fixed:` note with the reason on the same line.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const src = fileURLToPath(new URL("../src/", import.meta.url));
// The Duolo mark uses brand colors that never follow the theme.
const exempt = new Set(["components/DuoloMark.tsx"]);
let problems = 0;
const problem = (msg) => {
  console.error(msg);
  problems++;
};

const cssColor = /#[0-9a-fA-F]{3,8}(?![0-9a-fA-F\w-])|\b(?:rgba?|hsla?)\(\s*\d/;
const css = readFileSync(join(src, "styles.css"), "utf8").split("\n");
let inRoot = false;
let roots = 0;
css.forEach((line, i) => {
  if (line.startsWith(":root")) {
    inRoot = true;
    roots++;
  }
  if (inRoot) {
    if (line === "}") inRoot = false;
    return;
  }
  if (cssColor.test(line) && !line.includes("fixed:")) problem(`styles.css:${i + 1}: color literal, use a variable: ${line.trim()}`);
});
if (roots !== 1) problem(`styles.css: expected one :root block, found ${roots}`);

const pluginsDir = join(src, "plugins");
for (const folder of readdirSync(pluginsDir)) {
  if (!statSync(join(pluginsDir, folder)).isDirectory()) continue;
  for (const name of readdirSync(join(pluginsDir, folder)).filter((n) => n.endsWith(".css"))) {
    const rel = `plugins/${folder}/${name}`;
    readFileSync(join(pluginsDir, folder, name), "utf8")
      .split("\n")
      .forEach((line, i) => {
        if (line.startsWith(":root")) problem(`${rel}:${i + 1}: theme variables belong in styles.css`);
        if (cssColor.test(line) && !line.includes("fixed:")) problem(`${rel}:${i + 1}: color literal, use a variable: ${line.trim()}`);
      });
  }
}

const tsColor = /(["'])\s*(?:#(?:[0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})|(?:rgba?|hsla?)\(\s*\d[^"']*)\s*\1/;
const comment = /^\s*(?:\/\/|\/?\*)/;
function* sourceFiles(dir) {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    if (statSync(full).isDirectory()) yield* sourceFiles(full);
    else if (/\.tsx?$/.test(name)) yield full;
  }
}
for (const file of sourceFiles(src)) {
  const rel = file.slice(src.length).replace(/\\/g, "/");
  if (exempt.has(rel)) continue;
  readFileSync(file, "utf8")
    .split("\n")
    .forEach((line, i) => {
      if (!comment.test(line) && tsColor.test(line) && !line.includes("fixed:")) problem(`${rel}:${i + 1}: color literal, read a variable instead: ${line.trim()}`);
    });
}

if (problems) {
  console.error(`colors: ${problems} problem(s)`);
  process.exit(1);
}
console.log("colors: no hard-coded colors");
