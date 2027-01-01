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
  const tabbar = (on) => {
    const tab = (name, id, extra = "") => `<span class="tab${on === id ? " on" : ""}">${icon(name, 23)}${extra}</span>`;
    return `<div class="tabbar"><span class="glass one">${glyph(27, on === "bot" ? "#07C160" : "#D1D7E0")}<em class="badge">2</em></span>
      <span class="glass many">${tab("check-circle", "tasks")}${tab("clock", "clock", '<em class="dot"></em>')}${tab("chart", "chart")}${tab("gear", "gear")}</span></div>`;
  };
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
  const reviewBody = (withFinding = true) => `<div class="by">${agent("claude", 15)} Claude · ${t("review.round", { n: 2 })} · ${d.ago}</div><p class="verdict">${d.verdict}</p><small class="why">${t("review.reason", { reason: d.why })}</small>
    <h5 class="amber">${t("review.toDecide")} <span>1</span></h5>${withFinding ? finding : `<div style="height:${LANGS[lang].cjk ? 262 : 250}px"></div>`}
    <h5 class="red">${t("review.toFix")} <span>1</span></h5><div class="finding"><p>${d.f1}</p><code>P0 .github/workflows/ci.yml:12 #1</code></div>
    <div class="fold">${t("review.earlier", { n: 1 })} ${icon("chevron-right", 13)}</div>`;
  const sheetHead = (left, name, right) => `<div class="sheethead"><span>${left ? `<a class="cap">${left}</a>` : ""}</span><b>${name}</b><span><a class="cap">${right}</a></span></div>`;
  const file = (name, sub, a, r, gone) => `<div class="file"><div><b${gone ? ' style="text-decoration:line-through"' : ""}>${name}</b><small>${sub}</small></div>${a == null ? "" : `<span>${diff(a, r)}</span>`}${icon("chevron-right", 15, "color:#8C8C8C")}</div>`;
  const deliver = (files, a, r) => `<div class="deliver">${icon("diff", 16, "color:#A3A3A3")}<span>${files} ${diff(a, r)}</span><a>${t("mobile.nextStep.prShort")}</a>${icon("x", 14, "color:#A3A3A3")}</div>`;
  const auto = (mark, name, sub, runs) => `<div class="auto">${mark}<div><b>${name}</b><small>${sub}</small><span class="runs">${runs.map((c) => `<i style="background:${c}"></i>`).join("")}</span></div>${icon("chevron-right", 15, "color:#8C8C8C")}</div>`;
  const seg = (items, on) => `<div class="seg">${items.map((x, i) => `<span${i === on ? ' class="on"' : ""}>${x}</span>`).join("")}</div>`;
  const run = (time, label, color, text) => `<div class="run"><div><span>${time}</span><em style="color:${color};background:${color}26">${label}</em></div><p>${text}</p></div>`;
  const BARS = [[72, 0], [30, 17], [81, 16], [40, 0], [78, 13], [52, 24], [70, 0]];
  const tokens = (h = 170) => `<small class="l">${t("tokens.processed")}</small><div class="big">${d.total}<small>${t("tokens.sessions", { count: 46 })}</small></div>
    <div class="split"><i style="flex:4;background:#E4E4E4"></i><i style="flex:87;background:#0F6B3A"></i><i style="flex:6;background:#07C160"></i><i style="flex:3;background:#D29922"></i></div>
    <div class="legend">${[["#E4E4E4", "input", d.in], ["#0F6B3A", "cacheRead", d.cr], ["#07C160", "cacheWrite", d.cw], ["#D29922", "output", d.out]].map(([c, k, v]) => `<span><i style="background:${c}"></i>${t(`tokens.kind.${k}`)}<b>${v}</b></span>`).join("")}</div>
    <div class="rule"></div><div class="byday"><small>${t("tokens.byDay")}</small><small><i style="background:#D97757"></i>Claude <i style="background:#AB7DF8"></i>Codex</small></div>
    <div class="bars" style="height:${h}px">${BARS.map(([a, b], i) => `<div><s style="height:${b * h / 118}px;background:#AB7DF8"></s><s style="height:${a * h / 118}px;background:#D97757"></s><small>1/${i + 2}</small></div>`).join("")}</div>
    <div class="rule"></div><small class="l">${t("tokens.byModel")}</small>
    ${[["#D97757", "claude-opus-5-5", 75, d.m1], ["#AB7DF8", "gpt-5.5-codex", 15, d.m2], ["#D97757", "claude-sonnet-5-5", 10, d.m3]].map(([c, m, p, v]) => `<div class="model"><i style="background:${c}"></i><span>${m}</span><small>${p}%</small><b>${v}</b></div>`).join("")}`;
  const periods = [t("tokens.period.day"), ...[7, 30, 90].map((n) => t("tokens.period.days", { n }))];
  const phone = (body, cls = "") => `<div class="ui phone-ui ${cls}">${status}${body}</div>`;

  // ---- A phone's screens ----
  const phoneScreens = {
    hero: phone(`<div class="bothead"><span></span><div><b>Duolo Bot</b><small>${spinner("#4493F8", 11)} ${t("mobile.crew.active", { count: 2 })} ${icon("chevron-down", 10)}</small></div>${icon("pencil", 19)}</div>
      <div class="chat">${bubble(d.wantCsv)}${steps(d.ran)}${says(d.botPlan)}${bubble(d.botAsk2)}${says(d.botGoing)}${bubble(d.botAsk3)}${says(d.botAnswer3)}</div>
      <div class="foot"><span class="pending"><i style="background:#D29922">?</i><i style="background:#AB7DF8;margin-left:-5px">${icon("eye", 11)}</i>${t("bot.pendingCount", { n: 2 })} ${icon("chevron-right", 13, "color:#8C8C8C")}</span>${input()}${tabbar("bot")}</div>`),
    ask: phone(`${title(d.csv)}<div class="chat">${bubble(d.wantCsv)}${steps(d.read)}${says(d.csvDone)}</div>`),
    tasks: phone(`${listHead}<div class="list">${list()}</div><div class="foot">${tabbar("tasks")}</div>`),
    review: phone(`<div class="sheet">${sheetHead(t("review.recheck"), t("mobile.review.title"), t("common.done"))}<div class="pad">${reviewBody(false)}</div></div>`, "under"),
    voice: phone(`<div class="bothead"><span></span><div><b>Duolo Bot</b><small>${spinner("#4493F8", 11)} ${t("mobile.crew.active", { count: 2 })} ${icon("chevron-down", 10)}</small></div>${icon("pencil", 19)}</div>
      <div class="chat">${bubble(d.wantCsv)}${steps(d.ran)}${says(d.botPlan)}</div>`),
    deliver: phone(`<div class="sheet">${sheetHead("", t("changes.title"), icon("x", 16))}<div class="pad"><small class="l">${d.uncommitted}</small>
      ${file("export.ts", `src/orders · ${d.new}`, 64, 0)}${file("api.ts", "src", 18, 4)}${file("csv.ts", `src/orders · ${d.renamed}`, 3, 2)}${file("report.ts", `src/legacy · ${d.deleted}`, 0, 41, true)}${file("export.png", `docs · ${d.new}`)}${file("README.md", "", 6, 1)}</div></div>`, "under"),
    schedule: phone(`<div class="page"><h3>${t("automation.title")}</h3>${seg([t("automation.all"), t("automation.filterLook"), t("automation.paused")], 0)}
      <div class="card">${auto(MARK.pass, d.audit, d.weekdays, ["#2EA043", "#D29922", "#2EA043"])}${auto(MARK.ask, d.tests, d.nightly, ["#2EA043", "#2EA043", "#D29922"])}${auto(MARK.pass, d.weekly, d.weeklyAt, ["#2EA043", "#2EA043", "#2EA043"])}</div></div><div class="foot">${tabbar("clock")}</div>`),
    tokens: phone(`<div class="page"><h3>${t("tokens.title")}</h3>${seg(periods, 1)}${tokens()}</div><div class="foot">${tabbar("chart")}</div>`),
  };

  // ---- What stands out in front of the phone, larger ----
  const pops = {
    ask: `<div class="ui pop">${prompt}</div>`,
    tasks: `<div class="ui pop rowpop">${row("claude", d.csv, "shop", `feat/order-csv ${diff(96, 4)}`, "ask")}</div>`,
    review: `<div class="ui pop findpop">${finding}</div>`,
    voice: `<div class="ui pop voicepop"><p>${d.said}<i class="caret"></i></p><div class="vb">${icon("x", 20)}<span class="wave">${[5, 9, 15, 24, 13, 28, 19, 9, 22, 30, 17, 25, 11, 18, 8, 14, 6].map((h) => `<i style="height:${h}px"></i>`).join("")}</span>${icon("pencil", 20)}<a>${icon("arrow-up", 24)}</a></div></div>`,
    deliver: `<div class="ui pop delpop">${deliver(d.files6, 91, 48)}</div>`,
    schedule: `<div class="ui pop runpop">${run("02:14", t("automation.result.attention"), "#D29922", d.testsBad)}${run("09:03", t("automation.result.ok"), "#2EA043", d.auditOk)}</div>`,
  };

  // ---- An iPad's screens ----
  const side = (on, task) => {
    const item = (id, ic, name, extra = "") => `<div class="item${on === id ? " on" : ""}">${ic}<b>${name}</b>${extra}</div>`;
    return `<div class="side"><div class="first">${item("bot", glyph(24, on === "bot" ? "#07C160" : "#A3A3A3"), "Duolo Bot", '<em class="badge">2</em>')}${icon("sidebar-collapse", 18)}</div>
      ${item("clock", icon("clock", 22), t("automation.title"), '<em class="dot"></em>')}${item("chart", icon("chart", 22), t("tokens.title"))}${item("gear", icon("gear", 22), t("settings.title"))}
      <div class="rule"></div>${listHead}<div class="list">${list(task)}</div></div>`;
  };
  const padStatus = `<div class="padstatus"><b>9:41</b><b>${d.day}</b><span class="sys">${status.match(/<svg width="17"[\s\S]*?<\/svg>/)[0]}<b>100%</b>${status.match(/<svg width="27"[\s\S]*?<\/svg>/)[0]}</span></div>`;
  const pad = (left, body, over = "") => `<div class="ui pad-ui">${padStatus}<div class="cols">${left}<div class="pane">${body}</div></div>${over}</div>`;
  const noBack = (name, right = "") => title(name, right, "");
  const newTask = `<div class="newtask"><div class="nh">${icon("x", 17)}<a>${t("newTask.startButton")}</a></div>${seg([t("newTask.modeProject"), t("newTask.modeQuick")], 0)}<p>${d.said}<i class="caret"></i></p>
    <div class="ni">${icon("image", 18)}${icon("mic", 20)}</div><h6>${t("newTask.where")}</h6><div class="card kv"><div>${t("newTask.project")}<span>${icon("repo", 15)} shop ${icon("chevron-right", 13)}</span></div><div>${t("newTask.scopeRepos")}<span>api, web ${icon("chevron-right", 13)}</span></div></div>
    <h6>${t("newTask.who")}</h6><div class="card kv"><div>${t("newTask.writerTitle")}<span>${agent("claude", 15)} Claude ${icon("chevron-right", 13)}</span></div></div></div>`;
  const depsTalk = `<div class="talk">${bubble(d.wantDeps)}${steps(d.ran)}${says(d.depsDone)}<ul>${d.depsList.map((x) => `<li>${x}</li>`).join("")}</ul><div class="found">${disc("#F85149", "2", 17)} Claude · ${t("review.metaIssues", { n: 2 })}</div>${bubble(d.fixCi)}${steps(d.edited)}${says(d.ciDone)}</div>`;
  const csvTalk = `<div class="talk">${bubble(d.wantCsv)}${steps(d.read)}${says(d.csvPlan)}${bubble(d.csvAnswer)}${steps(d.read)}${says(d.csvDone)}</div>`;
  const padScreens = {
    hero: pad(side(null, "deps"), `${noBack(d.deps, MARK.two)}${depsTalk}<div class="padfoot">${deliver(d.files3, 128, 94)}${input(moreHint)}</div>`),
    ask: pad(side(null, "csv"), `${noBack(d.csv)}${csvTalk}<div class="padfoot flush">${prompt}</div>`),
    review: pad(side(null, "deps"), `${noBack(d.deps, MARK.two)}${depsTalk}<div class="padfoot">${deliver(d.files3, 128, 94)}${input(moreHint)}</div>`,
      `<div class="veil"></div><div class="padsheet">${sheetHead(t("review.recheck"), t("mobile.review.title"), t("common.done"))}<div class="pad">${reviewBody()}</div></div>`),
    keys: pad(side("bot"), `${noBack("Duolo Bot")}<div class="talk" style="padding-top:110px">${bubble(d.wantCsv)}</div>`, `<div class="veil"></div><div class="padsheet new">${newTask}</div>`),
    tokens: pad(side("chart"), `<div class="talk tk"><div class="ptitle">${t("tokens.title")}</div>${seg(periods, 1)}${tokens(210)}</div>`),
    window: `<div class="ui pad-ui desk">${padStatus}
      <div class="win web"><div class="wb"><i></i><i></i><i></i><span>${d.web}</span></div><div class="wc"><aside>${"<u></u>".repeat(7)}</aside><main><h2></h2>
        <div class="kp"><u></u><u></u><u></u></div>${`<div class="tr"><u></u><u></u><u></u><u></u></div>`.repeat(9)}</main></div></div>
      <div class="win duo"><div class="wctl"><i></i><i></i><i></i></div>${title(d.deps, MARK.two)}${depsTalk}<div class="padfoot">${deliver(d.files3, 128, 94)}<div class="input typing">${icon("apps", 18, "color:#A3A3A3")}<span>${d.said.slice(0, LANGS[lang].cjk ? 12 : 26)}<i class="caret"></i></span><a>${icon("arrow-up", 18)}</a></div></div></div></div>`,
  };

  // ---- An iPhone Duo's screens: the status is at the right, beside the page, and the page keeps clear of it ----
  const duoStatus = `<div class="duostatus"><b>9:41</b><svg width="42" height="42" viewBox="0 0 42 42" fill="none"><path d="M5.6 31.500a19 19 0 1 1 30.800 0" stroke="currentColor" stroke-width="3.200" stroke-linecap="round"/><g fill="currentColor" fill-opacity=".4"><circle cx="11" cy="37" r="2"/><circle cx="17.500" cy="39.800" r="2"/><circle cx="24.500" cy="39.800" r="2"/><circle cx="31" cy="37" r="2"/></g></svg>${status.match(/<svg width="17"[\s\S]*?<\/svg>/)[0]}</div><div class="bar"></div>`;
  const closed = (body) => `<div class="ui duo-ui closed">${duoStatus}<div class="in">${body}</div></div>`;
  const open = (left, body, over = "") => `<div class="ui duo-ui open">${duoStatus}<div class="cols">${left}<div class="pane">${body}</div></div>${over}</div>`;
  const botHead = `<div class="bothead"><span></span><div><b>Duolo Bot</b><small>${spinner("#4493F8", 11)} ${t("mobile.crew.active", { count: 2 })} ${icon("chevron-down", 10)}</small></div>${icon("pencil", 19)}</div>`;
  const shortDeps = `${bubble(d.wantDeps)}${steps(d.ran)}${says(d.depsDone)}<div class="found">${disc("#F85149", "2", 17)} Claude · ${t("review.metaIssues", { n: 2 })}</div>`;
  const draft = `<div class="input typing">${icon("apps", 18, "color:#A3A3A3")}<span>${d.said.slice(0, LANGS[lang].cjk ? 11 : 20)}<i class="caret"></i></span><a>${icon("arrow-up", 18)}</a></div>`;
  const closedScreens = {
    hero: closed(`${botHead}<div class="chat">${bubble(d.wantCsv)}${steps(d.ran)}${says(d.botPlan)}${bubble(d.botAsk2)}${says(d.botGoing)}</div><div class="foot">${input()}${tabbar("bot")}</div>`),
    ask: closed(`${title(d.csv)}<div class="chat">${bubble(d.wantCsv)}${steps(d.read)}${says(d.csvDone)}</div>`),
    tasks: closed(`${listHead}<div class="list">${list()}</div><div class="foot">${tabbar("tasks")}</div>`),
    voice: closed(`${botHead}<div class="chat">${bubble(d.wantCsv)}${steps(d.ran)}${says(d.botPlan)}</div>`),
    schedule: closed(`<div class="page"><h3>${t("automation.title")}</h3>${seg([t("automation.all"), t("automation.filterLook"), t("automation.paused")], 0)}
      <div class="card">${auto(MARK.pass, d.audit, d.weekdays, ["#2EA043", "#D29922", "#2EA043"])}${auto(MARK.ask, d.tests, d.nightly, ["#2EA043", "#2EA043", "#D29922"])}</div></div><div class="foot">${tabbar("clock")}</div>`),
    tokens: closed(`<div class="page"><h3>${t("tokens.title")}</h3>${seg(periods, 1)}${tokens(130)}</div><div class="foot">${tabbar("chart")}</div>`),
    fold: closed(`${title(d.deps, MARK.two)}<div class="chat">${shortDeps}</div><div class="foot">${draft}</div>`),
  };
  const openScreens = {
    hero: open(side(null, "deps"), `${noBack(d.deps, MARK.two)}<div class="talk">${shortDeps}${bubble(d.fixCi)}${steps(d.edited)}${says(d.ciDone)}</div><div class="padfoot">${deliver(d.files3, 128, 94)}${input(moreHint)}</div>`),
    fold: open(side(null, "deps"), `${noBack(d.deps, MARK.two)}<div class="talk">${shortDeps}</div><div class="padfoot">${draft}</div>`),
    ask: open(side(null, "csv"), `${noBack(d.csv)}<div class="talk">${bubble(d.wantCsv)}${steps(d.read)}${says(d.csvDone)}</div><div class="padfoot flush">${prompt}</div>`),
    review: open(side(null, "deps"), `${noBack(d.deps, MARK.two)}<div class="talk">${shortDeps}</div><div class="padfoot">${input(moreHint)}</div>`,
      `<div class="veil"></div><div class="padsheet">${sheetHead(t("review.recheck"), t("mobile.review.title"), t("common.done"))}<div class="pad">${reviewBody()}</div></div>`),
    tokens: open(side("chart"), `<div class="talk tk"><div class="ptitle">${t("tokens.title")}</div>${seg(periods, 1)}${tokens(125)}</div>`),
  };
  return { phoneScreens, pops, padScreens, closedScreens, openScreens };
}

export const UI_CSS = `
.ui,.ui *{box-sizing:border-box;margin:0}
.ui{font:400 16px/1.4 "Mona Sans","PingFang SC",sans-serif;color:#E4E4E4;background:#161616;position:relative;overflow:hidden;text-align:left;letter-spacing:0}
.ui i,.ui em{font-style:normal}.ui small{font-size:13px;color:#A3A3A3}.ui b{font-weight:600}.ui code{font:400 15px "SF Mono",Menlo,monospace;font-variant-ligatures:none}
.ic{display:inline-block;flex:none;line-height:0}.ic svg{width:100%;height:100%;display:block}
.disc{display:inline-flex;align-items:center;justify-content:center;border-radius:50%;color:#161616;font-weight:700;flex:none;line-height:1}
.add{color:#2EA043}.del{color:#F85149}.ui .add,.ui .del{font-weight:500}
.phone-ui{width:440px;height:956px}
.phone-ui.under{background:#0A0A0A}
.status{height:62px;display:flex;align-items:center;justify-content:space-between;padding:6px 30px 0 52px;position:relative;z-index:3}
.status b{font:600 17px -apple-system,sans-serif}.island{position:absolute;left:50%;top:14px;width:126px;height:37px;margin-left:-63px;border-radius:20px;background:#000}
.sys{display:inline-flex;gap:6px;align-items:center}
.bothead{display:grid;grid-template-columns:44px 1fr 44px;align-items:center;justify-items:center;text-align:center;padding:4px 8px 8px;border-bottom:.5px solid #2A2A2A}
.bothead b{font-size:17px;display:block;line-height:1.25}.bothead small{display:inline-flex;align-items:center;gap:5px;font-size:12px}
.head{display:grid;grid-template-columns:90px 1fr 90px;align-items:center;text-align:center;padding:4px 18px;height:50px}.head>span:first-child{text-align:left}.head b{font-size:16.500px;white-space:nowrap}.head .r{display:flex;gap:16px;justify-content:flex-end;align-items:center}
.chat{padding:18px 24px;display:flex;flex-direction:column;gap:18px}
.bubble{align-self:flex-end;background:#262626;border-radius:20px;padding:10px 16px;max-width:310px;line-height:1.42}
.says{line-height:1.55;text-wrap:pretty}.ui ul{padding:0 0 0 20px;margin:-8px 0 0;line-height:1.75}.ui p{text-wrap:pretty}.steps{color:#A3A3A3;font-size:14px;display:flex;align-items:center;gap:6px}
.foot{position:absolute;left:0;right:0;bottom:122px;padding:0 16px;display:flex;flex-direction:column;gap:14px;align-items:center}
.pending{display:flex;align-items:center;gap:7px;font-size:14px;font-weight:500;border:1px solid #2A2A2A;border-radius:20px;padding:8px 14px;background:#161616}.pending i:not(.ic){width:18px;height:18px;border-radius:5px;display:inline-flex;align-items:center;justify-content:center;color:#161616;font-size:12px;font-weight:700;box-shadow:0 0 0 1.500px #161616}
.input{width:100%;height:52px;border-radius:26px;background:#222;display:flex;align-items:center;gap:14px;padding:0 16px 0 20px;color:#8C8C8C}.input>span{flex:1}.input>.ic:last-child{color:#E4E4E4}
.tabbar{display:flex;gap:12px;width:100%}.glass{height:58px;border-radius:29px;background:rgba(40,40,40,.62);box-shadow:inset 0 0 0 .5px rgba(255,255,255,.18);display:flex;align-items:center;justify-content:center;position:relative}
.one{width:58px}.many{flex:1;padding:0 5px}.tab{flex:1;height:48px;border-radius:24px;display:flex;align-items:center;justify-content:center;color:#D1D7E0;position:relative}.tab.on{background:rgba(255,255,255,.1);color:#07C160}
.badge{background:#D29922;color:#161616;font-size:11.500px;font-weight:700;min-width:19px;height:19px;border-radius:10px;display:inline-flex;align-items:center;justify-content:center;padding:0 5px}.one .badge{position:absolute;top:3px;right:0}
.dot{width:8px;height:8px;border-radius:50%;background:#D29922}.tab .dot{position:absolute;top:10px;left:calc(50% + 8px)}
.listhead{display:flex;align-items:center;gap:8px;padding:8px 18px 4px 16px;height:46px}.listhead b{font-size:17px}.listhead span{flex:1}.listhead .ic:last-child{margin-left:12px}
.list h6{font-size:13px;font-weight:500;color:#A3A3A3;padding:14px 16px 4px}
.row{display:flex;align-items:center;gap:10px;padding:10px 0;margin:0 16px;border-bottom:.5px solid #2A2A2A}.row>div{flex:1;min-width:0}.row.on{background:#222;border-radius:10px;border-color:transparent;margin:0 8px;padding:10px 8px}
.row .t{display:flex;align-items:center;gap:6px;white-space:nowrap}.row .t b{font-size:16px;overflow:hidden;text-overflow:ellipsis}.row .s{font-size:13.500px;color:#A3A3A3;margin-top:2px;white-space:nowrap}
.tag{font-size:12px;color:#A3A3A3;background:#222;border-radius:5px;padding:1px 6px}.row.on .tag{background:#2E2E2E}
.prompt{background:#222;border-radius:26px 26px 0 0;padding:20px 20px 28px;display:flex;flex-direction:column;gap:10px}.prompt .who{display:flex;align-items:center;gap:9px;color:#D29922;font-size:15px;font-weight:500}.prompt code{margin-top:4px}.prompt small{font-size:14px;margin-bottom:6px}
.btn{height:50px;border-radius:25px;background:#2E2E2E;display:flex;align-items:center;justify-content:center;font-weight:500;white-space:nowrap}.btn.go{background:#07C160;color:#04210F}
.sheet{position:absolute;inset:62px 0 0;background:#161616;border-radius:38px 38px 0 0;padding-top:16px}
.sheethead{display:grid;grid-template-columns:1fr auto 1fr;align-items:center;padding:0 16px 14px}.sheethead b{font-size:17px}.sheethead>span:last-child{text-align:right}.cap{display:inline-flex;align-items:center;height:44px;min-width:44px;justify-content:center;padding:0 16px;border-radius:22px;background:#222;box-shadow:inset 0 0 0 .5px rgba(255,255,255,.2)}.cap .ic{margin:0 -2px}
.pad{padding:6px 20px}.by{display:flex;align-items:center;gap:7px;font-size:14px;color:#A3A3A3}.verdict{margin:6px 0 4px;line-height:1.45}.why{font-size:14px!important}
h5{font-size:14.500px;font-weight:600;margin:24px 0 12px!important}h5 span{color:#A3A3A3;font-weight:400;margin-left:3px}.amber{color:#D29922}.red{color:#F85149}
.finding{display:flex;flex-direction:column;gap:6px}.finding code{font-size:13px;color:#A3A3A3}.finding small{font-size:14px;line-height:1.45}.pair{display:flex;gap:9px;margin-top:6px}.pill{background:#2E2E2E;border-radius:19px;height:38px;padding:0 17px;display:flex;align-items:center;font-size:15px;font-weight:500}
.fold{display:flex;align-items:center;gap:7px;color:#A3A3A3;font-size:14px;margin-top:26px}
.l{display:block;font-size:14px!important;margin-bottom:6px}
.file{display:flex;align-items:center;gap:12px;padding:14px 0;border-bottom:.5px solid #2A2A2A;min-height:69px}.file>div{flex:1;min-width:0}.file div b{display:block;font-weight:500}.file small{display:block;margin-top:2px;white-space:nowrap}.file span{white-space:nowrap;font:400 13px "SF Mono",Menlo,monospace}
.deliver{width:100%;display:flex;align-items:center;gap:10px;height:50px;border-radius:16px;background:#1C1C1C;box-shadow:inset 0 0 0 1px #2A2A2A;padding:0 16px;font-size:15px}.deliver>span{flex:1}.deliver a{background:#E4E4E4;color:#161616;font-weight:600;font-size:14.500px;border-radius:17px;height:34px;padding:0 14px;display:flex;align-items:center;margin-right:6px}
.page{padding:8px 16px}.page h3{font-size:18px;font-weight:600;padding:8px 0 12px}
.seg{display:flex;background:#2A2A2D;border-radius:17px;height:34px;padding:2px;margin-bottom:22px}.seg span{flex:1;display:flex;align-items:center;justify-content:center;font-size:13.500px;font-weight:500;border-radius:15px;white-space:nowrap}.seg .on{background:#636366;font-weight:600}
.card{background:#222;border-radius:24px;padding:4px 16px}.auto{display:flex;align-items:center;gap:13px;padding:14px 0;border-bottom:.5px solid #333}.auto:last-child{border:0}.auto>div{flex:1}.auto b{display:block}.auto small{display:block;line-height:1.4}.runs{display:flex;gap:5px;margin-top:7px}.runs i{width:7px;height:7px;border-radius:50%}
.run{background:#222;border-radius:18px;padding:14px 16px;box-shadow:inset 0 0 0 .5px #3A3A3A}.run div{display:flex;gap:10px;align-items:center;font-size:14px;color:#A3A3A3;margin-bottom:6px}.run em{font-size:13px;font-weight:500;border-radius:7px;padding:2px 9px}.run p{line-height:1.45}
.big{font-size:38px;font-weight:700;line-height:1.1;margin-bottom:14px}.big small{font-size:15px;font-weight:400;margin-left:9px}.split{display:flex;gap:2px;height:8px;border-radius:4px;overflow:hidden}.legend{display:grid;grid-template-columns:1fr 1fr;gap:6px 18px;margin-top:12px;font-size:14px;color:#A3A3A3}.legend span{display:flex;align-items:center;gap:7px}.legend b{margin-left:auto;color:#E4E4E4}.legend i{width:8px;height:8px;border-radius:2.500px}
.rule{height:.5px;background:#2A2A2A;margin:20px 0}.byday{display:flex;justify-content:space-between}.byday small{font-size:14px}.byday i{display:inline-block;width:8px;height:8px;border-radius:50%;margin:0 3px 0 8px}
.bars{display:flex;justify-content:space-around;align-items:flex-end;margin:14px 0 22px}.bars div{display:flex;flex-direction:column;justify-content:flex-end;gap:0;width:23px;height:100%;position:relative}.bars s{display:block}.bars s:first-child{border-radius:4px 4px 0 0}.bars s[style^="height:0"]+s{border-radius:4px 4px 0 0}.bars s:nth-child(2){border-radius:0 0 4px 4px}.bars s[style^="height:0"]+s{border-radius:4px}.bars small{position:absolute;bottom:-21px;left:-12px;right:-12px;text-align:center;font-size:11px}
.model{display:flex;align-items:center;gap:10px;padding:10px 0;border-bottom:.5px solid #2A2A2A}.model i{width:8px;height:8px;border-radius:50%}.model span{flex:1}.model b{width:70px;text-align:right}
.caret{display:inline-block;width:2px;height:1.15em;background:#07C160;vertical-align:-.2em;margin-left:2px}
.pop{overflow:visible!important;background:#262626!important;border-radius:30px}.pop .prompt{background:none}
.pop .prompt{border-radius:30px}.rowpop{border-radius:22px;padding:6px 2px}.rowpop .row{border:0}.rowpop .tag{background:#2E2E2E}
.findpop{border-radius:26px;padding:20px}.voicepop{border-radius:30px;padding:24px}.voicepop p{font-size:20px;line-height:1.45;min-height:88px}.vb{display:flex;align-items:center;gap:20px;margin-top:20px}.wave{flex:1;display:flex;align-items:center;gap:4px}.wave i{width:3.500px;border-radius:2px;background:#07C160}.vb a{width:54px;height:54px;border-radius:50%;background:#07C160;color:#04210F;display:flex;align-items:center;justify-content:center}
.delpop{border-radius:20px}.delpop .deliver{height:64px;border-radius:20px;background:none;box-shadow:none;font-size:16px}.runpop{background:none!important;display:flex;flex-direction:column;gap:12px}
.pad-ui{width:1376px;height:1032px}.padstatus{position:absolute;left:0;right:0;top:0;height:32px;display:flex;gap:12px;align-items:center;padding:0 24px;z-index:4;font-family:-apple-system,sans-serif}.padstatus b{font:600 13.500px -apple-system,"PingFang SC",sans-serif}.padstatus .sys{margin-left:auto}
.cols{display:flex;height:100%}.side{width:320px;border-right:1px solid #2A2A2A;padding-top:34px;overflow:hidden;flex:none}.side .rule{margin:8px 0 2px;height:1px}
.first{display:flex;align-items:center;gap:12px;padding-right:18px}.first .item{flex:1;margin-right:0}.item{display:flex;align-items:center;gap:12px;height:46px;margin:0 8px;padding:0 10px;border-radius:10px;color:#A3A3A3}.item b{flex:1;color:#E4E4E4;font-weight:500}.item.on{background:#222}.item.on b{font-weight:600}.item.on .ic{color:#07C160}.item .dot{margin-right:5px}
.pane{flex:1;position:relative;padding-top:34px;min-width:0}.talk{width:728px;margin:0 auto;padding:18px 0;display:flex;flex-direction:column;gap:18px}.talk .bubble{max-width:540px}.found{display:flex;align-items:center;gap:8px;color:#F85149;font-size:15px;font-weight:500}
.padfoot{position:absolute;bottom:26px;left:50%;width:740px;margin-left:-370px;display:flex;flex-direction:column;gap:10px}.cols .padfoot{bottom:94px}.cols .padfoot.flush{bottom:0;width:760px;margin-left:-380px}
.veil{position:absolute;inset:0;background:rgba(0,0,0,.34);z-index:5}.padsheet{position:absolute;z-index:6;left:50%;top:50%;width:620px;height:700px;margin:-350px 0 0 -310px;border-radius:38px;background:#1A1A1A;box-shadow:0 30px 90px rgba(0,0,0,.55),0 0 0 .5px #3A3A3A;padding-top:14px}.padsheet .pad{padding:8px 26px}
.padsheet.new{height:590px;margin-top:-306px}.newtask{padding:4px 26px}.nh{display:flex;justify-content:space-between;align-items:center;margin-bottom:16px}.nh a{background:#07C160;color:#04210F;font-weight:500;border-radius:22px;height:44px;padding:0 21px;display:flex;align-items:center}.newtask p{font-size:18px;line-height:1.5;min-height:110px}.ni{display:flex;gap:22px;justify-content:flex-end;color:#A3A3A3;margin-bottom:8px}.newtask h6{font-size:13px;font-weight:500;color:#A3A3A3;margin:18px 4px 8px}.kv>div{display:flex;justify-content:space-between;align-items:center;height:52px;color:#A3A3A3;border-bottom:.5px solid #333}.kv>div:last-child{border:0}.kv span{color:#E4E4E4;display:flex;gap:7px;align-items:center}
.tk{gap:0;padding-top:8px}.ptitle{text-align:center;font-weight:600;font-size:17px;padding:8px 0 18px}.tk .seg{margin-bottom:26px}
.desk{background:linear-gradient(150deg,#BFD9FF 0%,#7FB2FB 45%,#2F6FD6 100%)}.desk .padstatus{color:#0B1B33}
.win{position:absolute;border-radius:26px;overflow:hidden;box-shadow:0 24px 70px rgba(5,20,50,.4)}
.web{left:44px;top:62px;width:830px;height:916px;background:#fff}.wb{height:54px;background:#EEF1F5;display:flex;align-items:center;gap:7px;padding:0 20px;color:#59636E;font-size:14px;font-weight:500}.wb i,.wctl i{width:11px;height:11px;border-radius:50%;background:#C6CCD4}.wb span{margin:0 auto;padding-right:50px}.wc{display:flex;height:100%}.wc u{display:block;background:#E6EAEF;border-radius:5px;height:12px}.wc aside{width:180px;border-right:1px solid #EDF0F3;padding:28px 22px;display:flex;flex-direction:column;gap:24px}.wc aside u:nth-child(2){background:#BBD6FF}.wc main{flex:1;padding:28px 30px}.wc h2{width:170px;height:20px;border-radius:6px;background:#CDD4DC}.kp{display:flex;gap:16px;margin:26px 0 18px}.kp u{flex:1;height:84px;border-radius:14px;background:#F1F4F8}.tr{display:grid;grid-template-columns:2fr 3fr 2fr 1fr;gap:34px;padding:22px 0;border-bottom:1px solid #EDF0F3}
.duo{left:898px;top:62px;width:434px;height:916px;background:#161616}.duo .head{padding-left:92px;grid-template-columns:28px 1fr 64px}.duo .talk{width:auto;padding:18px 24px}.duo .padfoot{width:auto;left:14px;right:14px;margin:0;bottom:18px}.wctl{position:absolute;left:18px;top:20px;display:flex;gap:6px}.wctl i{background:#636366}.duo .head{height:52px;margin-top:0}.duo .bubble{max-width:310px}
.typing{color:#E4E4E4}.typing a{width:36px;height:36px;border-radius:50%;background:#07C160;color:#04210F;display:flex;align-items:center;justify-content:center;margin-right:-6px}
.closed{width:466px;height:678px}.open{width:951px;height:669px}
.duostatus{position:absolute;right:28px;width:42px;z-index:7;display:flex;flex-direction:column;align-items:center;gap:6px}.duostatus b{font:600 16px -apple-system,sans-serif}.duostatus svg+svg{position:absolute;top:39px;left:12px}
.closed .duostatus{top:81px}.open .duostatus{top:28px}.bar{position:absolute;z-index:7;left:50%;bottom:8px;width:167px;height:5px;margin-left:-83px;border-radius:3px;background:#4A4A4A}.open .bar{width:245px;margin-left:-122px}
.in{position:absolute;inset:14px 100px 0 0}.closed .chat{padding:14px 8px 14px 24px}.closed .bubble{max-width:270px}.closed .head{padding:0 5px 0 20px}.closed .foot{left:16px;right:0;padding:0;bottom:14px}.closed .listhead{padding-right:4px}.closed .list{height:520px;overflow:hidden}.closed .row{margin-right:4px}
.closed .page{padding:0 0 0 16px;height:580px;overflow:hidden}.closed .seg span{font-size:12.500px}
.open .side{padding-top:17px}.open .pane{padding:14px 100px 0 0}.open .talk{width:auto;padding:12px 9px 12px 25px}.open .talk .bubble{max-width:400px}.open .cols .padfoot,.open .cols .padfoot.flush{left:16px;right:100px;width:auto;margin:0;bottom:42px}.open .cols .padfoot.flush{bottom:0}
.open .padsheet{width:655px;height:auto;top:8px;bottom:0;margin:0 0 0 -327px;border-radius:38px 38px 0 0}.open h5{margin:18px 0 9px!important}.open .tk{padding-top:0}.open .tk .ptitle{padding:8px 0 12px}.open .tk .seg{margin-bottom:16px}.open .tk .rule{margin:14px 0}
`;
