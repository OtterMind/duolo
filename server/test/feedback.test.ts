// The feedback service (feedback.ts) against a fake GitHub: filing issues, "me too" counted in one comment,
// similar issues and issue states, and its limits. A real PostgreSQL (docker compose up -d), one database per run.

import { randomUUID } from "node:crypto";
import type { AddressInfo } from "node:net";

import pg from "pg";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { authOptions, createAuth } from "../src/auth.js";
import { buildApp } from "../src/app.js";
import { loadConfig, type Config } from "../src/config.js";
import { migrate } from "../src/db.js";
import { countComment, feedbackConfigFromEnv } from "../src/feedback.js";
import { MemoryMailer } from "../src/mailer.js";

process.env.NODE_ENV = "test";
const ADMIN_URL = process.env.TEST_DATABASE_URL ?? "postgres://duolo:duolo@localhost:54329/duolo";
const dbName = `duolo_test_${randomUUID().replace(/-/g, "").slice(0, 12)}`;

type Call = { method: string; path: string; body: any };

/** GitHub as the service sees it: issues 7, 11 and 12 exist, 8 is a pull request, the rest don't. */
class FakeGitHub {
  calls: Call[] = [];
  private nextIssue = 100;
  private nextComment = 1;
  comments = new Map<number, string>();
  /** The next request of this kind fails with a 502. */
  failNext: "issue" | "comment" | null = null;
  /** How long filing an issue takes, in milliseconds. */
  fileDelay = 0;

  fetch: typeof fetch = async (input, init) => {
    const url = new URL(String(input));
    const call = { method: init?.method ?? "GET", path: url.pathname + url.search, body: init?.body ? JSON.parse(String(init.body)) : undefined };
    this.calls.push(call);
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
    const { method, body } = call;
    const path = url.pathname;
    const filing = path.match(/^\/repos\/OtterMind\/([^/]+)\/issues$/);
    if (method === "POST" && filing) {
      if (this.fileDelay) await new Promise((resolve) => setTimeout(resolve, this.fileDelay));
      if (this.failNext === "issue") {
        this.failNext = null;
        return json(502, { message: "Bad Gateway" });
      }
      const number = this.nextIssue++;
      return json(201, { number, html_url: `https://github.com/OtterMind/${filing[1]}/issues/${number}` });
    }
    const issue = path.match(/^\/repos\/OtterMind\/duolo\/issues\/(\d+)$/);
    if (method === "GET" && issue) {
      if (["7", "11", "12"].includes(issue[1])) return json(200, { number: Number(issue[1]) });
      if (issue[1] === "8") return json(200, { number: 8, pull_request: {} });
      return json(404, { message: "Not Found" });
    }
    const comment = path.match(/^\/repos\/OtterMind\/duolo\/issues\/(\d+)\/comments$/);
    if (method === "POST" && comment) {
      if (this.failNext === "comment") {
        this.failNext = null;
        return json(502, { message: "Bad Gateway" });
      }
      await new Promise((resolve) => setTimeout(resolve, 20));
      const id = this.nextComment++;
      this.comments.set(id, body.body);
      return json(201, { id });
    }
    const edit = path.match(/^\/repos\/OtterMind\/duolo\/issues\/comments\/(\d+)$/);
    if (method === "PATCH" && edit) {
      if (!this.comments.has(Number(edit[1]))) return json(404, { message: "Not Found" });
      this.comments.set(Number(edit[1]), body.body);
      return json(200, { id: Number(edit[1]) });
    }
    if (method === "GET" && path === "/search/issues") {
      return json(200, {
        items: [
          { number: 7, title: "Input method drops characters", html_url: "https://github.com/OtterMind/duolo/issues/7", state: "open" },
          { number: 3, title: "Old one", html_url: "https://github.com/OtterMind/duolo/issues/3", state: "closed" },
        ],
      });
    }
    if (method === "POST" && path === "/graphql") {
      return json(200, {
        data: {
          repository: {
            i1: { number: 1, state: "OPEN", stateReason: null },
            i2: { number: 2, state: "CLOSED", stateReason: "COMPLETED" },
            i3: { number: 3, state: "CLOSED", stateReason: "NOT_PLANNED" },
            i4: { number: 4, state: "CLOSED", stateReason: "DUPLICATE" },
            i5: null,
          },
        },
        errors: [{ type: "NOT_FOUND" }],
      });
    }
    return json(500, { message: `unexpected ${method} ${path}` });
  };
}

const github = new FakeGitHub();
let pool: pg.Pool;
let base = "";
let offBase = "";
/** Starts another instance on the same database with other settings. */
let startWith: (env: Record<string, string>) => Promise<string>;
const closers: (() => Promise<void>)[] = [];

async function start(config: Config) {
  const app = await buildApp({ config, pool, auth: createAuth(config, pool, new MemoryMailer()), githubFetch: github.fetch });
  await app.listen({ port: 0, host: "127.0.0.1" });
  closers.push(() => app.close());
  return `http://127.0.0.1:${(app.server.address() as AddressInfo).port}`;
}

beforeAll(async () => {
  const admin = new pg.Client({ connectionString: ADMIN_URL });
  await admin.connect();
  await admin.query(`create database ${dbName}`);
  await admin.end();
  const databaseUrl = ADMIN_URL.replace(/\/[^/]*$/, `/${dbName}`);
  pool = new pg.Pool({ connectionString: databaseUrl });
  const config = loadConfig({ NODE_ENV: "test", FEEDBACK_GITHUB_TOKEN: "bot-token", FEEDBACK_DAILY_PER_SENDER: "2" });
  const withDb = { ...config, databaseUrl, publicUrl: "http://localhost" };
  await migrate(pool, authOptions(withDb, pool, new MemoryMailer()));
  base = await start(withDb);
  offBase = await start({ ...withDb, feedback: { ...withDb.feedback, token: "" } });
  startWith = async (env) => {
    const feedback = loadConfig({ NODE_ENV: "test", FEEDBACK_GITHUB_TOKEN: "bot-token", ...env }).feedback;
    return start({ ...withDb, feedback });
  };
});

afterAll(async () => {
  for (const close of closers) await close();
  await pool.end();
  const admin = new pg.Client({ connectionString: ADMIN_URL });
  await admin.connect();
  await admin.query(`drop database if exists ${dbName}`);
  await admin.end();
});

const post = (url: string, body: unknown) =>
  fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });

describe("feedback", () => {
  it("is off without a token", async () => {
    const response = await post(`${offBase}/v1/feedback`, { title: "x", body: "y", install: "install-a1" });
    expect(response.status).toBe(503);
    expect(await response.json()).toEqual({ error: "feedbackUnavailable" });
  });

  it("files issues as the bot, with a label for the kind, a few a day per sender", async () => {
    const issue = { title: "Input method drops characters", body: "Typing drops characters\n\n---\nSent from Duolo", kind: "bug", install: "install-a1" };
    const first = await post(`${base}/v1/feedback`, issue);
    expect(first.status).toBe(200);
    expect(await first.json()).toEqual({ number: 100, url: "https://github.com/OtterMind/duolo/issues/100" });
    const filed = github.calls.find((c) => c.path === "/repos/OtterMind/duolo/issues")!;
    expect(filed.body).toEqual({ title: issue.title, body: issue.body, labels: ["bug"] });

    github.failNext = "issue";
    const failed = await post(`${base}/v1/feedback`, { ...issue, kind: undefined });
    expect(failed.status).toBe(502);
    expect(await failed.json()).toEqual({ error: "feedbackFailed" });
    // What GitHub didn't take doesn't count against the sender.
    expect((await post(`${base}/v1/feedback`, { ...issue, kind: undefined })).status).toBe(200);
    expect(github.calls.filter((c) => c.path === "/repos/OtterMind/duolo/issues").at(-1)!.body.labels).toEqual([]);
    const third = await post(`${base}/v1/feedback`, { ...issue, install: "install-b2" });
    expect(third.status).toBe(429);
    expect(await third.json()).toEqual({ error: "rateLimited" });

    for (const bad of [{ ...issue, title: "" }, { ...issue, install: "x" }, { ...issue, kind: "question" }]) {
      expect((await post(`${base}/v1/feedback`, bad)).status).toBe(400);
    }
  });

  it("counts each installation's me too once, in one comment", async () => {
    const plusOne = (number: number, install: string) => post(`${base}/v1/feedback/${number}/plus-one`, { install });
    expect(await (await plusOne(7, "install-a1")).json()).toEqual({ count: 1 });
    expect(await (await plusOne(7, "install-b2")).json()).toEqual({ count: 2 });
    expect(await (await plusOne(7, "install-b2")).json()).toEqual({ count: 2 });
    expect(github.calls.filter((c) => c.path.endsWith("/issues/7/comments")).length).toBe(1);
    expect(github.calls.filter((c) => c.method === "PATCH").length).toBe(1);
    expect([...github.comments.values()]).toEqual([countComment(2)]);
    expect(countComment(1)).toContain("1 more Duolo user has run into this too.");

    // Someone deletes the counting comment: the next change puts it back.
    github.comments.clear();
    expect(await (await plusOne(7, "install-c3")).json()).toEqual({ count: 3 });
    expect([...github.comments.values()]).toEqual([countComment(3)]);

    // GitHub fails while the count is being shown: the same "me too" again mends it, counted once.
    github.failNext = "comment";
    expect((await plusOne(11, "install-a1")).status).toBe(502);
    expect(await (await plusOne(11, "install-a1")).json()).toEqual({ count: 1 });
    expect(github.calls.filter((c) => c.method === "POST" && c.path.endsWith("/issues/11/comments")).length).toBe(2);

    // Two first "me too"s at once make one comment.
    const both = await Promise.all([plusOne(12, "install-a1"), plusOne(12, "install-b2")]);
    expect(both.map((r) => r.status)).toEqual([200, 200]);
    expect(github.calls.filter((c) => c.method === "POST" && c.path.endsWith("/issues/12/comments")).length).toBe(1);

    expect((await plusOne(8, "install-a1")).status).toBe(404);
    expect((await plusOne(9, "install-a1")).status).toBe(404);
    expect((await plusOne(0, "install-a1")).status).toBe(400);
  });

  it("finds similar issues, reusing a recent search", async () => {
    const search = async (q: string) => (await (await fetch(`${base}/v1/feedback/search?q=${encodeURIComponent(q)}`)).json()) as any;
    expect(await search("abc")).toEqual({ issues: [] });
    const found = await search("中文输入会丢字");
    expect(found.issues.map((i: any) => [i.number, i.state])).toEqual([[7, "open"], [3, "closed"]]);
    await search("中文输入会丢字");
    const searched = github.calls.filter((c) => c.path.startsWith("/search/issues"));
    expect(searched.length).toBe(1);
    expect(new URL(`https://x${searched[0].path}`).searchParams.get("q")).toBe("repo:OtterMind/duolo is:issue 中文输入会丢字");
  });

  it("keeps its limits when they are written wrong", () => {
    expect(feedbackConfigFromEnv({ FEEDBACK_DAILY_PER_SENDER: "ten", FEEDBACK_DAILY_TOTAL: "" })).toMatchObject({
      dailyPerSender: 10,
      dailyTotal: 300,
    });
    expect(feedbackConfigFromEnv({ FEEDBACK_DAILY_PER_SENDER: "3" }).dailyPerSender).toBe(3);
  });

  it("tells where issues stand, leaving out those it can't see", async () => {
    const response = await fetch(`${base}/v1/feedback/states?numbers=1,2,3,4,5,abc`);
    expect(await response.json()).toEqual({ states: { 1: "open", 2: "done", 3: "declined", 4: "duplicate" } });
    const asked = github.calls.filter((c) => c.path === "/graphql");
    expect(asked.length).toBe(1);
    expect(asked[0].body.variables).toEqual({ owner: "OtterMind", name: "duolo" });
    await fetch(`${base}/v1/feedback/states?numbers=1,2`);
    expect(github.calls.filter((c) => c.path === "/graphql").length).toBe(1);
    const many = Array.from({ length: 51 }, (_, i) => i + 1).join(",");
    expect((await fetch(`${base}/v1/feedback/states?numbers=${many}`)).status).toBe(400);
  });
});

describe("feedback limits and retries", () => {
  const issue = (install: string, key?: string) => ({ title: "Crash", body: "It crashes\n\n---\nSent from Duolo", install, key });
  const filedTo = (repo: string) => github.calls.filter((c) => c.method === "POST" && c.path === `/repos/OtterMind/${repo}/issues`).length;

  it("lets two requests at once use the last issue of the day only once, across instances", async () => {
    const env = { FEEDBACK_REPO: "OtterMind/quota", FEEDBACK_DAILY_TOTAL: "1" };
    const [one, two] = [await startWith(env), await startWith(env)];
    github.fileDelay = 50;
    const answers = await Promise.all([post(`${one}/v1/feedback`, issue("install-q1")), post(`${two}/v1/feedback`, issue("install-q2"))]);
    github.fileDelay = 0;
    expect(answers.map((r) => r.status).sort()).toEqual([200, 429]);
    expect(filedTo("quota")).toBe(1);
  });

  it("files one issue per submission, however often it is tried", async () => {
    const base = await startWith({ FEEDBACK_REPO: "OtterMind/keys" });
    // The first try is still at GitHub when the desktop gives up and tries again.
    github.fileDelay = 150;
    const first = post(`${base}/v1/feedback`, issue("install-k1", "submission-a"));
    await new Promise((resolve) => setTimeout(resolve, 40));
    const early = await post(`${base}/v1/feedback`, issue("install-k1", "submission-a"));
    expect(early.status).toBe(409);
    expect(await early.json()).toEqual({ error: "feedbackPending" });
    const filed = await (await first).json();
    github.fileDelay = 0;
    const again = await post(`${base}/v1/feedback`, issue("install-k1", "submission-a"));
    expect(await again.json()).toEqual(filed);
    expect(filedTo("keys")).toBe(1);

    // GitHub fails: the submission and the day's quota are free again, so the same submission can be tried again.
    github.failNext = "issue";
    expect((await post(`${base}/v1/feedback`, issue("install-k1", "submission-b"))).status).toBe(502);
    const retried = await post(`${base}/v1/feedback`, issue("install-k1", "submission-b"));
    expect(retried.status).toBe(200);
    expect(filedTo("keys")).toBe(3);
  });
});
