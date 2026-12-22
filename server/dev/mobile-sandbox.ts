// 手机端联调沙箱：真的服务端（临时数据库）加一台模拟电脑，手机可以真的配对、收发、回答。
//
//   docker compose up -d        # PostgreSQL
//   pnpm mobile-sandbox         # 打印配对链接；要在真机上用：pnpm mobile-sandbox -- --host 192.168.x.x
//
// Phones sign in first: with sandbox@example.com and the code 123456 (no mail is sent). Google, GitHub and Apple are
// offered too where they are set in the environment (GOOGLE_CLIENT_ID and _SECRET, GITHUB_…, APPLE_APP_BUNDLE_ID), to
// see their buttons; signing in with them needs their callback at this address. AUTH_REQUIRED=false lets phones pair
// without signing in, for automated checks.
//
// GET http://localhost:8788/link   换一个新的配对链接（配对码只能用一次）
// GET http://localhost:8788/state  模拟电脑现在的状态和收到过的命令（自动化测试用）
// POST http://localhost:8788/offline、/online  让模拟电脑离线、上线
// POST http://localhost:8788/bot  The simulated computer makes Duolo Bot and it says hello (no open_bot from the phone needed)
// POST http://localhost:8788/bot/new  Duolo Bot starts over in a new conversation, as if new_bot_conversation came in
// GET http://localhost:8788/images  the images phones sent, as the simulated computer received them (id, bytes, sha256)
// POST http://localhost:8788/tokens/silent、/tokens/answer  The simulated computer stops (or goes back to) answering token_usage
// POST http://localhost:8788/fresh  第一个任务的账号额度用完、上下文太大，换账号后开了新会话（fresh_session）
//
// 模拟电脑按 docs/mobile.md 的约定收发，Rust 的实现接上之前由它当参照。

import { createCipheriv, createDecipheriv, createHash, createPublicKey, diffieHellman, generateKeyPairSync, hkdfSync, randomBytes, randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";

import pg from "pg";
import WebSocket from "ws";

import { buildApp } from "../src/app.js";
import { authOptions, createAuth } from "../src/auth.js";
import { loadConfig } from "../src/config.js";
import { migrate } from "../src/db.js";
import { MemoryMailer } from "../src/mailer.js";

process.env.NODE_ENV = "test";
const arg = (name: string, fallback: string) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const host = arg("host", "localhost");
const port = Number(arg("port", "8787"));
const controlPort = Number(arg("control", "8788"));

// ---- 服务端 ----

const ADMIN_URL = process.env.TEST_DATABASE_URL ?? "postgres://duolo:duolo@localhost:54329/duolo";
const dbName = `duolo_sandbox_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
const admin = new pg.Client({ connectionString: ADMIN_URL });
await admin.connect();
await admin.query(`create database ${dbName}`);

// 中途出错也要删掉临时库。
async function dropDatabase() {
  await admin.query(`drop database if exists ${dbName} with (force)`);
  await admin.end();
}
process.on("uncaughtException", (err) => {
  console.error(err);
  void dropDatabase().finally(() => process.exit(1));
});

const databaseUrl = ADMIN_URL.replace(/\/[^/]*$/, `/${dbName}`);
const pool = new pg.Pool({ connectionString: databaseUrl });
const mailer = new MemoryMailer();
const config = {
  ...loadConfig({
    ...Object.fromEntries(
      ["GOOGLE_CLIENT_ID", "GOOGLE_CLIENT_SECRET", "GITHUB_CLIENT_ID", "GITHUB_CLIENT_SECRET", "APPLE_APP_BUNDLE_ID", "AUTH_REQUIRED"]
        .filter((name) => process.env[name])
        .map((name) => [name, process.env[name]]),
    ),
    NODE_ENV: "test",
    REVIEW_EMAIL: "sandbox@example.com",
    REVIEW_CODE: "123456",
  }),
  databaseUrl,
  publicUrl: `http://${host}:${port}`,
};
await migrate(pool, authOptions(config, pool, mailer));
const app = await buildApp({ config, pool, auth: createAuth(config, pool, mailer) });
await app.listen({ port, host: "0.0.0.0" });
const base = `http://127.0.0.1:${port}`;

async function call(path: string, init: { method?: string; body?: unknown; token?: string } = {}) {
  // Node 的 fetch 会带 sec-fetch-*，better-auth 当成浏览器请求，要求有 Origin。
  const headers: Record<string, string> = { "content-type": "application/json", origin: config.publicUrl };
  if (init.token) headers.authorization = `Bearer ${init.token}`;
  const res = await fetch(base + path, {
    method: init.method ?? (init.body ? "POST" : "GET"),
    headers,
    body: init.body ? JSON.stringify(init.body) : undefined,
  });
  if (!res.ok) throw new Error(`${path}: ${res.status} ${await res.text()}`);
  return res.json();
}

// ---- 模拟电脑：登录、密钥、配对 ----

// Anonymous, as a computer is: the first phone that pairs takes it into its account.
const { token } = await call("/v1/auth/sign-in/anonymous", { body: {} });

const keys = generateKeyPairSync("x25519");
const rawPublic = keys.publicKey.export({ format: "der", type: "spki" }).subarray(-32);
const SPKI = Buffer.from("302a300506032b656e032100", "hex");
const me = (await call("/v1/devices", { token, body: { name: "MacBook Pro", platform: "mac", publicKey: rawPublic.toString("base64") } })).device;

/** 给出去、还没有手机用上的密码。 */
const openSecrets: Buffer[] = [];
async function pairingLink() {
  const { code } = await call("/v1/pairings", { token, method: "POST" });
  const secret = randomBytes(32);
  openSecrets.push(secret);
  const q = new URLSearchParams({ v: "1", server: config.publicUrl, code, key: rawPublic.toString("base64url"), secret: secret.toString("base64url") });
  return `duolo://pair?${q}`;
}

interface Phone {
  id: string;
  toPhone: Buffer;
  fromPhone: Buffer;
}
const phones = new Map<string, Phone>();

function channel(id: string, phoneKey: Buffer, secret: Buffer): Phone {
  const peer = createPublicKey({ key: Buffer.concat([SPKI, phoneKey]), format: "der", type: "spki" });
  const shared = diffieHellman({ privateKey: keys.privateKey, publicKey: peer });
  const derive = (direction: string) =>
    Buffer.from(hkdfSync("sha256", shared, secret, Buffer.concat([Buffer.from(`duolo/v1 ${direction}`), rawPublic, phoneKey]), 32));
  return { id, toPhone: derive("desktop->phone"), fromPhone: derive("phone->desktop") };
}
const header = (id: string, from: string, to: string) => Buffer.from(`duolo/v1\n${id}\n${from}\n${to}`);

function open(key: Buffer, body: string, aad: Buffer) {
  const data = Buffer.from(body, "base64");
  if (data[0] !== 1) throw new Error("unknown version");
  const decipher = createDecipheriv("chacha20-poly1305", key, data.subarray(1, 13), { authTagLength: 16 });
  decipher.setAAD(aad, { plaintextLength: data.length - 29 });
  decipher.setAuthTag(data.subarray(-16));
  return Buffer.concat([decipher.update(data.subarray(13, -16)), decipher.final()]).toString();
}

/** 认出是哪台手机：第一次来的，用没用过的密码逐个试，能解开的就是它的。 */
async function identify(from: string, body: string, aad: Buffer): Promise<{ phone: Phone; text: string } | null> {
  const known = phones.get(from);
  if (known) return { phone: known, text: open(known.fromPhone, body, aad) };
  const { devices } = await call("/v1/devices", { token });
  const device = devices.find((d: { id: string }) => d.id === from);
  for (const secret of device ? openSecrets : []) {
    try {
      const phone = channel(from, Buffer.from(device.publicKey, "base64"), secret);
      const text = open(phone.fromPhone, body, aad);
      phones.set(from, phone);
      openSecrets.splice(openSecrets.indexOf(secret), 1);
      console.log(`[sandbox] paired ${device.name}`);
      return { phone, text };
    } catch {
      // 不是这个密码。
    }
  }
  return null;
}

// ---- 模拟电脑：任务 ----

type Event = { task: number; seq: number; at: number; type: string } & Record<string, unknown>;
interface Task {
  id: number;
  project: string;
  /** 项目里的哪个仓库；项目本身就是仓库时为空。 */
  repo?: string;
  title: string;
  branch: string;
  status: string;
  writer: string;
  reviewer: string;
  since: number;
  turn?: number;
  updatedAt: number;
  prompt?: { seq: number; question: string; detail: string; options: string[] };
  reviewingSince?: number;
  /** The running review's `review_started` event (cancel_review names it). */
  reviewRun?: number;
  review?: {
    finishedAt: number;
    ok: boolean;
    verdict: string;
    issues: number;
    summary: string;
    output: string;
    round?: number;
    reviewer?: string;
    reason?: string;
    focus?: string;
    findings?: Finding[];
    /** Earlier rounds kept (review_round asks for one). */
    earlier?: number[];
  };
  /** The earlier rounds of its review, by round. */
  rounds?: Record<number, { review: Omit<NonNullable<Task["review"]>, "output" | "earlier">; output: string }>;
  diff?: { files: number; insertions: number; deletions: number };
  /** 由哪个定时任务建的（定时任务的名字）。 */
  automation?: string;
  /** Works in the project's own folder: a handoff can't fork it. */
  inPlace?: boolean;
  /** Agents whose earlier session in this task can be picked up again. */
  resumable?: string[];
  /** The account its writer uses (`AccountOverview.id`). */
  account?: string;
  events: Event[];
}

interface Finding {
  revision?: number;
  id: number;
  severity: string;
  location: string | null;
  text: string;
  fixed: boolean | null;
  note: string;
  decision: string | null;
  open: boolean;
}

/** 调度 bot 拆出来的方案，和 wire.rs 的 PlanOverview 一样；Agent 存种类，发出去时换成 AgentOption。 */
interface PlanItem {
  title: string;
  project: string | null;
  task: number | null;
  writer: string;
  reviewer: string;
  review: boolean;
  files: string[];
  created: number | null;
  /** 交给写代码的 Agent 的需求和不审阅的理由，只在等批准时发给手机。 */
  prompt: string;
  reviewNote: string | null;
}
/** 方案里的定时任务，和 wire.rs 的 PlanAutomationOverview 一样；需求只在等批准时发给手机。 */
interface PlanAutomation {
  remove: boolean;
  name: string;
  cron: string;
  project: string | null;
  task: number | null;
  nextRuns: number[];
  prompt: string;
  created: number | null;
}
interface Plan {
  id: number;
  title: string;
  createdAt: number;
  items: PlanItem[];
  automations: PlanAutomation[];
  agreement: string | null;
  conflicts: string[];
  status: string;
}

const NAMES: Record<string, string> = { claude: "Claude", codex: "Codex" };
/** 图标颜色和电脑一样取插件的 icon_color。 */
const colorOf = (kind: string) => {
  try {
    const toml = readFileSync(new URL(`../../crates/duolo-agent/agents/${kind}/agent.toml`, import.meta.url), "utf8");
    return toml.match(/^icon_color\s*=\s*"([^"]+)"/m)?.[1];
  } catch {
    return undefined;
  }
};

/** 列表状态，和 crates/duolo-core/src/wire.rs 的 TaskState::of 同样的规则（沙箱代替电脑算）。 */
function stateOf(t: Task): string {
  if (t.status === "needs_input") return "needs_you";
  if (t.reviewingSince != null) return "reviewing";
  if (t.status === "running") return "writing";
  if (t.status === "failed") return "crashed";
  const r = t.review;
  if (r && !(t.status === "idle" && t.since > r.finishedAt)) {
    if (!r.ok) return "review_failed";
    return r.verdict === "issues" ? "issues" : r.verdict === "pass" ? "passed" : "reviewed";
  }
  return t.status === "idle" ? "written" : t.status === "exited" ? "ended" : "not_started";
}
const minute = 60_000;
const tasks: Task[] = [];

// The computer's AI accounts (wire.rs `AccountsOverview`): two for Claude, the first nearly used up, one for Codex.
let accountVersion = "";
let autoSwitch = true;
const accounts: Record<string, Record<string, unknown>[]> = {
  claude: [
    {
      id: "", source: "default", email: "me@example.com", signedIn: true, chosen: true, inUse: 2, plan: "Max",
      windows: [
        { minutes: 300, percent: 86.5, resetsAt: Date.now() + 95 * minute, level: "warning", runsOutAt: Date.now() + 40 * minute },
        { minutes: 10080, percent: 41.2, resetsAt: Date.now() + 3 * 24 * 60 * minute, level: "normal" },
      ],
      extra: { kind: "spend", currency: "USD", spent: 12.5, limit: 50.0 },
    },
    {
      id: "9f86d081884c7d65", source: "duolo", email: "work@example.com", signedIn: true, chosen: false, inUse: 0, plan: "Pro",
      windows: [{ minutes: 300, percent: 12.0, resetsAt: Date.now() + 200 * minute, level: "normal" }],
    },
  ],
  codex: [
    {
      id: "", source: "default", email: "", signedIn: true, chosen: true, inUse: 1,
      windows: [{ minutes: 300, percent: 23.4, resetsAt: Date.now() + 150 * minute, level: "normal" }],
      extra: { kind: "credits", balance: 120.0, unlimited: false },
      renewsAt: Date.now() + 12 * 24 * 60 * minute,
    },
  ],
};

/** The tokens the agents used, as the computer answers `token_usage` (duolo-core `TokenReport`): made up, the same
 *  for the same period, with days starting at the phone's midnight. */
function tokenReport(days: number, offset: number, request?: string) {
  const hourly = days === 1;
  const count = hourly ? 24 : days;
  const length = hourly ? 3600 : 86_400;
  const now = Math.floor(Date.now() / 1000);
  const first = hourly
    ? (Math.floor(now / 3600) - 23) * 3600
    : (Math.floor((now + offset * 60) / 86_400) - days + 1) * 86_400 - offset * 60;
  const wave = (i: number, scale: number) => Math.round(scale * (0.35 + 0.65 * Math.abs(Math.sin(i * 1.7 + scale))));
  const buckets = Array.from({ length: count }, (_, i) => ({
    start: first + i * length,
    agents: [wave(i, hourly ? 2_000_000 : 40_000_000), i % 3 ? wave(i + 2, hourly ? 600_000 : 12_000_000) : 0],
  }));
  const sums = [0, 1].map((a) => buckets.reduce((n, b) => n + b.agents[a], 0));
  const split = (n: number) => ({
    input: Math.round(n * 0.04), cacheRead: Math.round(n * 0.87), cacheWrite: Math.round(n * 0.06), output: Math.round(n * 0.03),
  });
  const add = (a: ReturnType<typeof split>, b: ReturnType<typeof split>) =>
    ({ input: a.input + b.input, cacheRead: a.cacheRead + b.cacheRead, cacheWrite: a.cacheWrite + b.cacheWrite, output: a.output + b.output });
  const claude = split(sums[0]);
  const codex = split(sums[1]);
  return {
    v: 1, type: "token_usage", at: Date.now(), days, hourly, total: add(claude, codex), sessions: 6 * Math.min(days, 30) + 4,
    agents: [
      { agent: "claude", name: "Claude", color: "#d97757", tokens: claude, sessions: 5 * Math.min(days, 30) },
      { agent: "codex", name: "Codex", tokens: codex, sessions: Math.min(days, 30) + 4 },
    ],
    models: [
      { model: "claude-opus-5-5", agent: "claude", tokens: split(sums[0] * 0.88) },
      { model: "gpt-5.5-codex", agent: "codex", tokens: codex },
      { model: "claude-sonnet-5-5", agent: "claude", tokens: split(sums[0] * 0.12) },
    ],
    buckets,
    ...(request ? { request } : {}),
  };
}

/** The accounts as the computer answers `accounts`: `checked` says when usage was last read. */
function accountsOverview(checked: boolean) {
  return {
    v: 1,
    type: "accounts",
    at: Date.now(),
    autoSwitch,
    agents: Object.entries(accounts).map(([kind, list]) => ({
      agent: agent(kind),
      usage: true,
      accounts: list.map((a) => ({ ...a, ...(checked ? { checkedAt: Date.now() } : {}) })),
    })),
  };
}
const plans: Plan[] = [];

/** 定时任务，和 wire.rs 的 AutomationOverview 一样（最近的执行在前）。 */
interface AutomationRun {
  at: number;
  task: number | null;
  status: string;
  reason: string | null;
  summary: string;
}
interface Automation {
  id: number;
  name: string;
  cron: string;
  enabled: boolean;
  autoPaused: boolean;
  nextRunAt: number | null;
  project: string | null;
  task: number | null;
  prompt: string;
  runs: AutomationRun[];
}
const automations: Automation[] = [];
/** 调度 bot 的任务；手机发 open_bot 前没有。 */
let bot: Task | null = null;
let rev = Date.now();

// ---- Projects: one of several repositories, the ones the phone adds, and those being added ----

type SandboxProject = { id: string; name: string; branch: string; branches: string[]; repos?: string[]; repoBases?: Record<string, string>; quick?: boolean };
const projects: SandboxProject[] = [
  { id: "shop", name: "shop", branch: "main", branches: ["main", "develop"], repos: ["api", "web", "docs-site"], repoBases: { web: "release" } },
  { id: "docs", name: "docs", branch: "main", branches: ["main"] },
  { id: "@quick", name: "Quick tasks", branch: "", branches: [], quick: true },
];
/** Projects being added from a phone (`Overview.adding`). */
const adding: { name: string; url?: string; percent?: number; error?: string }[] = [];
/** Each repository's branches, as `branches` with a `repo` answers. */
const REPO_BRANCHES: Record<string, string[]> = { api: ["main", "develop", "feat/export"], web: ["main", "release", "next"], "docs-site": ["main"] };
/** The simulated computer's folders (`folders`), under its home folder; a name ending in `*` is a repository. */
const HOME = "/Users/sandbox";
const FOLDERS: Record<string, string[]> = {
  [HOME]: ["code", "Desktop", "Documents"],
  [`${HOME}/code`]: ["billing*", "infra*", "playground", "website*"],
  [`${HOME}/code/playground`]: ["experiment-a*", "experiment-b*"],
  [`${HOME}/Desktop`]: [],
  [`${HOME}/Documents`]: ["notes"],
  [`${HOME}/Documents/notes`]: [],
};
const folderName = (path: string) => path.split("/").filter(Boolean).pop() ?? path;
function listFolders(path: string | undefined, request: unknown) {
  const at = path ?? HOME;
  const kids = FOLDERS[at];
  if (!kids) return { v: 1, type: "folders", path: at, folders: [], error: "notAFolder", ...(request ? { request } : {}) };
  const parent = at === HOME ? undefined : at.slice(0, at.lastIndexOf("/")) || "/";
  const folders = kids.map((k) => {
    const repo = k.endsWith("*");
    const name = repo ? k.slice(0, -1) : k;
    return { name, path: `${at}/${name}`, ...(repo ? { repo: true } : {}) };
  });
  return { v: 1, type: "folders", path: at, ...(parent ? { parent } : {}), folders, ...(request ? { request } : {}) };
}
const repoOf = (url: string) => url.trim().replace(/\/+$/, "").split(/[/:]/).pop()?.replace(/\.git$/, "") ?? "";
function addProject(name: string, repos: string[] = []) {
  projects.splice(projects.length - 1, 0, { id: name, name, branch: "main", branches: ["main"], ...(repos.length > 1 ? { repos } : {}) });
  broadcast(overview());
}
/** Like the computer: a clone's progress shows in the overview, then the project is in. */
function cloneInto(name: string, url: string, repos: string[]) {
  const entry: (typeof adding)[number] = { name, url, percent: 0 };
  adding.push(entry);
  broadcast(overview());
  const step = () => {
    entry.percent = Math.min(100, (entry.percent ?? 0) + 25);
    if (entry.percent < 100) {
      broadcast(overview());
      return later(1000, step);
    }
    adding.splice(adding.indexOf(entry), 1);
    addProject(name, repos);
  };
  later(1000, step);
}
let nextId = 1;

function addTask(project: string, title: string, branch: string, ago: number, writer = "claude", reviewer = "codex"): Task {
  const at = Date.now() - ago;
  const task: Task = { id: nextId++, project, repo: "", title, branch, status: "not_started", writer, reviewer, since: at, updatedAt: at, events: [] };
  tasks.push(task);
  return task;
}

function record(task: Task, type: string, fields: Record<string, unknown> = {}, at = Date.now()) {
  if (type === "message" && fields.speaker === "user") task.turn = (task.turn ?? 0) + 1;
  const event: Event = { task: task.id, seq: task.events.length + 1, at, type, ...fields };
  task.events.push(event);
  task.updatedAt = at;
  if (type === "status") {
    task.status = fields.status as string;
    task.since = at;
    if (task.status !== "needs_input") task.prompt = undefined;
  }
  if (type === "diff") task.diff = fields as Task["diff"];
  return event;
}
const say = (task: Task, speaker: "user" | "agent", text: string, at?: number, images: unknown[] = []) =>
  record(task, "message", { speaker, agent: 0, text, ...(images.length > 0 && { images }) }, at);

// ---- Images (docs/design/attachments.md) ----

/** The images phones sent, by id: what the simulated computer fetched and opened. */
const receivedImages = new Map<string, Buffer>();

/** Fetches the images a command names with a key from the server, opens and checks them, deletes them there, and
 *  returns the command with the keys dropped, as the computer does (crates/duolo-link/src/images.rs). */
async function receiveImages(command: Record<string, any>): Promise<Record<string, any>> {
  const images: Record<string, any>[] = command.images ?? [];
  for (const image of images.filter((i) => i.key)) {
    const res = await fetch(`${base}/v1/blobs/${image.id}`, { headers: { authorization: `Bearer ${token}` } });
    if (!res.ok) throw new Error(`blob ${image.id}: ${res.status}`);
    const sealed = Buffer.from(await res.arrayBuffer());
    const decipher = createDecipheriv("chacha20-poly1305", Buffer.from(image.key, "base64"), sealed.subarray(1, 13), { authTagLength: 16 });
    decipher.setAAD(Buffer.from(`duolo/blob/v1\n${image.id}`), { plaintextLength: sealed.length - 29 });
    decipher.setAuthTag(sealed.subarray(sealed.length - 16));
    const data = Buffer.concat([decipher.update(sealed.subarray(13, sealed.length - 16)), decipher.final()]);
    if (image.sha256 && createHash("sha256").update(data).digest("hex") !== image.sha256) throw new Error(`image ${image.id} changed`);
    receivedImages.set(image.id, data);
    await fetch(`${base}/v1/blobs/${image.id}`, { method: "DELETE", headers: { authorization: `Bearer ${token}` } });
  }
  return { ...command, images: images.map(({ key: _, ...kept }) => kept) };
}
const tool = (task: Task, name: string, target: string, at?: number) => record(task, "tool", { agent: 0, tool: name, target }, at);
const status = (task: Task, value: string, at?: number) => record(task, "status", { agent: 0, status: value }, at);

function ask(task: Task, question: string, detail: string, options: string[], at?: number) {
  status(task, "needs_input", at);
  const event = record(task, "prompt", { agent: 0, question, detail, options }, at);
  task.prompt = { seq: event.seq, question, detail, options };
}

function seed() {
  const now = Date.now();
  const csv = addTask("shop", "Export orders as CSV", "feat/order-csv-export", 9 * minute);
  say(csv, "user", "Add CSV export to the order list, with a date filter", now - 9 * minute);
  tool(csv, "Read", "src/orders/list.tsx", now - 8 * minute);
  tool(csv, "Edit", "src/orders/list.tsx", now - 5 * minute);
  tool(csv, "Write", "src/orders/export.ts", now - 4 * minute);
  say(csv, "agent", "The export works and can be filtered by date. I'd like to run the tests to make sure nothing else broke.", now - 2 * minute);
  record(csv, "diff", { files: 3, insertions: 96, deletions: 4 }, now - 2 * minute);
  ask(csv, "Do you want to proceed?", "pnpm test --filter orders", ["Yes", "Yes, and don't ask again for this task", "No, and tell Claude what to do differently"], now - minute);
  // Its account is nearly used up: the task shows a usage ring.
  csv.account = "";

  const deps = addTask("shop", "Upgrade dependencies", "chore/deps", 26 * 60 * minute, "codex", "claude");
  deps.resumable = ["claude"];
  say(deps, "user", "Upgrade everything to the latest version", now - 26 * 60 * minute);
  tool(deps, "shell", "pnpm update --latest", now - 25 * 60 * minute);
  say(deps, "agent", "Everything is on the latest version. Build and tests pass.", now - 24 * 60 * minute);
  record(deps, "diff", { files: 3, insertions: 128, deletions: 94 }, now - 24 * 60 * minute);
  status(deps, "idle", now - 24 * 60 * minute);
  finishReview(deps, "issues", "CI still uses Node 18, so the build fails after merging. One more below.", "[ISSUES 2] CI still uses Node 18, so the build fails after merging.\n\n- **CI uses Node 18.** The new Vite needs 20.19 or later.\n- **Old esbuild in the lockfile.** Two copies get installed.", now - 23 * 60 * minute);

  const login = addTask("shop", "Fix the login redirect loop", "fix/login-redirect-loop", 6 * minute);
  login.inPlace = true;
  say(login, "user", "After signing in it bounces between the login page and the home page. Please fix it.", now - 6 * minute);
  for (const f of ["router/guard.ts", "session/restore.ts", "pages/Login.tsx"]) tool(login, "Read", f, now - 5 * minute);
  say(login, "agent", "The route guard runs before the session is restored: at that moment there is no signed-in state, so it goes to the login page; once restored, the login page sends you back home.", now - 4 * minute);
  for (const f of ["router/guard.ts", "session/restore.ts", "pages/Login.tsx", "tests/login.spec.ts"]) tool(login, "Edit", f, now - 3 * minute);
  record(login, "diff", { files: 4, insertions: 42, deletions: 8 }, now - 3 * minute);
  say(login, "agent", "Changed it. Running the related tests now.", now - 2 * minute);
  status(login, "running", now - 2 * minute);
  tool(login, "Bash", "pnpm test login", now - 2 * minute);

  const sidebar = addTask("shop", "Rework the sidebar", "feat/sidebar", 40 * minute);
  sidebar.repo = "web";
  say(sidebar, "agent", "Drag to reorder and collapse both work now.", now - 2 * minute);
  status(sidebar, "idle", now - 2 * minute);
  sidebar.reviewingSince = now - minute;
  record(sidebar, "review_started", { reviewer: "codex" }, now - minute);

  const pay = addTask("shop", "Refactor payment callbacks", "refactor/payment", 180 * minute);
  say(pay, "agent", "Repeated notifications no longer post twice.", now - 130 * minute);
  status(pay, "idle", now - 130 * minute);
  finishReview(pay, "pass", "No issues found", "[PASS] No issues found", now - 120 * minute);

  const images = addTask("shop", "Move image storage", "feat/images", 200 * minute);
  say(images, "agent", "Copying the second batch of images.", now - 190 * minute);
  status(images, "failed", now - 180 * minute);

  const search = addTask("shop", "Highlight search results", "feat/highlight", 30 * minute);
  say(search, "agent", "Matching words are highlighted.", now - 20 * minute);
  status(search, "idle", now - 20 * minute);

  const audit = addTask("shop", "Dependency audit · 12-03 09:00", "duolo/audit", 60 * minute);
  audit.automation = "Dependency audit";
  say(audit, "agent", "No known vulnerabilities. 3 packages have minor updates.", now - 50 * minute);
  status(audit, "idle", now - 50 * minute);

  const day = 24 * 60 * minute;
  automations.push(
    {
      id: 1, name: "Dependency audit", cron: "0 9 * * 1-5", enabled: true, autoPaused: false, nextRunAt: nextNine(1)[0],
      project: "shop", task: null, prompt: "Check dependencies for known vulnerabilities.",
      runs: [
        { at: now - 60 * minute, task: audit.id, status: "ok", reason: null, summary: "No known vulnerabilities. 3 packages have minor updates." },
        { at: now - day, task: null, status: "attention", reason: null, summary: "lodash 4.17.20 has a prototype pollution advisory; upgrade to 4.17.21." },
        { at: now - 2 * day, task: null, status: "skipped", reason: "missed", summary: "" },
      ],
    },
    {
      id: 2, name: "Staging smoke test", cron: "0 * * * *", enabled: false, autoPaused: true, nextRunAt: null,
      project: null, task: null, prompt: "Open staging and check the login page loads.",
      runs: [
        { at: now - 2 * 60 * minute, task: null, status: "failed", reason: null, summary: "staging.example.com timed out after 30 s." },
        { at: now - 3 * 60 * minute, task: null, status: "failed", reason: null, summary: "staging.example.com timed out after 30 s." },
        { at: now - 4 * 60 * minute, task: null, status: "error", reason: null, summary: "" },
      ],
    },
  );

  // 第二轮审阅：一条改了、一条它说不改等你决定、一条你已经同意不改。
  deps.review = {
    ...deps.review!,
    round: 2,
    reviewer: "claude",
    reason: "touches the build",
    findings: [
      { id: 1, severity: "critical", location: ".github/workflows/ci.yml:12", text: "CI still uses Node 18; the new Vite needs 20.19 or later.", fixed: true, note: "Bumped to Node 22", decision: null, open: false },
      { id: 2, severity: "suggestion", location: "pnpm-lock.yaml", text: "Two copies of esbuild get installed.", fixed: false, note: "Comes from storybook; goes away when it upgrades next month", decision: null, open: true },
      { id: 3, severity: "style", location: null, text: "Sort the dependencies alphabetically.", fixed: false, note: "", decision: "accepted", open: false },
    ],
    earlier: [1],
  };
  // The first round, which the phone asks for when it is opened.
  deps.rounds = {
    1: {
      review: {
        finishedAt: now - 90 * minute, ok: true, verdict: "issues", issues: 1, summary: "CI needs a newer Node", round: 1, reviewer: "codex",
        findings: [
          { id: 1, severity: "critical", location: ".github/workflows/ci.yml:12", text: "CI still uses Node 18; the new Vite needs 20.19 or later.", fixed: null, note: "", decision: null, open: true },
        ],
      },
      output: "[ISSUES] CI needs a newer Node",
    },
  };

  // Duolo Bot 一开始还没打开过：手机上点它时建好，先看到引导。

  const tracking = addTask("shop", "Remove old tracking events", "chore/tracking", 30 * 60 * minute);
  say(tracking, "agent", "Removed the events nobody reports any more.", now - 29 * 60 * minute);
  status(tracking, "exited", now - 29 * 60 * minute);
}

function finishReview(task: Task, verdict: string, summary: string, output: string, at = Date.now(), focus?: string) {
  const reviewer = task.reviewer;
  if (!task.events.some((e) => e.type === "review_started")) record(task, "review_started", { reviewer }, at - minute);
  const issues = verdict === "issues" ? 2 : 0;
  task.reviewingSince = undefined;
  task.reviewRun = undefined;
  // Like the computer: the round before is kept, and the phone asks for it by number.
  const before = task.review;
  let round = 1;
  if (before) {
    const { output: previous, earlier, ...kept } = before;
    const number = before.round ?? 1;
    task.rounds = { ...task.rounds, [number]: { review: { ...kept, round: number }, output: previous } };
    round = number + 1;
  }
  const earlier = Object.keys(task.rounds ?? {}).map(Number).sort((a, b) => a - b);
  task.review = { finishedAt: at, ok: true, verdict, issues, summary, output, round, reviewer, ...(focus ? { focus } : {}), ...(earlier.length ? { earlier } : {}) };
  record(task, "review_finished", { ok: true, verdict, issues, summary }, at);
}

/** Starts a review (with `reviewer` and `focus` when given); it passes after a while unless it was stopped or restarted. */
function startReview(task: Task, reviewer?: string, focus?: string) {
  if (reviewer) task.reviewer = reviewer;
  update(task, () => {
    task.reviewingSince = Date.now();
    task.reviewRun = record(task, "review_started", { reviewer: task.reviewer }).seq;
  });
  const run = task.reviewRun;
  later(5000, () => task.reviewRun === run && update(task, () => finishReview(task, "pass", "No issues found", "[PASS] No issues found", Date.now(), focus)));
}

function openBot(): Task {
  if (!bot) {
    bot = addTask("dispatch", "Dispatch", "", 0);
    status(bot, "idle");
  }
  return bot;
}

/** bot 回一份方案（替换掉还没批准的那份）。 */
function propose(bot: Task) {
  for (const old of plans) if (old.status === "proposed") old.status = "discarded";
  update(bot, () => {
    say(bot, "agent", "Split into 2 tasks. The interface is agreed up front, so both can run at the same time.");
    status(bot, "idle");
  });
  plans.push({
    id: plans.length + 1,
    title: "Order export",
    createdAt: Date.now(),
    items: [
      {
        title: "Export API", project: "shop", task: null, writer: "claude", reviewer: "codex", review: true, files: ["src/orders/export.ts", "src/api.ts"], created: null,
        prompt: "Add GET /orders/export that streams all orders as CSV (id,total,createdAt). Page through the database 500 rows at a time. Add a test.",
        reviewNote: "Touches the public API",
      },
      {
        title: "Front end exportOrders()", project: "docs", task: null, writer: "codex", reviewer: "claude", review: false, files: ["src/client.ts"], created: null,
        prompt: "Add exportOrders() to the client that calls GET /orders/export and saves the file.", reviewNote: "Small wrapper, no review needed",
      },
    ],
    automations: [
      {
        remove: false, name: "Export smoke test", cron: "0 9 * * 1-5", project: "shop", task: null, created: null,
        nextRuns: nextNine(3),
        prompt: "Call GET /orders/export on staging and check the CSV has a header and at least one row. Report attention if not.",
      },
    ],
    agreement: "GET /orders/export → text/csv; header id,total,createdAt",
    conflicts: ["Both change src/api.ts with #3; the one merged later resolves it"],
    status: "proposed",
  });
  broadcast(overview());
}

/** 接下来 `n` 个工作日早上 9 点（Unix 毫秒），给方案里的定时任务用。 */
function nextNine(n: number): number[] {
  const runs: number[] = [];
  const at = new Date();
  at.setHours(9, 0, 0, 0);
  while (runs.length < n) {
    if (at.getTime() > Date.now() && at.getDay() !== 0 && at.getDay() !== 6) runs.push(at.getTime());
    at.setDate(at.getDate() + 1);
  }
  return runs;
}

/** 批准：第一项（要审）停下来问你要不要跑测试，第二项（不审）直接做完。 */
function approvePlan(plan: Plan) {
  plan.status = "approved";
  plan.items.forEach((item, i) => {
    const task = addTask(item.project ?? "shop", item.title, `duolo/${nextId}`, 0, item.writer, item.reviewer);
    item.created = task.id;
    update(task, () => (record(task, "task_created", { title: task.title, branch: task.branch }), status(task, "running"), tool(task, "Read", "README.md")));
    if (i === 0) later(4000, () => update(task, () => ask(task, "Do you want to proceed?", "npm test", ["Yes", "No"])));
    else later(6000, () => update(task, () => (say(task, "agent", "Added exportOrders() and its tests."), status(task, "idle"))));
  });
  if (bot) {
    const b = bot;
    update(b, () => say(b, "user", `Plan ${plan.id} is approved and dispatched.`));
    later(1500, () => update(b, () => (say(b, "agent", "Both tasks have started. I'll follow up when they stop."), status(b, "idle"))));
  }
}

const agent = (kind: string) => ({ kind, name: NAMES[kind] ?? kind, ...(colorOf(kind) ? { color: colorOf(kind) } : {}) });
function overview() {
  return {
    v: 1,
    type: "overview",
    noticeAt: Date.now(),
    rev: ++rev,
    projects,
    ...(adding.length ? { adding } : {}),
    tasks: tasks.map((t) => {
      const { review, events, writer, reviewer, rounds: _rounds, ...rest } = t;
      // Like the computer: a new conversation of the bot has nothing said in it yet.
      const start = events.findLastIndex((e) => e.type === "conversation_started");
      const last = events.slice(start + 1).findLast((e) => e.type === "message")?.text ?? "";
      const { output: _, ...brief } = review ?? ({} as Partial<NonNullable<Task["review"]>>);
      const state = stateOf(t);
      return { ...rest, state, untitled: false, writer: agent(writer), reviewer: agent(reviewer), last, seq: events.length, ...(review ? { review: brief } : {}) };
    }),
    agents: Object.keys(NAMES).map(agent),
    // What this simulated computer can do beyond the first version (wire.rs `feature`).
    features: [
      "review_with", "cancel_review", "send_findings", "review_rounds", "handoff", "accounts", "decide_seen", "changes", "images", "token_usage",
      "multi_repo", "task_model", "create_project", "repo_bases", "project_sources", "terminal", "set_surface",
      "deliver",
    ],
    writer: "claude",
    reviewer: "codex",
    ...(bot ? { bot: bot.id } : {}),
    // Duolo Bot's home as the computer sends it (already translated; English here): capabilities, shortcuts, follow-ups.
    botHome: {
      groups: [
        {
          id: "work",
          title: "Dispatch and follow up",
          entries: [
            { id: "progress", icon: "activity", title: "How is it going?", body: "What's done, what's running, what waits for you", say: "How is everything going?", send: true },
            { id: "split", icon: "git-branch", title: "Split a request", body: "Into tasks that can run at the same time", say: "Split this request into tasks: ", send: false },
          ],
        },
        {
          id: "tidy",
          title: "Tidy up",
          entries: [{ id: "clean", icon: "folder", title: "Free disk space", body: "Clean build output of idle tasks", say: "Which tasks' build output can be cleaned?", send: true }],
        },
      ],
      quick: ["progress", "split", "clean"],
      wakes: [],
    },
    plans: plans.map((p) => ({
      ...p,
      items: p.items.map(({ prompt, reviewNote, ...i }) => ({
        ...i,
        writer: agent(i.writer),
        reviewer: agent(i.reviewer),
        // 和电脑一样：需求只在等批准时带上。
        prompt: p.status === "proposed" ? prompt : null,
        reviewNote: p.status === "proposed" ? reviewNote : null,
      })),
      automations: p.automations.map((a) => ({ ...a, prompt: p.status === "proposed" ? a.prompt : null })),
    })),
    automations,
  };
}

// ---- 模拟电脑：收发 ----

let socket: WebSocket | null = null;
let wanted = true;
/** token_usage goes unanswered, as when the computer's token usage plugin was just turned off (`/tokens/silent`). */
let tokensSilent = false;
const received: unknown[] = [];
const done = new Map<string, unknown>();
/** Commands still running (receiving their images), by id: one sent again meanwhile gets the same result. */
const runningCommands = new Map<string, Promise<unknown>>();
/** The last command of each task: the next waits for it. */
const taskLanes = new Map<number, Promise<void>>();

function sendTo(phone: Phone, message: object) {
  if (socket?.readyState !== WebSocket.OPEN) return;
  const id = randomUUID();
  const nonce = randomBytes(12);
  const plaintext = Buffer.from(JSON.stringify(message));
  const cipher = createCipheriv("chacha20-poly1305", phone.toPhone, nonce, { authTagLength: 16 });
  cipher.setAAD(header(id, me.id, phone.id), { plaintextLength: plaintext.length });
  const body = Buffer.concat([Buffer.from([1]), nonce, cipher.update(plaintext), cipher.final(), cipher.getAuthTag()]);
  socket.send(JSON.stringify({ type: "send", to: phone.id, id, body: body.toString("base64") }));
}

const online = new Set<string>();
/** 只推给在线的手机：离线的上线后自己会要。 */
function broadcast(message: object) {
  for (const phone of phones.values()) if (online.has(phone.id)) sendTo(phone, message);
}
function changed(task: Task, from: number) {
  broadcast({ v: 1, type: "events", task: task.id, events: task.events.slice(from), latest: task.events.length });
  broadcast(overview());
}
/** 改任务，并把新的事件推出去。 */
function update(task: Task, body: () => void) {
  const from = task.events.length;
  body();
  changed(task, from);
}
const later = (ms: number, body: () => void) => setTimeout(body, ms);

function execute(command: Record<string, unknown>): { ok: boolean; task?: number; error?: string } {
  if (command.type === "create_task") {
    const prompt = String(command.prompt);
    const task = addTask(String(command.project), prompt.split("\n")[0].slice(0, 60), `duolo/${nextId}`, 0, String(command.writer ?? "claude"), String(command.reviewer ?? "codex"));
    update(task, () => {
      record(task, "task_created", { title: task.title, branch: task.branch });
      say(task, "user", prompt, undefined, (command.images as unknown[]) ?? []);
      status(task, "running");
      tool(task, "Read", "README.md");
    });
    later(6000, () => update(task, () => (say(task, "agent", "Done. Have a look."), status(task, "idle"))));
    return { ok: true, task: task.id };
  }
  if (command.type === "create_project") {
    const urls = ((command.urls as string[] | undefined) ?? []).filter((u) => u.trim());
    const url = command.url as string | undefined;
    const path = command.path as string | undefined;
    const given = (command.name as string | undefined)?.trim() || undefined;
    if (path) {
      if (!FOLDERS[path] && !Object.values(FOLDERS).some((kids) => kids.includes(`${folderName(path)}*`))) return { ok: false, error: "notAFolder" };
      if (projects.some((p) => p.name === folderName(path))) return { ok: false, error: "pathExists" };
      addProject(folderName(path));
      return { ok: true };
    }
    if (urls.length > 0) {
      const name = given ?? `${repoOf(urls[0])}-workspace`;
      cloneInto(name, urls.join(" "), urls.map(repoOf));
      return { ok: true };
    }
    if (url) {
      cloneInto(given ?? repoOf(url), url, []);
      return { ok: true };
    }
    if (!given) return { ok: false, error: "notAFolder" };
    addProject(given);
    return { ok: true };
  }
  // The made-up terminal is always there: switching to it has nothing to do.
  if (command.type === "set_surface") return { ok: true, task: Number(command.task) };
  // Delivering: a made-up pull request; a merge first finds the base moved on, so the merge-commit question shows.
  if (command.type === "create_pr") return { ok: true, url: `https://github.com/acme/shop/pull/${Number(command.task)}` };
  if (command.type === "merge_task") {
    return command.merge_commit ? { ok: true } : { ok: false, error: "mergeNotFastForward", params: { base: "main" } };
  }
  if (command.type === "open_bot") {
    const had = bot != null;
    const task = openBot();
    if (!had) broadcast(overview());
    return { ok: true, task: task.id };
  }
  if (command.type === "new_bot_conversation") {
    if (!bot) return { ok: false, error: "taskNotFound" };
    const b = bot;
    update(b, () => record(b, "conversation_started"));
    return { ok: true };
  }
  if (command.type === "approve_plan" || command.type === "discard_plan") {
    const plan = plans.find((p) => p.id === command.plan);
    if (!plan || plan.status !== "proposed") return { ok: false, error: "internal" };
    if (command.type === "approve_plan") approvePlan(plan);
    else plan.status = "discarded";
    broadcast(overview());
    return { ok: true };
  }
  if (command.type === "set_automation_enabled" || command.type === "run_automation") {
    const a = automations.find((x) => x.id === command.automation);
    if (!a) return { ok: false, error: "automationNotFound" };
    if (command.type === "set_automation_enabled") {
      a.enabled = Boolean(command.enabled);
      a.autoPaused = false;
      a.nextRunAt = a.enabled ? nextNine(1)[0] : null;
    } else {
      a.runs.unshift({ at: Date.now(), task: null, status: "running", reason: null, summary: "" });
    }
    broadcast(overview());
    return { ok: true };
  }
  if (command.type === "choose_account" || command.type === "change_account") {
    const list = accounts[String(command.agent)];
    if (!list?.some((a) => a.id === command.account)) return { ok: false, error: "internal" };
    if (command.type === "change_account" && (list.find(a => a.chosen)?.id !== command.previous || (command.expected != null && accountVersion !== command.expected))) return { ok: false, error: "taskChanged" };
    accountVersion = String(command.version ?? "");
    for (const a of list) a.chosen = a.id === command.account;
    return { ok: true };
  }
  if (command.type === "set_auto_switch_account") {
    accountVersion = "";
    autoSwitch = Boolean(command.on);
    return { ok: true };
  }
  const task = tasks.find((t) => t.id === command.task);
  if (!task) return { ok: false, error: "taskNotFound" };
  switch (command.type) {
    case "handoff": {
      const to = String(command.to);
      const request = command.request ? String(command.request) : "";
      if (command.mode === "review") {
        if (task.reviewRun !== undefined) return { ok: false, error: "reviewChanged" };
        startReview(task, to, request || undefined);
        return { ok: true };
      }
      if (command.mode === "fork") {
        if (task.inPlace) return { ok: false, error: "needsGit" };
        const fork = addTask(task.project, `${task.title} (${NAMES[to] ?? to})`, `duolo/${nextId}`, 0, to, task.writer);
        update(fork, () => {
          record(fork, "task_created", { title: fork.title, branch: fork.branch });
          if (request) say(fork, "user", request);
          status(fork, "running");
        });
        later(5000, () => update(fork, () => (say(fork, "agent", "Picked it up from where it was."), status(fork, "idle"))));
        return { ok: true, task: fork.id };
      }
      // A relay stops a writer the user saw: one that moved on since isn't stopped.
      const seen = command.seen as { writer?: string; since?: number; turn?: number } | undefined;
      if (!seen || seen.writer !== task.writer || seen.since !== task.since || seen.turn !== (task.turn ?? 0)) return { ok: false, error: "taskChanged" };
      const from = task.writer;
      task.writer = to;
      task.resumable = [...new Set([...(task.resumable ?? []), from])];
      update(task, () => {
        record(task, "writer_changed", { from: 0, to: 1, kind: to });
        if (request) say(task, "user", request);
        status(task, "running");
      });
      later(5000, () => update(task, () => (say(task, "agent", "I read through the work so far and carried on."), status(task, "idle"))));
      return { ok: true };
    }
    case "send_message":
      if (task === bot) {
        update(task, () => (say(task, "user", String(command.text)), status(task, "running"), tool(task, "Bash", "duolo status --json")));
        later(2500, () => propose(task));
        return { ok: true };
      }
      update(task, () => (say(task, "user", String(command.text), undefined, (command.images as unknown[]) ?? []), status(task, "running"), tool(task, "Grep", "TODO")));
      later(5000, () => {
        const seen = ((command.images as unknown[]) ?? []).length;
        update(task, () => (say(task, "agent", seen ? `Got ${seen} image(s): ${command.text}` : `Got it: ${command.text}`), status(task, "idle")));
      });
      return { ok: true };
    case "answer": {
      const prompt = task.prompt;
      const option = Number(command.option);
      if (!prompt || prompt.seq !== command.prompt || option >= prompt.options.length) return { ok: false, error: "promptChanged" };
      update(task, () => {
        status(task, "running");
        if (option < 2) tool(task, "Bash", prompt.detail);
      });
      later(6000, () => update(task, () => (say(task, "agent", option < 2 ? "All tests pass." : "OK, I won't run it."), status(task, "idle"))));
      // 方案里要审的：做完由 bot 叫审阅，这里直接审过。
      if (plans.some((p) => p.items.some((i) => i.created === task.id && i.review))) {
        later(7000, () => startReview(task));
      }
      return { ok: true };
    }
    case "interrupt":
      update(task, () => status(task, "idle"));
      return { ok: true };
    case "resume_session": {
      // 和电脑一样：最近一次开的新会话之后又换过写代码的 Agent 就接不回了。
      const last = task.events.findLast((e) => e.type === "fresh_session" || e.type === "writer_changed");
      if (last?.type !== "fresh_session") return { ok: false, error: "earlierSessionGone" };
      update(task, () => record(task, "writer_changed", { from: last.to, to: last.from, kind: task.writer }));
      return { ok: true };
    }
    case "start_review":
      startReview(task);
      return { ok: true };
    case "review_with":
      if (task.reviewRun !== undefined) return { ok: false, error: "reviewChanged" };
      startReview(task, command.reviewer ? String(command.reviewer) : undefined, command.focus ? String(command.focus) : undefined);
      return { ok: true };
    case "cancel_review":
      // A stop that arrives late doesn't stop the next review.
      if (task.reviewRun === undefined) return { ok: true };
      if (task.reviewRun !== command.run) return { ok: false, error: "reviewChanged" };
      task.reviewingSince = undefined;
      task.reviewRun = undefined;
      broadcast(overview());
      return { ok: true };
    case "send_findings": {
      // The same answers as the engine's `findings_message`.
      const review = task.review;
      if (!review) return { ok: false, error: "noReview" };
      if ((review.round ?? 1) !== command.round || task.reviewRun !== undefined) return { ok: false, error: "reviewChanged" };
      const items = Array.isArray(command.items) ? (command.items as number[]) : null;
      const findings = review.findings ?? [];
      if (findings.length && items?.some((id) => !findings.some((f) => f.id === id))) return { ok: false, error: "findingNotFound" };
      const todo = findings.filter((f) => f.open && f.fixed === null && f.decision !== "must_fix" && (!items || items.includes(f.id)));
      if (findings.length && !todo.length) return { ok: false, error: "noReview" };
      const name = NAMES[review.reviewer ?? task.reviewer] ?? task.reviewer;
      const text = findings.length
        ? `${name} reviewed the changes and asks you to fix these:\n\n${todo.map((f) => `${f.id}. [${f.severity}] ${f.location ? `${f.location} — ` : ""}${f.text}`).join("\n")}`
        : `${name} reviewed the changes:\n\n${review.output}`;
      update(task, () => (say(task, "user", text), status(task, "running")));
      later(5000, () => update(task, () => (say(task, "agent", "Fixed them."), status(task, "idle"))));
      return { ok: true };
    }
    // An older phone's decision counts unchecked, as on the computer; the newer one names what it decided on.
    case "decide_finding":
    case "decide_finding_seen": {
      const finding = task.review?.findings?.find((f) => f.id === command.item);
      if (!finding) return { ok: false, error: "internal" };
      if (command.type === "decide_finding_seen" && (command.round !== (task.review?.round ?? 1) || command.revision !== (finding.revision ?? 0) || finding.fixed !== false || finding.decision)) return { ok: false, error: "reviewChanged" };
      finding.revision = (finding.revision ?? 0) + 1;
      finding.decision = String(command.decision);
      finding.open = finding.decision === "must_fix";
      if (finding.decision === "must_fix") {
        // 交回给写代码的 Agent，它改完再回应。
        finding.fixed = null;
        update(task, () => (say(task, "user", `Please fix item ${finding.id} after all: ${finding.text}`), status(task, "running")));
        later(5000, () => {
          finding.fixed = true;
          finding.open = false;
          finding.note = "Fixed";
          update(task, () => (say(task, "agent", `Fixed item ${finding.id}.`), status(task, "idle")));
        });
      } else broadcast(overview());
      return { ok: true };
    }
    case "close_task":
      update(task, () => record(task, "task_closed"));
      tasks.splice(tasks.indexOf(task), 1);
      broadcast(overview());
      return { ok: true };
    default:
      return { ok: false, error: "internal" };
  }
}

/** What a task changed, made up from its branch: a few files of each kind, so the phone has something to show. */
function sampleChanges(task: Task) {
  const files = [
    { path: "src/orders/export.ts", kind: "added", insertions: 64, deletions: 0 },
    { path: "src/api.ts", kind: "modified", insertions: 18, deletions: 4 },
    { path: "src/orders/csv.ts", oldPath: "src/orders/format.ts", kind: "renamed", insertions: 3, deletions: 2 },
    { path: "src/legacy/report.ts", kind: "deleted", insertions: 0, deletions: 41 },
    { path: "docs/export.png", kind: "added", insertions: 0, deletions: 0, binary: true },
    { path: "README.md", kind: "modified", insertions: 6, deletions: 1 },
  ];
  return { from: "a1b2c3d", to: `t${task.id}-${task.events.length}`, files, more: 0, uncommitted: true, commits: 2 };
}

/** A file's diff, made up: one hunk of an edit, or the whole file when it's new or gone. */
function sampleDiff(path: string) {
  if (path.endsWith(".png")) return { hunks: [], binary: true };
  if (path === "src/legacy/report.ts") {
    const lines = Array.from({ length: 41 }, (_, i) => ({ kind: "deleted", old: i + 1, text: `  // old report line ${i + 1}` }));
    return { hunks: [{ section: "", oldStart: 1, newStart: 0, lines }] };
  }
  if (path === "src/orders/export.ts") {
    const body = [
      'import { listOrders } from "./store";',
      'import { toCsv } from "./csv";',
      "",
      "/** Streams every order as CSV, newest first. */",
      "export async function* exportOrders(since?: Date): AsyncGenerator<string> {",
      "	yield toCsv.header();",
      "	for await (const order of listOrders({ since, order: \"desc\" })) {",
      "		yield toCsv.row(order);",
      "	}",
      "}",
    ];
    return { hunks: [{ section: "", oldStart: 0, newStart: 1, lines: body.map((text, i) => ({ kind: "added", new: i + 1, text })) }] };
  }
  return {
    hunks: [
      {
        section: "export function routes(app: App)",
        oldStart: 40,
        newStart: 40,
        lines: [
          { kind: "context", old: 40, new: 40, text: '  app.get("/orders", listOrders);' },
          { kind: "context", old: 41, new: 41, text: '  app.get("/orders/:id", getOrder);' },
          { kind: "deleted", old: 42, text: '  app.get("/orders/report", legacyReport);' },
          { kind: "added", new: 42, text: '  app.get("/orders/export", async (req, res) => {' },
          { kind: "added", new: 43, text: '    res.type("text/csv");' },
          { kind: "added", new: 44, text: "    for await (const chunk of exportOrders(req.query.since)) res.write(chunk);" },
          { kind: "added", new: 45, text: "    res.end();" },
          { kind: "added", new: 46, text: "  });" },
          { kind: "context", old: 43, new: 47, text: "}" },
        ],
      },
    ],
  };
}

/** The terminals phones mirror (docs/mobile.md, "Terminal on the phone"): a made-up shell that echoes what's typed. */
const terminals = new Map<string, { seq: number; input: number; line: string }>();
const ESC = "\x1b";
const PROMPT = `${ESC}[32mshop${ESC}[0m ${ESC}[34m~/shop${ESC}[0m $ `;

function terminalFrame(phone: Phone, id: string, data: string, extra: Record<string, unknown> = {}) {
  const stream = terminals.get(id);
  if (!stream) return;
  stream.seq += 1;
  sendTo(phone, { v: 1, type: "terminal_output", id, seq: stream.seq, data: Buffer.from(data).toString("base64"), input: stream.input, ...extra });
}

function onTerminal(phone: Phone, message: Record<string, any>) {
  const id = String(message.id);
  switch (message.type) {
    case "terminal_open": {
      const task = tasks.find((t) => t.id === message.task);
      if (!task) return sendTo(phone, { v: 1, type: "terminal_end", id, error: "taskNotFound" });
      terminals.set(id, { seq: 0, input: 0, line: "" });
      const lines = [
        `${ESC}[1mClaude Code${ESC}[0m — ${task.title}`,
        "",
        `${ESC}[2m> Reading src/orders/export.ts${ESC}[0m`,
        `${ESC}[33m●${ESC}[0m Streaming the CSV export instead of building it in memory.`,
        `  ${ESC}[32m+ export async function* exportOrders(since?: Date)${ESC}[0m`,
        `  ${ESC}[31m- export async function exportOrders(since?: Date): Promise<string>${ESC}[0m`,
        "",
        "中文和 emoji 🙂 占两格，对齐要和电脑上一样。",
        "",
        PROMPT,
      ];
      return terminalFrame(phone, id, lines.join("\r\n"), { reset: true, cols: 80, rows: 24 });
    }
    case "terminal_input": {
      const stream = terminals.get(id);
      if (!stream || message.seq <= stream.input) return;
      stream.input = message.seq;
      let echo = "";
      for (const ch of String(message.data)) {
        if (ch === "\r") {
          const line = stream.line.trim();
          stream.line = "";
          echo += "\r\n" + (line ? `${ESC}[2mran: ${line}${ESC}[0m\r\n` : "") + PROMPT;
        } else if (ch === "\x7f") {
          if (stream.line) {
            stream.line = stream.line.slice(0, -1);
            echo += "\b \b";
          }
        } else if (ch === "\x03") {
          stream.line = "";
          echo += "^C\r\n" + PROMPT;
        } else if (ch >= " ") {
          stream.line += ch;
          echo += ch;
        }
      }
      return terminalFrame(phone, id, echo);
    }
    case "terminal_close":
      terminals.delete(id);
      return;
  }
}

function onPhoneMessage(phone: Phone, text: string) {
  const message = JSON.parse(text);
  received.push(message);
  if (String(message.type).startsWith("terminal_")) return onTerminal(phone, message);
  // Like the computer: an answer gives back the name of the request it answers.
  const named = typeof message.request === "string" ? { request: message.request } : {};
  switch (message.type) {
    case "sync":
      return sendTo(phone, overview());
    case "review_round": {
      const task = tasks.find((t) => t.id === message.task);
      const kept = task?.rounds?.[message.round];
      return sendTo(phone, { v: 1, type: "review_round", task: message.task, round: message.round, review: kept?.review ?? null, output: kept?.output ?? "", ...named });
    }
    case "accounts":
      // Like the computer: what's known at once, then again once usage is read.
      sendTo(phone, { ...accountsOverview(false), ...named });
      later(message.force ? 2500 : 1200, () => sendTo(phone, { ...accountsOverview(true), ...named }));
      return;
    case "token_usage":
      if (tokensSilent) return;
      // The first read of the records takes a moment on the computer.
      later(600, () => sendTo(phone, tokenReport(Number(message.days), Number(message.offset ?? 0), message.request as string | undefined)));
      return;
    case "changes": {
      // Like the computer: a task run right in the project folder has no branch to compare.
      const task = tasks.find((t) => t.id === message.task);
      if (!task) return sendTo(phone, { v: 1, type: "changes", task: message.task, error: "taskNotFound", ...named });
      if (task.inPlace) return sendTo(phone, { v: 1, type: "changes", task: task.id, error: "needsGit", ...named });
      return later(400, () => sendTo(phone, { v: 1, type: "changes", task: task.id, changes: sampleChanges(task), ...named }));
    }
    case "file_diff":
      return later(300, () =>
        sendTo(phone, { v: 1, type: "file_diff", task: message.task, path: message.path, to: message.to, diff: sampleDiff(message.path), ...named }),
      );
    case "branches": {
      const project = projects.find((p) => p.id === message.project);
      if (!project) return;
      const list = message.repo ? (REPO_BRANCHES[message.repo] ?? ["main"]) : project.branches;
      return later(200, () => sendTo(phone, { v: 1, type: "branches", project: project.id, ...(message.repo ? { repo: message.repo } : {}), branch: "main", branches: list, ...named }));
    }
    case "models":
      return later(200, () =>
        sendTo(phone, {
          v: 1, type: "models", agent: message.agent,
          models: message.agent === "claude" ? [{ id: "opus", name: "Opus", description: "Most capable", default: true }, { id: "sonnet", name: "Sonnet" }] : [],
          ...named,
        }),
      );
    case "folders":
      return later(200, () => sendTo(phone, listFolders(message.path, message.request)));
    case "fetch": {
      const task = tasks.find((t) => t.id === message.task);
      if (!task) return;
      // 分页：一次最多 200 条。
      const events = task.events.filter((e) => e.seq > message.after).slice(0, 200);
      sendTo(phone, { v: 1, type: "events", task: task.id, events, latest: task.events.length, request: message.request });
      if (task.review) sendTo(phone, { v: 1, type: "review", task: task.id, finishedAt: task.review.finishedAt, output: task.review.output });
      return;
    }
    case "command": {
      // Decisions are run only while fresh; intents keep a week (mobile/contract/wire.json `commands`).
      const live = !["create_task", "send_message", "close_task", "open_bot", "new_bot_conversation"].includes(message.command.type);
      const late = Date.now() - message.at > (live ? 5 * minute : 7 * 24 * 60 * minute);
      // 同一个编号只执行一次，再来就回同样的结果。
      const kept = done.get(message.id);
      if (kept || late) {
        const result = kept ?? { ok: false, error: "commandExpired" };
        done.set(message.id, result);
        return sendTo(phone, { v: 1, type: "result", id: message.id, result });
      }
      // Sent again while still running (its images being received): answered once it's done, not run twice.
      const running = runningCommands.get(message.id);
      if (running) {
        void running.then((result) => sendTo(phone, { v: 1, type: "result", id: message.id, result }));
        return;
      }
      // Images come first, off the server; one that can't be had refuses the command. A task's commands run in the
      // order they came, as on the computer: one waiting for its images holds back those after it.
      const lane = typeof message.command.task === "number" && !live ? message.command.task : null;
      const before = lane === null ? Promise.resolve() : (taskLanes.get(lane) ?? Promise.resolve());
      const result = before
        .then(() => receiveImages(message.command))
        .then(execute, (err) => (console.error("[sandbox]", err), { ok: false, error: "imageUnavailable" }));
      runningCommands.set(message.id, result);
      if (lane !== null) taskLanes.set(lane, result.then(() => undefined));
      void result.then((result) => {
        done.set(message.id, result);
        runningCommands.delete(message.id);
        sendTo(phone, { v: 1, type: "result", id: message.id, result });
      });
      return;
    }
  }
}

function connect() {
  if (!wanted) return;
  const ws = new WebSocket(`${base.replace("http", "ws")}/v1/connect`, { headers: { authorization: `Bearer ${token}` } });
  socket = ws;
  let queue = Promise.resolve();
  ws.on("message", (data) => {
    queue = queue.then(() => onRelay(ws, JSON.parse(data.toString()))).catch((err) => console.error("[sandbox]", err));
  });
  ws.on("close", () => wanted && setTimeout(connect, 500));
}

async function onRelay(ws: WebSocket, m: Record<string, any>) {
  if (m.type === "hello") for (const p of m.peers) p.online ? online.add(p.id) : online.delete(p.id);
  if (m.type === "presence") m.online ? online.add(m.device) : online.delete(m.device);
  if (m.type !== "message") return;
  try {
    const hit = await identify(m.from, m.body, header(m.id, m.from, me.id));
    if (hit) onPhoneMessage(hit.phone, hit.text);
    else console.log("[sandbox] message from an unpaired phone ignored");
  } catch (err) {
    console.error("[sandbox] bad message", err);
  }
  ws.send(JSON.stringify({ type: "ack", ids: [m.id] }));
}

seed();
connect();

// ---- 控制口 ----

createServer(async (req, res) => {
  const reply = (body: string) => res.writeHead(200, { "content-type": "text/plain" }).end(body);
  switch (req.url) {
    case "/link":
      return reply(await pairingLink());
    case "/state":
      return reply(JSON.stringify({ received, tasks: tasks.map(({ events, ...t }) => ({ ...t, seq: events.length })), phones: [...phones.keys()] }));
    case "/images":
      return reply(JSON.stringify([...receivedImages].map(([id, data]) => ({ id, bytes: data.length, sha256: createHash("sha256").update(data).digest("hex") }))));
    case "/offline":
      wanted = false;
      socket?.close();
      return reply("offline");
    case "/online":
      wanted = true;
      connect();
      return reply("online");
    case "/tokens/silent":
    case "/tokens/answer":
      tokensSilent = req.url === "/tokens/silent";
      return reply(req.url);
    case "/fresh": {
      const t = tasks.find((x) => x !== bot);
      if (t) update(t, () => record(t, "fresh_session", { from: 0, to: 1, tokens: 107_601, window: 200_000 }));
      return reply(t ? "fresh session" : "no task");
    }
    case "/bot/new": {
      const b = bot;
      if (b) update(b, () => record(b, "conversation_started"));
      return reply(b ? "new conversation" : "no bot");
    }
    case "/bot": {
      const had = bot != null;
      const b = openBot();
      update(b, () => (say(b, "user", "What's going on?"), say(b, "agent", "Two tasks are at work and one waits for your choice.")));
      if (!had) broadcast(overview());
      return reply(String(b.id));
    }
    default:
      return res.writeHead(404).end();
  }
}).listen(controlPort, "127.0.0.1");

console.log(`[sandbox] relay ${config.publicUrl}\n[sandbox] sign in with sandbox@example.com, code 123456`);
console.log(`[sandbox] pair with:\n${await pairingLink()}`);

let closing = false;
async function shutdown() {
  if (closing) return;
  closing = true;
  wanted = false;
  socket?.close();
  await app.close();
  await pool.end();
  await dropDatabase();
  process.exit(0);
}
process.on("SIGINT", () => void shutdown());
process.on("SIGTERM", () => void shutdown());
