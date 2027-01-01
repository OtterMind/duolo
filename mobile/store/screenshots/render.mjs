#!/usr/bin/env node
// Draws the App Store pictures (docs/release.md) with Chrome:
//
//   node mobile/store/screenshots/render.mjs [--lang zh-Hans] [--device ipad] [--only ask]
//
// into out/<store language>/<device>/, in the sizes App Store Connect takes: the 6.9" iPhone, the 6.3" one (the same
// pictures, smaller), the 13" iPad, and the outer and inner screens of iPhone Duo; and out/sheet-*.png with all of a set side by side. The words are in copy.mjs, the
// app's screens in ui.mjs.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { COPY, LANGS } from "./copy.mjs";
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
  hero: ["#07C160", INK], ask: ["#F2B134", INK], tasks: ["#6CABFB", INK], review: ["#B892FA", INK],
  voice: ["#0A3A22", "#F1FBF5"], deliver: ["#E8ECEA", INK], schedule: ["#8FE0B4", INK], tokens: ["#E68A68", INK],
  keys: ["#0A3A22", "#F1FBF5"], window: ["#6CABFB", INK], fold: ["#6CABFB", INK],
};
const DEVICES = {
  iphone: { width: 440, height: 956, scale: 3, slides: ["hero", "ask", "tasks", "review", "voice", "deliver", "schedule", "tokens"] },
  ipad: { width: 1376, height: 1032, scale: 2, slides: ["hero", "ask", "review", "keys", "window", "tokens"] },
  "duo-outer": { width: 466, height: 678, scale: 3, slides: ["hero", "ask", "tasks", "voice", "schedule", "tokens"] },
  "duo-inner": { width: 951, height: 669, scale: 3, slides: ["hero", "fold", "ask", "review", "tokens"] },
};

// The 6.3" iPhone has the 6.9" one's pictures, drawn smaller. Their shapes differ by a pixel: one more at the bottom.
DEVICES["iphone-medium"] = { ...DEVICES.iphone, width: 402, height: 874, as: "iphone", zoom: 402 / 440 };
const TALL = ["iphone", "duo-outer"];

const br = (text) => text.replaceAll("\n", "<br>");

/** The logo's two circles, larger than a picture: one runs on from each picture into the next. */
function mark(device, index) {
  const { width, height } = DEVICES[device];
  const size = height * 0.92;
  const pitch = width * (TALL.includes(device) ? 2.5 : 1.5);
  let out = "";
  for (let n = 0; n * pitch < width * 9; n++) {
    const left = n * pitch + width * 0.42 - index * width;
    if (left < width && left + size > 0) out += `<div class="mark" style="left:${left}px;top:${n % 2 ? height * 0.02 : height * 0.3}px">${glyph(size, "#fff")}</div>`;
  }
  return out;
}

function slide(lang, device, name, index) {
  const { phoneScreens, pops, padScreens, closedScreens, openScreens } = screens(lang);
  const [ground, ink] = GROUND[name];
  const [head, sub] = COPY[lang][device][name];
  const dark = ink !== INK;
  const words = `<header><h1>${br(head)}</h1><p>${br(sub)}</p></header>`;
  const keys = name === "keys" ? `<div class="keys">${COPY[lang].keys.map(([k, v]) => `<div><span>${k.split(" ").map((x) => `<kbd>${x}</kbd>`).join("")}</span>${v}</div>`).join("")}</div>` : "";
  const front = pops[name] ? `<div class="front f-${name}">${pops[name]}</div>` : "";
  const body = {
    iphone: () => `${words}<div class="device phone">${phoneScreens[name]}</div>${front}`,
    ipad: () => `${words}${keys}<div class="device tablet">${padScreens[name]}</div>`,
    "duo-outer": () => `${words}<div class="device folded">${closedScreens[name]}</div>${front}`,
    "duo-inner": () => `${words}<div class="device unfolded">${openScreens[name]}</div>${name === "fold" ? `<div class="device folded">${closedScreens.fold}</div>` : ""}`,
  }[device]();
  return `<section class="${device} s-${name}${LANGS[lang].cjk ? " cjk" : ""}" style="background:${ground};color:${ink};--mark:${dark ? 0.06 : name === "deliver" ? 0.6 : 0.17}">${mark(device, index)}${body}</section>`;
}

const CSS = `
@font-face{font-family:"Mona Sans";src:url("${font}");font-weight:200 900;font-stretch:75% 125%}
*{box-sizing:border-box}html,body{margin:0}
section{position:relative;overflow:hidden;font-family:"Mona Sans","PingFang SC",sans-serif;-webkit-font-smoothing:antialiased}
.mark{position:absolute;opacity:var(--mark)}
header{position:relative;z-index:2}h1{margin:0;font-weight:800;font-stretch:112%;letter-spacing:-.022em;line-height:1.02}
header p{margin:0;font-weight:500;line-height:1.35;opacity:.8;text-wrap:balance}
.cjk h1{font-weight:700;font-stretch:100%;letter-spacing:0;line-height:1.16}
.device{position:absolute;background:#000;z-index:1}.device>.ui{transform-origin:0 0;position:absolute}
.iphone{width:440px;height:956px}.iphone header{padding:46px 28px 0}.iphone h1{font-size:43px}.iphone.cjk h1{font-size:49px}.iphone header p{font-size:18px;margin-top:14px}
.phone{left:38px;top:268px;width:364px;height:790px;border-radius:62px;box-shadow:0 0 0 1.500px #4A4F55,0 0 0 3.500px #1B1D20,0 34px 70px rgba(0,0,0,.34)}
.phone>.ui{left:9px;top:9px;transform:scale(.78636);border-radius:66px}
.s-hero .foot{bottom:186px!important}.s-hero .phone{top:318px}.s-hero h1{font-size:47px}.s-hero.cjk h1{font-size:60px}.s-hero.cjk .phone{top:292px}
.front{position:absolute;z-index:3}.front>.ui{box-shadow:0 26px 60px rgba(0,0,0,.5),0 0 0 1px #434343}
.f-ask{left:16px;right:16px;bottom:40px}.f-tasks{left:14px;right:14px;top:404px}.f-tasks>.ui{transform:scale(1.04)}
.f-review{left:16px;right:16px;top:506px}.f-voice{left:16px;right:16px;bottom:44px}
.f-deliver{left:16px;right:16px;bottom:52px}.f-schedule{left:16px;right:16px;bottom:86px}.f-schedule>.ui{box-shadow:none}.f-schedule .run{box-shadow:0 22px 50px rgba(0,0,0,.45),inset 0 0 0 .5px #3A3A3A}
.ipad{width:1376px;height:1032px}.ipad header{padding:52px 72px 0}.ipad h1{font-size:62px}.ipad.cjk h1{font-size:62px}.ipad header p{font-size:25px;margin-top:12px}
.tablet{left:112px;top:226px;width:1152px;height:868px;border-radius:52px;box-shadow:0 0 0 1.500px #4A4F55,0 0 0 4px #1B1D20,0 40px 90px rgba(0,0,0,.36)}
.tablet>.ui{left:18px;top:18px;transform:scale(.81105);border-radius:42px}
.s-ask .tablet,.s-review .tablet,.s-window .tablet{top:212px}
.s-ask.ipad .tablet{top:-88px}.s-ask.ipad header{position:absolute;bottom:52px;left:0;padding-top:0}
.keys{position:absolute;z-index:3;left:72px;right:72px;bottom:34px;display:flex;justify-content:space-between;color:${INK}}
.keys div{display:flex;flex-direction:column;align-items:center;gap:13px;font-size:20px;font-weight:600;color:#F1FBF5}.keys span{display:flex;gap:8px}
kbd{font:600 27px "Mona Sans",sans-serif;height:66px;min-width:66px;padding:0 20px;border-radius:17px;background:#F1FBF5;color:${INK};display:flex;align-items:center;justify-content:center;box-shadow:0 6px 0 #A9CDB9,0 18px 34px rgba(0,0,0,.4)}
.s-keys .tablet{top:-158px}.s-keys header{position:absolute;top:0;padding-top:744px}
.duo-outer{width:466px;height:678px}.duo-outer header{padding:34px 30px 0}.duo-outer h1{font-size:38px}.duo-outer.cjk header{padding-top:27px}.duo-outer.cjk h1{font-size:36px}.duo-outer header p{font-size:15.500px;margin-top:9px}
.folded{width:340px;height:489px;border-radius:13px 49px 49px 13px;box-shadow:0 0 0 1.500px #4A4F55,0 0 0 3.500px #1B1D20,0 30px 60px rgba(0,0,0,.34)}.folded>.ui{left:7px;top:7px;transform:scale(.7);border-radius:9px 59px 59px 9px}
.duo-outer .folded{left:63px;top:163px}.duo-outer.s-hero .foot{bottom:14px!important}.duo-outer .front{left:14px;right:14px}
.duo-outer .f-ask{bottom:12px}.duo-outer .f-tasks{top:217px;left:36px;right:36px}.duo-outer .f-tasks>.ui{transform:none}.duo-outer .f-voice{bottom:16px}.duo-outer .f-schedule{bottom:14px}
.duo-inner{width:951px;height:669px}.duo-inner header{padding:28px 50px 0}.duo-inner h1,.duo-inner.cjk h1{font-size:42px}.duo-inner header p{font-size:18px;margin-top:7px}
.unfolded{left:114px;top:136px;width:722px;height:513px;border-radius:50px;box-shadow:0 0 0 1.500px #4A4F55,0 0 0 4px #1B1D20,0 34px 74px rgba(0,0,0,.36)}.unfolded>.ui{left:9px;top:9px;transform:scale(.74);border-radius:55px}
.duo-inner.s-ask .unfolded{top:20px}.duo-inner.s-ask header{position:absolute;bottom:26px;left:0;padding-top:0}
.s-fold .unfolded{left:342px;top:184px;width:551px;height:393px;border-radius:40px}.s-fold .unfolded>.ui{transform:scale(.56)}
.s-fold .folded{left:50px;top:184px;width:275px;height:394px;border-radius:11px 40px 40px 11px}.s-fold .folded>.ui{transform:scale(.56)}.s-fold .closed .foot{bottom:42px}
${UI_CSS}`;

const page = (body, extra = "") => `<!doctype html><meta charset="utf-8"><style>${CSS}${extra}</style>${body}`;
const work = mkdtempSync(join(tmpdir(), "store-pictures-"));
function shoot(html, file, width, height, scale) {
  const source = join(work, "page.html");
  writeFileSync(source, html);
  const done = spawnSync(CHROME, ["--headless=new", "--disable-gpu", "--hide-scrollbars", "--allow-file-access-from-files", `--force-device-scale-factor=${scale}`, `--window-size=${width},${height}`, "--virtual-time-budget=3000", `--screenshot=${file}`, `file://${source}`], { encoding: "utf8" });
  if (done.status !== 0) throw new Error(done.stderr || String(done.error));
}

for (const lang of Object.keys(LANGS).filter((x) => !arg("lang") || x === arg("lang"))) {
  for (const [device, { width, height, scale, slides, as = device, zoom = 1 }] of Object.entries(DEVICES).filter(([x]) => !arg("device") || x === arg("device"))) {
    const dir = join(here, "out", lang, device);
    // All of them drawn again: none left from before, when there were others, as every picture here is uploaded.
    if (!arg("only")) rmSync(dir, { recursive: true, force: true });
    mkdirSync(dir, { recursive: true });
    const drawn = slides.map((name, i) => slide(lang, as, name, i));
    const fit = zoom === 1 ? "" : `section{zoom:${zoom};height:${Math.ceil(height / zoom)}px!important}`;
    slides.forEach((name, i) => {
      if (arg("only") && arg("only") !== name) return;
      shoot(page(drawn[i], fit), join(dir, `${String(i + 1).padStart(2, "0")}-${name}.png`), width, height, scale);
    });
    const columns = as === "iphone" ? 4 : as === "duo-outer" ? 3 : 2;
    const rows = Math.ceil(slides.length / columns);
    const gap = 24;
    shoot(page(`<div class="all">${drawn.join("")}</div>`, `body{background:#fff}.all{display:grid;grid-template-columns:repeat(${columns},${width}px);gap:${gap}px;padding:${gap}px}${fit}`),
      join(here, "out", `sheet-${lang}-${device}.png`), columns * (width + gap) + gap, rows * (height + gap) + gap, 1);
    console.log(`${lang} ${device}: ${slides.length}`);
  }
}
rmSync(work, { recursive: true });
