// The App Store pictures: one thing Duolo does on each, told with the app's own pieces (ui.mjs) drawn large, with no device
// around them. Each has three layouts, in points: "tall" for an iPhone (440 × 956, the headline above 236), "small" for the
// outer screen of iPhone Duo (466 × 678, above 160), and "wide" for its inner screen and the iPad (951 × 669, left of 440).
import { COPY } from "./copy.mjs";
import { glyph, icon, screens } from "./ui.mjs";

const INK = "#07150D";
const AGENTS = ["claude", "codex", "gemini", "cursor-cli", "copilot", "opencode", "qwen"];
const WAVE = [10, 18, 30, 22, 44, 70, 52, 88, 116, 84, 60, 98, 132, 104, 72, 46, 80, 120, 92, 58, 76, 42, 28, 50, 34, 18, 26, 12];

/** @param device whose words to use where they differ: "ipad" has its own */
export function posters(lang, layout, device) {
  const { t, d, parts, padScreen, foldScreens } = screens(lang);
  const { agent, says, row, prompt, finding, deliver, run, disc, diff, MARK } = parts;
  const p = { ...COPY[lang].posters, ...COPY[lang].posters[device] };
  /** A piece at a place; `zoom` draws it smaller. */
  const at = (style, body, cls = "", zoom = 1) => `<div class="ui at ${cls}" style="${style}">${zoom === 1 ? body : `<div style="zoom:${zoom}">${body}</div>`}</div>`;
  /** Lines from one piece to the next, behind the pieces. */
  const wire = (path, color = INK) => `<svg class="wire" width="951" height="956" fill="none" stroke="${color}" stroke-width="2.500" stroke-linecap="round" stroke-dasharray="1 8"><path d="${path}"/></svg>`;
  const face = (name, size) => `<span class="face" style="width:${size}px;height:${size}px">${agent(name, size * 0.54)}</span>`;
  const line = (kind, number, code) => `<div class="${kind}"><i>${number}</i><u>${{ a: "+", r: "−" }[kind] ?? ""}</u><span>${code}</span></div>`;

  // ---- hero ----
  // The logo is the two of you: the computer fills one circle, the phone is the other.
  const logo = (style, size) => `<div class="logo" style="${style}">${glyph(size, INK)}</div>`;
  const term = (style) => at(style, `<div>${icon("device-desktop", 24, "color:#07C160")}</div><p><b>●</b> Read src/orders/list.ts</p><p><b>●</b> Edit src/orders/export.ts</p><p><b>●</b> Bash pnpm test</p><p class="ok">✓ ${p.passed}</p>`, "term");
  const wanted = (style, cls = "") => at(style, d.wantCsv, `mine ${cls}`);
  const reply = (style) => at(style, `<div class="from">${glyph(20, "#07C160")}<b>Duolo Bot</b></div>${says(p.started)}`, "piece reply");
  const agents = (style, size) => `<div class="agents" style="${style}">${AGENTS.map((name) => face(name, size)).join("")}</div>`;

  // ---- ask ----
  const note = (style) => at(style, `<span class="app">${glyph(28, "#07C160")}</span><div><b>${d.csv}</b><p>${t("mobile.prompt.title", { agent: "Claude" })}</p></div><small>${p.now}</small>`, "piece note");
  const question = (style) => at(style, `${prompt}<i class="tap"></i>`, "piece question");
  const went = (style) => at(style, `${MARK.pass}<p>${p.goesOn}</p>`, "piece went");

  // ---- bot ----
  const bot = (style, size) => `<div class="bot" style="width:${size}px;height:${size}px;${style}">${glyph((size * 2) / 3, "#07C160")}</div>`;
  const job = (style, who, name, agentName, mark) => at(style, `${face(who, 48)}<div><b>${name}</b><p>${agentName}</p></div>${mark}`, "piece job");
  const jobs = (first, second) => job(first, "claude", p.api, "Claude Code", MARK.review) + job(second, "codex", p.screen, "Codex", MARK.write);
  const plan = (style) => at(style, says(d.botPlan), "piece said");

  // ---- tasks ----
  const group = (mark, count, name, rows) => `<div class="group"><div class="gh"><b style="color:${mark}">${count}</b>${name}</div>${rows}</div>`;
  const groups = (style) => at(style, `${group("#D29922", 3, t("mobile.filter.attention"), row("claude", d.csv, "shop", `feat/order-csv ${diff(96, 4)}`, "ask") + row("codex", d.deps, "shop", `chore/deps ${diff(128, 94)}`, "two") + row("claude", d.images, "media", "feat/images", "bad"))}
    ${group("#4493F8", 2, t("mobile.filter.active"), row("claude", d.sidebar, "web", "feat/sidebar", "review") + row("codex", d.login, "shop", `fix/login-redirect ${diff(42, 8)}`, "write"))}
    ${group("#2EA043", 3, t("mobile.filter.done"), row("claude", d.pay, "shop", `refactor/payment ${diff(210, 187)}`, "pass") + row("claude", d.search, "web", `feat/highlight ${diff(37, 5)}`, "done") + row("codex", d.old, "web", "chore/tracking", "done"))}`, "groups");

  // ---- review ----
  const pair = (style, zoom) => at(style, `<div class="two"><svg width="400" height="248"><circle cx="276" cy="124" r="108" fill="#F7FBF8" stroke="${INK}" stroke-width="16"/><circle cx="116" cy="124" r="116" fill="${INK}"/></svg>
    <div class="who-writes">${agent("codex", 54)}<b>Codex</b><p>${p.writes}</p></div><div class="who-reviews">${agent("claude", 54)}<b>Claude</b><p>${p.reviews}</p></div></div>`, "", zoom);
  const rounds = (style) => at(style, `<div class="rounds"><span>${t("review.round", { n: 1 })}${disc("#F85149", "5", 21)}</span><i></i><span class="on">${t("review.round", { n: 2 })}${disc("#F85149", "2", 21)}</span><i></i><span class="next">${t("review.round", { n: 3 })}</span></div>`);
  const decide = (style) => at(style, `<h5 class="amber">${t("review.toDecide")} <span>1</span></h5>${finding}`, "piece decide");

  // ---- deliver ----
  const code = [
    line("", 11, `<s>export async function</s> exportOrders(`),
    line("r", 12, "  orders: Order[],"),
    line("a", 12, "  filters: OrderFilters,"),
    line("a", 13, "  out: Writable,"),
    line("", 14, ") {"),
    line("r", 15, "  <s>return</s> orders.map(toCsvRow);"),
    line("a", 15, "  <s>const</s> { from, to } = filters;"),
    line("a", 16, "  <s>for await</s> (<s>const</s> order"),
    line("a", 17, "    <s>of</s> findOrders({ from, to })) {"),
    line("a", 18, "    out.write(toCsvRow(order));"),
    line("a", 19, "  }"),
    line("", 20, "}"),
  ];
  const patch = (style, count = code.length) => at(style, `<div class="fh">${icon("diff", 18, "color:#A3A3A3")}<b>src/api.ts</b>${diff(18, 4)}</div><div class="code">${code.slice(0, count).join("")}</div>`, "piece patch");
  const files = (style) => at(style, `<div class="fl"><b>export.ts</b>${diff(64, 0)}</div><div class="fl"><b>csv.ts</b>${diff(3, 2)}</div><div class="fl"><b>README.md</b>${diff(6, 1)}</div>`, "piece files");
  const send = (style) => at(style, deliver(d.files6, 91, 48), "piece send");

  // ---- voice ----
  const sound = (style, scale) => `<div class="sound" style="${style}">${WAVE.map((h) => `<i style="height:${h * scale}px"></i>`).join("")}</div>`;
  const heard = (style) => `<p class="heard" style="${style}">${d.said}<i class="caret"></i></p>`;
  const talkbar = (style, zoom) => at(style, `<div class="talkbar"><span>${icon("x", 26)}</span><a>${icon("arrow-up", 42)}</a><span>${icon("pencil", 26)}</span></div>`, "", zoom);

  // ---- schedule ----
  const ticks = Array.from({ length: 48 }, (_, i) => {
    const a = (i / 48) * 2 * Math.PI;
    const [x, y] = [Math.sin(a), -Math.cos(a)];
    const inner = i % 12 === 0 ? 128 : i % 2 ? 142 : 137;
    return `<path d="M${170 + x * inner} ${170 + y * inner}L${170 + x * 148} ${170 + y * 148}"/>`;
  }).join("");
  const stop = (hour, color) => {
    const a = (hour / 24) * 2 * Math.PI;
    return `<circle cx="${170 + Math.sin(a) * 96}" cy="${170 - Math.cos(a) * 96}" r="11" fill="${color}"/>`;
  };
  const dial = (style, zoom) => at(style, `<div class="dial"><svg width="340" height="340" fill="none"><circle cx="170" cy="170" r="168" fill="${INK}"/><g stroke="#E4E4E4" stroke-opacity=".5" stroke-width="2" stroke-linecap="round">${ticks}</g><circle cx="170" cy="170" r="96" stroke="#E4E4E4" stroke-opacity=".16" stroke-width="2"/>${stop(2, "#D29922")}${stop(9, "#07C160")}<g fill="#A3A3A3" font-family="Mona Sans" font-size="14" font-weight="600" text-anchor="middle"><text x="170" y="57">0</text><text x="291" y="175">6</text><text x="170" y="293">12</text><text x="50" y="175">18</text></g></svg><div><b>9:00</b><p>${d.audit}</p></div></div>`, "", zoom);
  const slots = (first, second) =>
    at(first, run("02:00", t("automation.result.attention"), "#D29922", `<b>${d.tests}</b><br>${d.testsBad}`), "slot") +
    at(second, run("09:00", t("automation.result.ok"), "#2EA043", `<b>${d.audit}</b><br>${d.auditOk}`), "slot");

  // ---- private ----
  const end = (style, ic, name) => at(style, `<div class="place">${icon(ic, 19)}${name}</div>${says(d.csvDone)}`, "piece end");
  const ends = (first, second) => end(first, "device-desktop", p.computer) + end(second, "device-mobile", p.phone);
  const sealed = (style) => at(style, `<code>9f3ac81e77b0d24a5c6ee1097d3bf258a4c0<br>e1d85b27f6903ca84be25f70d91c6ab3e842<br>70cb4f9ad1358e62b7f00c9d4ea1863f52db</code><p>${p.relay}</p>`, "sealed");

  return {
    tall: () => ({
      hero: `${logo("left:-76px;top:196px", 640)}${term("left:40px;top:402px")}${wanted("right:20px;top:640px;width:318px")}${reply("left:20px;top:738px;width:330px")}${agents("left:20px;right:20px;top:886px", 46)}`,
      ask: `${wire("M220 330V420M220 740V830")}${note("left:20px;right:20px;top:246px")}${question("left:20px;right:20px;top:404px")}${went("left:20px;right:20px;top:812px")}`,
      bot: `${wire("M220 340V452M196 520C110 540 110 560 110 604M244 520C330 540 330 590 330 700")}${wanted("right:20px;top:250px;width:346px", "large")}${bot("left:172px;top:438px", 96)}${jobs("left:20px;top:596px;width:300px", "right:20px;top:692px;width:300px")}${plan("left:20px;right:20px;top:806px")}`,
      tasks: groups("left:20px;right:20px;top:226px"),
      review: `${pair("left:20px;top:286px")}${rounds("left:20px;right:20px;top:590px")}${decide("left:20px;right:20px;top:664px")}`,
      deliver: `${patch("left:20px;top:246px;width:470px")}${files("left:20px;right:20px;top:684px")}${send("left:10px;right:10px;top:850px")}`,
      voice: `${sound("left:-6px;right:-6px;top:262px;height:200px", 1.35)}${heard("left:28px;right:28px;top:500px")}${talkbar("left:28px;right:28px;top:778px")}`,
      schedule: `${dial("left:50px;top:246px")}${slots("left:20px;right:20px;top:616px", "left:20px;right:20px;top:760px")}`,
      private: `${wire("M220 340V500M220 630V730", "#07C160")}${ends("left:20px;right:20px;top:266px", "left:20px;right:20px;top:712px")}${sealed("left:0;right:0;top:488px")}`,
    }),
    small: () => ({
      hero: `${logo("left:-72px;top:120px", 580)}${term("left:36px;top:262px")}${wanted("right:20px;top:452px;width:318px")}${reply("left:20px;top:546px;width:330px")}`,
      ask: `${wire("M233 480V580")}${question("left:20px;right:20px;top:164px")}${went("left:20px;right:20px;top:562px")}`,
      bot: `${wire("M233 220V300M210 330C110 345 110 370 110 400M256 330C356 345 356 400 356 470")}${wanted("right:20px;top:166px;width:346px", "large")}${bot("left:197px;top:278px", 72)}${jobs("left:20px;top:378px;width:290px", "right:20px;top:466px;width:290px")}${plan("left:20px;right:20px;top:566px")}`,
      tasks: groups("left:20px;right:20px;top:160px"),
      review: `${pair("left:73px;top:158px", 0.8)}${rounds("left:20px;right:20px;top:376px")}${decide("left:20px;right:20px;top:438px")}`,
      deliver: `${patch("left:20px;top:166px;width:490px", 11)}${send("left:20px;right:20px;top:580px")}`,
      voice: `${sound("left:-6px;right:-6px;top:166px;height:130px", 0.95)}${heard("left:30px;right:30px;top:318px;font-size:29px")}${talkbar("left:30px;right:30px;top:536px", 0.85)}`,
      schedule: `${dial("left:138px;top:150px", 0.56)}${slots("left:20px;right:20px;top:360px", "left:20px;right:20px;top:506px")}`,
      private: `${wire("M233 220V340M233 450V520", "#07C160")}${ends("left:20px;right:20px;top:160px", "left:20px;right:20px;top:512px")}${sealed("left:0;right:0;top:338px")}`,
    }),
    wide: () => ({
      hero: `${logo("left:440px;top:-6px", 680)}${term("left:505px;top:160px")}${wanted("right:44px;top:396px;width:330px")}${reply("left:450px;top:496px;width:340px")}${agents("left:48px;top:556px;width:346px", 42)}`,
      layout: `<div class="bare" style="left:48px;top:150px"><div style="zoom:.6214">${padScreen}</div></div>`,
      fold: `<div class="bare closed-one" style="left:48px;top:176px"><div style="zoom:.62">${foldScreens.closed}</div></div><div class="bare" style="left:357px;top:176px"><div style="zoom:.5740">${foldScreens.open}</div></div>`,
      ask: `${wire("M690 120V190M690 510V590")}${note("left:470px;right:48px;top:48px")}${question("left:470px;right:48px;top:172px")}${went("left:470px;right:48px;top:556px")}`,
      bot: `${wire("M690 120V200M666 262C560 282 560 310 560 340M714 262C830 282 830 340 830 440")}${wanted("right:48px;top:48px;width:346px", "large")}${bot("left:642px;top:180px", 96)}${jobs("left:450px;top:332px;width:300px", "right:48px;top:428px;width:300px")}${plan("left:450px;right:48px;top:534px")}`,
      review: `${pair("left:476px;top:40px")}${rounds("left:450px;right:48px;top:326px")}${decide("left:450px;right:48px;top:400px")}`,
      deliver: `${patch("left:450px;top:72px;width:540px")}${send("left:450px;right:48px;top:514px")}`,
      voice: `${sound("left:450px;right:-6px;top:72px;height:190px", 1.35)}${heard("left:450px;right:48px;top:296px;font-size:31px")}${talkbar("left:450px;right:48px;top:500px")}`,
      keys: `<div class="keys">${COPY[lang].keys.map(([keys, name]) => `<div><span>${keys.split(" ").map((key) => `<kbd>${key}</kbd>`).join("")}</span>${name}</div>`).join("")}</div>`,
      schedule: `${dial("left:536px;top:36px", 0.84)}${slots("left:450px;right:48px;top:346px", "left:450px;right:48px;top:490px")}`,
      private: `${wire("M700 150V290M700 380V480", "#07C160")}${ends("left:450px;right:48px;top:66px", "left:450px;right:48px;top:466px")}${sealed("left:450px;right:0;top:268px;border-radius:28px 0 0 28px")}`,
    }),
  }[layout]();
}

export const POSTER_CSS = `
.at{position:absolute!important;z-index:3;overflow:visible!important;background:none!important}
.at.piece{background:#1A1A1A!important;border-radius:28px;box-shadow:0 22px 50px rgba(0,0,0,.34),inset 0 0 0 1px rgba(255,255,255,.07)}
.at.mine{background:#F7FBF8!important;color:#0C1A12!important;border-radius:26px 26px 8px 26px;padding:16px 20px;font-size:19px;font-weight:600;line-height:1.4;box-shadow:0 18px 40px rgba(0,0,0,.28)}.at.mine.large{font-size:21px;padding:18px 22px}
.wire{position:absolute;left:0;top:0;z-index:2}
.face{display:inline-flex;align-items:center;justify-content:center;border-radius:50%;background:#2B2B2B;flex:none}.face .ic{color:#F1F1F1!important}.face .ic:has(svg){line-height:0}
.logo{position:absolute}.term{z-index:2!important;width:320px;font:400 16.500px/1.3 "SF Mono",Menlo,monospace!important}.term p{margin-top:13px!important;color:#DDE8E1;white-space:nowrap}.term p b{color:#07C160;font-weight:400}.term .ok{color:#07C160}
.from{display:flex;align-items:center;gap:8px;margin-bottom:6px;font-size:15px}.reply{padding:16px 20px;font-size:17px}
.agents{position:absolute;display:flex;justify-content:space-between;z-index:3}.agents .face{background:${INK}}
.note{display:flex;align-items:center;gap:14px;padding:16px 18px}.note>div{flex:1}.note b{font-size:18px}.note p{color:#C9C9C9;font-size:16px}.note small{align-self:flex-start;margin-top:3px}.app{width:50px;height:50px;border-radius:13px;background:#0B0F0D;display:flex;align-items:center;justify-content:center;box-shadow:inset 0 0 0 1px #333}
.question .prompt{background:none;padding:24px 22px 24px;gap:12px}.question .prompt .who{font-size:18px}.question .prompt code{font-size:18px}.question .btn{height:58px;border-radius:29px;font-size:17.500px}.question .prompt small{font-size:15px}
.tap{position:absolute;z-index:5;right:64px;top:128px;width:76px;height:76px;border-radius:50%;background:rgba(255,255,255,.34);box-shadow:0 0 0 2.500px rgba(255,255,255,.9),0 0 0 16px rgba(255,255,255,.14),0 10px 24px rgba(0,0,0,.3)}
.went{display:flex;align-items:center;gap:13px;padding:20px 20px;font-size:17px}.went p{flex:1}.went .ic{transform:scale(1.25)}
.bot{position:absolute;z-index:3;border-radius:50%;background:${INK};display:flex;align-items:center;justify-content:center;box-shadow:0 0 0 12px rgba(7,21,13,.14)}
.job{display:flex;align-items:center;gap:13px;padding:14px 18px 14px 14px}.job>div{flex:1;min-width:0}.job b{font-size:18px;white-space:nowrap}.job p{color:#A3A3A3;font-size:14.500px}.said{padding:18px 22px;font-size:17px}
.groups{display:flex;flex-direction:column;gap:11px}.group{background:#1A1A1A;border-radius:28px;padding:10px 4px 6px;box-shadow:0 20px 44px rgba(0,0,0,.26),inset 0 0 0 1px rgba(255,255,255,.07)}.gh{display:flex;align-items:baseline;gap:10px;padding:2px 18px 0;font-size:16px;font-weight:600}.gh b{font-size:34px;font-weight:800;font-stretch:112%;line-height:1.15}.group .row:last-child{border:0}.group .row .t b{font-size:17px}.group .tag{background:#2C2C2C}
.two{position:relative;width:400px;height:248px}.who-writes,.who-reviews{position:absolute;width:130px;text-align:center;display:flex;flex-direction:column;align-items:center;top:61px}.who-writes b,.who-reviews b{font-size:20px;margin-top:10px}.who-writes p,.who-reviews p{font-size:15px;color:#A3A3A3}.who-writes{left:51px}.who-writes .ic{color:#F1F1F1!important}.who-reviews{left:227px;color:#0C1A12}.who-reviews p{color:#4A5A51!important}
.rounds{display:flex;align-items:center;gap:8px}.rounds span{display:flex;align-items:center;gap:8px;height:44px;padding:0 13px;border-radius:22px;background:rgba(7,21,13,.16);color:${INK};font-weight:600;font-size:15px;white-space:nowrap}.rounds .on{background:${INK};color:#F1F1F1}.rounds .next{background:none;box-shadow:inset 0 0 0 2px rgba(7,21,13,.3)}.rounds>i{flex:1;height:2.500px;border-radius:2px;background:rgba(7,21,13,.35)}
.decide{padding:20px 22px 22px}.decide h5{margin:0 0 10px!important;font-size:16px}.decide .finding p{font-size:19px;font-weight:600}.decide .finding small{font-size:15.500px}.decide .pill{height:46px;border-radius:23px;padding:0 22px;font-size:16px}
.patch{overflow:hidden!important;padding-bottom:12px}.fh{display:flex;align-items:center;gap:9px;padding:17px 20px 13px;border-bottom:1px solid #2A2A2A;font-size:16px}.code{font:400 15px/1 "SF Mono",Menlo,monospace;padding-top:9px}.code div{display:flex;align-items:center;height:29px;white-space:pre}.code span{white-space:pre}.code div>i{width:42px;text-align:right;color:#6A6A6A;font-size:13px}.code u{width:26px;text-align:center;text-decoration:none}.code s{text-decoration:none;color:#AB7DF8}.code .a{background:rgba(46,160,67,.2)}.code .a u{color:#3FB950}.code .r{background:rgba(248,81,73,.17)}.code .r u{color:#F85149}
.files{padding:6px 20px}.fl{display:flex;gap:9px;align-items:center;height:46px;border-bottom:1px solid #2A2A2A}.fl:last-child{border:0}.fl b:first-child{flex:1;font-size:16px}
.send .deliver{height:76px;border-radius:26px;background:none;box-shadow:none;padding:0 22px;font-size:18px}.send .deliver a{height:44px;border-radius:22px;padding:0 20px;font-size:17px;background:#07C160;color:#04210F}.at.send{border-radius:26px}
.sound{position:absolute;display:flex;align-items:center;justify-content:space-between;z-index:2}.sound i{width:9px;border-radius:5px;background:#07C160}
.heard{position:absolute;z-index:3;margin:0;font-weight:600;font-size:33px;line-height:1.36;color:#F1FBF5;text-wrap:pretty}.cjk .heard{font-size:35px;line-height:1.46}
.talkbar{display:flex;align-items:center;justify-content:space-between}.talkbar span{width:68px;height:68px;border-radius:50%;background:rgba(241,251,245,.1);display:flex;align-items:center;justify-content:center}.talkbar a{width:112px;height:112px;border-radius:50%;background:#07C160;color:#04210F;display:flex;align-items:center;justify-content:center;box-shadow:0 0 0 18px rgba(7,193,96,.16),0 0 0 40px rgba(7,193,96,.08)}
.dial{position:relative;width:340px;height:340px;filter:drop-shadow(0 24px 36px rgba(0,0,0,.22))}.dial div{position:absolute;inset:0;display:flex;flex-direction:column;align-items:center;justify-content:center}.dial div b{font-size:54px;font-weight:800;font-stretch:112%;line-height:1}.dial div p{color:#A3A3A3;font-size:16px;margin-top:8px}
.slot .run{background:#1A1A1A;border-radius:26px;padding:18px 20px;box-shadow:0 20px 44px rgba(0,0,0,.28),inset 0 0 0 1px rgba(255,255,255,.07)}.slot .run p{font-size:16px}.slot .run p b{font-size:18px}
.end{padding:20px 22px}.place{display:flex;align-items:center;gap:9px;color:#A3A3A3;font-size:15px;margin-bottom:9px}.end .says{font-size:19px}.sealed{background:#07C160!important;color:#04210F!important;padding:18px 0 16px;text-align:center!important}.sealed code{font-size:18.500px;line-height:1.5;opacity:.72;white-space:nowrap;display:block}.sealed p{font-weight:600;font-size:17px;margin-top:9px}
.bare{position:absolute;z-index:3;border-radius:30px;overflow:hidden;box-shadow:0 30px 70px rgba(0,0,0,.34),0 0 0 1px rgba(255,255,255,.1)}.bare .pad-ui{height:840px}.bare .pad-ui .padfoot{bottom:26px}.bare.closed-one{border-radius:6px 37px 37px 6px}
.keys{position:absolute;z-index:3;left:470px;right:48px;top:62px;display:flex;flex-direction:column;gap:22px}.keys div{display:flex;align-items:center;gap:22px;font-size:25px;font-weight:600}.keys span{display:flex;gap:11px;width:262px;justify-content:flex-end}
kbd{font:600 29px "Mona Sans",sans-serif;height:86px;min-width:86px;padding:0 24px;border-radius:22px;background:#1A1A1A;color:#F1F1F1;display:flex;align-items:center;justify-content:center;box-shadow:inset 0 0 0 1px rgba(255,255,255,.1),0 8px 0 #07150D,0 22px 34px rgba(0,0,0,.26)}
`;
