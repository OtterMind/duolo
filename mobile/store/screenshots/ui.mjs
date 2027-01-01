// The app's screens drawn in HTML, in the app's own font, icons, colors (mobile/ios/Duolo/Theme.swift) and words
// (locales/*.json). Sizes are the app's points: a phone is 440 × 956, an iPad 1376 × 1032, an iPhone Duo
// 466 × 678 closed and 951 × 669 open.
import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { COPY, LANGS } from "./copy.mjs";

const root = fileURLToPath(new URL("../../..", import.meta.url));
const assets = `${root}/mobile/ios/Duolo/Assets.xcassets`;
const svg = (folder, name) => {
  const dir = `${assets}/${folder}/${name}.imageset`;
  return readFileSync(`${dir}/${readdirSync(dir).find((file) => file.endsWith(".svg"))}`, "utf8").replace(/ (width|height)="\d+"/g, "");
};
const cache = new Map();
export const icon = (name, size = 18, style = "") => {
  if (!cache.has(name)) cache.set(name, svg("Icons", name).replaceAll("#000", "currentColor").replace("<svg", '<svg fill="currentColor"'));
  return `<i class="ic" style="width:${size}px;height:${size}px;${style}">${cache.get(name)}</i>`;
};
const agent = (name, size = 15) => `<i class="ic" style="width:${size}px;height:${size}px;color:${name === "claude" ? "#D97757" : "#A3A3A3"}">${svg("Agents", `agent-${name}`).replace(/ (fill|style)="[^"]*"/g, "").replace("<svg", '<svg fill="currentColor"')}</i>`;
export const glyph = (size, color) =>
  `<svg width="${size}" height="${size}" viewBox="0 0 63.02 63.02" style="display:block;color:${color}"><circle cx="23.92" cy="31.51" r="23.92" fill="currentColor"/><circle cx="39.1" cy="31.51" r="21.16" fill="none" stroke="currentColor" stroke-width="5.52"/></svg>`;

export function screens(lang) {
  const words = JSON.parse(readFileSync(`${root}/locales/${LANGS[lang].locale}.json`, "utf8"));
  const t = (key, vars = {}) => {
    if (!(key in words)) throw new Error(`No ${key} in locales/${LANGS[lang].locale}.json`);
    return words[key].replace(/\{(\w+)(?:\|(\w+)\|(\w+))?\}/g, (_, name, one, other) => (one ? (vars[name] === 1 ? one : other) : (vars[name] ?? "")));
  };
  const d = COPY[lang].demo;

  // ---- Pieces ----
  const spinner = (color, size = 18) =>
    `<svg width="${size}" height="${size}" viewBox="0 0 18 18" fill="none"><circle cx="9" cy="9" r="7.6" stroke="${color}" stroke-opacity=".3" stroke-width="2"/><path d="M9 1.4a7.6 7.6 0 0 1 5.4 13" stroke="${color}" stroke-width="2" stroke-linecap="round"/></svg>`;
  const disc = (color, inner, size = 20) => `<span class="disc" style="background:${color};width:${size}px;height:${size}px;font-size:${size * 0.6}px">${inner}</span>`;
  const MARK = {
    ask: disc("#D29922", "!"),
    bad: disc("#F85149", icon("x", 13)),
    two: disc("#F85149", "2"),
    write: spinner("#4493F8", 20),
    review: spinner("#AB7DF8", 20),
    pass: `<span style="color:#2EA043">${icon("check-circle-fill", 20)}</span>`,
    done: `<span style="color:#9198A1">${icon("check-circle", 20)}</span>`,
  };
  const diff = (a, r) => `<b class="add">+${a}</b> <b class="del">−${r}</b>`;
  const tag = (name) => `<span class="tag">${name}</span>`;
  const bubble = (text) => `<div class="bubble">${text}</div>`;
  const says = (text) => `<p class="says">${text}</p>`;
  const steps = (text) => `<div class="steps">${text} ${icon("chevron-right", 13)}</div>`;
  const status = `<div class="status"><b>9:41</b><span class="island"></span><span class="sys">
    <svg width="19" height="12" viewBox="0 0 19 12" fill="currentColor"><rect y="8" width="3.4" height="4" rx="1"/><rect x="5.2" y="5.4" width="3.4" height="6.6" rx="1"/><rect x="10.4" y="2.7" width="3.4" height="9.3" rx="1"/><rect x="15.6" width="3.4" height="12" rx="1"/></svg>
    <svg width="17" height="12" viewBox="0 0 17 12" fill="currentColor"><path d="M8.5 2.4c2.3 0 4.4.9 6 2.4.1.1.3.1.4 0l1.2-1.2c.1-.1.1-.3 0-.5a11 11 0 0 0-15.2 0c-.1.2-.1.4 0 .5l1.2 1.2c.1.1.3.1.4 0a8.700 8.700 0 0 1 6-2.400zm0 3.900c1.300 0 2.500.5 3.400 1.300.1.1.3.1.500 0l1.200-1.200c.1-.1.1-.3 0-.500a7.400 7.400 0 0 0-10.200 0c-.1.200-.1.400 0 .500l1.200 1.200c.2.1.400.1.500 0 .9-.8 2.100-1.300 3.400-1.300zm2.300 2.800c.1.100.1.300 0 .400L8.700 11.700c-.1.100-.300.100-.400 0L6.200 9.500c-.1-.1-.1-.300 0-.400a3.500 3.500 0 0 1 4.600 0z"/></svg>
    <svg width="27" height="13" viewBox="0 0 27 13" fill="none"><rect x=".5" y=".5" width="23" height="12" rx="3.8" stroke="currentColor" stroke-opacity=".4"/><rect x="2" y="2" width="20" height="9" rx="2.500" fill="currentColor"/><path d="M25 4.500v4c.8-.3 1.300-1.100 1.300-2s-.5-1.700-1.300-2z" fill="currentColor" fill-opacity=".5"/></svg></span></div>`;
  const input = (hint = t("bot.placeholder")) => `<div class="input">${icon("apps", 18, "color:#A3A3A3")}<span>${hint}</span>${icon("mic", 21)}</div>`;
  const moreHint = t("mobile.hint.more", { icon: icon("apps", 15, "vertical-align:-2px") });
  const title = (name, right = "", left = icon("chevron-left", 19)) => `<div class="head"><span>${left}</span><b>${name}</b><span class="r">${right}${icon("kebab-horizontal", 19)}</span></div>`;
  const prompt = `<div class="prompt"><div class="who">${disc("#D29922", "!", 20)} ${t("mobile.prompt.title", { agent: "Claude" })}</div>
    <code>pnpm test --filter orders</code><small>${d.proceed}</small>
    <a class="btn go">${d.yes}</a><a class="btn">${d.always}</a><a class="btn">${d.no}</a></div>`;
  const row = (who, name, project, sub, mark, on) =>
    `<div class="row${on ? " on" : ""}"><div><div class="t">${agent(who)}<b>${name}</b>${tag(project)}</div><div class="s">${sub}</div></div>${MARK[mark]}</div>`;
  const list = (on) => `
    <h6>${t("mobile.filter.attention")} · 3</h6>
    ${row("claude", d.csv, "shop", `feat/order-csv ${diff(96, 4)}`, "ask", on === "csv")}
    ${row("codex", d.deps, "shop", `chore/deps ${diff(128, 94)}`, "two", on === "deps")}
    ${row("claude", d.images, "media", "feat/images", "bad")}
    <h6>${t("mobile.filter.active")} · 2</h6>
    ${row("claude", d.sidebar, "web", "feat/sidebar", "review")}
    ${row("codex", d.login, "shop", `fix/login-redirect ${diff(42, 8)}`, "write", on === "login")}
    <h6>${t("mobile.filter.done")} · 3</h6>
    ${row("claude", d.pay, "shop", `refactor/payment ${diff(210, 187)}`, "pass")}
    ${row("claude", d.search, "web", `feat/highlight ${diff(37, 5)}`, "done")}
    ${row("codex", d.old, "web", "chore/tracking", "done")}`;
  const listHead = `<div class="listhead"><b>${t("mobile.filter.all")}</b>${icon("chevron-down", 14, "color:#A3A3A3")}<span></span>${icon("search", 19)}${icon("plus", 20)}</div>`;
  const finding = `<div class="finding"><p>${d.f2}</p><code>P1 pnpm-lock.yaml #2</code><small>${t("review.declined", { agent: "Codex", note: d.f2note })}</small>
    <div class="pair"><a class="pill">${t("review.accept")}</a><a class="pill">${t("review.insist")}</a></div></div>`;
  const deliver = (files, a, r) => `<div class="deliver">${icon("diff", 16, "color:#A3A3A3")}<span>${files} ${diff(a, r)}</span><a>${t("mobile.nextStep.prShort")}</a>${icon("x", 14, "color:#A3A3A3")}</div>`;
  const run = (time, label, color, text) => `<div class="run"><div><span>${time}</span><em style="color:${color};background:${color}26">${label}</em></div><p>${text}</p></div>`;

  // ---- An iPad's screens ----
  const side = (on, task) => {
    const item = (id, ic, name, extra = "") => `<div class="item${on === id ? " on" : ""}">${ic}<b>${name}</b>${extra}</div>`;
    return `<div class="side"><div class="first">${item("bot", glyph(24, on === "bot" ? "#07C160" : "#A3A3A3"), "Duolo Bot", '<em class="badge">2</em>')}${icon("sidebar-collapse", 18)}</div>
      ${item("clock", icon("clock", 22), t("automation.title"), '<em class="dot"></em>')}${item("chart", icon("chart", 22), t("tokens.title"))}${item("gear", icon("gear", 22), t("settings.title"))}
      <div class="rule"></div>${listHead}<div class="list">${list(task)}</div></div>`;
  };
  const padStatus = `<div class="padstatus"><b>9:41</b><b>${d.day}</b><span class="sys">${status.match(/<svg width="17"[\s\S]*?<\/svg>/)[0]}<b>100%</b>${status.match(/<svg width="27"[\s\S]*?<\/svg>/)[0]}</span></div>`;
  const pad = (left, body) => `<div class="ui pad-ui">${padStatus}<div class="cols">${left}<div class="pane">${body}</div></div></div>`;
  const noBack = (name, right = "") => title(name, right, "");
  const depsTalk = `<div class="talk">${bubble(d.wantDeps)}${steps(d.ran)}${says(d.depsDone)}<ul>${d.depsList.map((x) => `<li>${x}</li>`).join("")}</ul><div class="found">${disc("#F85149", "2", 17)} Claude · ${t("review.metaIssues", { n: 2 })}</div>${bubble(d.fixCi)}${steps(d.edited)}${says(d.ciDone)}</div>`;
  const padScreen = pad(side(null, "deps"), `${noBack(d.deps, MARK.two)}${depsTalk}<div class="padfoot">${deliver(d.files3, 128, 94)}${input(moreHint)}</div>`);

  // ---- An iPhone Duo's screens: the status is at the right, beside the page, and the page keeps clear of it ----
  const duoStatus = `<div class="duostatus"><b>9:41</b><svg width="42" height="42" viewBox="0 0 42 42" fill="none"><path d="M5.6 31.500a19 19 0 1 1 30.800 0" stroke="currentColor" stroke-width="3.200" stroke-linecap="round"/><g fill="currentColor" fill-opacity=".4"><circle cx="11" cy="37" r="2"/><circle cx="17.500" cy="39.800" r="2"/><circle cx="24.500" cy="39.800" r="2"/><circle cx="31" cy="37" r="2"/></g></svg>${status.match(/<svg width="17"[\s\S]*?<\/svg>/)[0]}</div><div class="bar"></div>`;
  const closed = (body) => `<div class="ui duo-ui closed">${duoStatus}<div class="in">${body}</div></div>`;
  const open = (left, body) => `<div class="ui duo-ui open">${duoStatus}<div class="cols">${left}<div class="pane">${body}</div></div></div>`;
  const shortDeps = `${bubble(d.wantDeps)}${steps(d.ran)}${says(d.depsDone)}<div class="found">${disc("#F85149", "2", 17)} Claude · ${t("review.metaIssues", { n: 2 })}</div>`;
  const draft = `<div class="input typing">${icon("apps", 18, "color:#A3A3A3")}<span>${d.said.slice(0, LANGS[lang].cjk ? 11 : 20)}<i class="caret"></i></span><a>${icon("arrow-up", 18)}</a></div>`;
  const foldScreens = {
    closed: closed(`${title(d.deps, MARK.two)}<div class="chat">${shortDeps}</div><div class="foot">${draft}</div>`),
    open: open(side(null, "deps"), `${noBack(d.deps, MARK.two)}<div class="talk">${shortDeps}</div><div class="padfoot">${draft}</div>`),
  };
  return { t, d, parts: { agent, says, row, prompt, finding, deliver, run, disc, diff, MARK }, padScreen, foldScreens };
}

export const UI_CSS = `
.ui,.ui *{box-sizing:border-box;margin:0}
.ui{font:400 16px/1.4 "Mona Sans","PingFang SC",sans-serif;color:#E4E4E4;background:#161616;position:relative;overflow:hidden;text-align:left;letter-spacing:0}
.ui i,.ui em{font-style:normal}.ui small{font-size:13px;color:#A3A3A3}.ui b{font-weight:600}.ui code{font:400 15px "SF Mono",Menlo,monospace;font-variant-ligatures:none}
.ic{display:inline-block;flex:none;line-height:0}.ic svg{width:100%;height:100%;display:block}
.disc{display:inline-flex;align-items:center;justify-content:center;border-radius:50%;color:#161616;font-weight:700;flex:none;line-height:1}
.add{color:#2EA043}.del{color:#F85149}.ui .add,.ui .del{font-weight:500}
.sys{display:inline-flex;gap:6px;align-items:center}
.head{display:grid;grid-template-columns:90px 1fr 90px;align-items:center;text-align:center;padding:4px 18px;height:50px}.head>span:first-child{text-align:left}.head b{font-size:16.500px;white-space:nowrap}.head .r{display:flex;gap:16px;justify-content:flex-end;align-items:center}
.chat{padding:18px 24px;display:flex;flex-direction:column;gap:18px}
.bubble{align-self:flex-end;background:#262626;border-radius:20px;padding:10px 16px;max-width:310px;line-height:1.42}
.says{line-height:1.55;text-wrap:pretty}.ui ul{padding:0 0 0 20px;margin:-8px 0 0;line-height:1.75}.ui p{text-wrap:pretty}.steps{color:#A3A3A3;font-size:14px;display:flex;align-items:center;gap:6px}
.foot{position:absolute;left:0;right:0;bottom:122px;padding:0 16px;display:flex;flex-direction:column;gap:14px;align-items:center}
.input{width:100%;height:52px;border-radius:26px;background:#222;display:flex;align-items:center;gap:14px;padding:0 16px 0 20px;color:#8C8C8C}.input>span{flex:1}.input>.ic:last-child{color:#E4E4E4}
.badge{background:#D29922;color:#161616;font-size:11.500px;font-weight:700;min-width:19px;height:19px;border-radius:10px;display:inline-flex;align-items:center;justify-content:center;padding:0 5px}
.dot{width:8px;height:8px;border-radius:50%;background:#D29922}
.listhead{display:flex;align-items:center;gap:8px;padding:8px 18px 4px 16px;height:46px}.listhead b{font-size:17px}.listhead span{flex:1}.listhead .ic:last-child{margin-left:12px}
.list h6{font-size:13px;font-weight:500;color:#A3A3A3;padding:14px 16px 4px}
.row{display:flex;align-items:center;gap:10px;padding:10px 0;margin:0 16px;border-bottom:.5px solid #2A2A2A}.row>div{flex:1;min-width:0}.row.on{background:#222;border-radius:10px;border-color:transparent;margin:0 8px;padding:10px 8px}
.row .t{display:flex;align-items:center;gap:6px;white-space:nowrap}.row .t b{font-size:16px;overflow:hidden;text-overflow:ellipsis}.row .s{font-size:13.500px;color:#A3A3A3;margin-top:2px;white-space:nowrap}
.tag{font-size:12px;color:#A3A3A3;background:#222;border-radius:5px;padding:1px 6px}.row.on .tag{background:#2E2E2E}
.prompt{background:#222;border-radius:26px 26px 0 0;padding:20px 20px 28px;display:flex;flex-direction:column;gap:10px}.prompt .who{display:flex;align-items:center;gap:9px;color:#D29922;font-size:15px;font-weight:500}.prompt code{margin-top:4px}.prompt small{font-size:14px;margin-bottom:6px}
.btn{height:50px;border-radius:25px;background:#2E2E2E;display:flex;align-items:center;justify-content:center;font-weight:500;white-space:nowrap}.btn.go{background:#07C160;color:#04210F}
h5{font-size:14.500px;font-weight:600;margin:24px 0 12px!important}h5 span{color:#A3A3A3;font-weight:400;margin-left:3px}.amber{color:#D29922}
.finding{display:flex;flex-direction:column;gap:6px}.finding code{font-size:13px;color:#A3A3A3}.finding small{font-size:14px;line-height:1.45}.pair{display:flex;gap:9px;margin-top:6px}.pill{background:#2E2E2E;border-radius:19px;height:38px;padding:0 17px;display:flex;align-items:center;font-size:15px;font-weight:500}
.deliver{width:100%;display:flex;align-items:center;gap:10px;height:50px;border-radius:16px;background:#1C1C1C;box-shadow:inset 0 0 0 1px #2A2A2A;padding:0 16px;font-size:15px}.deliver>span{flex:1}.deliver a{background:#E4E4E4;color:#161616;font-weight:600;font-size:14.500px;border-radius:17px;height:34px;padding:0 14px;display:flex;align-items:center;margin-right:6px}
.run{background:#222;border-radius:18px;padding:14px 16px;box-shadow:inset 0 0 0 .5px #3A3A3A}.run div{display:flex;gap:10px;align-items:center;font-size:14px;color:#A3A3A3;margin-bottom:6px}.run em{font-size:13px;font-weight:500;border-radius:7px;padding:2px 9px}.run p{line-height:1.45}
.rule{height:.5px;background:#2A2A2A;margin:20px 0}
.caret{display:inline-block;width:2px;height:1.15em;background:#07C160;vertical-align:-.2em;margin-left:2px}
.pad-ui{width:1376px;height:1032px}.padstatus{position:absolute;left:0;right:0;top:0;height:32px;display:flex;gap:12px;align-items:center;padding:0 24px;z-index:4;font-family:-apple-system,sans-serif}.padstatus b{font:600 13.500px -apple-system,"PingFang SC",sans-serif}.padstatus .sys{margin-left:auto}
.cols{display:flex;height:100%}.side{width:320px;border-right:1px solid #2A2A2A;padding-top:34px;overflow:hidden;flex:none}.side .rule{margin:8px 0 2px;height:1px}
.first{display:flex;align-items:center;gap:12px;padding-right:18px}.first .item{flex:1;margin-right:0}.item{display:flex;align-items:center;gap:12px;height:46px;margin:0 8px;padding:0 10px;border-radius:10px;color:#A3A3A3}.item b{flex:1;color:#E4E4E4;font-weight:500}.item.on{background:#222}.item.on b{font-weight:600}.item.on .ic{color:#07C160}.item .dot{margin-right:5px}
.pane{flex:1;position:relative;padding-top:34px;min-width:0}.talk{width:728px;margin:0 auto;padding:18px 0;display:flex;flex-direction:column;gap:18px}.talk .bubble{max-width:540px}.found{display:flex;align-items:center;gap:8px;color:#F85149;font-size:15px;font-weight:500}
.padfoot{position:absolute;bottom:26px;left:50%;width:740px;margin-left:-370px;display:flex;flex-direction:column;gap:10px}.cols .padfoot{bottom:94px}
.typing{color:#E4E4E4}.typing a{width:36px;height:36px;border-radius:50%;background:#07C160;color:#04210F;display:flex;align-items:center;justify-content:center;margin-right:-6px}
.closed{width:466px;height:678px}.open{width:951px;height:669px}
.duostatus{position:absolute;right:28px;width:42px;z-index:7;display:flex;flex-direction:column;align-items:center;gap:6px}.duostatus b{font:600 16px -apple-system,sans-serif}.duostatus svg+svg{position:absolute;top:39px;left:12px}
.closed .duostatus{top:81px}.open .duostatus{top:28px}.bar{position:absolute;z-index:7;left:50%;bottom:8px;width:167px;height:5px;margin-left:-83px;border-radius:3px;background:#4A4A4A}.open .bar{width:245px;margin-left:-122px}
.in{position:absolute;inset:14px 100px 0 0}.closed .chat{padding:14px 8px 14px 24px}.closed .bubble{max-width:270px}.closed .head{padding:0 5px 0 20px}.closed .foot{left:16px;right:0;padding:0;bottom:14px}.closed .listhead{padding-right:4px}.closed .list{height:520px;overflow:hidden}.closed .row{margin-right:4px}
.open .side{padding-top:17px}.open .pane{padding:14px 100px 0 0}.open .talk{width:auto;padding:12px 9px 12px 25px}.open .talk .bubble{max-width:400px}.open .cols .padfoot{left:16px;right:100px;width:auto;margin:0;bottom:42px}
.open h5{margin:18px 0 9px!important}
`;
