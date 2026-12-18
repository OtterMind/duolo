// 端到端测试：真的 PostgreSQL（docker compose up -d），每次测试建一个临时数据库，跑完删掉。
// 走一遍完整流程：电脑端（Mac）用邮箱验证码登录 → 登记设备 → 生成配对码 → 手机扫码登录 → 互相转发 → 离线补发 → 解除设备。

import { randomUUID } from "node:crypto";
import type { AddressInfo } from "node:net";

import pg from "pg";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import WebSocket from "ws";

import { authOptions, createAuth } from "../src/auth.js";
import { buildApp, redactUrl } from "../src/app.js";
import { loadConfig, type Config } from "../src/config.js";
import { migrate } from "../src/db.js";
import { MemoryMailer } from "../src/mailer.js";
import { Store } from "../src/store.js";

process.env.NODE_ENV = "test";
const ADMIN_URL = process.env.TEST_DATABASE_URL ?? "postgres://duolo:duolo@localhost:54329/duolo";
const dbName = `duolo_test_${randomUUID().replace(/-/g, "").slice(0, 12)}`;

let base = "";
let wsBase = "";
/** 同一个数据库上的第二个实例（主备切换时设备会分别连在两台上）。 */
let wsOther = "";
/** 再起一个实例（测完关掉），返回它的 WebSocket 地址。 */
let startInstance: (overrides?: Partial<Config>) => Promise<{ ws: string; close: () => Promise<void> }>;
const mailer = new MemoryMailer();
let close: () => Promise<void>;
/** The test database, for looking at the mailbox directly. */
let db: pg.Pool;

beforeAll(async () => {
  const admin = new pg.Client({ connectionString: ADMIN_URL });
  await admin.connect();
  await admin.query(`create database ${dbName}`);
  await admin.end();

  const databaseUrl = ADMIN_URL.replace(/\/[^/]*$/, `/${dbName}`);
  const pool = new pg.Pool({ connectionString: databaseUrl });
  db = pool;
  // Phones here pair without signing in, as servers that don't require it allow (account.test.ts signs in).
  const config = { ...loadConfig({ NODE_ENV: "test", AUTH_REQUIRED: "false" }), databaseUrl, publicUrl: "http://localhost" };
  await migrate(pool, authOptions(config, pool, mailer));
  const app = await buildApp({
    config, pool, auth: createAuth(config, pool, mailer), push: { send: async () => "sent" },
  });
  await app.listen({ port: 0, host: "127.0.0.1" });
  const { port } = app.server.address() as AddressInfo;
  base = `http://127.0.0.1:${port}`;
  wsBase = `ws://127.0.0.1:${port}`;
  startInstance = async (overrides = {}) => {
    const extra = await buildApp({ config: { ...config, ...overrides }, pool, auth: createAuth(config, pool, mailer) });
    await extra.listen({ port: 0, host: "127.0.0.1" });
    return { ws: `ws://127.0.0.1:${(extra.server.address() as AddressInfo).port}`, close: () => extra.close() };
  };
  const other = await buildApp({ config, pool, auth: createAuth(config, pool, mailer) });
  await other.listen({ port: 0, host: "127.0.0.1" });
  wsOther = `ws://127.0.0.1:${(other.server.address() as AddressInfo).port}`;
  close = async () => {
    await other.close();
    await app.close();
    await pool.end();
    const admin = new pg.Client({ connectionString: ADMIN_URL });
    await admin.connect();
    await admin.query(`drop database if exists ${dbName} with (force)`);
    await admin.end();
  };
});

afterAll(async () => close?.());

async function call(path: string, init: { method?: string; body?: unknown; token?: string; lang?: string } = {}) {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (init.token) headers.authorization = `Bearer ${init.token}`;
  if (init.lang) headers["accept-language"] = init.lang;
  const res = await fetch(base + path, {
    method: init.method ?? (init.body ? "POST" : "GET"),
    headers,
    body: init.body ? JSON.stringify(init.body) : undefined,
  });
  const text = await res.text();
  return { status: res.status, json: text ? JSON.parse(text) : null };
}

/** 邮箱验证码登录，返回令牌。 */
async function signIn(email: string, lang = "en") {
  const sent = await call("/v1/auth/email-otp/send-verification-otp", { body: { email, type: "sign-in" }, lang });
  expect(sent.status).toBe(200);
  await new Promise((r) => setTimeout(r, 20));
  const mail = mailer.sent.filter((m) => m.to === email).at(-1)!;
  const otp = mail.text.match(/\b\d{6}\b/)![0];
  const res = await call("/v1/auth/sign-in/email-otp", { body: { email, otp } });
  expect(res.status, JSON.stringify(res.json)).toBe(200);
  return { token: res.json.token as string, mail };
}

/** 一条 WebSocket 连接，收到的消息按顺序存起来。 */
class Client {
  readonly received: Record<string, unknown>[] = [];
  readonly socket: WebSocket;
  closed: number | null = null;
  constructor(token: string, server = wsBase, early?: object, autoPong = true) {
    this.socket = new WebSocket(`${server}/v1/connect`, { headers: { authorization: `Bearer ${token}` }, autoPong });
    // 连上就发，不等 hello（服务器还在验证身份）。
    if (early) this.socket.on("open", () => this.send(early));
    this.socket.on("message", (data) => this.received.push(JSON.parse(data.toString())));
    this.socket.on("close", (code) => (this.closed = code));
  }
  send(message: object) {
    this.socket.send(JSON.stringify(message));
  }
  async waitFor(match: (m: Record<string, unknown>) => boolean, what: string) {
    for (let i = 0; i < 100; i++) {
      const hit = this.received.find(match);
      if (hit) return hit;
      await new Promise((r) => setTimeout(r, 30));
    }
    throw new Error(`timed out waiting for ${what}: ${JSON.stringify(this.received)}`);
  }
  async closeAndWait() {
    this.socket.close();
    for (let i = 0; i < 100 && this.closed === null; i++) await new Promise((r) => setTimeout(r, 20));
  }
}

const key = (c: string) => Buffer.alloc(32, c).toString("base64");

describe("Duolo server", () => {
  let macToken = "";
  let phoneToken = "";
  let macId = "";
  let phoneId = "";

  it("signs in with an email code, in the user's language", async () => {
    const { token, mail } = await signIn("ada@example.com", "zh-CN,zh;q=0.9");
    expect(mail.subject).toMatch(/^你的 Duolo 登录验证码：\d{6}$/);
    expect(mail.text).toContain("10 分钟内有效");
    macToken = token;
    const unauthorized = await call("/v1/devices");
    expect(unauthorized).toEqual({ status: 401, json: { error: "unauthorized" } });
  });

  it("registers the Mac and pairs a phone with a one-time code", async () => {
    const mac = await call("/v1/devices", {
      token: macToken,
      body: { name: "MacBook Pro", platform: "mac", publicKey: key("m") },
    });
    expect(mac.status).toBe(200);
    macId = mac.json.device.id;

    const pairing = await call("/v1/pairings", { token: macToken, method: "POST" });
    expect(pairing.json.code).toMatch(/^[2-9A-HJKMNP-Z]{8}$/);

    const claim = await call("/v1/pairings/claim", {
      body: { code: pairing.json.code.toLowerCase(), device: { name: "iPhone", platform: "ios", publicKey: key("p") } },
    });
    expect(claim.status, JSON.stringify(claim.json)).toBe(200);
    expect(claim.json.desktop).toMatchObject({ id: macId, publicKey: key("m") });
    phoneToken = claim.json.token;
    phoneId = claim.json.device.id;

    const again = await call("/v1/pairings/claim", {
      body: { code: pairing.json.code, device: { name: "iPhone 2", platform: "ios", publicKey: key("q") } },
    });
    expect(again).toEqual({ status: 404, json: { error: "invalidPairingCode" } });

    const list = await call("/v1/devices", { token: phoneToken });
    expect(list.json.devices.map((d: { platform: string }) => d.platform)).toEqual(["mac", "ios"]);
  });

  it("relays messages between the user's devices and reports presence", async () => {
    const mac = new Client(macToken);
    const hello = await mac.waitFor((m) => m.type === "hello", "mac hello");
    expect(hello).toMatchObject({ device: { id: macId }, peers: [{ id: phoneId, online: false }] });

    const phone = new Client(phoneToken);
    await phone.waitFor((m) => m.type === "hello", "phone hello");
    await mac.waitFor((m) => m.type === "presence" && m.online === true, "phone online");

    mac.send({ type: "send", to: phoneId, id: "e1", body: "ciphertext-1" });
    await mac.waitFor((m) => m.type === "sent" && m.id === "e1", "sent");
    const got = await phone.waitFor((m) => m.type === "message" && m.id === "e1", "message");
    expect(got).toMatchObject({ from: macId, body: "ciphertext-1" });
    phone.send({ type: "ack", ids: ["e1"] });

    // 手机离线时发的，上线后补发；确认过的不再发。
    await phone.closeAndWait();
    await mac.waitFor((m) => m.type === "presence" && m.online === false, "phone offline");
    mac.send({ type: "send", to: phoneId, id: "e2", body: "ciphertext-2" });
    await mac.waitFor((m) => m.type === "sent" && m.id === "e2", "sent e2");
    const back = new Client(phoneToken);
    await back.waitFor((m) => m.type === "message" && m.id === "e2", "queued message");
    expect(back.received.some((m) => m.id === "e1")).toBe(false);
    back.send({ type: "ack", ids: ["e2"] });
    await back.closeAndWait();
    await mac.closeAndWait();
  });

  it("drops connections that stop answering pings and reports them offline", async () => {
    const instance = await startInstance({ heartbeatMs: 100 });
    const mac = new Client(macToken, instance.ws);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    // 网络悄悄断了的手机：连接还在，但不再回应 ping。
    const phone = new Client(phoneToken, instance.ws, undefined, false);
    await phone.waitFor((m) => m.type === "hello", "phone hello");
    await mac.waitFor((m) => m.type === "presence" && m.online === true, "phone online");
    await mac.waitFor((m) => m.type === "presence" && m.online === false, "phone offline");
    expect(phone.closed).not.toBeNull();
    // 正常回应 ping 的一直连着。
    expect(mac.closed).toBeNull();
    await mac.closeAndWait();
    await instance.close();
  });

  it("relays transient messages only to online devices and never stores them", async () => {
    const mac = new Client(macToken);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    mac.send({ type: "send", to: phoneId, id: "t1", body: "page", transient: true });
    await mac.waitFor((m) => m.type === "error" && m.code === "offline" && m.id === "t1", "offline");

    const phone = new Client(phoneToken);
    await phone.waitFor((m) => m.type === "hello", "phone hello");
    await mac.waitFor((m) => m.type === "presence" && m.online === true, "phone online");
    expect(phone.received.some((m) => m.id === "t1")).toBe(false);
    mac.send({ type: "send", to: phoneId, id: "t2", body: "page", transient: true });
    const got = await phone.waitFor((m) => m.type === "message" && m.id === "t2", "transient message");
    expect(got).toMatchObject({ from: macId, body: "page", transient: true });
    expect(mac.received.some((m) => m.type === "sent" && m.id === "t2")).toBe(false);

    // 没确认也不补发：重新连上后收不到。
    await phone.closeAndWait();
    const back = new Client(phoneToken);
    await back.waitFor((m) => m.type === "hello", "phone hello again");
    await new Promise((r) => setTimeout(r, 200));
    expect(back.received.some((m) => m.id === "t2")).toBe(false);
    await back.closeAndWait();
    await mac.closeAndWait();
  });

  it("keeps a message only as long as its sender asked, and only the newest of a kind", async () => {
    const mac = new Client(macToken);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    // The phone is offline: these wait in its mailbox.
    mac.send({ type: "send", to: phoneId, id: "short", body: "result", ttl: 50 });
    mac.send({ type: "send", to: phoneId, id: "kept", body: "intent", ttl: 60_000 });
    mac.send({ type: "send", to: phoneId, id: "old", body: "state 1", collapse: "state" });
    mac.send({ type: "send", to: phoneId, id: "new", body: "state 2", collapse: "state" });
    mac.send({ type: "send", to: phoneId, id: "zero", body: "page", ttl: 0 });
    await mac.waitFor((m) => m.type === "sent" && m.id === "new", "sent");
    await mac.waitFor((m) => m.type === "error" && m.code === "offline" && m.id === "zero", "ttl 0 is transient");
    await new Promise((r) => setTimeout(r, 100));

    const phone = new Client(phoneToken);
    await phone.waitFor((m) => m.type === "message" && m.id === "new", "newest of its kind");
    await new Promise((r) => setTimeout(r, 100));
    const got = phone.received.filter((m) => m.type === "message").map((m) => m.id);
    expect(got).toEqual(["kept", "new"]);
    phone.send({ type: "ack", ids: got });
    // The next test counts this mailbox. A socket close can finish before the database processes the acknowledgment.
    const store = new Store(db);
    await expect.poll(() => store.pendingCount(phoneId)).toBe(0);
    await phone.closeAndWait();
    await mac.closeAndWait();
  });

  it("doesn't count expired messages against a full mailbox", async () => {
    const store = new Store(db);
    const id = randomUUID();
    const before = await store.pendingCount(phoneId);
    for (const n of ["a", "b"]) await store.putMessage({ id: `${id}-${n}`, from: macId, to: phoneId, body: "x", ttlMs: 1 });
    await store.putMessage({ id: `${id}-c`, from: macId, to: phoneId, body: "x", ttlMs: 60_000 });
    await new Promise((r) => setTimeout(r, 20));
    const waiting = (await store.pendingFor(phoneId)).map((e) => e.id).filter((m) => m.startsWith(id));
    expect(waiting).toEqual([`${id}-c`]);
    expect(await store.pendingCount(phoneId)).toBe(before + 1);
    await store.ack(phoneId, [`${id}-c`]);
  });

  it("lets Windows and Linux desktops pair too, but not phones", async () => {
    const denied = await call("/v1/pairings", { token: phoneToken, method: "POST" });
    expect(denied).toEqual({ status: 403, json: { error: "desktopOnly" } });
    for (const platform of ["windows", "linux"]) {
      const { token } = await signIn(`${platform}@example.com`);
      await call("/v1/devices", { token, body: { name: `${platform} PC`, platform, publicKey: key("w") } });
      const pairing = await call("/v1/pairings", { token, method: "POST" });
      expect(pairing.status, platform).toBe(200);
    }
  });

  it("never relays to another user's devices", async () => {
    const { token } = await signIn("eve@example.com");
    await call("/v1/devices", { token, body: { name: "Eve's PC", platform: "windows", publicKey: key("e") } });
    const eve = new Client(token);
    await eve.waitFor((m) => m.type === "hello", "eve hello");
    eve.send({ type: "send", to: phoneId, id: "x", body: "hi" });
    await eve.waitFor((m) => m.type === "error" && m.code === "unknownDevice", "rejected");
    await eve.closeAndWait();
  });

  it("keeps sealed images for the recipient only, within the limits", async () => {
    const blob = (id: string, init: { method?: string; token: string; to?: string; body?: Buffer }) =>
      fetch(`${base}/v1/blobs/${id}`, {
        method: init.method ?? "GET",
        headers: {
          authorization: `Bearer ${init.token}`,
          ...(init.body && { "content-type": "application/octet-stream" }),
          ...(init.to && { "duolo-to": init.to }),
        },
        body: init.body,
      });
    const sealed = Buffer.from("sealed image bytes");
    const id = "img-0123456789abcdef";
    expect((await blob(id, { method: "PUT", token: phoneToken, to: macId, body: sealed })).status).toBe(200);
    // Sending it again after a lost answer is fine, sealed anew too: the last one put is kept. Another device can't
    // take the id.
    expect((await blob(id, { method: "PUT", token: phoneToken, to: macId, body: Buffer.from("sealed image BYTES") })).status).toBe(200);
    expect((await blob(id, { method: "PUT", token: phoneToken, to: macId, body: sealed })).status).toBe(200);
    expect((await blob(id, { method: "PUT", token: macToken, to: phoneId, body: sealed })).status).toBe(409);
    expect((await blob("short", { method: "PUT", token: phoneToken, to: macId, body: sealed })).status).toBe(400);

    const taken = await blob(id, { token: macToken });
    expect(taken.status).toBe(200);
    expect(Buffer.from(await taken.arrayBuffer())).toEqual(sealed);

    const { token: eve } = await signIn("eve@example.com");
    const eveDevice = await call("/v1/devices", { token: eve, body: { name: "Eve's Mac", platform: "mac", publicKey: key("f") } });
    const eveId = eveDevice.json.device.id as string;
    expect((await blob(id, { token: eve })).status).toBe(404);
    expect((await blob("img-to-someone-else", { method: "PUT", token: phoneToken, to: eveId, body: sealed })).status).toBe(404);
    // Deleting someone else's does nothing.
    await blob(id, { method: "DELETE", token: eve });
    expect((await blob(id, { token: macToken })).status).toBe(200);

    expect((await blob(id, { method: "DELETE", token: macToken })).status).toBe(200);
    expect((await blob(id, { token: macToken })).status).toBe(404);

    const tooBig = Buffer.alloc(11 * 1024 * 1024);
    expect((await blob("img-too-big-0123456", { method: "PUT", token: phoneToken, to: macId, body: tooBig })).status).toBe(413);
    // Refused before the body is read.
    const anonymous = await fetch(`${base}/v1/blobs/img-anonymous-0123`, {
      method: "PUT",
      headers: { "content-type": "application/octet-stream", "duolo-to": macId },
      body: sealed,
    });
    expect(anonymous.status).toBe(401);
  });

  it("keeps a user's sealed images within the quota, even when they come at once", async () => {
    const instance = await startInstance({ blobQuotaBytes: 250 });
    const http = instance.ws.replace(/^ws:/, "http:");
    const put = (id: string, body: Buffer) =>
      fetch(`${http}/v1/blobs/${id}`, {
        method: "PUT",
        headers: { authorization: `Bearer ${phoneToken}`, "content-type": "application/octet-stream", "duolo-to": macId },
        body,
      }).then((r) => r.status);
    try {
      const ids = Array.from({ length: 5 }, (_, i) => `img-quota-000000${i}`);
      const statuses = await Promise.all(ids.map((id) => put(id, Buffer.alloc(100, 1))));
      expect(statuses.filter((s) => s === 200)).toHaveLength(2);
      expect(statuses.filter((s) => s === 413)).toHaveLength(3);
      // A retry of one that made it is still fine at the edge of the quota: it isn't counted again.
      const kept = ids[statuses.indexOf(200)];
      expect(await put(kept, Buffer.alloc(100, 1))).toBe(200);
      for (const id of ids) {
        await fetch(`${http}/v1/blobs/${id}`, { method: "DELETE", headers: { authorization: `Bearer ${macToken}` } });
      }
    } finally {
      await instance.close();
    }
  });

  it("keeps messages sent right after connecting, before the server has checked who it is", async () => {
    const mac = new Client(macToken, wsBase, { type: "send", to: phoneId, id: "early-1", body: "early" });
    await mac.waitFor((m) => m.type === "sent" && m.id === "early-1", "sent");
    const phone = new Client(phoneToken, wsBase, { type: "ping" });
    await phone.waitFor((m) => m.type === "pong", "pong");
    await phone.waitFor((m) => m.type === "message" && m.id === "early-1", "early message");
    phone.send({ type: "ack", ids: ["early-1"] });
    await phone.closeAndWait();
    await mac.closeAndWait();
  });

  it("relays between devices connected to different instances", async () => {
    const mac = new Client(macToken, wsBase);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    const phone = new Client(phoneToken, wsOther);
    const hello = await phone.waitFor((m) => m.type === "hello", "phone hello");
    // The computer on the other instance is online, as the phone is told on arriving.
    expect((hello.peers as { id: string; online: boolean }[]).find((p) => p.id === macId)).toMatchObject({ online: true });
    await mac.waitFor((m) => m.type === "presence" && m.device === phoneId && m.online === true, "phone online elsewhere");
    const pushPhone = () => call("/v1/push", { token: macToken, body: { to: phoneId, id: "notice", body: "sealed" } });
    await call("/v1/devices/me/push", { method: "PUT", token: phoneToken, body: { kind: "apns", token: "test" } });
    expect((await pushPhone()).json).toEqual({ sent: false });
    mac.send({ type: "send", to: phoneId, id: "x1", body: "across" });
    const got = await phone.waitFor((m) => m.type === "message" && m.id === "x1", "message across instances");
    expect(got).toMatchObject({ from: macId, body: "across" });
    phone.send({ type: "ack", ids: ["x1"] });

    // 手机换到另一台实例上：旧连接断开，但不算离线。
    const moved = new Client(phoneToken, wsBase);
    await moved.waitFor((m) => m.type === "hello", "phone hello again");
    for (let i = 0; i < 100 && phone.closed === null; i++) await new Promise((r) => setTimeout(r, 20));
    expect(phone.closed).toBe(4000);
    await new Promise((r) => setTimeout(r, 200));
    const last = mac.received.filter((m) => m.type === "presence" && m.device === phoneId).at(-1);
    expect(last).toMatchObject({ online: true });
    await moved.closeAndWait();
    await expect.poll(async () => (await pushPhone()).json.sent).toBe(true);
    await call("/v1/devices/me/push", { method: "DELETE", token: phoneToken });
    await mac.closeAndWait();
  });

  it("tells the user's other devices, on any instance, that a device was removed", async () => {
    const pairing = await call("/v1/pairings", { token: macToken, method: "POST" });
    const claim = await call("/v1/pairings/claim", {
      body: { code: pairing.json.code, device: { name: "iPhone 2", platform: "ios", publicKey: key("q") } },
    });
    const otherId = claim.json.device.id;
    const mac = new Client(macToken, wsOther);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    const phone = new Client(phoneToken, wsBase);
    await phone.waitFor((m) => m.type === "hello", "phone hello");

    // The phone signs out: it removes itself.
    const res = await call(`/v1/devices/${otherId}`, { token: claim.json.token, method: "DELETE" });
    expect(res.json).toEqual({ ok: true });
    expect(await mac.waitFor((m) => m.type === "removed", "removed elsewhere")).toEqual({ type: "removed", device: otherId });
    expect(await phone.waitFor((m) => m.type === "removed", "removed here")).toEqual({ type: "removed", device: otherId });
    await phone.closeAndWait();
    await mac.closeAndWait();
  });

  it("says a device is gone when the instance it was on closes", async () => {
    const mac = new Client(macToken, wsBase);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    const late = await startInstance();
    const phone = new Client(phoneToken, late.ws);
    await phone.waitFor((m) => m.type === "hello", "phone hello");
    await mac.waitFor((m) => m.type === "presence" && m.device === phoneId && m.online === true, "phone online elsewhere");
    await late.close();
    await mac.waitFor((m) => m.type === "presence" && m.device === phoneId && m.online === false, "phone gone with its instance");
    // Arriving on the other instance, the computer is told so too.
    const again = new Client(macToken, wsOther);
    const hello = await again.waitFor((m) => m.type === "hello", "mac hello again");
    expect((hello.peers as { id: string; online: boolean }[]).find((p) => p.id === phoneId)).toMatchObject({ online: false });
    await again.closeAndWait();
    await mac.closeAndWait();
  });

  it("forgets a device of an instance that went away without a word", async () => {
    const quick = await startInstance({ presenceMs: 100 });
    const mac = new Client(macToken, quick.ws);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    const { rows } = await db.query<{ user_id: string }>("select user_id from device where id = $1", [macId]);
    // An instance that crashed: it said a device of the user's came, and nothing since.
    const ghost = { from: "crashed", event: { kind: "presence", user: rows[0].user_id, device: "ghost-device", online: true, instance: "crashed" } };
    await db.query("select pg_notify('duolo_relay', $1)", [JSON.stringify(ghost)]);
    await mac.waitFor((m) => m.type === "presence" && m.device === "ghost-device" && m.online === true, "ghost online");
    await mac.waitFor((m) => m.type === "presence" && m.device === "ghost-device" && m.online === false, "ghost forgotten");
    await mac.closeAndWait();
    await quick.close();
  });

  it("passes transient messages to a device on another instance, even one that started later", async () => {
    const mac = new Client(macToken, wsBase);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    const phone = new Client(phoneToken, wsOther);
    await phone.waitFor((m) => m.type === "hello", "phone hello");
    await mac.waitFor((m) => m.type === "presence" && m.device === phoneId && m.online === true, "phone online elsewhere");
    mac.send({ type: "send", to: phoneId, id: "tx1", body: "page", transient: true });
    const got = await phone.waitFor((m) => m.type === "message" && m.id === "tx1", "transient across instances");
    expect(got).toMatchObject({ from: macId, body: "page", transient: true });
    await phone.closeAndWait();

    // 新起的实例不知道之前连上的电脑：开始监听时点名，电脑那台重新报一遍。
    const late = await startInstance();
    await new Promise((r) => setTimeout(r, 500));
    const moved = new Client(phoneToken, late.ws);
    const lateHello = await moved.waitFor((m) => m.type === "hello", "phone hello on the new instance");
    expect((lateHello.peers as { id: string; online: boolean }[]).find((p) => p.id === macId)).toMatchObject({ online: true });
    moved.send({ type: "send", to: macId, id: "tx2", body: "request", transient: true });
    const request = await mac.waitFor((m) => m.type === "message" && m.id === "tx2", "transient to the computer");
    expect(request).toMatchObject({ from: phoneId, transient: true });
    expect(moved.received.some((m) => m.type === "error" && m.id === "tx2")).toBe(false);
    await moved.closeAndWait();
    await late.close();
    await mac.closeAndWait();
  });

  it("delivers a long backlog in batches as they are acknowledged", async () => {
    const mac = new Client(macToken);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    const total = 620;
    for (let i = 0; i < total; i++) mac.send({ type: "send", to: phoneId, id: `b${i}`, body: "x" });
    await mac.waitFor((m) => m.type === "sent" && m.id === `b${total - 1}`, "all stored");
    const phone = new Client(phoneToken);
    const seen = new Set<string>();
    for (let round = 0; round < 50 && seen.size < total; round++) {
      await new Promise((r) => setTimeout(r, 50));
      const fresh = phone.received.filter((m) => m.type === "message" && !seen.has(m.id as string)).map((m) => m.id as string);
      fresh.forEach((id) => seen.add(id));
      if (fresh.length) phone.send({ type: "ack", ids: fresh });
    }
    expect(seen.size).toBe(total);
    await phone.closeAndWait();
    await mac.closeAndWait();
  });

  it("refuses to store more once a device's mailbox is full", async () => {
    const db = new pg.Client({ connectionString: ADMIN_URL.replace(/\/[^/]*$/, `/${dbName}`) });
    await db.connect();
    await db.query(
      "insert into mailbox (to_device, id, from_device, body) select $1, 'fill-' || n, $2, 'x' from generate_series(1, 10000) n",
      [phoneId, macId],
    );
    const mac = new Client(macToken);
    await mac.waitFor((m) => m.type === "hello", "mac hello");
    // The mailbox is counted once every 100 messages while it has room: one of the next 100 finds it full.
    for (let n = 0; n < 100; n++) mac.send({ type: "send", to: phoneId, id: `over-${n}`, body: "x" });
    await mac.waitFor((m) => m.type === "error" && m.code === "mailboxFull", "mailbox full");
    await db.query("delete from mailbox where to_device = $1", [phoneId]);
    mac.send({ type: "send", to: phoneId, id: "room", body: "x" });
    await mac.waitFor((m) => m.type === "sent" && m.id === "room", "stored again");
    await db.query("delete from mailbox where to_device = $1", [phoneId]);
    await db.end();
    await mac.closeAndWait();
  });

  it("does not let a phone act as a computer or unlink the computer", async () => {
    // 平台登记以后改不了：手机重新登记成电脑，也生成不了配对码。
    await call("/v1/devices", { token: phoneToken, body: { name: "iPhone", platform: "mac", publicKey: key("p") } });
    const pairing = await call("/v1/pairings", { token: phoneToken, method: "POST" });
    expect(pairing).toEqual({ status: 403, json: { error: "desktopOnly" } });
    const unlink = await call(`/v1/devices/${macId}`, { token: phoneToken, method: "DELETE" });
    expect(unlink).toEqual({ status: 403, json: { error: "desktopOnly" } });
  });

  it("pairs multiple concurrent remote desktop clients with isolated visibility and transient-only relay access", async () => {
    // Generate two concurrent client invite codes (`userA` and `userB`) without invalidating the first, and ensure
    // phone pairing codes cannot be consumed via `claim-client` (nor client codes via phone `claim`).
    const phonePair = await call("/v1/pairings", { token: macToken, method: "POST" });
    expect(phonePair.status).toBe(200);
    expect(
      (
        await call("/v1/pairings/claim-client", {
          body: { code: phonePair.json.code, device: { name: "Wrong Kind", publicKey: key("wk") } },
        })
      ).status,
    ).toBe(404);

    const pairA = await call("/v1/pairings/client", { token: macToken, method: "POST" });
    const pairB = await call("/v1/pairings/client", { token: macToken, method: "POST" });
    expect(pairA.status).toBe(200);
    expect(pairB.status).toBe(200);
    expect(pairA.json.code).not.toBe(pairB.json.code);

    // Phone `claim` cannot consume a client invite code.
    expect(
      (
        await call("/v1/pairings/claim", {
          body: { code: pairA.json.code, device: { name: "Phone", platform: "ios", publicKey: key("ph") } },
        })
      ).status,
    ).toBe(404);

    // Both `pairA` and `pairB` remain valid and claimable concurrently!
    const claimedA = await call("/v1/pairings/claim-client", {
      body: { code: pairA.json.code, device: { name: "User A Mac", publicKey: key("clientA") } },
    });
    const claimedB = await call("/v1/pairings/claim-client", {
      body: { code: pairB.json.code, device: { name: "User B Linux", publicKey: key("clientB") } },
    });
    expect(claimedA.status).toBe(200);
    expect(claimedB.status).toBe(200);
    expect(claimedA.json.device.platform).toBe("client");
    expect(claimedA.json.desktop.id).toBe(macId);

    const clientTokenA = claimedA.json.token as string;
    const clientIdA = claimedA.json.device.id as string;
    const clientTokenB = claimedB.json.token as string;
    const clientIdB = claimedB.json.device.id as string;

    // A claimed remote client cannot create pairings, re-register as a desktop, upload blobs, unlink the host,
    // enumerate sibling session tokens via better-auth, delete the host user, or read/delete account state.
    expect((await call("/v1/pairings", { token: clientTokenA, method: "POST" })).status).toBe(403);
    expect((await call("/v1/pairings/client", { token: clientTokenA, method: "POST" })).status).toBe(403);
    expect(
      (await call("/v1/devices", { token: clientTokenA, body: { name: "Escalate", platform: "mac", publicKey: key("e") } }))
        .status,
    ).toBe(403);
    expect((await call(`/v1/devices/${macId}`, { token: clientTokenA, method: "DELETE" })).status).toBe(403);
    expect((await call("/v1/auth/get-session", { token: clientTokenA })).status).toBe(403);
    expect((await call("/v1/auth/list-sessions", { token: clientTokenA })).status).toBe(403);
    expect((await call("/v1/auth/delete-anonymous-user", { token: clientTokenA, method: "POST", body: {} })).status).toBe(403);
    expect((await call("/v1/account", { token: clientTokenA })).status).toBe(403);
    expect((await call("/v1/account", { token: clientTokenA, method: "DELETE" })).status).toBe(403);
    expect((await call("/v1/account/sign-out", { token: clientTokenA, method: "POST" })).status).toBe(403);
    // Device-bound host tokens also cannot enumerate sibling session bearer tokens via `/v1/auth/list-sessions`.
    expect((await call("/v1/auth/list-sessions", { token: macToken })).status).toBe(403);

    // Client A only sees itself and the host computer in GET /v1/devices — never Client B or phones!
    const listedForA = await call("/v1/devices", { token: clientTokenA });
    expect(listedForA.status).toBe(200);
    const idsSeenByA = (listedForA.json.devices as { id: string }[]).map((d) => d.id).sort();
    expect(idsSeenByA).toEqual([clientIdA, macId].sort());

    // Host and remote client exchange transient frames over /v1/connect, while persistent mailbox frames and
    // client-to-client sends are rejected.
    const hostWs = new Client(macToken);
    const clientWsA = new Client(clientTokenA);
    const clientWsB = new Client(clientTokenB);
    await hostWs.waitFor((m) => m.type === "hello", "host hello");
    const helloA = await clientWsA.waitFor((m) => m.type === "hello", "clientA hello");
    await clientWsB.waitFor((m) => m.type === "hello", "clientB hello");
    expect((helloA.peers as { id: string }[]).map((p) => p.id)).toEqual([macId]);

    // Non-transient send from a client is rejected (`badRequest`).
    clientWsA.send({ type: "send", to: macId, id: "non-transient", body: "blocked" });
    await clientWsA.waitFor((m) => m.type === "error" && m.id === "non-transient" && m.code === "badRequest", "reject persistent");

    // Client-to-client send is rejected (`unknownDevice`).
    clientWsA.send({ type: "send", to: clientIdB, id: "lateral", body: "blocked", transient: true });
    await clientWsA.waitFor((m) => m.type === "error" && m.id === "lateral" && m.code === "unknownDevice", "reject lateral");

    clientWsA.send({ type: "send", to: macId, id: "rpc-1", body: "opaque-req", transient: true });
    const req = await hostWs.waitFor((m) => m.type === "message" && m.id === "rpc-1", "host receives rpc-1");
    expect(req.from).toBe(clientIdA);
    expect(req.body).toBe("opaque-req");

    hostWs.send({ type: "send", to: clientIdA, id: "rpc-2", body: "opaque-resp", transient: true });
    const resp = await clientWsA.waitFor((m) => m.type === "message" && m.id === "rpc-2", "client receives rpc-2");
    expect(resp.from).toBe(macId);
    expect(resp.body).toBe("opaque-resp");

    // Host revokes both remote clients.
    expect((await call(`/v1/devices/${clientIdA}`, { token: macToken, method: "DELETE" })).status).toBe(200);
    expect((await call(`/v1/devices/${clientIdB}`, { token: macToken, method: "DELETE" })).status).toBe(200);
    await hostWs.closeAndWait();
    await clientWsA.closeAndWait();
    await clientWsB.closeAndWait();
  });

  it("limits how often pairing codes can be guessed", async () => {
    const guess = () =>
      call("/v1/pairings/claim", { body: { code: "AAAAAAAA", device: { name: "x", platform: "ios", publicKey: key("g") } } });
    let last = await guess();
    for (let i = 0; i < 40 && last.status !== 429; i++) last = await guess();
    expect(last).toEqual({ status: 429, json: { error: "rateLimited" } });
  });

  it("keeps tokens out of the logs", () => {
    expect(redactUrl("/v1/auth/callback/github?code=secret&state=value")).toBe("/v1/auth/callback/github");
    expect(redactUrl("/v1/account/native/begin?challenge=value")).toBe("/v1/account/native/begin");
    expect(redactUrl("/v1/connect?token=secret&x=1")).toBe("/v1/connect");
    expect(redactUrl("/v1/voice?a=1&TOKEN=s")).toBe("/v1/voice");
  });

  it("unlinking a device signs it out and disconnects it", async () => {
    const phone = new Client(phoneToken);
    await phone.waitFor((m) => m.type === "hello", "phone hello");
    const res = await call(`/v1/devices/${phoneId}`, { token: macToken, method: "DELETE" });
    expect(res.json).toEqual({ ok: true });
    for (let i = 0; i < 100 && phone.closed === null; i++) await new Promise((r) => setTimeout(r, 20));
    expect(phone.closed).toBe(4401);
    expect((await call("/v1/devices", { token: phoneToken })).status).toBe(401);
  });
});
