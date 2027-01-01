// Writes the texts a phone app shows, out of all of Duolo's (locales/*.json), to a folder: most are the computer's, and
// the apps would carry them in every language. Both apps' builds run it (mobile/ios/project.yml, and
// mobile/android/app/build.gradle.kts), so what is packaged always goes with the code.
//
//   node mobile/scripts/phone-locales.mjs <ios|ios-push|android> <folder>
//
// A key is taken when the app's code has it in quotes, wherever that is. One put together ("state.\(code)",
// "state.$code", "state." + code) takes every key that starts the same. A key made any other way would be missed, and the
// app would show the key itself: write keys out in full.
import { mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const SOURCES = {
  ios: ["mobile/ios/Duolo", "mobile/ios/DuoloKit/Sources"],
  // The notification extension only says what a notification does.
  "ios-push": ["mobile/ios/DuoloPush", "mobile/ios/DuoloKit/Sources/DuoloKit/Domain/Push.swift"],
  android: ["mobile/android/app/src/main", "mobile/android/core/src/main"],
};

const [app, out] = process.argv.slice(2);
if (!SOURCES[app] || !out) throw new Error("usage: phone-locales.mjs <ios|ios-push|android> <folder>");

function code(path) {
  if (statSync(path).isDirectory()) return readdirSync(path).map((name) => code(join(path, name))).join("");
  return /\.(swift|kt)$/.test(path) ? readFileSync(path, "utf8") : "";
}
const source = SOURCES[app].map((path) => code(join(repo, path))).join("\n");

const whole = new Set([...source.matchAll(/"([A-Za-z]+(?:\.\w+)+)"/g)].map((m) => m[1]));
const starts = new Set([
  ...[...source.matchAll(/"([A-Za-z]+\.[\w.]*)(?:\\\(|\$)/g)].map((m) => m[1]),
  ...[...source.matchAll(/"([A-Za-z]+\.[\w.]*)"\s*\+/g)].map((m) => m[1]),
  ...[...source.matchAll(/"([A-Za-z]+\.(?:\w+\.)*)"/g)].map((m) => m[1]),
]);
const shown = (key) => whole.has(key) || [...starts].some((start) => key.startsWith(start));

const from = join(repo, "locales");
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
let count = 0;
for (const name of readdirSync(from).filter((name) => name.endsWith(".json"))) {
  const texts = Object.entries(JSON.parse(readFileSync(join(from, name), "utf8"))).filter(([key]) => shown(key));
  if (!texts.length) throw new Error(`no text of ${name} is used by ${app}`);
  writeFileSync(join(out, name), JSON.stringify(Object.fromEntries(texts)));
  count = texts.length;
}
console.log(`${app}: ${count} texts`);
