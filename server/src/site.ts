// Public website, downloads, privacy, terms, and app store support pages.
//
// Pages pick their language from Accept-Language, or `?lang=zh-CN` (remembered in a cookie). The home, download
// and support pages take their words from locales/*.json (site.*, 14 languages); the privacy policy and terms are
// legal texts in English and Simplified Chinese only (site/*.html), and other languages get the English one with a
// note. Pages run no scripts: tabs, menus and answers are radio buttons and <details>.

import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import type { FastifyInstance, FastifyReply, FastifyRequest } from "fastify";
import QRCode from "qrcode";

import { sendApk, type ApkMirror } from "./apk.js";
import { APP_STORE, PLAY_STORE } from "./app-update.js";
import { matchLocale, t, type Locale } from "./i18n.js";
import { PACKAGES, RELEASES, REPO, Releases, type Package } from "./releases.js";

const dir = process.env.DUOLO_SITE_DIR ?? fileURLToPath(new URL("../site/", import.meta.url));
/** 有译本的法律文本语言；其他语言用英文版。 */
const LEGAL_LOCALES = ["en", "zh-CN"] as const;

const files = new Map<string, string>();
export function file(name: string): string {
  let text = files.get(name);
  if (text === undefined) {
    text = readFileSync(`${dir}/${name}`, "utf8");
    files.set(name, text);
  }
  return text;
}

const escape = (text: string) =>
  text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

/** The language: `?lang=` (remembered in a cookie), then the cookie, then Accept-Language. */
function localeOf(request: FastifyRequest, reply?: FastifyReply): Locale {
  const lang = (request.query as Record<string, unknown> | undefined)?.lang;
  if (typeof lang === "string" && lang) {
    const picked = matchLocale(lang);
    reply?.header("set-cookie", `lang=${picked}; Path=/; Max-Age=31536000; SameSite=Lax`);
    return picked;
  }
  const saved = /(?:^|;\s*)lang=([\w-]+)/.exec(request.headers.cookie ?? "")?.[1];
  return matchLocale(saved ? `${saved},${request.headers["accept-language"] ?? ""}` : request.headers["accept-language"]);
}

/** The visitor's system, from the User-Agent: which download to offer first. */
type Os = "mac" | "windows" | "linux" | "phone";
function osOf(request: FastifyRequest): { os: Os; arm: boolean; phone: "ios" | "android" | null } {
  const ua = request.headers["user-agent"] ?? "";
  if (/iPhone|iPad|iPod/.test(ua)) return { os: "phone", arm: true, phone: "ios" };
  if (/Android/.test(ua)) return { os: "phone", arm: true, phone: "android" };
  if (/Windows/.test(ua)) return { os: "windows", arm: false, phone: null };
  if (/Linux|X11|CrOS/.test(ua)) return { os: "linux", arm: /aarch64|arm64/i.test(ua), phone: null };
  return { os: "mac", arm: false, phone: null };
}

/** Chat apps' built-in browsers (WeChat, QQ, DingTalk, Weibo), which open neither app stores nor .apk downloads. */
const inAppBrowser = (request: FastifyRequest) => /MicroMessenger|\bQQ\/|DingTalk|Weibo/i.test(request.headers["user-agent"] ?? "");

const ICON = {
  github: '<path d="M12 .5a11.5 11.5 0 0 0-3.64 22.41c.58.1.79-.25.79-.56v-2c-3.2.7-3.88-1.37-3.88-1.37-.52-1.33-1.28-1.69-1.28-1.69-1.05-.71.08-.7.08-.7 1.16.08 1.77 1.19 1.77 1.19 1.03 1.77 2.7 1.26 3.36.96.1-.75.4-1.26.73-1.55-2.55-.29-5.24-1.28-5.24-5.69 0-1.26.45-2.28 1.19-3.09-.12-.29-.52-1.46.11-3.05 0 0 .97-.31 3.17 1.18a11 11 0 0 1 5.77 0c2.2-1.49 3.17-1.18 3.17-1.18.63 1.59.23 2.76.11 3.05.74.81 1.19 1.83 1.19 3.09 0 4.42-2.7 5.39-5.26 5.68.41.36.78 1.06.78 2.14v3.17c0 .31.21.67.8.56A11.5 11.5 0 0 0 12 .5Z" fill="currentColor" stroke="none"/>',
  apple: '<path d="M16.37 12.6c-.02-2.3 1.88-3.4 1.97-3.46-1.07-1.57-2.74-1.78-3.33-1.8-1.42-.15-2.77.83-3.49.83-.72 0-1.83-.81-3.01-.79-1.55.02-2.98.9-3.78 2.29-1.61 2.8-.41 6.94 1.16 9.21.77 1.11 1.68 2.36 2.88 2.31 1.16-.05 1.6-.75 3-.75s1.79.75 3.02.73c1.25-.02 2.04-1.13 2.8-2.25.88-1.29 1.25-2.54 1.27-2.6-.03-.01-2.43-.93-2.49-3.72ZM14.07 5.85c.64-.78 1.07-1.85.95-2.92-.92.04-2.03.61-2.69 1.39-.59.68-1.11 1.77-.97 2.82 1.03.08 2.07-.52 2.71-1.29Z" fill="currentColor" stroke="none"/>',
  play: '<path d="M4 2.8c-.3.3-.5.8-.5 1.4v15.6c0 .6.2 1.1.5 1.4l9-9.2zM14.2 13.2l2.6 2.6-11 6.3c-.5.3-1 .3-1.3.1zM14.2 10.8l-9.7-9c.3-.2.8-.2 1.3.1l11 6.3zM18 9l3 1.7c.9.5.9 2.1 0 2.6L18 15l-2.9-3z" fill="currentColor" stroke="none"/>',
  windows: '<path d="M3 5.5 10.5 4.5v7H3zM12 4.3 21 3v8.5h-9zM3 12.5h7.5v7L3 18.5zM12 12.5h9V21l-9-1.3z" fill="currentColor" stroke="none"/>',
  linux: '<path d="M12 3c-2.2 0-3.5 1.8-3.5 4.2 0 1.3.3 2.2-.6 3.6C6.7 12.6 5 14.6 5 17c0 .8.3 1.5.8 2M12 3c2.2 0 3.5 1.8 3.5 4.2 0 1.3-.3 2.2.6 3.6 1.2 1.8 2.9 3.8 2.9 6.2 0 .8-.3 1.5-.8 2M8.5 20.5c1 .4 2.2.5 3.5.5s2.5-.1 3.5-.5M10 8h.01M14 8h.01M10.5 10.5c.9.6 2.1.6 3 0"/>',
  phone: '<rect x="7" y="2.5" width="10" height="19" rx="2.5"/><path d="M11 18.5h2"/>',
  download: '<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>',
  globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.7 3.8 5.7 3.8 9s-1.3 6.3-3.8 9c-2.5-2.7-3.8-5.7-3.8-9S9.5 5.7 12 3Z"/>',
  lock: '<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>',
  check: '<path d="m5 12 5 5 9-10"/>',
  idle: '<path d="M12 3a9 9 0 1 0 9 9"/><path d="M12 7v5l3 2"/>',
  swap: '<path d="M7 7h10l-3-3M17 17H7l3 3"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  terminal: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="m7 9 3 3-3 3M13 15h4"/>',
  plug: '<path d="M9 2v6M15 2v6M6 8h12v4a6 6 0 0 1-12 0zM12 18v4"/>',
  web: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18M7 6.5h.01M10 6.5h.01"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  language: '<path d="M4 5h8M8 3v2M5.5 5c.6 3.5 3 6.5 6.5 8M10.5 5C10 8.5 7.5 11.5 4 13M13 21l4-10 4 10M14.5 17.5h5"/>',
  desktop: '<rect x="2" y="4" width="20" height="13" rx="2"/><path d="M8 21h8M12 17v4"/>',
  code: '<path d="m8 8-5 4 5 4M16 8l5 4-5 4M14 4l-4 16"/>',
};
const icon = (name: keyof typeof ICON, size = 20) =>
  `<svg class="i" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICON[name]}</svg>`;
/** Duolo's mark: two circles. */
const mark = (size: number, color = "#2bd27a") =>
  `<svg width="${size}" height="${size}" viewBox="0 0 63.02 63.02" aria-hidden="true"><circle cx="23.92" cy="31.51" r="23.92" fill="${color}"/><circle cx="39.1" cy="31.51" r="21.16" fill="none" stroke="${color}" stroke-width="5.52"/></svg>`;

/** Built-in agents the page shows. Their icons are the plugins' (site/agents/*.svg, copied from
 *  crates/duolo-agent/agents/<id>/icon.svg; the test checks they match). */
const AGENTS = [
  { id: "claude", name: "Claude Code", color: "#d97757" },
  { id: "codex", name: "Codex" },
  { id: "gemini", name: "Gemini CLI" },
  { id: "copilot", name: "GitHub Copilot" },
  { id: "opencode", name: "OpenCode" },
  { id: "grok", name: "Grok" },
  { id: "qwen", name: "Qwen Code" },
  { id: "kimi", name: "Kimi Code" },
  { id: "kilo", name: "Kilo Code" },
  { id: "cline", name: "Cline" },
  { id: "goose", name: "goose" },
  { id: "codebuddy", name: "WorkBuddy Code" },
  { id: "dsh", name: "DeepSeek Harness" },
  { id: "hermes", name: "Hermes" },
  { id: "antigravity", name: "Antigravity" },
  { id: "pi", name: "pi" },
];
const agentIcon = (id: string, color = "currentColor", size = 18) =>
  `<span class="agent" style="width:${size}px;height:${size}px;background:${color};-webkit-mask:url(/agents/${id}.svg) center/contain no-repeat;mask:url(/agents/${id}.svg) center/contain no-repeat"></span>`;

/** The language menu: each language is named in itself, never translated. */
const LANGUAGES: [Locale, string][] = [
  ["en", "English"], ["zh-CN", "简体中文"], ["zh-TW", "繁體中文"], ["ja", "日本語"], ["ko", "한국어"], ["es", "Español"], ["fr", "Français"],
  ["de", "Deutsch"], ["pt-BR", "Português (Brasil)"], ["ru", "Русский"], ["it", "Italiano"], ["tr", "Türkçe"], ["vi", "Tiếng Việt"], ["id", "Bahasa Indonesia"],
];

/** What a page needs to know about the site and the visitor. */
interface Ctx {
  site: URL;
  locale: Locale;
  version: string | null;
  qr: string;
  visitor: ReturnType<typeof osOf>;
}

/** Text helpers for one language: escaped text, a title whose second line is dimmed, a number with its unit. */
function words(locale: Locale) {
  const tr = (key: string, vars: Record<string, string | number> = {}) => escape(t(locale, key, vars));
  const lines = (key: string) => tr(key).replace(/\n/g, "<br>");
  const titled = (key: string) => {
    const [first, ...rest] = tr(key).split("\n");
    return rest.length ? `${first}<br><span class="mute">${rest.join("<br>")}</span>` : first;
  };
  return { tr, lines, titled };
}

/** A page: `wide` pages lay out their own sections; `base` is what the menu's section links start with. */
function page(ctx: Ctx, title: string, body: string, wide = false, base = "/"): string {
  const { site, locale } = ctx;
  const { tr } = words(locale);
  const current = LANGUAGES.find(([code]) => code === locale)?.[1] ?? "English";
  const menu = `<details class="lang"><summary aria-label="${tr("site.language")}">${icon("globe", 16)}<span>${escape(current)}</span></summary><div>${LANGUAGES.map(
    ([code, name]) => `<a href="?lang=${code}" lang="${code}"${code === locale ? ' aria-current="true"' : ""}>${escape(name)}</a>`,
  ).join("")}<p>${tr("site.languageNote")}</p></div></details>`;
  return `<!doctype html>
<html lang="${locale}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escape(title)}</title>
<meta name="description" content="${tr("site.description")}">
<meta property="og:title" content="Duolo — ${tr("site.tagline")}">
<meta property="og:description" content="${tr("site.description")}">
<meta property="og:image" content="${site.origin}/icon.png">
<meta name="theme-color" content="#0a0b0d">
<link rel="icon" type="image/png" href="/favicon.png">
<style>${STYLE}</style>
</head>
<body>
<header class="top"><div class="wrap bar">
<a class="brand" href="/"><img src="/icon.png" alt="" width="28" height="28">Duolo</a>
<nav class="links"><a href="${base}#features">${tr("site.navFeatures")}</a><a href="${base}#bot">Duolo Bot</a><a href="${base}#phone">${tr("site.navPhone")}</a><a href="${base}#light">${tr("site.navLight")}</a><a href="${base}#compare">${tr("site.navCompare")}</a><a href="${REPO}#readme">${tr("site.navDocs")}</a><a href="${REPO}/releases">${tr("site.changelog")}</a></nav>
<div class="end">${menu}<a class="ghost" href="${REPO}" aria-label="GitHub">${icon("github", 20)}</a><a class="button light small" href="/download">${tr("site.navDownload")}</a></div>
</div></header>
<main class="${wide ? "pg" : "wrap doc"}">${body}</main>
<footer class="foot"><div class="wrap foot-bar">
<span class="copy">© 2026 Aita Technology (Hangzhou) Co., Ltd. · ${tr("site.footerNote")}</span>
<a href="/privacy">${tr("site.privacy")}</a><a href="/terms">${tr("site.terms")}</a><a href="/support">${tr("site.support")}</a><a href="${REPO}">GitHub</a>
</div></footer>
</body>
</html>`;
}

/** The version shown next to a download, when it is known. */
const versioned = (ctx: Ctx, rest: string) => (ctx.version ? `v${escape(ctx.version)} · ${rest}` : rest);

const storeButtons = (ctx: Ctx) => {
  const { tr } = words(ctx.locale);
  return `<div class="stores"><a class="store" href="${APP_STORE}">${icon("apple", 22)}<span><small>${tr("site.storeApple")}</small><b>App Store</b></span></a><a class="store" href="${PLAY_STORE}">${icon("play", 20)}<span><small>${tr("site.storeGoogle")}</small><b>Google Play</b></span></a></div>`;
};

/**
 * The download card: a tab per system (radio buttons, the visitor's checked), each with its main button, a one-line
 * install command and a link to every package. `name` keeps two cards on one page apart.
 */
function downloadCard(ctx: Ctx, name: string): string {
  const { tr } = words(ctx.locale);
  const { site, visitor } = ctx;
  const tabs: [Os, string, string][] = [["mac", "macOS", icon("apple", 16)], ["windows", "Windows", icon("windows", 15)], ["linux", "Linux", icon("linux", 16)], ["phone", tr("site.tabPhone"), icon("phone", 16)]];
  const radios = tabs.map(([os]) => `<input type="radio" name="${name}" id="${name}-${os}"${os === visitor.os ? " checked" : ""}>`).join("");
  const labels = tabs.map(([os, label, glyph]) => `<label for="${name}-${os}">${glyph}${label}</label>`).join("");
  const desktop = (os: Os, pkg: Package, glyph: string, title: string, note: string, shell: string, cmd: string, meta: string) =>
    `<div class="pane p-${os}"><a class="dl" href="/download/${pkg}">${glyph}<span><b>${title}</b><small>${note}</small></span>${icon("download", 20)}</a>
<div class="cmd"><span class="shell">${shell}</span><code>${escape(cmd)}</code></div>
<p class="meta">${versioned(ctx, meta)} · <a href="/download#packages">${tr("site.dlAll")}</a></p></div>`;
  const linux = visitor.arm ? "appimage-arm64" : "appimage";
  return `<div class="dlcard" id="get">${radios}<div class="segs" role="presentation">${labels}</div>
${desktop("mac", "mac", icon("apple", 24), tr("site.download"), tr("site.dlMacNote"), "Homebrew", "brew install --cask ottermind/duolo/duolo", `${tr("site.dlSigned")} · ${tr("site.dlUpdates")}`)}
${desktop("windows", "windows", icon("windows", 22), tr("site.dlWindows"), tr("site.dlWindowsNote"), "PowerShell", `irm ${site.origin}/install.ps1 | iex`, `Windows 10 · 11 · ${tr("site.dlUpdates")}`)}
${desktop("linux", linux, icon("linux", 24), tr("site.dlLinux"), tr("site.dlLinuxNote"), "Shell", `curl -fsSL ${site.origin}/install.sh | sh`, `x86_64 · ARM64 · ${tr("site.dlUpdates")}`)}
<div class="pane p-phone"><div class="qr">${ctx.qr}</div><div class="qr-text"><b>${tr("site.qrTitle")}</b><p>${tr("site.qrBody")}</p>${storeButtons(ctx)}<p class="far">${tr("site.phoneFar", { host: site.host })}</p></div></div>
</div>`;
}

/** A group of horizontal bars, each on the group's own scale; `[low, high]` draws a range. */
function bars(title: string, note: string, rows: [string, boolean, number | [number, number], string, string][]): string {
  const top = Math.max(...rows.map(([, , v]) => (Array.isArray(v) ? v[1] : v)));
  const pct = (n: number) => `${((n / top) * 100).toFixed(1)}%`;
  return `<div class="bgroup"><p>${title}<span>${note}</span></p>${rows
    .map(([who, me, v, label, times]) => {
      const bar = Array.isArray(v)
        ? `<i class="fill flat" style="width:${pct(v[0])}"></i><i class="range" style="left:${pct(v[0])};width:${pct(v[1] - v[0])}"></i>`
        : `<i class="fill" style="width:${pct(v)}"></i>`;
      return `<div class="brow${me ? " me" : ""}" title="${who}: ${label}"><span class="who">${who}</span><span class="track">${bar}</span><span class="val">${label}${times ? `<i>${times}</i>` : ""}</span></div>`;
    })
    .join("")}</div>`;
}

/** Tasks, commands and code in the home page illustrations are samples, like the screenshots, and stay untranslated. */
function home(ctx: Ctx): string {
  const { locale } = ctx;
  const { tr, lines, titled } = words(locale);
  const label = (n: string, key: string) => `<p class="label">${n} · ${tr(key)}</p>`;
  const MB = (n: number | string) => `${n} MB`;
  const sec = (n: string) => tr("site.seconds", { n });
  const D = "Duolo", O = "Orca", T = "T3 Code";
  const step = (n: string, title: string, body: string) => `<li><span class="num mono">${n}</span><b>${tr(title)}</b><span>${tr(body)}</span></li>`;
  const tick = (title: string, body: string) => `<li><span class="tick">${icon("check", 11)}</span><span><b>${tr(title)}</b><span>${tr(body)}</span></span></li>`;
  const yes = (key?: string) => `<td><span class="y">✓${key ? ` ${tr(key)}` : ""}</span></td>`;
  const them = (key: string) => `<td><span class="m">${tr(key)}</span></td>`;
  const none = `<td><span class="n">–</span></td>`;
  const row = (key: string, ...cells: string[]) => `<tr><td>${tr(key)}</td>${cells.join("")}</tr>`;
  const more = (glyph: keyof typeof ICON, title: string, body: string) => `<article class="card"><span class="ic">${icon(glyph, 18)}</span><h3>${tr(title)}</h3><p>${tr(body)}</p></article>`;
  const faq = (q: string, a: string, open = false) => `<details${open ? " open" : ""}><summary>${tr(q)}</summary><p>${tr(a)}</p></details>`;
  const diskRow = (title: string, state: string, tone: string, size: string, result: string, done: string) =>
    `<div class="drow"><b>${title}</b><span class="mono size">${size}</span><span class="mono ${tone}">${state}</span><span class="mono ${done}">${result}</span></div>`;
  const wave = [12, 24, 34, 18, 28, 40, 22, 14, 30, 20, 10].map((h) => `<i style="height:${h}px"></i>`).join("");
  const github = `<a href="${REPO}/issues">GitHub</a>`;

  return page(
    ctx,
    `Duolo — ${t(locale, "site.tagline")}`,
    `<section id="top" class="hero dots"><div class="glow"></div><div class="wrap hero-in">
<div class="hero-copy">
<p class="status mono"><span class="dot"></span>${tr("site.heroStatus")}</p>
<h1>${tr("site.heroLine1")}<br><span class="accent">${tr("site.heroLine2")}</span><span class="cursor"></span></h1>
<p class="lead">${tr("site.intro")}</p>
${downloadCard(ctx, "os")}
</div>
<div class="stack" aria-hidden="true">
<div class="tcard back"><p class="thead">${agentIcon("claude", "#d97757", 15)}<b>Fix login redirect</b><span class="pill ok">✓ reviewed</span></p><p class="dim mono">fix/login-redirect · <i class="ins">+9</i> <i class="del">−3</i></p><p class="okline mono">Codex review · no issues</p></div>
<div class="tcard mid"><p class="thead">${agentIcon("codex", "#c9cdd3", 15)}<b>Stripe billing</b><span class="pill run">◐ working</span></p><p class="dim mono">feat/stripe-billing · <i class="ins">+212</i> <i class="del">−19</i></p><p class="mono">● Read src/billing/webhook.ts</p><p class="mono">● Writing tests for invoice.paid…</p></div>
<div class="tcard front"><p class="thead">${agentIcon("claude", "#d97757", 15)}<b>Export orders as CSV</b><span class="pill wait">● needs you</span></p><p class="dim mono">feat/order-csv-export · <i class="ins">+48</i> <i class="del">−6</i></p><p class="mono">● Ran pnpm test — 42 passed</p><div class="ask mono">Run the migration on staging?<p><span>1. Yes</span><span>2. No</span></p></div></div>
</div>
</div></section>

<section class="strip"><div class="wrap strip-in">
<p class="count"><b>16<span class="accent">+</span></b><span class="mono">${tr("site.agentsBuiltIn")}</span></p>
<p class="names">${AGENTS.map((a, i) => `<span${i < 4 ? ' class="hi"' : ""}>${a.name}</span>`).join("")}</p>
</div></section>

<section id="features" class="wrap sec">
<div class="head"><div><p class="label">${tr("site.featuresLabel")}</p><h2>${titled("site.featuresTitle")}</h2></div><p class="body">${tr("site.featuresBody")}</p></div>
<div class="bento">
<article class="card span4 col"><div class="intro">${label("01", "site.reviewLabel")}<h3 class="big">${lines("site.reviewTitle")}</h3><p class="body sm">${tr("site.reviewBody1")}</p></div>
<div class="mono review" aria-hidden="true"><p class="rhead">${agentIcon("codex", "#c9cdd3", 14)} Codex · reviewing feat/stripe-billing<span>read-only</span></p>
<div><p><span class="p1">P1</span>webhook.ts:41 — the signature is checked after the body is parsed; verify the raw body first.</p><p><span class="p2">P2</span>invoice.paid is handled twice when Stripe retries; store the event id.</p>
<p class="fakes"><span class="fake primary">Send to Claude ↵</span><span class="fake">Hand off to Codex</span></p></div></div></article>
<article class="card span2 col">${label("02", "site.statusLabel")}<h3>${lines("site.statusTitle")}</h3>
<div class="states" aria-hidden="true"><p class="on"><span>Export orders</span><em class="mono wait">● needs you</em></p><p><span>Stripe billing</span><em class="mono run">◐ working</em></p><p><span>Login redirect</span><em class="mono okc">✓ reviewed</em></p><p><span>Paginate API</span><em class="mono bad">✕ failed</em></p></div>
<p class="mono note">${tr("site.statusMockNote")}</p></article>
<article class="card span2 col">${label("03", "site.handoffLabel")}<h3>${lines("site.handoffTitle")}</h3>
<div class="mono relayed" aria-hidden="true"><p class="who"><i style="background:#d97757"></i>Claude<span>feat/cursor-paging</span></p>
<div class="branch"><p class="dim">↳ handoff --to codex --fork</p><p class="who"><i style="background:#c9cdd3"></i>Codex<span>feat/keyset-paging</span></p></div>
<p class="who"><i class="you"></i>${tr("site.handoffMockYou")}<span>${tr("site.handoffMockKeep")}</span></p></div></article>
<article class="card span4 row"><div class="intro">${label("04", "site.voiceLabel")}<h3 class="big">${lines("site.voiceTitle")}</h3><p class="body sm">${tr("site.voiceBody1")}</p></div>
<div class="mono voice" aria-hidden="true"><p class="wave">${wave}<span class="dim">${tr("site.voiceHolding")} · 0:04</span></p>
<p class="heard">把 use state 那个 hook 加上，export CSV 也挪到 orders ts 里</p>
<p class="fixed">把 <em>useState</em> 那个 hook 加上，<em>exportCsv</em> 也挪到 <em>orders.ts</em> 里</p></div></article>
<article class="card span3 col">${label("05", "site.limitsLabel")}<h3>${tr("site.limitsTitle")}</h3><p class="body sm">${tr("site.limitsBody")}</p>
<div class="mono meters" aria-hidden="true"><p><span>personal</span><i class="full"></i><em class="bad">100%</em></p><p><span>work</span><i><b style="width:18%"></b></i><em>18%</em></p><p class="dim">→ ${tr("site.limitsSwitched")}</p></div></article>
<article class="card span3 col">${label("06", "site.lostLabel")}<h3>${tr("site.lostTitle")}</h3><p class="body sm">${tr("site.lostBody")}</p>
<div class="mono log" aria-hidden="true"><p><span class="dim">close</span> Export orders as CSV</p><p><span class="okc">✓</span> 3 files committed to feat/order-csv-export</p><p><span class="okc">✓</span> worktree removed · branch kept</p></div></article>
</div>
</section>

<section id="bot" class="wrap sec split">
<div class="half">${label("07", "site.botLabel")}<h2>${titled("site.botTitle")}</h2><p class="body">${tr("site.botBody")}</p>
<ol class="steps">${step("01", "site.botStep1", "site.botStep1Body")}${step("02", "site.botStep2", "site.botStep2Body")}${step("03", "site.botStep3", "site.botStep3Body")}${step("04", "site.botStep4", "site.botStep4Body")}</ol>
<p class="rule">${icon("lock", 18)}<span>${tr("site.botRule")}</span></p></div>
<div class="half chat" aria-hidden="true">
<div class="card convo"><p class="chead">${mark(22)}<b>Duolo Bot</b><span class="mono">3 at work · 1 needs you</span></p>
<p class="me">Split the orders export into monthly files and add tests; also move us to React 19.</p>
<p>Two tasks. They don't depend on each other, so both can start now:</p>
<div class="plan"><p><span class="mono dim">1</span><span>Monthly order export <em>· shop</em></span><span class="mono"><b class="claude">Claude</b> writes → Codex reviews</span></p>
<p><span class="mono dim">2</span><span>Upgrade to React 19 <em>· shop</em></span><span class="mono">Codex writes → <b class="claude">Claude</b> reviews</span></p>
<p class="fakes"><span class="fake primary">Approve and start</span><span class="fake">Change it</span></p></div></div>
<div class="card mono timeline"><p class="dim">then it follows up</p>
<p><span>14:02</span><i style="background:#4493f8"></i><b>Both tasks started; back in 20 minutes</b></p>
<p><span>14:23</span><i style="background:#f85149"></i><b>React 19: Claude found 2 issues, sent back to Codex</b></p>
<p><span>14:38</span><i style="background:#ab7df8"></i><b>React 19: fixed, second review running</b></p>
<p><span>14:41</span><i style="background:#2bd27a"></i><b>Order export: review passed, <em class="wait">ready to merge →</em></b></p></div>
</div>
</section>

<section id="phone" class="band"><div class="wrap split">
<div class="half">${label("08", "site.phoneLabel")}<h2>${lines("site.phoneTitle")}</h2><p class="body">${tr("site.phoneBody")}</p>
<div class="card qrcard"><div class="qr">${ctx.qr}</div><div><b>${tr("site.qrTitle")}</b><p>${tr("site.qrBodyShort")}</p>${storeButtons(ctx)}<a class="apk" href="/download/apk">${tr("site.apk")}</a></div></div>
<ol class="pairing">${["site.pair1", "site.pair2", "site.pair3"].map((key, i) => `<li><span class="mono">0${i + 1}</span>${tr(key)}</li>`).join("")}</ol></div>
<div class="half phones"><div class="glow"></div>
<img class="ph back" src="/shots/phone-tasks.webp" width="780" height="1688" alt="${tr("site.phoneTasksAlt")}" loading="lazy">
<img class="ph" src="/shots/phone-bot.webp" width="780" height="1688" alt="${tr("site.phoneBotAlt")}" loading="lazy"></div>
</div></section>

<section class="wrap sec">
<div class="head"><div>${label("09", "site.realLabel")}<h2>${titled("site.realTitle")}</h2></div><p class="body">${tr("site.realBody")}</p></div>
<div class="frame"><img src="/shots/desktop.webp" width="2400" height="1500" alt="${tr("site.realAlt")}" loading="lazy"></div>
<ul class="caps">${[["#4493f8", "site.realCap1"], ["#d29922", "site.realCap2"], ["#ab7df8", "site.realCap3"], ["#f85149", "site.realCap4"]].map(([c, key]) => `<li><i style="background:${c}"></i>${tr(key)}</li>`).join("")}</ul>
</section>

<section id="light" class="wrap sec">
<div class="head"><div>${label("10", "site.lightLabel")}<h2>${titled("site.lightTitle")}</h2></div><p class="body">${tr("site.lightBody")}</p></div>
<div class="stats">
<div class="stat"><b>33<small>MB</small></b><span>${tr("site.statMac")}</span><em>${tr("site.statMacNote")}</em></div>
<div class="stat"><b>1/3</b><span>${tr("site.statMemory")}</span><em>${tr("site.statMemoryNote")}</em></div>
<div class="stat"><b>1/2</b><span>${tr("site.statCpu")}</span><em>${tr("site.statCpuNote")}</em></div>
<div class="stat"><b>${sec("1.0")}</b><span>${tr("site.statStart")}</span><em>${tr("site.statStartNote")}</em></div>
</div>
<div class="charts">
<div class="card chart"><h3>${tr("site.sizeTitle")}</h3><p class="sub">${tr("site.sizeNote")}</p><div class="bars">
${bars(tr("site.rowMac"), "MB", [[D, true, 33, MB(33), ""], [O, false, 262, MB(262), "8×"], [T, false, 249, MB(249), "7.5×"]])}
${bars(tr("site.rowWindows"), "MB", [[D, true, 12, MB(12), ""], [O, false, 208, MB(208), "17×"], [T, false, 415, MB(415), "34×"]])}
${bars(tr("site.rowInstalled"), "MB", [[D, true, 75, MB(75), ""], [O, false, 650, MB(650), "9×"], [T, false, 636, MB(636), "8.5×"]])}
${bars(tr("site.rowIphone"), "MB", [[D, true, 10.5, MB(10.5), ""], [O, false, 37.6, MB(37.6), "3.6×"], [T, false, 126.7, MB(126.7), "12×"]])}
${bars(tr("site.rowAndroid"), "MB", [[D, true, 4.5, MB(4.5), ""], [O, false, 127, MB(127), "28×"], [T, false, 148, MB(148), "33×"]])}
</div></div>
<div class="col gap">
<div class="card chart"><h3>${tr("site.runTitle")}</h3><p class="sub">${tr("site.runNote")}</p><div class="bars">
${bars(tr("site.rowMemory"), tr("site.rangeNote"), [[D, true, [160, 370], "160–370", ""], [O, false, [940, 1060], "940–1,060", "3–6×"]])}
${bars(tr("site.rowCpuIdle"), tr("site.average"), [[D, true, 1.3, "1.3%", ""], [O, false, 2.6, "2.6%", "2×"]])}
${bars(tr("site.rowCpuBusy"), tr("site.average"), [[D, true, 3.5, "3.5%", ""], [O, false, 9.9, "9.9%", "2.8×"]])}
${bars(tr("site.rowStartup"), tr("site.median"), [[D, true, 1.0, sec("1.0"), ""], [O, false, 1.6, sec("1.6"), "1.6×"]])}
</div></div>
<div class="card idle"><span class="ic">${icon("idle", 18)}</span><p><b>${tr("site.idleTitle")}</b> ${tr("site.idleBody")}</p></div>
</div>
</div>
<div class="why">
<div><p class="label dim">${tr("site.whyDesktop")}</p><p><span class="mono">${tr("site.whyThem")}</span>${tr("site.whyDesktopThem")}</p><p class="us"><span class="mono">Duolo</span>${tr("site.whyDesktopUs")}</p></div>
<div><p class="label dim">${tr("site.whyPhone")}</p><p><span class="mono">${tr("site.whyThem")}</span>${tr("site.whyPhoneThem")}</p><p class="us"><span class="mono">Duolo</span>${tr("site.whyPhoneUs")}</p></div>
</div>
<details class="method"><summary class="mono">${tr("site.methodShow")}</summary><div><div class="scroll"><table class="mono">
<thead><tr><th></th><th>Duolo</th><th>Orca</th><th>T3 Code</th></tr></thead><tbody>
${[
  ["site.rowMac", MB(33), MB(262), MB(249)], ["site.rowWindows", MB(12), MB(208), MB(415)], ["site.rowInstalled", MB(75), MB(650), MB(636)],
  ["site.rowIphone", MB(10.5), MB(37.6), MB(126.7)], ["site.rowAndroid", MB(4.5), MB(127), MB(148)], ["site.rowMemory", "160–370 MB", "940–1,060 MB", ""],
  ["site.rowCpuIdle", "1.3%", "2.6%", ""], ["site.rowCpuBusy", "3.5%", "9.9%", ""], ["site.rowGpu", "0%", "0–1%", ""], ["site.rowStartup", sec("1.0"), sec("1.6"), ""],
].map(([key, ...cells]) => `<tr><td>${tr(key)}</td>${cells.map((c) => `<td>${c || tr("site.notMeasured")}</td>`).join("")}</tr>`).join("")}
</tbody></table></div><p>${tr("site.method")}</p></div></details>
</section>

<section id="disk" class="wrap sec"><div class="diskbox">
<div class="half">${label("11", "site.diskLabel")}<h2>${titled("site.diskTitle")}</h2><p class="body">${tr("site.diskBody")}</p>
<ul class="ticks">${tick("site.diskMerged", "site.diskMergedBody")}${tick("site.diskUnmerged", "site.diskUnmergedBody")}${tick("site.diskBusy", "site.diskBusyBody")}</ul>
<p class="note">${tr("site.diskNote")}</p></div>
<div class="half col gap">
<div class="card report"><p class="rtitle">${mark(18)}<b>${tr("site.diskReport")}</b><span class="mono">09:00 · ${tr("site.diskIdle", { count: 5 })}</span></p>
${diskRow("Dark mode for settings", tr("site.diskStateMerged"), "okc", "3.2 GB", tr("site.diskArchived"), "accent")}
${diskRow("Fix the cart badge", tr("site.diskStateMerged"), "okc", "2.6 GB", tr("site.diskArchived"), "accent")}
${diskRow("Upgrade to React 19", tr("site.diskStateCommits", { count: 3 }), "wait", "1.9 GB", tr("site.diskCleaned", { dir: "node_modules" }), "soft")}
${diskRow("Rust sidecar for exports", tr("site.diskStateFiles", { count: 1 }), "wait", "6.4 GB", tr("site.diskCleaned", { dir: "target" }), "soft")}
${diskRow("Stripe billing webhooks", tr("site.diskStateBusy"), "run", "1.1 GB", tr("site.diskSkipped"), "dim")}
</div>
<div class="card freed"><p><span>${tr("site.diskUsage")}</span><b>−14.1 GB</b></p>
${bars("", "", [[tr("site.diskBefore"), false, 16.8, "16.8 GB", ""], [tr("site.diskAfter"), true, 2.7, "2.7 GB", ""]])}
<p class="mono note">${tr("site.diskSample")}</p></div>
</div>
</div></section>

<section id="compare" class="wrap sec">
<div class="head"><div>${label("12", "site.compareLabel")}<h2>${titled("site.compareTitle")}</h2></div><p class="body">${tr("site.compareIntro")}</p></div>
<div class="table"><table class="cmp">
<thead><tr><th></th><th class="us">DUOLO</th><th>ORCA</th><th>T3 CODE</th></tr></thead><tbody>
<tr class="grp"><td colspan="4">${tr("site.cmpBasics")}</td></tr>
${row("site.cmpCli", yes(), yes(), yes())}
${row("site.cmpWorktree", yes(), yes(), yes())}
${row("site.cmpRowAgents", yes("site.cmpAgentsUs"), yes("site.cmpAgentsOrca"), yes("site.cmpAgentsT3"))}
${row("site.cmpRowPr", yes(), yes(), yes())}
${row("site.cmpPhone", yes("site.cmpPhoneUs"), `<td><span class="y">✓ React Native</span></td>`, `<td><span class="y">✓ React Native</span></td>`)}
<tr class="grp"><td colspan="4">${tr("site.cmpMore")}</td></tr>
${row("site.cmpRowReview", yes("site.cmpReviewUs"), them("site.cmpOrcaReview"), them("site.cmpT3Review"))}
${row("site.cmpBot", yes("site.cmpBotUs"), them("site.cmpBotOrca"), none)}
${row("site.cmpRowVoice", yes("site.cmpAuto"), them("site.cmpOrcaVoice"), none)}
${row("site.cmpHandoff", yes("site.cmpHandoffUs"), none, them("site.cmpHandoffT3"))}
${row("site.cmpRowUsage", yes(), them("site.cmpOrcaUsage"), none)}
${row("site.cmpSurfaces", yes(), yes(), none)}
${row("site.cmpSchedule", yes(), yes(), none)}
${row("site.cmpRowSsh", yes(), them("site.cliLabel"), none)}
${row("site.cmpRemote", yes(), them("site.cmpOrcaRemote"), them("site.cmpRemoteT3"))}
<tr class="grp"><td colspan="4">${tr("site.cmpTheirs")}</td></tr>
${row("site.cmpBots", none, yes(), none)}
${row("site.cmpWeb", none, none, yes())}
</tbody></table></div>
<div class="below"><p class="switch"><span class="ic">${icon("swap", 18)}</span>${tr("site.cmpSwitch")}</p><p class="mono note">${tr("site.compareNote")}</p></div>
</section>

<section class="wrap sec">
<div class="head"><div>${label("13", "site.moreLabel")}<h2>${titled("site.moreTitle")}</h2></div></div>
<div class="more">
${more("clock", "site.moreSchedule", "site.moreScheduleBody")}
${more("terminal", "site.moreCli", "site.moreCliBody")}
${more("plug", "site.moreAgent", "site.moreAgentBody")}
${more("web", "site.moreWeb", "site.moreWebBody")}
${more("folder", "site.moreRemove", "site.moreRemoveBody")}
${more("language", "site.moreLanguages", "site.moreLanguagesBody")}
${more("desktop", "site.moreSystems", "site.moreSystemsBody")}
${more("code", "site.moreOpen", "site.moreOpenBody")}
</div>
</section>

<section id="faq" class="wrap sec faq">
<div class="faq-head">${label("14", "site.faqLabel")}<h2>${tr("site.faqTitle")}</h2><p class="body">${tr("site.faqAsk", { github: "\u0000" }).replace("\u0000", github)}</p></div>
<div class="answers">${faq("site.faq1Q", "site.faq1A", true)}${faq("site.faq2Q", "site.faq2A")}${faq("site.faq3Q", "site.faq3A")}${faq("site.faq4Q", "site.faq4A")}${faq("site.faq5Q", "site.faq5A")}${faq("site.faq6Q", "site.faq6A")}${faq("site.faq7Q", "site.faq7A")}</div>
</section>

<section id="download" class="cta"><div class="wrap cta-in">
<img src="/icon.png" alt="" width="72" height="72">
<h2>${tr("site.ctaTitle")}</h2>
<p class="body">${tr("site.ctaBody")}</p>
<div class="tiles">
<a href="/download/mac">${icon("apple", 22)}<b>macOS</b><small>${tr("site.dlMacShort")}</small><span>${tr("site.ctaDownload")} ↓</span></a>
<a href="/download/windows">${icon("windows", 20)}<b>Windows</b><small>x64 · .exe · .msi</small><span>${tr("site.ctaDownload")} ↓</span></a>
<a href="/download#packages">${icon("linux", 22)}<b>Linux</b><small>.AppImage · .deb · .rpm</small><span>${tr("site.ctaDownload")} ↓</span></a>
<a href="${APP_STORE}">${icon("phone", 22)}<b>iPhone</b><small>App Store</small><span>${tr("site.ctaGet")} ↗</span></a>
<a href="${PLAY_STORE}">${icon("play", 20)}<b>Android</b><small>Google Play · .apk</small><span>${tr("site.ctaGet")} ↗</span></a>
</div>
<div class="install"><p class="note">${tr("site.installTitle")}</p>
<div class="cmd"><span class="shell">macOS · Linux</span><code>curl -fsSL ${ctx.site.origin}/install.sh | sh</code></div>
<div class="cmd"><span class="shell">Windows · PowerShell</span><code>irm ${ctx.site.origin}/install.ps1 | iex</code></div></div>
</div></section>`,
    true,
    "",
  );
}

/** `/download`: the visitor's installer first, every package, the phone app and the first steps. */
function downloads(ctx: Ctx): string {
  const { tr, titled } = words(ctx.locale);
  const { site, visitor } = ctx;
  const file = (pkg: Package) => escape(PACKAGES[pkg].replace("{v}", ctx.version ?? "…"));
  const pkgRow = (title: string, name: string, desc: string, href: string, button: string) =>
    `<div class="pkg"><div><b>${title}</b><code>${name}</code><span>${desc}</span></div><a class="button small" href="${href}">${button}</a></div>`;
  const cmdRow = (title: string, cmd: string, desc: string) =>
    `<div class="pkg"><div><b>${title}</b><code class="sel">${escape(cmd)}</code><span>${desc}</span></div></div>`;
  const get = (ext: string) => tr("site.dlGet", { ext });
  const pk = visitor.os === "phone" ? "mac" : visitor.os;
  const tabs: [Os, string][] = [["mac", "macOS"], ["windows", "Windows"], ["linux", "Linux"]];
  const step = (n: number, title: string, body: string) => `<span class="mono">${tr("site.dlStep", { n: `0${n}` })}</span><b>${tr(title)}</b><p>${tr(body)}</p>`;
  const first = (keys: string, title: string, body: string) => `<li><span class="kbd mono">${keys}</span><b>${tr(title)}</b><p>${tr(body)}</p></li>`;
  return page(
    ctx,
    `${t(ctx.locale, "site.dlTitle")} — Duolo`,
    `<section class="hero dots dlhero"><div class="glow"></div><div class="wrap dl-in">
<div class="hero-copy">
${ctx.version ? `<p class="status mono"><span class="dot"></span>${tr("site.dlLatest", { version: `v${escape(ctx.version)}` })}</p>` : ""}
<h1>${tr("site.dlTitle")}</h1>
<p class="lead">${tr("site.dlLead")}</p>
</div>
${downloadCard(ctx, "dl")}
</div></section>

<section id="packages" class="wrap sec">
<div class="head"><div><p class="label">${tr("site.dlPackagesLabel")}</p><h2>${titled("site.dlPackages")}</h2></div></div>
<div class="pkgs">${tabs.map(([os]) => `<input type="radio" name="pk" id="pk-${os}"${os === pk ? " checked" : ""}>`).join("")}
<div class="segs">${tabs.map(([os, name]) => `<label for="pk-${os}">${name}</label>`).join("")}</div>
<div class="pane p-mac">
${pkgRow(tr("site.pkMac"), file("mac"), tr("site.pkMacBody"), "/download/mac", get(".dmg"))}
${cmdRow("Homebrew", "brew install --cask ottermind/duolo/duolo", tr("site.pkBrewBody"))}
${pkgRow(tr("site.pkMacApp"), file("mac-app"), tr("site.pkMacAppBody"), "/download/mac-app", get(".tar.gz"))}
</div>
<div class="pane p-windows">
${pkgRow(tr("site.pkExe"), file("windows"), tr("site.pkExeBody"), "/download/windows", get(".exe"))}
${pkgRow("Windows Installer", file("windows-msi"), tr("site.pkMsiBody"), "/download/windows-msi", get(".msi"))}
${cmdRow("PowerShell", `irm ${site.origin}/install.ps1 | iex`, tr("site.pkScriptBody"))}
</div>
<div class="pane p-linux">
${pkgRow("AppImage", file("appimage"), tr("site.pkAppImageBody"), "/download/appimage", get("AppImage"))}
${pkgRow("Debian · Ubuntu", file("deb"), tr("site.pkDebBody"), "/download/deb", get(".deb"))}
${pkgRow("Fedora · RHEL", file("rpm"), tr("site.pkRpmBody"), "/download/rpm", get(".rpm"))}
${pkgRow(tr("site.pkCli"), file("cli"), tr("site.pkCliBody"), "/download/cli", get(".tar.gz"))}
${pkgRow("ARM64", "aarch64 · arm64", tr("site.pkArmBody"), RELEASES, tr("site.pkAllFiles"))}
${cmdRow("Shell", `curl -fsSL ${site.origin}/install.sh | sh`, tr("site.pkScriptBody"))}
</div>
</div>
<p class="mono note links-row"><span>${tr("site.pkChecksums")}</span><a href="${REPO}/releases">${tr("site.pkOlder")}</a><a href="${REPO}/blob/main/docs/guide.md#install">${tr("site.pkSource")}</a></p>
</section>

<section id="phone" class="wrap sec">
<div class="head"><div><p class="label">${tr("site.tabPhone")}</p><h2>${titled("site.dlPhoneTitle")}</h2></div><p class="body">${tr("site.dlPhoneBody")}</p></div>
<ol class="cards3">
<li class="card">${step(1, "site.dlPhone1", "site.dlPhone1Body")}<div class="qrcard flat"><div class="qr">${ctx.qr}</div><div>${storeButtons(ctx)}<a class="apk" href="/download/apk">${tr("site.apk")}</a></div></div></li>
<li class="card">${step(2, "site.dlPhone2", "site.dlPhone2Body")}<p class="mono path">${tr("site.dlPhonePath")}</p></li>
<li class="card">${step(3, "site.dlPhone3", "site.dlPhone3Body")}<p class="mono relay"><span>${tr("site.phonePhone")}</span><em>⇄</em><span class="dash">${tr("site.phoneRelay")}</span><em>⇄</em><span>${tr("site.phoneComputer")}</span></p><p class="mono note">X25519 · ChaCha20-Poly1305 · ${tr("site.phoneCrypto")}</p></li>
</ol>
</section>

<section class="wrap sec last">
<div class="head"><div><p class="label">${tr("site.firstLabel")}</p><h2>${titled("site.firstTitle")}</h2></div><p class="body">${tr("site.firstBody")}</p></div>
<ol class="cards3 first">${first("⌘O", "site.first1", "site.first1Body")}${first("⌘N", "site.first2", "site.first2Body")}${first("⌘⇧R", "site.first3", "site.first3Body")}</ol>
</section>`,
    true,
  );
}

/**
 * `/app` on an Android phone, or in a chat app's built-in browser: the .apk and Google Play, the .apk first where
 * Google Play is mostly missing (Chinese, or a server that keeps the .apk itself for mainland China).
 */
function phoneApp(ctx: Ctx, inApp: boolean, apkHere: boolean): string {
  const { tr } = words(ctx.locale);
  const apkFirst = apkHere || ctx.locale === "zh-CN";
  const apk = `<a class="button ${apkFirst ? "primary" : "light"}" href="/download/apk">${icon("download", 18)}${tr("site.appApk")}</a>`;
  const play = `<a class="store" href="${PLAY_STORE}">${icon("play", 20)}<span><small>${tr("site.storeGoogle")}</small><b>Google Play</b></span></a>`;
  const apple = `<a class="store" href="${APP_STORE}">${icon("apple", 22)}<span><small>${tr("site.storeApple")}</small><b>App Store</b></span></a>`;
  const stores = ctx.visitor.phone === "ios" ? apple : apkFirst ? `${apk}${play}` : `${play}${apk}`;
  const head = inApp
    ? `<h1>${tr("site.appInAppTitle")}</h1><p>${tr("site.appInAppBody")}</p>`
    : `<h1>${tr("site.appTitle")}</h1><p>${tr("site.appBody")}</p>`;
  const note = ctx.visitor.phone === "ios" ? "" : `<p class="meta">${versioned(ctx, tr("site.appApkNote"))}</p>`;
  return page(ctx, `${t(ctx.locale, inApp ? "site.appInAppTitle" : "site.appTitle")} — Duolo`, `${head}<div class="stores app-stores">${stores}</div>${note}`);
}

function legal(ctx: Ctx, name: "privacy" | "terms"): string {
  const { locale, site } = ctx;
  const version = locale.startsWith("zh") ? "zh-CN" : LEGAL_LOCALES.find((l) => l === locale) ?? "en";
  const note = version === locale || (locale === "zh-TW" && version === "zh-CN") ? "" : `<p class="note">${escape(t(locale, "site.legalLanguage"))}</p>`;
  const body = file(`${name}.${version}.html`).replaceAll("{{siteHost}}", site.host);
  const title = /<h1>(.*?)<\/h1>/.exec(body)?.[1] ?? "Duolo";
  return page(ctx, `${title} — Duolo`, note + body);
}

function support(ctx: Ctx): string {
  const { tr } = words(ctx.locale);
  return page(
    ctx,
    `${t(ctx.locale, "site.support")} — Duolo`,
    `<h1>${tr("site.support")}</h1>
<p>${tr("site.supportBody")}</p>
<p><a class="button primary" href="${REPO}/issues">${tr("site.supportIssues")}</a></p>`,
  );
}

const CSP = "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

function html(reply: FastifyReply, text: string, status = 200, cache = "public, max-age=300") {
  return reply
    .status(status)
    .header("content-type", "text/html; charset=utf-8")
    .header("cache-control", cache)
    .header("content-security-policy", CSP)
    .header("x-content-type-options", "nosniff")
    .header("vary", "accept-language, cookie, user-agent")
    .send(text);
}

/** A QR code as an inline SVG, dark on white with its quiet zone. */
function qrSvg(text: string): string {
  const { modules } = QRCode.create(text, { errorCorrectionLevel: "M" });
  const n = modules.size;
  let path = "";
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (modules.get(y, x)) path += `M${x + 2} ${y + 2}h1v1h-1z`;
  return `<svg viewBox="0 0 ${n + 4} ${n + 4}" shape-rendering="crispEdges" role="img" aria-label="${escape(text)}"><path fill="#fff" d="M0 0h${n + 4}v${n + 4}H0z"/><path fill="#0a0b0d" d="${path}"/></svg>`;
}

export function registerSite(
  app: FastifyInstance,
  publicUrl: string,
  createDemo?: (locale: Locale) => string | null,
  releases = new Releases(),
  apk?: ApkMirror,
) {
  const site = new URL(publicUrl);
  // The origin also appears in copyable shell commands and installer scripts.
  if (!["https:", "http:"].includes(site.protocol) || !/^[a-z0-9.:_\[\]-]+$/i.test(site.host)) {
    throw new Error("PUBLIC_URL must have an HTTP(S) origin with a valid hostname");
  }
  const qr = qrSvg(`${site.origin}/app`);
  // Read the latest version now, so the first visitor already sees installer names with it.
  void releases.latest();
  const ctx = (request: FastifyRequest, reply: FastifyReply): Ctx => ({
    site, qr, locale: localeOf(request, reply), version: releases.known(), visitor: osOf(request),
  });
  if (createDemo) {
    app.route({ method: ["GET", "POST"], url: "/review-demo", handler(request, reply) {
      const c = ctx(request, reply);
      const { tr } = words(c.locale);
      const created = request.method === "POST";
      const link = created ? createDemo(c.locale) : null;
      const action = link ? `<p><a class="button primary" href="${escape(link)}">${tr("mobile.pair.connect")}</a></p>
<p><label>${tr("mobile.pair.paste")}<br><textarea readonly rows="4" style="width:100%">${escape(link)}</textarea></label></p>` : "";
      const form = `<form method="post" enctype="text/plain" action="/review-demo?lang=${c.locale}"><button class="button primary">${tr("site.demoCreate")}</button></form>`;
      return reply.code(created && !link ? 429 : 200).type("text/html; charset=utf-8").header("cache-control", "no-store")
        .header("referrer-policy", "no-referrer").header("x-robots-tag", "noindex")
        .header("content-security-policy", "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'")
        .send(page(c, tr("site.demo"), `<h1>${tr("site.demo")}</h1><p>${tr("site.demoBody")}</p>${action}${created && !link ? tr("error.server") : ""}${form}`));
    } });
  }
  app.get("/", (request, reply) => html(reply, home(ctx(request, reply))));
  app.get("/robots.txt", async (_, reply) => reply.type("text/plain").send("User-agent: *\nDisallow: /v1/\nDisallow: /demo/\nDisallow: /review-demo\nDisallow: /admin/\n"));
  for (const alias of ["/favicon.ico", "/apple-touch-icon.png", "/apple-touch-icon-precomposed.png"]) {
    app.get(alias, async (_, reply) => reply.redirect(alias === "/favicon.ico" ? "/favicon.png" : "/icon.png"));
  }
  app.get("/download", (request, reply) => html(reply, downloads(ctx(request, reply))));
  // Straight to the file of the latest release (the release page when GitHub can't be reached).
  app.get<{ Params: { name: string } }>("/download/:name", async (request, reply) => {
    const name = request.params.name;
    if (!Object.hasOwn(PACKAGES, name)) return reply.redirect("/download", 302);
    const held = name === "apk" ? apk?.current() : null;
    if (held) return sendApk(request, reply, held);
    return reply.header("cache-control", "no-store").redirect(await releases.url(name as Package), 302);
  });
  // The QR code on the site and in the desktop app: an iPhone goes to the App Store; Android gets Google Play or the .apk
  // (a page can't tell whether the phone has Google Play, and phones in mainland China mostly don't); a chat app's
  // built-in browser is asked to open the page in the phone's browser; anything else gets the download page.
  app.get("/app", (request, reply) => {
    const c = ctx(request, reply);
    const inApp = inAppBrowser(request);
    if (c.visitor.phone === "android" || (inApp && c.visitor.phone !== null)) return html(reply, phoneApp(c, inApp, !!apk?.current()), 200, "no-store");
    return reply.header("cache-control", "no-store").redirect(c.visitor.phone === "ios" ? APP_STORE : "/download#phone", 302);
  });
  app.get("/privacy", (request, reply) => html(reply, legal(ctx(request, reply), "privacy")));
  app.get("/terms", (request, reply) => html(reply, legal(ctx(request, reply), "terms")));
  app.get("/support", (request, reply) => html(reply, support(ctx(request, reply))));
  // Standalone release scripts use GitHub. Scripts served here use this deployment.
  for (const name of ["install.sh", "install.ps1"]) {
    app.get(`/${name}`, (_request, reply) =>
      reply
        .header("content-type", "text/plain; charset=utf-8")
        .header("cache-control", "public, max-age=300")
        .header("x-content-type-options", "nosniff")
        .send(file(name).replace(/'[^'\n]+' # @public-url/, `'${site.origin}' # @public-url`)),
    );
  }
  for (const [name, type] of [["icon.png", "image/png"], ["favicon.png", "image/png"], ["shots/desktop.webp", "image/webp"], ["shots/phone-bot.webp", "image/webp"], ["shots/phone-tasks.webp", "image/webp"]]) {
    app.get(`/${name}`, (_request, reply) =>
      reply.header("content-type", type).header("cache-control", "public, max-age=86400").send(readFileSync(`${dir}/${name}`)),
    );
  }
  // Google Search Console 的所有权验证文件（Google Play 开发者账号要验证组织网站），不要删。
  for (const name of readdirSync(dir).filter((f) => /^google[0-9a-f]+\.html$/.test(f))) {
    app.get(`/${name}`, (_request, reply) => reply.header("content-type", "text/html; charset=utf-8").send(file(name)));
  }
  // Every built-in agent's icon, not only those the page lists (the test checks they match the plugins).
  for (const name of readdirSync(`${dir}/agents`).filter((f) => f.endsWith(".svg"))) {
    app.get(`/agents/${name}`, (_request, reply) =>
      reply.header("content-type", "image/svg+xml").header("cache-control", "public, max-age=86400").send(file(`agents/${name}`)),
    );
  }
  // 别的地址：接口（/v1/…）照常回 JSON 的 404；浏览器来的给一个网页。
  app.setNotFoundHandler((request, reply) => {
    if (request.url.startsWith("/v1/") || !request.headers.accept?.includes("text/html")) {
      return reply.status(404).send({ error: "notFound" });
    }
    const c = ctx(request, reply);
    return html(reply, page(c, "Duolo", `<h1>404</h1><p>${escape(t(c.locale, "site.notFound"))}</p><p><a href="/">${site.host}</a></p>`), 404);
  });
}

const STYLE = `
:root{color-scheme:dark;--bg:#0a0b0d;--panel:#111316;--panel2:#0c0d10;--line:rgba(255,255,255,.08);--line2:rgba(255,255,255,.12);--fg:#eef0f2;--soft:#c9ced4;--muted:#a3aab3;--dim:#7d848d;--mute:#6c737b;
--accent:#2bd27a;--accent-fg:#04140b;--wait:#f5b041;--run:#8fbcff;--bad:#ff8a8a;--review:#ab7df8;--gray:#6c737b;
--sans:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,"Helvetica Neue","PingFang SC","Hiragino Sans","Microsoft YaHei","Noto Sans CJK SC",sans-serif;--mono:ui-monospace,"SF Mono",Menlo,Consolas,"Liberation Mono",monospace}
*{box-sizing:border-box}
html{scroll-behavior:smooth}
body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.6 var(--sans);-webkit-font-smoothing:antialiased;display:flex;flex-direction:column;min-height:100vh}
a{color:var(--accent);text-decoration:none}a:hover{color:#6be7a5}
p,h1,h2,h3,ol,ul{margin:0}ol,ul{padding:0;list-style:none}
.wrap{max-width:1200px;width:100%;margin:0 auto;padding-left:32px;padding-right:32px}
.i{flex:none}.mono{font-family:var(--mono)}.dim{color:var(--dim)}.mute{color:var(--mute)}.accent{color:var(--accent)}
.ins{color:var(--accent);font-style:normal}.del{color:var(--bad);font-style:normal}.wait{color:var(--wait)}.run{color:var(--run)}.bad{color:var(--bad)}.okc{color:var(--accent)}.soft{color:var(--soft)}
.top{position:sticky;top:0;z-index:20;background:rgba(10,11,13,.8);backdrop-filter:blur(14px);-webkit-backdrop-filter:blur(14px);border-bottom:1px solid rgba(255,255,255,.06)}
.bar{display:flex;align-items:center;gap:32px;height:68px}
.brand{display:flex;align-items:center;gap:10px;color:var(--fg);font-weight:800;font-size:19px;letter-spacing:-.02em}.brand:hover{color:var(--fg)}.brand img{border-radius:7px}
.links{display:flex;gap:24px;font-size:14px;white-space:nowrap}.links a,.ghost{color:var(--muted)}.links a:hover,.ghost:hover{color:var(--fg)}
.end{margin-left:auto;display:flex;align-items:center;gap:12px}.ghost{display:flex;padding:8px}
.button{display:inline-flex;align-items:center;justify-content:center;gap:10px;min-height:48px;padding:0 20px;border-radius:12px;border:1px solid var(--line2);background:#15181b;color:var(--fg);font-weight:650;font-size:15px;white-space:nowrap}
.button:hover{color:var(--fg);border-color:rgba(255,255,255,.24)}
.button.primary{background:var(--accent);border-color:var(--accent);color:var(--accent-fg)}.button.primary:hover{color:var(--accent-fg);filter:brightness(1.06)}
.button.light{background:var(--fg);border-color:var(--fg);color:var(--bg)}.button.light:hover{background:#fff;color:var(--bg)}
.button.small{min-height:40px;padding:0 16px;font-size:14px;border-radius:10px}
.lang{position:relative}.lang summary{list-style:none;cursor:pointer;display:flex;align-items:center;gap:6px;min-height:40px;padding:0 10px;border-radius:10px;color:var(--muted);font-size:13.5px}
.lang summary::-webkit-details-marker{display:none}.lang summary:hover,.lang[open] summary{color:var(--fg);background:#16191c}
.lang>div{position:absolute;right:0;top:46px;z-index:30;width:420px;max-width:calc(100vw - 32px);padding:10px;border-radius:14px;background:#15181b;border:1px solid var(--line2);box-shadow:0 24px 60px rgba(0,0,0,.6);display:grid;grid-template-columns:1fr 1fr;gap:2px}
.lang>div a{color:var(--soft);padding:9px 12px;border-radius:8px;font-size:14px}.lang>div a:hover{background:#1f2327;color:#fff}.lang>div a[aria-current]{color:var(--accent);background:#0b1a12}
.lang>div p{grid-column:1/-1;padding:8px 12px 4px;font:12px var(--mono);color:var(--dim);border-top:1px solid var(--line);margin-top:6px}
main{flex:1;min-width:0;width:100%}
.doc{max-width:760px;padding-top:56px;padding-bottom:80px}.doc p{margin:0 0 14px}
.doc h1{font-size:34px;line-height:1.25;margin:0 0 12px;letter-spacing:-.01em}
.doc h2{font-size:21px;margin:36px 0 10px}.doc h3{font-size:17px;margin:24px 0 6px}.doc ul,.doc ol{padding-left:22px;margin:0 0 14px}.doc ul{list-style:disc}.doc ol{list-style:decimal}.doc li{margin:4px 0}.doc .button{margin-top:8px}
.note{color:var(--dim);font-size:13px;line-height:1.6}
.label{font:500 12px var(--mono);letter-spacing:.12em;text-transform:uppercase;color:var(--accent)}.label.dim{color:var(--dim)}
h1{font-size:clamp(42px,5.2vw,70px);line-height:1.05;letter-spacing:-.045em;font-weight:900}
h2{font-size:clamp(32px,4.4vw,54px);line-height:1.08;letter-spacing:-.035em;font-weight:900;text-wrap:balance}
h3{font-size:24px;line-height:1.2;letter-spacing:-.02em;font-weight:800}h3.big{font-size:30px}
.body{color:var(--muted);font-size:17px;line-height:1.7;text-wrap:pretty}.body.sm{font-size:15px}
.card{background:var(--panel);border:1px solid var(--line);border-radius:20px}
.dots{background-image:radial-gradient(rgba(255,255,255,.07) 1px,transparent 1px);background-size:22px 22px}
.glow{position:absolute;right:-180px;top:40px;width:760px;height:760px;border-radius:50%;background:radial-gradient(closest-side,rgba(43,210,122,.16),rgba(43,210,122,0));pointer-events:none}
.sec{padding-top:128px;display:flex;flex-direction:column;gap:32px}
.head{display:flex;flex-wrap:wrap;gap:20px 64px;align-items:flex-end}.head>div{flex:1 1 520px;display:flex;flex-direction:column;gap:18px}.head>.body{flex:1 1 360px;max-width:460px}
.split{flex-direction:row;flex-wrap:wrap;gap:48px 64px;align-items:flex-start}.half{flex:1 1 440px;min-width:0;display:flex;flex-direction:column;gap:18px}
.col{display:flex;flex-direction:column}.gap{gap:14px}
.hero{position:relative;overflow:hidden;padding:88px 0 96px}
.hero-in{position:relative;display:flex;flex-wrap:wrap;gap:56px;align-items:center}
.hero-copy{flex:1 1 520px;min-width:0;display:flex;flex-direction:column;gap:28px}
.status{display:inline-flex;align-self:flex-start;align-items:center;gap:10px;padding:7px 14px;border-radius:999px;border:1px solid var(--line2);background:rgba(17,19,22,.8);font-size:12px;color:var(--muted)}
.dot{width:7px;height:7px;border-radius:50%;background:var(--accent);box-shadow:0 0 10px var(--accent)}
.cursor{display:inline-block;width:.42em;height:.82em;margin-left:.06em;background:var(--accent);vertical-align:-.04em;animation:blink 1.1s steps(1) infinite}@keyframes blink{50%{opacity:0}}
.lead{color:var(--muted);font-size:19px;line-height:1.7;max-width:560px}
.dlcard{position:relative;max-width:580px;padding:12px;border-radius:20px;background:rgba(17,19,22,.92);border:1px solid var(--line2);box-shadow:0 30px 80px rgba(0,0,0,.45);display:flex;flex-direction:column;gap:12px}
.dlcard>input,.pkgs>input{position:absolute;opacity:0;pointer-events:none}
.segs{display:flex;gap:4px;padding:4px;border-radius:12px;background:#0b0c0e}
.segs label{flex:1;min-height:40px;border-radius:9px;color:var(--muted);font-weight:600;font-size:14px;display:flex;align-items:center;justify-content:center;gap:7px;cursor:pointer}.segs label:hover{color:var(--fg)}
.pane{display:none;flex-direction:column;gap:10px}
${(["mac", "windows", "linux", "phone"] as const).map((os) => `#os-${os}:checked~.p-${os},#dl-${os}:checked~.p-${os},#pk-${os}:checked~.p-${os}{display:flex}#os-${os}:checked~.segs label[for=os-${os}],#dl-${os}:checked~.segs label[for=dl-${os}],#pk-${os}:checked~.segs label[for=pk-${os}]{background:#22262b;color:var(--fg);box-shadow:0 1px 0 rgba(255,255,255,.06) inset,0 4px 14px rgba(0,0,0,.4)}#os-${os}:focus-visible~.segs label[for=os-${os}],#dl-${os}:focus-visible~.segs label[for=dl-${os}],#pk-${os}:focus-visible~.segs label[for=pk-${os}]{outline:2px solid var(--accent)}`).join("\n")}
.dl{display:flex;align-items:center;gap:14px;min-height:64px;padding:0 22px;border-radius:14px;background:var(--accent);color:var(--accent-fg)}.dl:hover{color:var(--accent-fg);background:#46dd8c}
.dl span{flex:1;display:flex;flex-direction:column;line-height:1.25}.dl b{font-size:17px;font-weight:800}.dl small{font-size:12.5px;opacity:.75}
.cmd{display:flex;align-items:center;gap:12px;min-width:0;padding:10px 14px;border-radius:12px;background:#0b0c0e;border:1px solid rgba(255,255,255,.06)}
.cmd .shell{flex:none;font:11px var(--mono);color:var(--dim)}.cmd code{flex:1;min-width:0;overflow-x:auto;white-space:nowrap;font:13px var(--mono);color:var(--fg);user-select:all}
.cmd code::before{content:"$ ";color:var(--accent)}
.meta{padding:2px 8px 4px;font-size:12.5px;color:var(--dim)}
.p-phone{flex-direction:row!important;gap:20px;align-items:center;padding:8px}
.qr{flex:none;width:136px;height:136px;padding:8px;border-radius:14px;background:#fff}.qr svg{display:block;width:100%;height:100%}
.qr-text{display:flex;flex-direction:column;gap:10px}.qr-text b{font-size:16px}.qr-text p{font-size:13.5px;color:var(--muted);line-height:1.6}.qr-text .far{display:none}
.stores{display:flex;flex-wrap:wrap;gap:10px}.app-stores{margin:22px 0 10px}.app-stores .button{margin-top:0}
.store{display:flex;align-items:center;gap:10px;min-height:48px;padding:0 16px;border-radius:12px;background:var(--fg);color:var(--bg)}.store:hover{background:#fff;color:var(--bg)}
.store span{display:flex;flex-direction:column;line-height:1.1}.store small{font-size:10.5px;font-weight:500}.store b{font-size:16px;font-weight:800}
.stack{flex:1 1 380px;min-width:0;position:relative;height:440px}
.tcard{position:absolute;left:0;right:0;padding:18px 20px;border-radius:18px;border:1px solid var(--line2);font-size:12.5px;line-height:1.75;color:var(--soft);display:flex;flex-direction:column;gap:6px}
.tcard.back{top:0;margin:0 30px;transform:rotate(2.5deg);background:#121417;opacity:.6}
.tcard.mid{top:96px;margin:0 14px;transform:rotate(-1.5deg);background:#14171a;opacity:.85}
.tcard.front{top:212px;background:#16191d;border-color:rgba(245,176,65,.35);box-shadow:0 40px 100px rgba(0,0,0,.6),0 0 0 1px rgba(245,176,65,.08)}
.thead{display:flex;align-items:center;gap:9px;font-size:14px;color:var(--fg)}.thead b{flex:1;font-weight:700}
.pill{padding:2px 8px;border-radius:6px;font:11.5px var(--mono)}.pill.wait{background:rgba(245,176,65,.12);color:var(--wait)}.pill.run{background:rgba(143,188,255,.12);color:var(--run)}.pill.ok{background:rgba(43,210,122,.12);color:var(--accent)}
.okline{color:var(--accent)}
.ask{margin-top:6px;padding:12px 14px;border-radius:10px;border:1px solid #4a3a1c;background:#14110a;color:#e8d5b0}.ask p{display:flex;gap:8px;margin-top:8px}.ask span{padding:3px 10px;border-radius:6px;border:1px solid rgba(255,255,255,.14)}.ask span:first-child{background:var(--wait);border-color:var(--wait);color:#1a1205}
.strip{border-top:1px solid rgba(255,255,255,.06);border-bottom:1px solid rgba(255,255,255,.06);background:var(--panel2)}
.strip-in{display:flex;flex-wrap:wrap;align-items:center;gap:18px 40px;padding-top:30px;padding-bottom:30px}
.count{flex:none;display:flex;flex-direction:column;gap:2px}.count b{font-size:30px;font-weight:900;letter-spacing:-.03em;line-height:1.1}.count span{font-size:11px;color:var(--dim);letter-spacing:.1em;text-transform:uppercase}
.names{flex:1 1 600px;display:flex;flex-wrap:wrap;gap:10px 26px;font-size:16px;font-weight:600;color:#8d949c}.names .hi{color:var(--fg)}
.bento{display:grid;grid-template-columns:repeat(6,minmax(0,1fr));gap:16px}
.bento .card{padding:28px;gap:18px;overflow:hidden}.span2{grid-column:span 2}.span3{grid-column:span 3}.span4{grid-column:span 4}
.bento .row{display:flex;flex-wrap:wrap;gap:28px;align-items:center}.bento .intro{flex:1 1 280px;display:flex;flex-direction:column;gap:12px;max-width:540px}
.review{margin-top:auto;border-radius:14px;border:1px solid var(--line);background:var(--panel2);font-size:13px;color:var(--soft)}
.rhead{display:flex;align-items:center;gap:10px;padding:12px 16px;border-bottom:1px solid rgba(255,255,255,.06);color:var(--dim)}.rhead span{margin-left:auto}
.review>div{padding:16px;display:flex;flex-direction:column;gap:12px}.review>div>p:not(.fakes){display:flex;gap:12px}.p1{color:var(--bad);flex:none}.p2{color:var(--wait);flex:none}
.fakes{display:flex;flex-wrap:wrap;gap:8px}.fake{padding:7px 14px;border-radius:8px;border:1px solid var(--line2);font:600 13px var(--sans);color:var(--fg)}.fake.primary{background:var(--accent);border-color:var(--accent);color:var(--accent-fg)}
.states{margin-top:auto;display:flex;flex-direction:column;gap:4px;font-size:14px}.states p{display:flex;align-items:center;gap:10px;padding:10px 12px;border-radius:10px;color:#b5bbc2}.states p.on{background:#1a1d21;color:var(--fg)}.states span{flex:1}.states em{font-style:normal;font-size:11.5px}
.relayed{margin-top:auto;display:flex;flex-direction:column;gap:12px;font-size:12.5px;color:var(--muted)}
.who{display:flex;align-items:center;gap:10px;color:var(--fg)}.who i{width:10px;height:10px;border-radius:50%}.who .you{background:var(--accent)}.who span{color:var(--dim)}
.branch{margin-left:4px;padding-left:16px;border-left:1px dashed #3a3f45;display:flex;flex-direction:column;gap:10px}
.voice{flex:1 1 340px;display:flex;flex-direction:column;gap:12px;font-size:13px}
.wave{display:flex;align-items:center;gap:4px;height:40px}.wave i{width:4px;border-radius:2px;background:var(--accent)}.wave span{margin-left:12px;font-size:12px}
.heard{color:var(--dim);text-decoration:line-through;text-decoration-color:rgba(255,255,255,.25)}
.fixed{padding:12px 14px;border-radius:10px;background:#0b1a12;border:1px solid #1e4d33;color:var(--fg)}.fixed em{font-style:normal;color:var(--accent)}
.meters{margin-top:auto;display:flex;flex-direction:column;gap:10px;font-size:12px;color:var(--muted)}.meters p{display:flex;align-items:center;gap:10px}.meters span{width:70px}
.meters i{flex:1;height:6px;border-radius:3px;background:#1c1f23;position:relative;overflow:hidden}.meters i.full{background:var(--bad)}.meters i b{position:absolute;inset:0 auto 0 0;background:var(--accent)}.meters em{width:40px;text-align:right;font-style:normal;color:var(--fg)}.meters em.bad{color:var(--bad)}
.log{margin-top:auto;padding:14px 16px;border-radius:10px;background:var(--bg);border:1px solid rgba(255,255,255,.06);font-size:12px;line-height:1.9;color:var(--muted);overflow-wrap:anywhere}
.note.mono{font-size:11.5px}
.steps{margin-top:8px}.steps li{display:grid;grid-template-columns:34px 1fr;gap:4px 14px;padding:16px 0;border-top:1px solid var(--line)}
.steps .num{grid-row:span 2;width:34px;height:34px;border-radius:9px;background:#0b1a12;border:1px solid #1e4d33;color:var(--accent);font-size:12.5px;display:flex;align-items:center;justify-content:center}
.steps b{font-size:16.5px}.steps li>span:last-child{font-size:14.5px;color:var(--muted);line-height:1.6}
.rule{display:flex;gap:12px;align-items:flex-start;padding:16px 18px;border-radius:14px;background:#15120a;border:1px solid #4a3a12;font-size:14.5px;line-height:1.6;color:#e8d9a0}.rule .i{color:#e3b341;margin-top:2px}
.chat{flex:1 1 500px;gap:14px}
.convo{padding:22px;display:flex;flex-direction:column;gap:16px;font-size:15px;line-height:1.6}
.chead{display:flex;align-items:center;gap:10px;padding-bottom:14px;border-bottom:1px solid rgba(255,255,255,.06)}.chead span{margin-left:auto;font-size:11.5px;color:var(--dim)}
.convo .me{align-self:flex-end;max-width:82%;padding:10px 14px;border-radius:16px 16px 4px 16px;background:#22262b}
.plan{border-radius:14px;border:1px solid rgba(255,255,255,.1);background:var(--panel2);overflow:hidden}
.plan>p{display:flex;align-items:center;gap:12px;padding:12px 16px;border-bottom:1px solid rgba(255,255,255,.06)}.plan>p:last-child{border-bottom:0}.plan>p>span:nth-child(2){flex:1}.plan em{font-style:normal;color:var(--dim)}.plan .mono{font-size:12px;color:var(--muted)}.claude{color:#d97757;font-weight:400}
.timeline{padding:18px 22px;display:flex;flex-direction:column;gap:10px;font-size:12.5px;color:var(--soft)}.timeline>p.dim{font-size:11px;letter-spacing:.1em}
.timeline p{display:grid;grid-template-columns:46px 10px 1fr;gap:10px;align-items:baseline}.timeline>p.dim{display:block}.timeline span{color:var(--dim)}.timeline b{font-weight:400}.timeline i{width:8px;height:8px;border-radius:4px}.timeline em{font-style:normal}
.band{margin-top:128px;padding:96px 0;background:#0d1410;border-top:1px solid rgba(43,210,122,.14);border-bottom:1px solid rgba(43,210,122,.14);overflow:hidden}
.qrcard{display:flex;flex-wrap:wrap;gap:20px;align-items:center;padding:20px}.qrcard>div:last-child{flex:1 1 220px;display:flex;flex-direction:column;gap:10px}.qrcard p{font-size:14px;color:var(--muted)}.qrcard.flat{padding:0;background:none;border:0}
.apk{font-size:13px;color:var(--muted)}
.pairing{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(150px,100%),1fr));gap:12px}.pairing li{display:flex;flex-direction:column;gap:6px;padding-top:14px;border-top:1px solid var(--line2);font-size:14.5px;color:#dfe3e7}.pairing span{font-size:12px;color:var(--accent)}
.phones{position:relative;flex:1 1 420px;min-height:600px;align-items:center;justify-content:center}.phones .glow{right:auto;left:0;top:8%;width:100%;height:84%}
.ph{position:relative;width:270px;height:auto;border:9px solid #26292d;border-radius:46px;background:#161616;box-shadow:0 50px 120px rgba(0,0,0,.6),inset 0 0 0 1px rgba(255,255,255,.06);transform:translateX(86px) rotate(3deg)}
.ph.back{position:absolute;width:250px;transform:translateX(-84px) rotate(-6deg);filter:brightness(.82)}
.frame{padding:10px;border-radius:22px;background:linear-gradient(#1a1d21,#111316);border:1px solid var(--line);box-shadow:0 60px 140px rgba(0,0,0,.55)}.frame img{display:block;width:100%;height:auto;border-radius:14px}
.caps{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(220px,100%),1fr));gap:12px 24px}.caps li{display:flex;gap:10px;align-items:baseline;padding-top:14px;border-top:1px solid var(--line2);font-size:14.5px;color:#dfe3e7;line-height:1.5}.caps i{width:8px;height:8px;flex:none;border-radius:4px}
.stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(240px,100%),1fr));gap:16px}
.stat{display:flex;flex-direction:column;gap:6px;padding:22px;border-radius:18px;background:var(--panel);border:1px solid var(--line)}
.stat b{font-size:clamp(34px,3.6vw,46px);line-height:1;letter-spacing:-.04em;font-weight:900}.stat b small{font-size:.45em;letter-spacing:-.01em;margin-left:4px;color:var(--muted);font-weight:700}
.stat span{font-size:14px;color:var(--soft)}.stat em{font:11.5px var(--mono);color:var(--dim);font-style:normal}
.charts{display:flex;flex-wrap:wrap;gap:16px}.charts>*{flex:1 1 480px;min-width:0}
.chart{padding:28px;display:flex;flex-direction:column;gap:6px}.chart h3{font-size:22px}.sub{font-size:14px;color:var(--muted);margin-bottom:18px}
.bars{display:flex;flex-direction:column;gap:22px}
.bgroup{display:flex;flex-direction:column;gap:7px}.bgroup>p{font-size:13.5px;color:var(--soft);font-weight:600;display:flex;justify-content:space-between;gap:12px}.bgroup>p span{font:11.5px var(--mono);color:var(--dim)}.bgroup>p:empty{display:none}
.brow{display:grid;grid-template-columns:80px minmax(0,1fr) 128px;align-items:center;gap:12px;font-size:13px;border-radius:6px}.brow:hover{background:rgba(255,255,255,.03)}
.brow .who{color:var(--muted);display:block}.brow.me .who{color:var(--fg);font-weight:700}
.brow .track{height:12px;position:relative}
.brow .fill{position:absolute;left:0;top:0;bottom:0;min-width:4px;border-radius:0 4px 4px 0;background:var(--gray)}.brow .fill.flat{border-radius:0}.brow.me .fill{background:var(--accent)}
.brow .range{position:absolute;top:0;bottom:0;border-radius:0 4px 4px 0;background:repeating-linear-gradient(135deg,rgba(108,115,123,.55) 0 3px,rgba(108,115,123,.25) 3px 6px)}
.brow.me .range{background:repeating-linear-gradient(135deg,rgba(43,210,122,.6) 0 3px,rgba(43,210,122,.25) 3px 6px)}
.brow .val{font:12.5px var(--mono);color:var(--muted);white-space:nowrap}.brow.me .val{color:var(--fg)}.brow .val i{font-style:normal;color:var(--dim);margin-left:6px}
.idle{padding:24px 28px;display:flex;gap:16px;align-items:flex-start}.idle p{font-size:14.5px;line-height:1.65;color:var(--muted)}.idle b{color:var(--fg)}
.ic{width:38px;height:38px;flex:none;border-radius:10px;background:#0b1a12;border:1px solid #1e4d33;color:var(--accent);display:flex;align-items:center;justify-content:center}
.why{display:flex;flex-wrap:wrap;gap:28px 48px;padding-top:28px;border-top:1px solid var(--line)}.why>div{flex:1 1 300px;display:flex;flex-direction:column;gap:12px}
.why p:not(.label){display:flex;gap:12px;font-size:14.5px;line-height:1.6;color:var(--muted)}.why p.us{color:#dfe3e7}.why p>span{flex:none;width:56px;font-size:11.5px;padding-top:3px;color:var(--dim)}.why p.us>span{color:var(--accent)}
.method{border-radius:14px;border:1px solid var(--line);background:var(--panel2)}.method summary{cursor:pointer;padding:14px 18px;font-size:12.5px;color:var(--muted)}
.method>div{padding:0 18px 18px;display:flex;flex-direction:column;gap:14px}.method p{font-size:12.5px;line-height:1.7;color:var(--dim);max-width:880px}
.scroll{overflow-x:auto}.method table{width:100%;min-width:520px;border-collapse:collapse;font-size:12.5px;color:var(--soft)}.method th{padding:10px 14px;text-align:left;color:var(--dim);font-weight:500}.method td{padding:9px 14px;border-top:1px solid rgba(255,255,255,.06)}
.diskbox{position:relative;overflow:hidden;border-radius:28px;border:1px solid var(--line);background:linear-gradient(160deg,#101512,#0c0d10 55%);padding:clamp(28px,4vw,56px);display:flex;flex-wrap:wrap;gap:40px 56px;align-items:center}
.ticks li{display:flex;gap:12px;padding:14px 0;border-top:1px solid var(--line)}.ticks li>span:last-child{display:flex;flex-direction:column;gap:3px}.ticks b{font-size:16px}.ticks li>span:last-child>span{font-size:14.5px;color:var(--muted);line-height:1.6}
.tick{flex:none;width:18px;height:18px;margin-top:3px;border-radius:9px;background:#0b1a12;border:1px solid #1e4d33;color:var(--accent);display:flex;align-items:center;justify-content:center}.tick .i{stroke-width:3.5}
.report{overflow:hidden}.rtitle{display:flex;flex-wrap:wrap;align-items:center;gap:10px;padding:16px 18px}.rtitle b{font-size:15px}.rtitle span{margin-left:auto;font-size:11.5px;color:var(--dim)}
.drow{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:4px 16px;padding:14px 18px;border-top:1px solid rgba(255,255,255,.06)}.drow b{font-size:14.5px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.drow .size{font-size:12.5px;text-align:right}.drow .mono{font-size:11.5px}.drow>span:last-child{text-align:right}
.freed{padding:20px 22px;display:flex;flex-direction:column;gap:14px}.freed>p:first-child{display:flex;align-items:baseline;justify-content:space-between;gap:12px;font-size:14px;color:var(--muted)}.freed>p b{font-size:30px;letter-spacing:-.03em;font-weight:900;color:var(--accent)}
.freed .brow{grid-template-columns:70px minmax(0,1fr) 72px}
.table{overflow-x:auto;border-radius:20px;border:1px solid var(--line);background:var(--panel)}
.cmp{width:100%;min-width:820px;border-collapse:collapse;font-size:15px}.cmp th{padding:14px 22px;text-align:left;font:600 13px var(--mono);letter-spacing:.08em;color:var(--muted)}.cmp th.us{background:rgba(43,210,122,.08);color:var(--accent);font-weight:700}
.cmp td{padding:14px 22px;border-top:1px solid rgba(255,255,255,.06);vertical-align:top;line-height:1.5}.cmp th:first-child{width:34%}.cmp td:nth-child(2){background:rgba(43,210,122,.05)}
.cmp .grp td{border-top:1px solid var(--line2);padding-top:26px;font:600 11.5px var(--mono);letter-spacing:.1em;color:var(--dim);background:none;text-transform:uppercase}
.cmp .y{color:var(--accent)}.cmp td:nth-child(n+3) .y{color:var(--soft)}.cmp .n{color:#5b626b}.cmp .m{color:var(--muted)}
.below{display:flex;flex-wrap:wrap;gap:16px;align-items:center;justify-content:space-between}.switch{display:flex;align-items:center;gap:12px;font-size:15px;color:#dfe3e7}
.more{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:16px}.more article{padding:24px;display:flex;flex-direction:column;gap:10px}.more h3{font-size:17px}.more p{font-size:14px;line-height:1.6;color:var(--muted)}.more .ic{margin-bottom:6px}
.faq{flex-direction:row;flex-wrap:wrap;gap:32px 64px}.faq-head{flex:1 1 300px;display:flex;flex-direction:column;gap:18px}.answers{flex:2 1 560px;border-bottom:1px solid rgba(255,255,255,.1)}
.answers details{border-top:1px solid rgba(255,255,255,.1)}.answers summary{list-style:none;cursor:pointer;display:flex;justify-content:space-between;gap:20px;padding:22px 0;font-size:18px;font-weight:700;letter-spacing:-.01em}
.answers summary::-webkit-details-marker{display:none}.answers summary::after{content:"+";font:22px var(--mono);color:var(--dim);line-height:1}.answers details[open] summary::after{content:"−"}
.answers p{padding:0 0 24px;max-width:680px;color:var(--muted);font-size:16px;line-height:1.7}
.cta{margin-top:128px;border-top:1px solid rgba(255,255,255,.06);background:var(--panel2)}
.cta-in{display:flex;flex-direction:column;align-items:center;text-align:center;gap:24px;padding-top:96px;padding-bottom:96px}.cta img{border-radius:16px;box-shadow:0 0 60px rgba(43,210,122,.28)}.cta .body{max-width:640px}
.tiles{width:100%;display:grid;grid-template-columns:repeat(auto-fit,minmax(min(180px,100%),1fr));gap:12px;text-align:left;margin-top:8px}
.tiles a{display:flex;flex-direction:column;gap:4px;padding:20px;border-radius:16px;background:var(--panel);border:1px solid var(--line);color:var(--fg)}.tiles a:hover{border-color:rgba(43,210,122,.4);color:var(--fg)}
.tiles b{margin-top:8px;font-size:18px;font-weight:800}.tiles small{font:12px var(--mono);color:var(--dim)}.tiles span{margin-top:auto;padding-top:10px;font-size:13.5px;font-weight:600;color:var(--accent)}
.install{width:100%;max-width:640px;display:flex;flex-direction:column;gap:10px;text-align:left}.install .note{text-align:center}
.foot{border-top:1px solid rgba(255,255,255,.06);background:var(--bg)}
.foot-bar{display:flex;flex-wrap:wrap;gap:14px 24px;align-items:center;padding-top:28px;padding-bottom:28px;font:12px var(--mono);color:var(--dim)}.foot-bar .copy{flex:1 1 360px}.foot-bar>a{color:var(--muted)}.foot-bar>a:hover{color:var(--fg)}
.dlhero{padding-bottom:72px}.dl-in{position:relative;display:flex;flex-wrap:wrap;gap:40px 56px;align-items:center}.dl-in .dlcard{flex:1 1 480px;min-width:0}
.pkgs{position:relative;display:flex;flex-direction:column;gap:12px}.pkgs .segs{max-width:480px}
.pkg{display:flex;flex-wrap:wrap;align-items:center;gap:14px 24px;padding:20px 24px;border-radius:16px;background:var(--panel);border:1px solid var(--line)}
.pkg>div{flex:1 1 320px;min-width:0;display:grid;grid-template-columns:minmax(0,220px) minmax(0,1fr);gap:4px 20px;align-items:baseline}.pkg b{font-size:16px}.pkg code{font:12.5px var(--mono);color:var(--soft);overflow-wrap:anywhere}.pkg code.sel{user-select:all}.pkg>div>span{grid-column:2;font-size:14px;color:var(--muted)}
.links-row{display:flex;flex-wrap:wrap;gap:10px 24px}
.cards3{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(300px,100%),1fr));gap:16px}.cards3>li{padding:24px;display:flex;flex-direction:column;gap:12px}
.cards3 li>span.mono{font-size:12px;color:var(--accent)}.cards3 b{font-size:18px}.cards3 li>p{font-size:14.5px;color:var(--muted);line-height:1.6}
.path{padding:14px 16px;border-radius:12px;background:var(--panel2);border:1px solid var(--line);font-size:13px;color:var(--fg)}
.relay{display:flex;flex-wrap:wrap;align-items:center;gap:8px;font-size:12px;color:var(--muted)}.relay span{padding:6px 10px;border:1px solid var(--line2);border-radius:6px;color:var(--fg)}.relay .dash{border-style:dashed;color:var(--muted)}.relay em{font-style:normal;color:var(--accent)}
.kbd{align-self:flex-start;padding:4px 10px;border-radius:8px;background:#1c1f23;color:var(--fg)!important;font-size:13px!important}
.last{padding-bottom:128px}
@media (max-width:1280px){.links a:nth-child(n+6){display:none}}
@media (max-width:1060px){.links{display:none}}
@media (max-width:900px){.wrap{padding-left:16px;padding-right:16px}.bento{grid-template-columns:1fr}.bento>*{grid-column:auto!important}.more{grid-template-columns:1fr 1fr}.stack{display:none}.hero{padding:56px 0 64px}.sec{padding-top:96px}.band{margin-top:96px;padding:72px 0}.brow{grid-template-columns:64px minmax(0,1fr) 104px}.lang summary span{display:none}.pkg>div{grid-template-columns:1fr}.pkg>div>span{grid-column:auto}}
@media (max-width:700px){.p-phone .qr{display:none}.p-phone .qr-text .far{display:block;font-size:12.5px;color:var(--dim)}.qrcard .qr{display:none}.phones{min-height:520px}.ph{width:230px;transform:translateX(50px) rotate(3deg)}.ph.back{width:210px;transform:translateX(-60px) rotate(-6deg)}}
@media (max-width:560px){.more{grid-template-columns:1fr}.stats{grid-template-columns:1fr 1fr;gap:10px}.stat{padding:16px}.stat em{display:none}.segs label{font-size:13px;gap:5px}.segs label .i{display:none}.dl{padding:0 16px}.cmp{min-width:600px;font-size:13.5px}.cmp th,.cmp td{padding:12px 14px}.drow>span:last-child{grid-column:1/-1;text-align:left}.freed>p b{font-size:24px;white-space:nowrap}}
@media (prefers-reduced-motion:reduce){.cursor{animation:none}html{scroll-behavior:auto}}
`;
