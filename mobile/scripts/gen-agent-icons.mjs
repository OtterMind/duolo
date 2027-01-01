// Turns the icons of the built-in agent plugins (crates/duolo-agent/agents/<id>/icon.svg) into both apps' icon
// resources. Run it when plugins come or go or change their icon: node mobile/scripts/gen-agent-icons.mjs
//
// The icons are monochrome, in the color the computer sends with the data (the plugin's icon_color). The SVG becomes
// paths through duolo_agent::icon (cargo's phone-icon example), the same way the computer sends the icon of an agent
// added in its Settings, so both draw alike. One it can't turn is an error, so a new plugin's icon is never drawn
// wrong on phones unnoticed.
import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const plugins = join(repo, "crates/duolo-agent/agents");
const assets = join(repo, "mobile/ios/Duolo/Assets.xcassets/Agents");
const drawables = join(repo, "mobile/android/app/src/main/res/drawable");
const kotlin = join(repo, "mobile/android/app/src/main/kotlin/io/duolo/app/AgentIcons.kt");

const icons = JSON.parse(
  execFileSync("cargo", ["run", "-q", "-p", "duolo-agent", "--example", "phone-icon", "--", plugins], { cwd: repo, encoding: "utf8" }),
);
const unreadable = Object.keys(icons).filter((id) => !icons[id]);
if (unreadable.length) throw new Error(`icons the phones can't draw: ${unreadable.join(", ")}`);

// Xcode also packs each icon as pictures of the size it says it is, so it says 24 points, whatever its view box: at 1024
// they took more room than all the other icons together. It is still drawn from the paths at any size.
const points = (size, { width, height }) => +((size * 24) / Math.max(width, height)).toFixed(2);
const ios = ({ width, height, paths }) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}" width="${points(width, { width, height })}" height="${points(height, { width, height })}">` +
  paths
    .map((s) =>
      s.stroke != null
        ? `<path d="${s.d}" fill="none" stroke="#000" stroke-width="${s.stroke}" stroke-linecap="${s.cap}"/>`
        : `<path d="${s.d}" fill="#000"${s.evenOdd ? ' fill-rule="evenodd"' : ""}/>`,
    )
    .join("") +
  "</svg>\n";

const android = ({ width, height, paths }) => `<?xml version="1.0" encoding="utf-8"?>
<!-- Made from the plugin's icon.svg by mobile/scripts/gen-agent-icons.mjs -->
<vector xmlns:android="http://schemas.android.com/apk/res/android" android:width="${width}dp" android:height="${height}dp" android:viewportWidth="${width}" android:viewportHeight="${height}">
${paths
  .map((s) =>
    s.stroke != null
      ? `    <path android:strokeColor="#FF000000" android:strokeWidth="${s.stroke}" android:strokeLineCap="${s.cap}" android:pathData="${s.d}" />`
      : `    <path android:fillColor="#FF000000"${s.evenOdd ? ' android:fillType="evenOdd"' : ""} android:pathData="${s.d}" />`,
  )
  .join("\n")}
</vector>
`;

const ids = Object.keys(icons).sort();
rmSync(assets, { recursive: true, force: true });
mkdirSync(assets, { recursive: true });
writeFileSync(join(assets, "Contents.json"), JSON.stringify({ info: { author: "xcode", version: 1 } }, null, 2) + "\n");
for (const file of readdirSync(drawables).filter((f) => f.startsWith("ic_agent_"))) rmSync(join(drawables, file));
const names = [];
for (const id of ids) {
  const icon = icons[id];
  const res = id.toLowerCase().replace(/[^a-z0-9]/g, "_");
  const dir = join(assets, `agent-${id}.imageset`);
  mkdirSync(dir);
  writeFileSync(join(dir, "icon.svg"), ios(icon));
  const image = {
    images: [{ filename: "icon.svg", idiom: "universal" }],
    info: { author: "xcode", version: 1 },
    properties: { "preserves-vector-representation": true, "template-rendering-intent": "template" },
  };
  writeFileSync(join(dir, "Contents.json"), JSON.stringify(image, null, 2) + "\n");
  writeFileSync(join(drawables, `ic_agent_${res}.xml`), android(icon));
  names.push(`    ${JSON.stringify(id)} to R.drawable.ic_agent_${res},`);
}
writeFileSync(
  kotlin,
  `package io.duolo.app

// Made by mobile/scripts/gen-agent-icons.mjs: don't edit by hand.

/** The built-in agents' icons by kind; an agent without one shows its initial. */
val agentIcons: Map<String, Int> = mapOf(
${names.join("\n")}
)
`,
);
console.log(`${ids.length} agent icons: ${ids.join(", ")}`);
