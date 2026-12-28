// Error reports and diagnostic bundles against a real PostgreSQL (docker compose up -d), in a database of their own.

import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";

import type { FastifyInstance } from "fastify";
import pg from "pg";
import { afterAll, beforeAll, beforeEach, expect, it } from "vitest";

import { buildApp } from "../src/app.js";
import { authOptions, createAuth } from "../src/auth.js";
import { loadConfig } from "../src/config.js";
import { migrate } from "../src/db.js";
import type { ErrorAlert } from "../src/alert.js";
import { MemoryMailer } from "../src/mailer.js";
import { groupOf, purgeReports, type Record as ErrorRecord } from "../src/reports.js";

process.env.NODE_ENV = "test";
const ADMIN_URL = process.env.TEST_DATABASE_URL ?? "postgres://duolo:duolo@localhost:54329/duolo";
const dbName = `duolo_test_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
const contract = JSON.parse(readFileSync(new URL("../../mobile/contract/reports.json", import.meta.url), "utf8")) as {
  accepted: { day: string; count: number; record: ErrorRecord }[];
  refused: { why: string; change: object }[];
};

let app: FastifyInstance;
let db: pg.Pool;
const alerts: ErrorAlert[] = [];

async function admin(sql: string) {
  const client = new pg.Client({ connectionString: ADMIN_URL });
  await client.connect();
  await client.query(sql);
  await client.end();
}

beforeAll(async () => {
  await admin(`create database ${dbName}`);
  const databaseUrl = ADMIN_URL.replace(/\/[^/]*$/, `/${dbName}`);
  db = new pg.Pool({ connectionString: databaseUrl });
  const config = {
    ...loadConfig({ NODE_ENV: "test", REPORTS_ADMIN_TOKEN: "let-me-in", REPORTS_WEBHOOK_URL: "http://unused" }),
    databaseUrl,
    trustProxy: true,
  };
  const mailer = new MemoryMailer();
  await migrate(db, authOptions(config, db, mailer));
  app = await buildApp({
    config, pool: db, auth: createAuth(config, db, mailer), push: { send: async () => "sent" },
    alert: async (error) => alerts.push(error),
  });
});

afterAll(async () => {
  await app?.close();
  await db?.end();
  await admin(`drop database if exists ${dbName} with (force)`);
});

beforeEach(async () => {
  alerts.length = 0;
  await db.query("delete from error_group");
});

let address = 0;
/** From an address of its own, unless one is given. */
const send = (method: "GET" | "POST" | "DELETE", url: string, payload?: object, headers: Record<string, string> = {}) =>
  app.inject({ method, url, payload, headers: { "x-forwarded-for": `10.0.${++address >> 8}.${address & 255}`, ...headers } });
const developer = { authorization: "Bearer let-me-in" };

it("takes every kind of report the clients send and lists them by error", async () => {
  expect((await send("POST", "/v1/reports", { reports: contract.accepted })).json()).toEqual({ ok: true });
  expect((await send("POST", "/v1/reports", { reports: [contract.accepted[0]] })).statusCode).toBe(200);
  const { groups } = (await send("GET", "/v1/reports/groups", undefined, developer)).json();
  expect(groups).toHaveLength(contract.accepted.length);
  expect(groups[0]).toMatchObject({ kind: "panic", reports: 2, times: "6", versions: ["0.3.0"], systems: ["macos"] });
  const { reports } = (await send("GET", `/v1/reports/groups/${groups[0].id}`, undefined, developer)).json();
  expect(reports[0]).toEqual(contract.accepted[0]);
});

it("refuses a whole request with anything it doesn't know", async () => {
  for (const { why, change } of contract.refused) {
    const bad = { ...contract.accepted[0], record: { ...contract.accepted[0].record, ...change } };
    expect((await send("POST", "/v1/reports", { reports: [contract.accepted[1], bad] })).statusCode, why).toBe(400);
  }
  expect((await db.query("select 1 from error_report")).rowCount).toBe(0);
});

it("keeps nothing about who sent it", async () => {
  await send("POST", "/v1/reports", { reports: [contract.accepted[0]] }, { "x-forwarded-for": "203.0.113.9" });
  const { rows } = await db.query("select row_to_json(r)::text as r, row_to_json(g)::text as g from error_report r, error_group g");
  expect(JSON.stringify(rows)).not.toContain("203.0.113.9");
});

it("tells the developers once about a new error, and not about one the user can act on", async () => {
  const [panic, , failure] = contract.accepted;
  await send("POST", "/v1/reports", { reports: [panic] });
  await send("POST", "/v1/reports", { reports: [panic] });
  expect(alerts).toHaveLength(1);
  expect(alerts[0]).toMatchObject({
    spiking: false, title: expect.stringContaining("panic at crates/duolo-core/src/log.rs"), day: "2026-12-26", count: 3,
    recent: { reports: 1, times: 3, systems: [["macos 15.2", 1]], versions: [["0.3.0", 1]] },
  });
  expect(alerts[0].firstSeen).toBeInstanceOf(Date);
  const known = { ...failure, record: { ...failure.record, code: "notGitRepo" } };
  await send("POST", "/v1/reports", { reports: [known] });
  expect(alerts).toHaveLength(1);
});

it("tells when a known error is suddenly common", async () => {
  await send("POST", "/v1/reports", { reports: [contract.accepted[0]] });
  await db.query("update error_group set alerted_at = now() - interval '2 days'");
  alerts.length = 0;
  for (let i = 0; i < 19; i++) await send("POST", "/v1/reports", { reports: [contract.accepted[0]] });
  expect(alerts).toHaveLength(1);
  expect(alerts[0]).toMatchObject({ spiking: true, recent: { reports: 20, times: 60 } });
});

it("groups a panic with a message across versions, and tells different failures apart", () => {
  const panic = contract.accepted[0].record as Extract<ErrorRecord, { kind: "panic" }>;
  const later = { ...panic, version: "0.4.0", at: "crates/duolo-core/src/log.rs:40:5" };
  expect(groupOf(later).id).toBe(groupOf(panic).id);
  const numbered = { ...panic, message: "os error 32" };
  expect(groupOf({ ...numbered, at: later.at }).id).not.toBe(groupOf(numbered).id);
  expect(groupOf({ ...numbered, message: "os error 28" }).id).not.toBe(groupOf(numbered).id);
  const failure = contract.accepted[2].record as Extract<ErrorRecord, { kind: "failure" }>;
  expect(groupOf({ ...failure, cause: "io.NotFound" }).id).not.toBe(groupOf(failure).id);
});

it("tells apart exceptions that end in the same library function", () => {
  const frame = (name: string, line: number) => ({ name, file: "index-abc.js", line, column: 1 });
  const from = (caller: number): ErrorRecord => ({
    version: "0.4.0", os: "macos", arch: "aarch64", program: "app", kind: "ui", source: "uncaught", name: "TypeError",
    frames: [frame("invoke", 1), frame("caller", caller)],
  });
  expect(groupOf(from(2)).id).toBe(groupOf(from(2)).id);
  expect(groupOf(from(2)).id).not.toBe(groupOf(from(3)).id);
});

it("keeps a bundle until its sender deletes it, and shows it to developers only", async () => {
  const sent = (await send("POST", "/v1/diagnostics", { body: "the logs" })).json();
  expect(sent.id).toMatch(/^D-[2-9A-Z]{10}$/);
  const url = `/v1/diagnostics/${sent.id}`;
  expect((await send("GET", url)).statusCode).toBe(404);
  expect((await send("GET", url, undefined, { authorization: "Bearer wrong" })).statusCode).toBe(404);
  expect((await send("GET", url, undefined, developer)).body).toBe("the logs");
  await send("DELETE", url, undefined, { "duolo-key": "wrong" });
  expect((await send("GET", url, undefined, developer)).statusCode).toBe(200);
  await send("DELETE", url, undefined, { "duolo-key": sent.key });
  expect((await send("GET", url, undefined, developer)).statusCode).toBe(404);
});

it("limits what one address sends", async () => {
  const from = { "x-forwarded-for": "198.51.100.7" };
  const codes = [];
  for (let i = 0; i < 11; i++) codes.push((await send("POST", "/v1/diagnostics", { body: "x" }, from)).statusCode);
  expect(codes).toEqual([...Array(10).fill(200), 429]);
});

it("forgets reports after 30 days and bundles after 14", async () => {
  await send("POST", "/v1/reports", { reports: contract.accepted.slice(0, 2) });
  const { id } = (await send("POST", "/v1/diagnostics", { body: "old" })).json();
  await db.query("update error_report set received_at = now() - interval '31 days' where record->>'kind' = 'panic'");
  await db.query("update error_group set last_seen = now() - interval '31 days' where kind = 'panic'");
  await db.query("update diagnostic set created_at = now() - interval '15 days' where id = $1", [id]);
  await purgeReports(db);
  expect((await db.query("select record->>'kind' as kind from error_report")).rows).toEqual([{ kind: "ui" }]);
  expect((await db.query("select kind from error_group")).rows).toEqual([{ kind: "ui" }]);
  expect((await db.query("select 1 from diagnostic where id = $1", [id])).rowCount).toBe(0);
});
