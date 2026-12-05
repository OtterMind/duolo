// Copies the install.* messages from locales/*.json into the install scripts (server/site/install.sh and
// install.ps1), between their "BEGIN generated messages" / "END generated messages" lines. The scripts run
// on their own (`curl … | sh`, `irm … | iex`), so they carry their text with them; each gets only the keys it uses.
//
//   node server/scripts/install-messages.mjs           rewrite the scripts
//   node server/scripts/install-messages.mjs --check   fail if a script is out of date (run by check-i18n.mjs)
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const site = join(repo, "server/site");
const localesDir = join(repo, "locales");
const codes = ["en", ...readdirSync(localesDir).filter((f) => f.endsWith(".json") && f !== "en.json").map((f) => f.slice(0, -5)).sort()];
const locales = new Map(codes.map((code) => [code, JSON.parse(readFileSync(join(localesDir, `${code}.json`), "utf8"))]));

const BEGIN = "# BEGIN generated messages\n";
const END = "# END generated messages\n";

/** Keys the script uses, written as "install.something" (lines inside the generated block don't count). */
function usedKeys(text) {
  const outside = text.slice(0, text.indexOf(BEGIN)) + text.slice(text.indexOf(END));
  return [...new Set([...outside.matchAll(/"(install\.\w+)"/g)].map((m) => m[1]))].sort();
}

function shell(keys) {
  const quote = (s) => `'${s.replaceAll("'", "'\\''")}'`;
  const lines = ["lookup() {", "  case $1 in"];
  for (const [code, messages] of locales) {
    for (const key of keys) {
      if (messages[key] !== undefined) lines.push(`    ${quote(`${code}|${key}`)}) m=${quote(messages[key])} ;;`);
    }
  }
  lines.push("    *) return 1 ;;", "  esac", "}");
  return lines.join("\n") + "\n";
}

function powershell(keys) {
  const quote = (s) => `'${s.replaceAll("'", "''")}'`;
  const lines = ["$Messages = @{"];
  for (const [code, messages] of locales) {
    lines.push(`  ${quote(code)} = @{`);
    for (const key of keys) {
      if (messages[key] !== undefined) lines.push(`    ${quote(key)} = ${quote(messages[key])}`);
    }
    lines.push("  }");
  }
  lines.push("}");
  return lines.join("\n") + "\n";
}

const check = process.argv.includes("--check");
let stale = 0;
for (const [name, render] of [["install.sh", shell], ["install.ps1", powershell]]) {
  const path = join(site, name);
  const text = readFileSync(path, "utf8");
  const start = text.indexOf(BEGIN);
  const end = text.indexOf(END);
  if (start < 0 || end < start) throw new Error(`${name}: missing the generated messages markers`);
  const keys = usedKeys(text);
  for (const key of keys) {
    if (locales.get("en")[key] === undefined) throw new Error(`${name}: unknown key ${key}`);
  }
  const next = text.slice(0, start + BEGIN.length) + render(keys) + text.slice(end);
  if (next === text) continue;
  if (check) {
    console.error(`server/site/${name} is out of date: run node server/scripts/install-messages.mjs`);
    stale++;
  } else {
    writeFileSync(path, next);
    console.log(`updated server/site/${name}`);
  }
}
if (stale) process.exit(1);
