#!/usr/bin/env node
// Draws the App Store pictures (docs/release.md) with Chrome:
//
//   node mobile/store/screenshots/render.mjs [--lang zh-Hans] [--device ipad] [--only ask]
//
// into out/<store language>/<device>/, in the sizes App Store Connect takes: the 6.9" iPhone, the 6.3" one (the same
// pictures, smaller), the 13" iPad, and the outer and inner screens of iPhone Duo. To look through: out/sheet-*.png has a
// set side by side, out/preview.html all that was drawn. The pictures are in posters.mjs, the app's
// pieces they are made of in ui.mjs, the words in copy.mjs.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { COPY, LANGS } from "./copy.mjs";
import { POSTER_CSS, posters } from "./posters.mjs";
import { UI_CSS, glyph, screens } from "./ui.mjs";

const here = fileURLToPath(new URL(".", import.meta.url));
const font = pathToFileURL(join(here, "../../fonts/MonaSans.ttf"));
const arg = (name) => (process.argv.includes(`--${name}`) ? process.argv[process.argv.indexOf(`--${name}`) + 1] : null);
const CHROME =
  process.env.CHROME ??
  { darwin: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", win32: "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe" }[process.platform] ??
  "google-chrome";

/** Each picture's ground: the color the app gives what it's about (waiting is amber, writing blue, review purple). */
const INK = "#07150D";
const GROUND = {
  hero: ["#07C160", INK], ask: ["#F2B134", INK], bot: ["#8FE0B4", INK], tasks: ["#6CABFB", INK], review: ["#B892FA", INK],
  deliver: ["#E8ECEA", INK], voice: ["#0A3A22", "#F1FBF5"], schedule: ["#E68A68", INK], private: ["#0A1510", "#F1FBF5"],
  layout: ["#6CABFB", INK], keys: ["#6CABFB", INK], fold: ["#6CABFB", INK],
};
const PHONE = ["hero", "ask", "bot", "tasks", "review", "deliver", "voice", "schedule", "private"];
/** `layout` is which of posters.mjs's three it has, and `zoom` how much larger than that one it is drawn. */
const DEVICES = {
  iphone: { width: 440, height: 956, scale: 3, layout: "tall", slides: PHONE },
  ipad: { width: 1376, height: 1032, scale: 2, layout: "wide", zoom: 1376 / 951, slides: ["hero", "layout", "ask", "bot", "review", "deliver", "voice", "keys", "schedule", "private"] },
  "duo-outer": { width: 466, height: 678, scale: 3, layout: "small", slides: PHONE },
  "duo-inner": { width: 951, height: 669, scale: 3, layout: "wide", slides: ["hero", "fold", "ask", "bot", "review", "deliver", "voice", "schedule", "private"] },
  "iphone-medium": { width: 402, height: 874, scale: 3, layout: "tall", zoom: 402 / 440, slides: PHONE },
};

const br = (text) => text.replaceAll("\n", "<br>");

/** The logo's two circles, larger than a picture: one runs on from each picture into the next. */
function mark(width, height, index) {
  const size = height * 0.92;
  const pitch = width * (height > width ? 2.5 : 1.5);
  let out = "";
  for (let n = 0; n * pitch < width * 10; n++) {
    const left = n * pitch + width * 0.42 - index * width;
    if (left < width && left + size > 0) out += `<div class="mark" style="left:${left}px;top:${n % 2 ? height * 0.02 : height * 0.3}px">${glyph(size, "#fff")}</div>`;
  }
  return out;
}

function slide(lang, device, name, index) {
  const { layout, zoom = 1, ...size } = DEVICES[device];
  // Rounded up: a shape a pixel off the layout's must not leave a bare line at the bottom.
  const [width, height] = [Math.round(size.width / zoom), Math.ceil(size.height / zoom)];
  const [ground, ink] = GROUND[name];
  const [head, sub] = COPY[lang][device]?.[name] ?? COPY[lang].iphone[name];
  const light = ink !== INK ? 0.06 : name === "deliver" ? 0.6 : 0.17;
  return `<section class="${layout} s-${name}${LANGS[lang].cjk ? " cjk" : ""}" style="width:${width}px;height:${height}px;zoom:${zoom};background:${ground};color:${ink};--mark:${light}">${mark(width, height, index)}
    <header><h1>${br(head)}</h1><p>${br(sub)}</p></header><div class="stage">${posters(lang, layout, device)[name]}</div></section>`;
}

const CSS = `
@font-face{font-family:"Mona Sans";src:url("${font}");font-weight:200 900;font-stretch:75% 125%}
*{box-sizing:border-box}html,body{margin:0}
section{position:relative;overflow:hidden;font-family:"Mona Sans","PingFang SC",sans-serif;-webkit-font-smoothing:antialiased}
.mark{position:absolute;opacity:var(--mark)}
header{position:relative;z-index:2}h1{margin:0;font-weight:800;font-stretch:112%;letter-spacing:-.022em;line-height:1.02}
header p{margin:0;font-weight:500;line-height:1.35;opacity:.8;text-wrap:balance}
.cjk h1{font-weight:700;font-stretch:100%;letter-spacing:0;line-height:1.16}
.tall header{padding:42px 28px 0}.tall h1{font-size:45px}.tall.cjk h1{font-size:55px;line-height:1.12}.tall header p{font-size:18px;margin-top:12px}
.small header{padding:28px 30px 0}.small h1{font-size:38px}.small.cjk h1{font-size:40px;line-height:1.12}.small header p{font-size:15px;margin-top:8px}.small.cjk header{padding-top:24px}.small header p br{display:none}
.wide header{position:absolute;left:48px;top:0;bottom:0;width:380px;display:flex;flex-direction:column;justify-content:center}.wide h1{font-size:43px}.wide.cjk h1{font-size:54px;line-height:1.14}.wide header p{font-size:18px;margin-top:14px;max-width:350px}
.wide.s-layout header,.wide.s-fold header{width:auto;bottom:auto;top:46px}.wide.s-layout.cjk h1,.wide.s-fold.cjk h1{font-size:46px}.wide.s-layout header p,.wide.s-fold header p{margin-top:8px;max-width:none}
.stage{position:absolute;left:0;right:0;top:0;bottom:0}.wide .stage{top:calc(50% - 334.500px);height:669px;bottom:auto}.wide.s-layout .stage{top:0}
${UI_CSS}${POSTER_CSS}`;

const page = (body, extra = "") => `<!doctype html><meta charset="utf-8"><style>${CSS}${extra}</style>${body}`;
const work = mkdtempSync(join(tmpdir(), "store-pictures-"));
function shoot(html, file, width, height, scale) {
  const source = join(work, "page.html");
  writeFileSync(source, html);
  const done = spawnSync(CHROME, ["--headless=new", "--disable-gpu", "--hide-scrollbars", "--allow-file-access-from-files", `--force-device-scale-factor=${scale}`, `--window-size=${width},${height}`, "--virtual-time-budget=3000", `--screenshot=${file}`, `file://${source}`], { encoding: "utf8" });
  if (done.status !== 0) throw new Error(done.stderr || String(done.error));
}

/** All that was drawn, as one page to look through in a browser. */
let preview = "";
for (const lang of Object.keys(LANGS).filter((x) => !arg("lang") || x === arg("lang"))) {
  for (const [device, { width, height, scale, slides }] of Object.entries(DEVICES).filter(([x]) => !arg("device") || x === arg("device"))) {
    const dir = join(here, "out", lang, device);
    // All of them drawn again: none left from before, when there were others, as every picture here is uploaded.
    if (!arg("only")) rmSync(dir, { recursive: true, force: true });
    mkdirSync(dir, { recursive: true });
    const drawn = slides.map((name, i) => slide(lang, device, name, i));
    slides.forEach((name, i) => {
      if (arg("only") && arg("only") !== name) return;
      shoot(page(drawn[i]), join(dir, `${String(i + 1).padStart(2, "0")}-${name}.png`), width, height, scale);
    });
    const columns = height > width ? 5 : 3;
    const rows = Math.ceil(slides.length / columns);
    const gap = 24;
    shoot(page(`<div class="all">${drawn.join("")}</div>`, `body{background:#fff}.all{display:grid;grid-template-columns:repeat(${columns},${width}px);gap:${gap}px;padding:${gap}px}`),
      join(here, "out", `sheet-${lang}-${device}.png`), columns * (width + gap) + gap, rows * (height + gap) + gap, 1);
    if (device !== "iphone-medium") preview += `<h2>${lang} · ${device}</h2><div class="set" style="zoom:${Math.min(1, 640 / width)}">${drawn.join("")}</div>`;
    console.log(`${lang} ${device}: ${slides.length}`);
  }
}
writeFileSync(join(here, "out", "preview.html"), page(preview, `body{background:#fff;padding:24px;font-family:"Mona Sans","PingFang SC",sans-serif}h2{font-size:20px;margin:28px 0 14px}.set{display:flex;flex-wrap:wrap;gap:24px}section{flex:none}`));
rmSync(work, { recursive: true });
