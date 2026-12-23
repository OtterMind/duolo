// Checks that the built UI runs in the oldest WebKit Duolo supports: macOS 12.0 ships Safari 15.0
// (crates/duolo-app/tauri.macos.conf.json `minimumSystemVersion`, vite.config.ts `build.target`). Run by `pnpm build`,
// after `vite build`.
//
// esbuild lowers syntax to the target, but not everything:
// - a regular expression the target can't parse becomes `new RegExp(…)`, which throws only when that code first runs.
//   Lookbehind (`(?<=…)`, `(?<!…)`, Safari 16.4) in mdast-util-gfm-autolink-literal made every chat message throw on
//   macOS 12, React unmounted the whole window and it stayed black, also after a restart (package.json pins 2.0.0);
// - built-ins are never added. src/lib/compat.ts adds the ones the bundle uses; the rest are refused here unless the
//   code checks for them first (`typeof x`, `"x" in`).
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const assets = fileURLToPath(new URL("../dist/assets/", import.meta.url));

/** Newer than Safari 15.0 and not in compat.ts: the first group names it, as a guard would. */
const BUILTINS = [
  /\bstructuredClone\b/g,
  /\.(findLast|findLastIndex|toSorted|toReversed|toSpliced|isWellFormed|toWellFormed)\(/g,
  /\b(?:Object|Map)\.(groupBy)\b/g,
  /\bPromise\.(withResolvers)\b/g,
  /\bArray\.(fromAsync)\b/g,
  /\bAbortSignal\.(timeout|any)\b/g,
  /\bURL\.(canParse|parse)\(/g,
  /\.(union|intersection|difference|symmetricDifference|isSubsetOf|isSupersetOf|isDisjointFrom)\(/g,
  /\.(checkVisibility|showPopover|hidePopover|togglePopover)\(/g,
];

let problems = 0;
const problem = (name, code, at, what) => {
  problems++;
  console.error(`dist/assets/${name}: ${what}: …${code.slice(Math.max(0, at - 80), at + 80)}…`);
};

for (const name of readdirSync(assets).filter((f) => f.endsWith(".js"))) {
  const code = readFileSync(join(assets, name), "utf8");
  for (const m of code.matchAll(/\(\?<[=!]/g)) problem(name, code, m.index, "regex lookbehind, Safari 16.4");
  for (const pattern of BUILTINS) {
    for (const m of code.matchAll(pattern)) {
      const word = m[1] ?? m[0];
      const before = code.slice(Math.max(0, m.index - 200), m.index + m[0].length);
      if (before.includes(`typeof ${word}`) || before.includes(`"${word}"in`) || before.includes(`"${word}" in`)) continue;
      problem(name, code, m.index, `${word} is newer than Safari 15.0`);
    }
  }
}
if (problems > 0) {
  console.error(
    "Pin a dependency version without it (pnpm why, package.json `pnpm.overrides`), check for it before calling, or add it to src/lib/compat.ts.",
  );
  process.exit(1);
}
