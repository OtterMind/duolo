// The usage statistics page (src/admin.ts gives the data). What it shows came from anyone's computer: it only ever
// goes in as text (`h` below), never as HTML.

/** For the agents drawn apart (`drawn` in the data, in this order); the others are drawn together. */
const COLORS = ["#338ced", "#e76624", "#00a888", "#d28e05", "#e24d8b"];
const REST = "rest";
const REST_COLOR = "#85868f";
/** What agents the user added themselves, and those the server doesn't know, are counted as. */
const OTHER = "other";
const SYSTEMS = { mac: "macOS", windows: "Windows", linux: "Linux" };
/** Days, today included, whose tokens desktops are still sending: a day's are read when the next one begins. */
const UNFINISHED = 2;
const VERSIONS_SHOWN = 4;
const DAY_MS = 24 * 60 * 60 * 1000;

const root = document.getElementById("app");
const state = { range: 30, platform: "all", agent: null, cache: true };
let data = null;
let asked = 0;

/** An element; `props` are its properties, `style` and `data-`/`aria-` attributes among them. */
function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (name === "style") Object.assign(el.style, value);
    else if (name.includes("-")) el.setAttribute(name, value);
    else el[name] = value;
  }
  el.append(...children.flat().filter((child) => child !== null && child !== undefined));
  return el;
}

const int = (n) => Math.round(n).toLocaleString("en-US");
/** A number of tokens: 1,391 亿 / 74.0 亿 / 4,908 万 / 312. */
const tokens = (n) => (n >= 1e10 ? `${int(n / 1e8)} 亿` : n >= 1e8 ? `${(n / 1e8).toFixed(1)} 亿` : n >= 1e4 ? `${int(n / 1e4)} 万` : int(n));
const sum = (list) => list.reduce((a, b) => a + b, 0);
const dayName = (day) => `${Number(day.slice(5, 7))} 月 ${Number(day.slice(8))} 日`;
const dayBefore = (day, n) => new Date(Date.parse(`${day}T00:00:00Z`) - n * DAY_MS).toISOString().slice(0, 10);
/** The day it is in Beijing, wherever the page is opened: most users are there. */
const today = () => new Date(Date.now() + 8 * 60 * 60 * 1000).toISOString().slice(0, 10);
const used = (row) => row.input + row.cacheWrite + row.output + (state.cache ? row.cacheRead : 0);
const colorOf = (agent) => COLORS[data.drawn.indexOf(agent)] ?? REST_COLOR;
const groupOf = (agent) => (data.drawn.includes(agent) ? agent : REST);
const nameOf = (agent) => (agent === OTHER ? "用户添加或未识别的" : data.names[agent]);
/** The next round number up, for the top of a scale. */
function roundUp(n) {
  if (n <= 2) return 2;
  const power = 10 ** Math.floor(Math.log10(n));
  return [1, 1.6, 2, 3, 4, 6, 8, 10].map((k) => Math.round(k * power)).find((k) => k >= n);
}

const post = (path, body) =>
  fetch(path, { method: "POST", headers: { "content-type": "application/json", "accept-language": "zh-CN" }, body: JSON.stringify(body) });

// ---- Signing in ----

function mark() {
  return h("img", { src: "/icon.png", alt: "", width: 40, height: 40 });
}

function signIn(email = "") {
  data = null;
  const field = h("input", { id: "email", type: "email", autocomplete: "email", required: true, value: email });
  const send = h("button", { className: "button primary", type: "submit" }, "发送验证码");
  const problem = h("div", { className: "problem small", role: "alert" });
  const form = h("form", {}, h("label", { htmlFor: "email", className: "small" }, "邮箱"), field, send, problem);
  form.onsubmit = async (event) => {
    event.preventDefault();
    send.disabled = true;
    problem.textContent = "";
    const address = field.value.trim();
    const res = await post("/v1/auth/email-otp/send-verification-otp", { email: address, type: "sign-in" }).catch(() => null);
    send.disabled = false;
    if (res?.ok) return enterCode(address);
    problem.textContent = !res ? "连不上服务器，请检查网络后重试。" : res.status === 429 ? "发送得太频繁，请稍后再试。" : "没能发送验证码，请检查邮箱后重试。";
  };
  screen(h("div", {}, h("h1", {}, "Duolo 使用统计"), h("p", { className: "dim" }, "只有管理员可以查看。用你的邮箱登录。")), form);
  field.focus();
}

function enterCode(email) {
  const field = h("input", { id: "code", className: "code", inputMode: "numeric", autocomplete: "one-time-code", maxLength: 6 });
  const enter = h("button", { className: "button primary", type: "submit", disabled: true }, "登录");
  const back = h("button", { className: "button plain", type: "button", onclick: () => signIn(email) }, "换一个邮箱");
  const problem = h("div", { className: "problem small", role: "alert" });
  field.oninput = () => {
    field.value = field.value.replace(/\D/g, "");
    enter.disabled = field.value.length !== 6;
  };
  const form = h("form", {}, h("label", { htmlFor: "code", className: "small" }, "6 位数字"), field, enter, back, problem);
  form.onsubmit = async (event) => {
    event.preventDefault();
    if (field.value.length !== 6) return;
    enter.disabled = true;
    problem.textContent = "";
    const res = await post("/admin/stats/sign-in", { email, otp: field.value }).catch(() => null);
    if (res?.ok) return load();
    if (res?.status === 403) return denied(email);
    enter.disabled = false;
    problem.textContent = !res ? "连不上服务器，请检查网络后重试。" : res.status === 429 ? "尝试得太频繁，请稍后再试。" : res.status === 401 ? "验证码不对或已过期。" : "服务器出错了，请稍后重试。";
  };
  screen(h("div", {}, h("h1", {}, "输入验证码"), h("p", { className: "dim" }, `已发送到 ${email}，10 分钟内有效。`)), form);
  field.focus();
}

function denied(email) {
  screen(
    h("div", {}, h("h1", {}, "这个账号不能查看统计"), h("p", { className: "dim" }, `${email} 不在管理员名单里。需要查看的话，请联系负责服务器的同事添加。`)),
    h("button", { className: "button", onclick: () => signIn() }, "换一个账号"),
  );
}

const screen = (...children) => root.replaceChildren(h("div", { className: "sign-in" }, h("main", {}, mark(), ...children)));

// ---- The page ----

async function load() {
  const turn = ++asked;
  root.querySelector(".page")?.classList.add("loading");
  const query = new URLSearchParams({ today: today(), range: state.range, platform: state.platform });
  const res = await fetch(`/admin/stats/data?${query}`).catch(() => null);
  const body = res?.ok ? await res.json().catch(() => null) : null;
  // Another filter was picked since.
  if (turn !== asked) return;
  if (res?.status === 401) return signIn();
  if (body) data = body;
  draw(!body);
}

const pick = (change) => () => {
  Object.assign(state, change);
  draw();
  // What is there stays, dimmed, until the answer comes.
  if ("range" in change || "platform" in change) load();
};

function toggles(label, options) {
  return h("div", { className: "switch", role: "group", "aria-label": label }, options.map(([text, change]) => {
    const [[key, value]] = Object.entries(change);
    return h("button", { type: "button", "aria-pressed": state[key] === value, onclick: pick(change) }, text);
  }));
}

function draw(failed = false) {
  const signOut = h("button", { className: "button plain small", onclick: async () => { asked++; await post("/admin/stats/sign-out", {}).catch(() => {}); signIn(); } }, "退出");
  const system = h("select", { "aria-label": "系统" }, [["all", "全部系统"], ...Object.entries(SYSTEMS)].map(([value, name]) => h("option", { value }, name)));
  system.value = state.platform;
  system.onchange = () => pick({ platform: system.value })();
  const empty = data && !data.days.some((d) => d.active || d.opened) && !data.tokens.length;
  root.replaceChildren(
    h("header", { className: "top" }, h("div", { className: "row" }, h("img", { src: "/icon.png", alt: "", width: 28, height: 28 }), h("strong", { className: "grow" }, "Duolo 使用统计"), h("span", { className: "dim small" }, data?.email ?? ""), signOut)),
    h("main", { className: "page" },
      h("div", { className: "row" },
        h("div", { className: "grow" }, h("h1", {}, "日活和 Token"), h("p", { className: "dim small" }, "只包含没有关闭统计的用户。一个安装是一台电脑。“今天”按北京时间算，每个用户的用量记在他当地的日期。")),
        toggles("时间", [7, 30, 90].map((range) => [`近 ${range} 天`, { range }])), system),
      failed ? message("没能读取统计数据", "服务器没有响应。数据没有丢失，稍后重试即可。", h("button", { className: "button primary", onclick: load }, "重试"))
        : !data ? message("正在读取…", "")
        : empty ? message(state.platform === "all" ? "还没有收到统计" : "这个系统还没有统计", "用户使用当天就会有日活；当天的 Token 要等第二天上报后才完整。")
        : content()),
  );
}

const message = (title, body, ...more) => h("section", { className: "card message" }, h("h2", {}, title), h("p", {}, body), ...more);

/** The days with their tokens by agent, and by what is drawn as one. */
function byDay() {
  const days = new Map(data.days.map((d) => [d.day, { ...d, agents: new Map(), groups: new Map() }]));
  for (const row of data.tokens) {
    const day = days.get(row.day);
    if (!day) continue;
    const n = used(row);
    day.agents.set(row.agent, n);
    day.groups.set(groupOf(row.agent), (day.groups.get(groupOf(row.agent)) ?? 0) + n);
  }
  return [...days.values()].map((day) => ({ ...day, total: sum([...day.groups.values()]) }));
}

function content() {
  const days = byDay();
  const groups = [...data.drawn.map((id) => [id, nameOf(id), colorOf(id)]), [REST, "其他", REST_COLOR]].filter(([id]) => days.some((d) => d.groups.has(id)));
  if (state.agent && !groups.some(([id]) => id === state.agent)) state.agent = null;
  const hover = [];
  const charts = [usersChart(days, hover), tokensChart(days, groups, hover)];
  return [tiles(days), ...charts, h("div", { className: "split" }, agentTable(days), shares()), dailyTable(days, groups)];
}

function tiles(days) {
  const p = data.periods;
  const whole = dayBefore(data.today, UNFINISHED);
  const on = (day) => sum(data.tokens.filter((row) => row.day === day).map(used));
  const tile = (label, value, note, now, before) => {
    const change = before ? (now / before - 1) * 100 : null;
    const delta = change === null ? null : h("span", { className: change < 0 ? "down" : "up" }, `${change < 0 ? "↓" : "↑"} ${Math.abs(change).toFixed(1)}% `);
    return h("div", { className: "card tile" }, h("span", { className: "dim small" }, label), h("strong", {}, value), h("small", {}, delta, note));
  };
  return h("section", { className: "tiles", "aria-label": "概览" },
    tile("今天日活（到目前为止）", int(days.at(-1).active), `${int(days.at(-1).opened)} 台打开过窗口`),
    tile("昨天日活", int(p.day), "比上周同一天", p.day, p.dayBefore),
    tile("7 天活跃", int(p.week), "比前 7 天", p.week, p.weekBefore),
    tile("30 天活跃", int(p.month), "比前 30 天", p.month, p.monthBefore),
    tile("新增安装", int(sum(days.map((d) => d.fresh))), `近 ${data.range} 天第一次上报`),
    tile(`Token（${dayName(whole)}，已完整）`, tokens(on(whole)), "比上周同一天", on(whole), on(dayBefore(whole, 7))));
}

/** A plot over the days: its scale, and a readout of the day under the pointer, the same day in every plot. */
function plot(days, top, format, hover, { className = "", back = [], columns, tip, dot }) {
  const at = (i) => ((i + 0.5) / days.length) * 100;
  const cells = columns.map((column, i) => {
    column.onpointerenter = () => hover.forEach((show) => show(i));
    return column;
  });
  const over = h("div");
  const box = h("div", { className: `plot ${className}` }, back, h("div", { className: "columns" }, cells), over);
  box.onpointerleave = () => hover.forEach((show) => show(null));
  hover.push((i) => {
    cells.forEach((cell, k) => cell.classList.toggle("here", k === i));
    if (i === null) return over.replaceChildren();
    const x = `${at(i)}%`;
    // Beside the day, on the side with more room, and never out of the plot.
    const left = i > days.length / 2 ? `max(0px, calc(${x} - 222px))` : `min(calc(${x} + 12px), calc(100% - 210px))`;
    over.replaceChildren(
      ...(dot ? [h("div", { className: "line", style: { left: x } }), h("div", { className: "dot", style: { left: x, top: `${100 - (dot(days[i]) / top) * 100}%` } })] : []),
      h("div", { className: "tip", style: { left } }, h("div", { className: "dim" }, dayName(days[i].day), i >= days.length - (dot ? 1 : UNFINISHED) ? "，还在上报" : ""), tip(days[i])));
  });
  return [
    h("div", { className: "chart" }, h("div", { className: "scale", "aria-hidden": "true" }, [top, top / 2, 0].map((n) => h("span", {}, format(n)))), box),
    h("div", { className: "axis", "aria-hidden": "true" }, h("span", {}, dayName(days[0].day)), h("span", {}, dayName(days[Math.floor(days.length / 2)].day)), h("span", {}, "今天")),
  ];
}

const key = (color, name, box = false) => h("span", { className: "key" }, h("i", { className: box ? "box" : "", style: { background: color } }), name);

function usersChart(days, hover) {
  const top = roundUp(Math.max(...days.map((d) => Math.max(d.opened, d.active))));
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  for (const [name, value] of [["viewBox", "0 0 100 100"], ["preserveAspectRatio", "none"], ["role", "img"], ["aria-label", "每天活跃和打开过窗口的安装数，数值见每日明细"]]) svg.setAttribute(name, value);
  const points = (field) => days.map((d, i) => `${(((i + 0.5) / days.length) * 100).toFixed(3)} ${(100 - (d[field] / top) * 100).toFixed(3)}`);
  const active = points("active");
  const edge = (i) => active.at(i).split(" ")[0];
  for (const [d, style] of [
    [`M${active.join("L")}L${edge(-1)} 100L${edge(0)} 100Z`, { fill: "var(--accent)", fillOpacity: 0.1, stroke: "none" }],
    [`M${points("opened").join("L")}`, { stroke: "var(--opened)" }],
    [`M${active.join("L")}`, { stroke: "var(--accent)" }],
  ]) {
    const path = document.createElementNS(NS, "path");
    path.setAttribute("d", d);
    Object.assign(path.style, style);
    svg.append(path);
  }
  return h("section", { className: "card" },
    h("div", { className: "row" }, h("h2", { className: "grow" }, "每天活跃安装数"), key("var(--accent)", "活跃：发过消息或新建任务"), key("var(--opened)", "打开过窗口")),
    plot(days, top, int, hover, {
      back: svg, columns: days.map(() => h("div", { className: "column" })), dot: (d) => d.active,
      tip: (d) => [["活跃", d.active], ["打开过窗口", d.opened], ["新增安装", d.fresh]].map(([name, n]) => h("div", {}, h("b", {}, int(n)), ` ${name}`)),
    }));
}

function tokensChart(days, groups, hover) {
  const shown = groups.filter(([id]) => !state.agent || id === state.agent);
  const of = (day) => sum(shown.map(([id]) => day.groups.get(id) ?? 0));
  const top = roundUp(Math.max(...days.map(of)));
  const columns = days.map((day, i) =>
    h("div", { className: `column${i >= days.length - UNFINISHED ? " partial" : ""}` },
      h("div", { className: "stack", style: { height: `${(of(day) / top) * 100}%` } },
        shown.filter(([id]) => day.groups.get(id)).map(([id, , color]) => h("div", { style: { flex: `${day.groups.get(id) / of(day)} 1 0`, background: color } })))));
  return h("section", { className: "card" },
    h("div", { className: "row" }, h("h2", { className: "grow" }, "每天 Token 用量"), toggles("计入哪些 Token", [["全部 Token", { cache: true }], ["不含缓存读取", { cache: false }]])),
    h("div", { className: `agents${state.agent ? " picked" : ""}`, role: "group", "aria-label": "只看一个 Agent" },
      groups.map(([id, name, color]) => h("button", { type: "button", "aria-pressed": state.agent === id, onclick: pick({ agent: state.agent === id ? null : id }) }, key(color, name, true)))),
    plot(days, top, tokens, hover, {
      className: "bars", columns,
      tip: (d) => [h("div", {}, h("b", {}, tokens(of(d))), " 合计"), ...shown.map(([id, name, color]) => h("div", { className: "key" }, h("i", { style: { background: color } }), h("strong", {}, tokens(d.groups.get(id) ?? 0)), h("span", { className: "dim" }, name)))],
    }),
    h("p", { className: "note" }, "颜色较浅的最近两天还在上报，数字会继续增加。"));
}

function table(head, rows, width) {
  return h("div", { className: "scroll" }, h("table", { style: { minWidth: `${width}px` } },
    h("thead", {}, h("tr", {}, head.map((text) => h("th", { scope: "col" }, text)))),
    h("tbody", {}, rows.map(([name, ...cells]) => h("tr", {}, h("th", { scope: "row" }, name), cells.map((cell) => h("td", {}, cell)))))));
}

function agentTable(days) {
  const first = days[0].day;
  const totals = new Map();
  for (const row of data.tokens) {
    if (row.day < first) continue;
    const t = totals.get(row.agent) ?? { input: 0, cacheRead: 0, cacheWrite: 0, output: 0 };
    for (const field of Object.keys(t)) t[field] += row[field];
    totals.set(row.agent, t);
  }
  const all = sum([...totals.values()].map(used));
  const rows = [...totals].sort((a, b) => used(b[1]) - used(a[1])).map(([agent, t]) => [
    key(colorOf(agent), nameOf(agent), true),
    tokens(used(t)), all ? `${((used(t) / all) * 100).toFixed(1)}%` : "0%", tokens(t.input), state.cache ? tokens(t.cacheRead) : "不计入", tokens(t.cacheWrite), tokens(t.output),
  ]);
  return h("section", { className: "card" }, h("h2", {}, "各 Agent 用量"),
    rows.length ? table(["Agent", "Token", "占比", "输入", "缓存读取", "缓存写入", "输出"], rows, 600) : h("p", { className: "note" }, "这段时间还没有 Token 用量。"));
}

function shares() {
  const group = (title, rows) => {
    const all = sum(rows.map((row) => row.installs));
    return h("div", {}, h("h2", {}, title), rows.map(({ name, installs }) =>
      h("div", { className: "share" }, h("div", {}, h("span", { title: name }, name), h("span", {}, `${int(installs)} · ${Math.round((installs / all) * 100)}%`)),
        h("div", { className: "track" }, h("div", { style: { width: `${(installs / all) * 100}%` } })))));
  };
  const older = sum(data.versions.slice(VERSIONS_SHOWN).map((v) => v.installs));
  return h("section", { className: "card" },
    group("系统（活跃安装）", data.platforms.map((p) => ({ ...p, name: SYSTEMS[p.name] ?? p.name }))),
    group("版本（活跃安装）", [...data.versions.slice(0, VERSIONS_SHOWN), ...(older ? [{ name: "其他版本", installs: older }] : [])]));
}

function dailyTable(days, groups) {
  const rows = [...days].reverse().map((d, i) => [
    dayName(d.day) + (i === 0 ? "（今天）" : ""), int(d.active), int(d.opened), int(d.fresh), tokens(d.total), ...groups.map(([id]) => tokens(d.groups.get(id) ?? 0)),
  ]);
  return h("section", { className: "card" },
    h("div", { className: "row" }, h("h2", { className: "grow" }, "每日明细"), h("button", { className: "button small", onclick: () => exportCsv(days) }, "导出 CSV")),
    table(["日期", "活跃", "打开", "新增", "Token", ...groups.map(([, name]) => name)], rows, 480 + groups.length * 95));
}

/** The days as shown (system, cache reads or not), with exact numbers and every agent on its own. */
function exportCsv(days) {
  const agents = [...new Set(days.flatMap((d) => [...d.agents.keys()]))].sort();
  const lines = [["日期", "活跃", "打开", "新增", "Token", ...agents], ...[...days].reverse().map((d) => [d.day, d.active, d.opened, d.fresh, d.total, ...agents.map((a) => d.agents.get(a) ?? 0)])];
  // The mark at the start has Excel read it as UTF-8.
  const url = URL.createObjectURL(new Blob([`﻿${lines.map((line) => line.join(",")).join("\r\n")}\r\n`], { type: "text/csv" }));
  h("a", { href: url, download: `duolo-usage-${data.today}-${data.range}d-${data.platform}${state.cache ? "" : "-no-cache-reads"}.csv` }).click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

load();
