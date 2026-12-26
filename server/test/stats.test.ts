// Usage statistics (src/stats.ts), against a real PostgreSQL as server.test.ts does.

import { randomUUID } from "node:crypto";

import type { FastifyInstance } from "fastify";
import pg from "pg";
import { afterAll, beforeAll, expect, it, vi } from "vitest";

import { buildApp } from "../src/app.js";
import { authOptions, createAuth } from "../src/auth.js";
import { loadConfig } from "../src/config.js";
import { migrate } from "../src/db.js";
import { MemoryMailer } from "../src/mailer.js";
import { Store } from "../src/store.js";

process.env.NODE_ENV = "test";
const ADMIN_URL = process.env.TEST_DATABASE_URL ?? "postgres://duolo:duolo@localhost:54329/duolo";
const dbName = `duolo_test_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
let app: FastifyInstance;
let pool: pg.Pool;

async function admin(sql: string) {
  const client = new pg.Client({ connectionString: ADMIN_URL });
  await client.connect();
  await client.query(sql);
  await client.end();
}

beforeAll(async () => {
  await admin(`create database ${dbName}`);
  const databaseUrl = ADMIN_URL.replace(/\/[^/]*$/, `/${dbName}`);
  pool = new pg.Pool({ connectionString: databaseUrl });
  const config = { ...loadConfig({ NODE_ENV: "test" }), databaseUrl, publicUrl: "http://localhost" };
  const mailer = new MemoryMailer();
  await migrate(pool, authOptions(config, pool, mailer));
  // Every start runs it again.
  await migrate(pool, authOptions(config, pool, mailer));
  app = (await buildApp({ config, pool, auth: createAuth(config, pool, mailer) })) as unknown as FastifyInstance;
});

afterAll(async () => {
  await app?.close();
  await pool?.end();
  await admin(`drop database if exists ${dbName} with (force)`);
});

const date = (ago: number) => new Date(Date.now() - ago * 24 * 60 * 60 * 1000).toISOString().slice(0, 10);
const used = (agent: string, input: number, output = 0) => ({ agent, input, cacheRead: 0, cacheWrite: 0, output });
const day = (ago: number, active: boolean, tokens: object[] = []) => ({ day: date(ago), opened: true, active, tokens });
const send = (install: string, days: object[], more: object = {}, from = "10.0.0.1") =>
  app.inject({ remoteAddress: from, method: "POST", url: "/v1/stats", payload: { install, version: "1.0.0", platform: "mac", days, ...more } });
const daily = async (ago: number) =>
  (await pool.query("select active, opened, tokens from stats_daily where day = $1", [date(ago)])).rows[0];

it("counts installations and tokens by day, the same day sent again once", async () => {
  const [a, b] = [randomUUID(), randomUUID()];
  expect((await send(a, [day(3, true, [used("claude", 100, 10), used("codex", 5)]), day(2, false)])).statusCode).toBe(200);
  // Sent again: more was used since, then an older request arrives late.
  await send(a, [day(3, true, [used("claude", 150, 10)])]);
  await send(a, [day(3, false, [used("claude", 100, 10)])]);
  await send(b, [day(3, false, [used("claude", 1)])]);
  expect(await daily(3)).toEqual({ active: "1", opened: "2", tokens: "166" });
  expect(await daily(2)).toEqual({ active: "0", opened: "1", tokens: "0" });
  const { rows } = await pool.query("select agent, installs, total from stats_daily_tokens where day = $1 order by agent", [date(3)]);
  expect(rows).toEqual([
    { agent: "claude", installs: "2", total: "161" },
    { agent: "codex", installs: "1", total: "5" },
  ]);
});

it("refuses what a desktop wouldn't send, and skips days out of range", async () => {
  const id = randomUUID();
  expect((await send("me@example.com", [day(1, true)])).statusCode).toBe(400);
  expect((await send(id, [])).statusCode).toBe(400);
  expect((await send(id, [day(1, true)], { platform: "ios" })).statusCode).toBe(400);
  expect((await send(id, [day(1, true, [used("claude", -1)])])).statusCode).toBe(400);
  expect((await send(id, [day(1, true)], { version: "1\u0000" })).statusCode).toBe(400);
  expect((await send(id, [day(1, true, Array.from({ length: 25 }, (_, i) => used(`a${i}`, 1)))])).statusCode).toBe(400);
  expect((await send(id, [day(60, true), day(-10, true), { ...day(0, true), day: "2026-02-31" }, day(1, true)])).statusCode).toBe(200);
  const { rows } = await pool.query("select day::text from stats_day where install = $1", [id]);
  expect(rows).toEqual([{ day: date(1) }]);
});

it("deletes days older than 400 days", async () => {
  const id = randomUUID();
  await pool.query("insert into stats_day values ($1, current_date - 401, true, true, '1', 'mac'), ($1, current_date - 399, true, true, '1', 'mac')", [id]);
  await pool.query("insert into stats_tokens values ($1, current_date - 401, 'claude', 1, 0, 0, 0)", [id]);
  await new Store(pool).purge(1000);
  expect((await pool.query("select 1 from stats_day where install = $1", [id])).rowCount).toBe(1);
  expect((await pool.query("select 1 from stats_tokens where install = $1", [id])).rowCount).toBe(0);
});

it("counts a day of made-up numbers as the most a day can have", async () => {
  const id = randomUUID();
  await send(id, [day(20, true, [used("claude", 1e15, 1)]), day(19, true, [used("claude", 7)])]);
  await send(id, [day(20, true, [used("codex", 1e15, 1e15), used("made-up", 1e15)])]);
  const tokens = Number((await daily(20)).tokens);
  expect(tokens).toBeLessThanOrEqual(2e10);
  expect(tokens).toBeGreaterThan(2e10 - 10);
  expect((await daily(19)).tokens).toBe("7");
});

it("adds up the agents it doesn't know, whatever they are called", async () => {
  const id = randomUUID();
  await send(id, [day(21, true, [used("other", 1), used("new-agent", 2), used("constructor", 3), used("claude", 4)])]);
  for (let i = 0; i < 5; i++) await send(id, [day(21, true, [used(`x${i}`, 1), used(`y${i}`, 1)])]);
  const { rows } = await pool.query("select agent, input from stats_tokens where install = $1 order by agent", [id]);
  expect(rows).toEqual([{ agent: "claude", input: "4" }, { agent: "other", input: "6" }]);
});

it("takes only so many new installations a day from one address, and still the ones it has", async () => {
  const known = randomUUID();
  const from = "10.0.0.2";
  expect((await send(known, [day(5, true)], {}, from)).statusCode).toBe(200);
  for (let i = 1; i < 50; i++) await send(randomUUID(), [day(5, true)], {}, from);
  expect((await send(randomUUID(), [day(5, true)], {}, from)).statusCode).toBe(429);
  expect((await send(known, [day(4, true)], {}, from)).statusCode).toBe(200);
  expect((await daily(5)).active).toBe("50");
});

it("says in the log that storing failed, without the installation", async () => {
  const error = vi.spyOn(app.log, "error").mockImplementation(() => {});
  vi.spyOn(pool, "query").mockImplementationOnce(() => Promise.reject(Object.assign(new Error("disk full"), { code: "53100", detail: "row" })));
  expect((await send(randomUUID(), [day(1, true)])).statusCode).toBe(500);
  expect(error).toHaveBeenCalledWith({ code: "53100", message: "disk full" }, "usage statistics not stored");
  vi.restoreAllMocks();
});
