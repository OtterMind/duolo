// Tells the developers something through a chat's incoming webhook (docs/error-reporting.md).

import { createHmac } from "node:crypto";

import type { Record } from "./reports.js";

export interface WebhookConfig {
  /** Empty: nobody is told. */
  url: string;
  /** Feishu's signing secret; empty when the bot doesn't check signatures. */
  secret: string;
}

const FEISHU = ["open.feishu.cn", "open.larksuite.com"];

const isFeishu = (url: string) => FEISHU.includes(new URL(url).hostname);

/** An error to tell the developers about. Everything in `record` comes from outside: anyone can send a report. */
export interface ErrorAlert {
  id: string;
  title: string;
  /** Known before, and suddenly common; otherwise never seen before. */
  spiking: boolean;
  record: Record;
  /** The sender's calendar day it happened on, and how often that day. */
  day: string;
  count: number;
  firstSeen: Date;
  /** What arrived in the last 24 hours: reports, how often the error happened, and reports by system (`macos 15.2`) and version. */
  recent: { reports: number; times: number; systems: Tally; versions: Tally };
}
export type Tally = [name: string, reports: number][];

/** Read by the developers only, so not in locales/: Chinese in Feishu, English elsewhere. */
const WORDS = {
  zh: {
    fresh: "Duolo 新错误", spiking: "Duolo 错误突然变多", error: "错误", kind: "类型", device: "设备", program: "程序",
    version: "版本", day: "发生日期（用户当地）", received: "收到时间", first: "首次收到", recent: "最近 24 小时",
    systems: "系统分布", versions: "版本分布", actions: "出错前的操作", facts: "当时的情况", frames: "代码位置", id: "错误编号",
    times: (n: number) => `${n} 次`, reports: (r: number, n: number) => `${r} 份报告，共 ${n} 次`,
    kinds: { panic: "程序崩溃", ui: "界面错误", failure: "操作失败", native: "系统级崩溃", unclean_exit: "没有正常退出" },
    programs: { app: "桌面应用", cli: "命令行", serve: "远程主机", phone: "手机应用" },
  },
  en: {
    fresh: "Duolo: new error", spiking: "Duolo: error suddenly common", error: "Error", kind: "Kind", device: "Device",
    program: "Program", version: "Version", day: "Happened on (sender's day)", received: "Received", first: "First received",
    recent: "Last 24 hours", systems: "Systems", versions: "Versions", actions: "Last actions", facts: "With", frames: "Where", id: "ID",
    times: (n: number) => `${n}x`, reports: (r: number, n: number) => `${r} reports, ${n} times`,
    kinds: { panic: "panic", ui: "interface error", failure: "failed command", native: "native crash", unclean_exit: "unclean exit" },
    programs: { app: "desktop app", cli: "command line", serve: "remote host", phone: "phone app" },
  },
};
const SYSTEMS = { macos: "macOS", windows: "Windows", linux: "Linux", ios: "iOS", android: "Android" };
/** Frames and names shown; the rest is at /v1/reports/groups/<id>. A panic's first eight or so only record it. */
const FRAMES = 16;
const NAMES = 5;

function places(record: Record): string[] {
  if (record.kind === "ui") return record.frames.map((f) => `${f.name ?? "?"} (${f.file}:${f.line}:${f.column})`);
  if (record.kind === "panic" || record.kind === "native") {
    return record.frames.map((f) => `${f.module ?? "?"}+0x${(f.offset ?? 0).toString(16)}${f.name ? ` ${f.name}` : ""}`);
  }
  return [];
}

const tally = (items: Tally) => items.slice(0, NAMES).map(([name, n]) => `${name} × ${n}`).join(", ");
/** `macos 15.2` as people write it. */
const system = (os: string) => os.replace(/^\w+/, (name) => SYSTEMS[name as keyof typeof SYSTEMS] ?? name);

function describe(alert: ErrorAlert, lang: keyof typeof WORDS, now: number) {
  const w = WORDS[lang];
  const { record, recent } = alert;
  const zone = lang === "zh" ? "Asia/Shanghai" : "UTC";
  const at = (time: Date | number) =>
    `${new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeStyle: "medium", timeZone: zone }).format(time)} ${lang === "zh" ? "北京时间" : zone}`;
  const short: [string, string][] = [
    [w.kind, w.kinds[record.kind]],
    [w.program, w.programs[record.program]],
    [w.device, `${system([record.os, record.system].filter(Boolean).join(" "))} · ${record.arch}`],
    [w.version, record.version],
    [w.received, at(now)],
    [w.first, at(alert.firstSeen)],
    [w.day, `${alert.day} · ${w.times(alert.count)}`],
    [w.recent, w.reports(recent.reports, recent.times)],
  ];
  const long: [string, string][] = [
    [w.error, alert.title],
    [w.systems, tally(recent.systems.map(([os, n]) => [system(os), n]))],
    [w.versions, tally(recent.versions)],
    [w.facts, Object.entries(record.facts ?? {}).map(([name, value]) => `${name}=${value}`).join(", ")],
    [w.actions, (record.actions ?? []).slice(-8).join(" → ")],
    [w.frames, places(record).slice(0, FRAMES).join("\n")],
    [w.id, alert.id],
  ];
  return { title: alert.spiking ? w.spiking : w.fresh, short, long: long.filter(([, value]) => value) };
}

/** What to post: Feishu's custom bots get a card, others (Slack) `{ text }`. */
export function webhookBody({ url, secret }: WebhookConfig, alert: ErrorAlert, now = Date.now()): object {
  if (!isFeishu(url)) {
    const { title, short, long } = describe(alert, "en", now);
    return { text: [title, ...[...long, ...short].map(([label, value]) => `${label}: ${value}`)].join("\n") };
  }
  const { title, short, long } = describe(alert, "zh", now);
  // Plain text, never Feishu's markdown: what a report says must not mention everyone or make links.
  const text = ([label, value]: [string, string]) => ({ tag: "plain_text", content: `${label}：${value.includes("\n") ? "\n" : ""}${value}` });
  const [error, ...rest] = long;
  const message = {
    msg_type: "interactive",
    card: {
      config: { wide_screen_mode: true },
      header: { template: alert.spiking ? "red" : "orange", title: { tag: "plain_text", content: title } },
      elements: [
        { tag: "div", text: text(error) },
        { tag: "div", fields: short.map((field) => ({ is_short: true, text: text(field) })) },
        { tag: "hr" },
        ...rest.map((field) => ({ tag: "div", text: text(field) })),
      ],
    },
  };
  if (!secret) return message;
  const timestamp = String(Math.floor(now / 1000));
  // Feishu signs nothing with a key made of the time and the secret.
  const sign = createHmac("sha256", `${timestamp}\n${secret}`).update("").digest("base64");
  return { timestamp, sign, ...message };
}

/** Throws when the message didn't arrive. */
export async function postWebhook(config: WebhookConfig, alert: ErrorAlert): Promise<void> {
  const response = await fetch(config.url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(webhookBody(config, alert)),
    signal: AbortSignal.timeout(10_000),
  });
  if (!response.ok) throw new Error(`the webhook answered ${response.status}`);
  if (!isFeishu(config.url)) return;
  // Feishu answers 200 to what it refuses too (a wrong signature, a missing keyword).
  const { code } = (await response.json()) as { code?: number };
  if (code !== 0) throw new Error(`Feishu answered code ${code}`);
}
