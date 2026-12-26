// The usage statistics page (src/admin.ts), against a real PostgreSQL as server.test.ts does: who may read it, and
// that its numbers add up.

import { randomUUID } from "node:crypto";

import type { FastifyInstance } from "fastify";
import pg from "pg";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

import { buildApp } from "../src/app.js";
import { authOptions, createAuth } from "../src/auth.js";
import { loadConfig, type Config } from "../src/config.js";
import { migrate } from "../src/db.js";
import { MemoryMailer } from "../src/mailer.js";

process.env.NODE_ENV = "test";
const ADMIN_URL = process.env.TEST_DATABASE_URL ?? "postgres://duolo:duolo@localhost:54329/duolo";
const dbName = `duolo_test_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
const mailer = new MemoryMailer();
let config: Config;
let app: FastifyInstance;
let pool: pg.Pool;

async function admin(sql: string) {
  const client = new pg.Client({ connectionString: ADMIN_URL });
  await client.connect();
  await client.query(sql);
  await client.end();
}
const build = async (changed: Partial<Config> = {}) =>
  (await buildApp({ config: { ...config, ...changed }, pool, auth: createAuth(config, pool, mailer) })) as unknown as FastifyInstance;

beforeAll(async () => {
  await admin(`create database ${dbName}`);
  const databaseUrl = ADMIN_URL.replace(/\/[^/]*$/, `/${dbName}`);
  pool = new pg.Pool({ connectionString: databaseUrl });
  const env = { NODE_ENV: "test", ADMIN_EMAILS: " Boss@Example.com, review@example.com,", REVIEW_EMAIL: "Review@example.com", REVIEW_CODE: "246810" };
  config = { ...loadConfig(env), databaseUrl, publicUrl: "https://duolo.example" };
  await migrate(pool, authOptions(config, pool, mailer));
  app = await build();
});

afterAll(async () => {
  await app?.close();
  await pool?.end();
  await admin(`drop database if exists ${dbName} with (force)`);
});

async function signIn(email: string, code?: string) {
  await app.inject({ method: "POST", url: "/v1/auth/email-otp/send-verification-otp", payload: { email, type: "sign-in" } });
  const otp = code ?? (await vi.waitFor(() => mailer.sent.filter((m) => m.to === email).at(-1)!.text.match(/\d{6}/)![0]));
  return app.inject({ method: "POST", url: "/admin/stats/sign-in", payload: { email, otp } });
}
const date = (ago: number) => new Date(Date.now() - ago * 24 * 60 * 60 * 1000).toISOString().slice(0, 10);
const read = (cookie: string, query = "", on = app) =>
  on.inject({ method: "GET", url: `/admin/stats/data?today=${date(0)}&range=7&platform=all${query}`, headers: { cookie } });

describe("signing in", () => {
  it("lets in an admin, with a cookie good only here", async () => {
    const res = await signIn("boss@example.com");
    expect(res.statusCode).toBe(200);
    const set = String(res.headers["set-cookie"]);
    expect(set).toMatch(/^duolo_admin=[\w-]+\.[\w-]+; Path=\/admin; Max-Age=43200; HttpOnly; SameSite=Strict; Secure$/);
    const cookie = set.split(";")[0];
    expect((await read(cookie)).json()).toMatchObject({ email: "boss@example.com", range: 7 });
    // The account's session made on the way is gone.
    expect((await pool.query("select 1 from session")).rowCount).toBe(0);

    const [payload, signature] = cookie.slice("duolo_admin=".length).split(".");
    const other = Buffer.from(JSON.stringify({ email: "boss@example.com", until: Date.now() + 1e12 })).toString("base64url");
    for (const forged of [`${other}.${signature}`, `${payload}.${signature.slice(1)}`, payload, "", "a.b"]) {
      expect((await read(`duolo_admin=${forged}`)).statusCode).toBe(401);
    }
    // Taken off the list (after a restart), or 12 hours later.
    const without = await build({ adminEmails: ["someone@example.com"] });
    expect((await read(cookie, "", without)).statusCode).toBe(401);
    await without.close();
    const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 12 * 60 * 60 * 1000 + 1);
    expect((await read(cookie)).statusCode).toBe(401);
    now.mockRestore();
  });

  it("refuses others, app review and wrong codes", async () => {
    const other = await signIn("user@example.com");
    expect([other.statusCode, other.json(), other.headers["set-cookie"]]).toEqual([403, { error: "notAdmin" }, undefined]);
    // On the list by mistake: its code is fixed, and others have it.
    expect((await signIn("review@example.com", "246810")).statusCode).toBe(403);
    expect((await signIn("boss@example.com", "000000")).statusCode).toBe(401);
    expect((await read("")).statusCode).toBe(401);
  });

  it("doesn't take an account's session, an admin's included", async () => {
    await app.inject({ method: "POST", url: "/v1/auth/email-otp/send-verification-otp", payload: { email: "boss@example.com", type: "sign-in" } });
    const sent = mailer.sent.length;
    const otp = await vi.waitFor(() => mailer.sent.slice(sent - 1).at(-1)!.text.match(/\d{6}/)![0]);
    const res = await app.inject({ method: "POST", url: "/v1/auth/sign-in/email-otp", payload: { email: "boss@example.com", otp } });
    const { token } = res.json();
    const data = await app.inject({ url: `/admin/stats/data?today=${date(0)}&range=7&platform=all`, headers: { authorization: `Bearer ${token}`, cookie: String(res.headers["set-cookie"]) } });
    expect(data.statusCode).toBe(401);
  });

  it("isn't there without admins", async () => {
    const none = await build({ adminEmails: [] });
    expect((await none.inject("/admin/stats")).statusCode).toBe(404);
    expect((await read("", "", none)).statusCode).toBe(404);
    await none.close();
    const page = await app.inject("/admin/stats");
    expect([page.statusCode, page.headers["x-robots-tag"]]).toEqual([200, "noindex"]);
    expect(page.headers["content-security-policy"]).toContain("script-src 'self';");
  });
});

it("adds up days, periods, systems and versions", async () => {
  const used = (agent: string, input: number, cacheRead = 0) => ({ agent, input, cacheRead, cacheWrite: 0, output: 0 });
  const day = (ago: number, active: boolean, tokens: object[] = []) => ({ day: date(ago), opened: true, active, tokens });
  const send = (install: string, platform: string, version: string, days: object[]) =>
    app.inject({ method: "POST", url: "/v1/stats", payload: { install, platform, version, days } });
  const [a, b, c] = [randomUUID(), randomUUID(), randomUUID()];
  await send(a, "mac", "1.0.0", [day(20, true)]);
  await send(a, "mac", "1.1.0", [day(2, true, [used("claude", 10, 90)]), day(1, true), day(0, true)]);
  await send(b, "windows", "1.1.0", [day(9, true, [used("codex", 7)]), day(8, true), day(2, false, [used("claude", 5)]), day(1, true)]);
  await send(c, "mac", "1.0.0", [day(1, false)]);

  const cookie = String((await signIn("boss@example.com")).headers["set-cookie"]).split(";")[0];
  const res = await read(cookie);
  const all = res.json();
  expect(all.days).toHaveLength(7);
  expect(all.days.at(0)).toEqual({ day: date(6), active: 0, opened: 0, fresh: 0 });
  expect(all.days.slice(-3)).toEqual([
    { day: date(2), active: 1, opened: 2, fresh: 0 },
    { day: date(1), active: 2, opened: 3, fresh: 1 },
    { day: date(0), active: 1, opened: 1, fresh: 0 },
  ]);
  // Also the days a week before the last whole one, to compare with.
  expect(all.tokens).toEqual([
    { day: date(9), agent: "codex", input: 7, cacheRead: 0, cacheWrite: 0, output: 0 },
    { day: date(2), agent: "claude", input: 15, cacheRead: 90, cacheWrite: 0, output: 0 },
  ]);
  expect(all.periods).toEqual({ day: 2, dayBefore: 1, week: 2, weekBefore: 1, month: 2, monthBefore: 0 });
  expect(all.platforms).toEqual([{ name: "mac", installs: 1 }, { name: "windows", installs: 1 }]);
  expect(all.versions).toEqual([{ name: "1.1.0", installs: 2 }]);
  expect(all).toMatchObject({ drawn: ["claude", "codex"], names: { claude: "Claude", codex: "Codex" } });
  for (const id of [a, b, c]) expect(res.body).not.toContain(id);

  const only = (await app.inject({ url: `/admin/stats/data?today=${date(0)}&range=30&platform=windows`, headers: { cookie } })).json();
  expect(only.days).toHaveLength(30);
  expect(only.days.at(-2)).toEqual({ day: date(1), active: 1, opened: 1, fresh: 0 });
  expect(only.tokens.map((t: { agent: string; input: number }) => [t.agent, t.input])).toEqual([["codex", 7], ["claude", 5]]);
  expect(only.periods).toMatchObject({ day: 1, week: 1 });
  expect((await app.inject({ url: `/admin/stats/data?today=2020-01-01&range=7&platform=all`, headers: { cookie } })).statusCode).toBe(400);
});

it("calls an agent it doesn't know by its id", async () => {
  // From when the server knew it.
  const install = randomUUID();
  await pool.query("insert into stats_day (install, day, version, platform) values ($1, $2, '1', 'mac')", [install, date(3)]);
  await pool.query("insert into stats_tokens (install, day, agent, input) values ($1, $2, 'constructor', 1)", [install, date(3)]);
  const cookie = String((await signIn("boss@example.com")).headers["set-cookie"]).split(";")[0];
  expect((await read(cookie)).json().names).toMatchObject({ constructor: "constructor" });
});

it("doesn't start with admins whose codes would go to the log", () => {
  const env = { NODE_ENV: "production", BETTER_AUTH_SECRET: "x".repeat(32), ADMIN_EMAILS: "boss@example.com" };
  expect(() => loadConfig(env)).toThrow("SMTP_URL");
  expect(loadConfig({ ...env, SMTP_URL: "smtps://mail.example", MAIL_FROM: "a@example.com" }).adminEmails).toEqual(["boss@example.com"]);
});
