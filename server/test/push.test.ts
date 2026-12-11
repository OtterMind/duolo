// 推送通知：APNs、FCM 的请求格式（对着本机的假服务器），以及接口（真的 PostgreSQL，发推送那一步用假的发送器）。

import { generateKeyPairSync, randomUUID, verify, type KeyObject } from "node:crypto";
import { createServer } from "node:http";
import http2 from "node:http2";
import type { AddressInfo } from "node:net";

import pg from "pg";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import WebSocket from "ws";

import { authOptions, createAuth } from "../src/auth.js";
import { buildApp } from "../src/app.js";
import { loadConfig } from "../src/config.js";
import { migrate } from "../src/db.js";
import { MemoryMailer } from "../src/mailer.js";
import {
  ApnsSender,
  createPushSender,
  FcmSender,
  pushConfigFromEnv,
  RateLimiter,
  signJwt,
  type PushMessage,
  type PushOptions,
  type PushResult,
  type PushSender,
  type PushTarget,
} from "../src/push.js";

process.env.NODE_ENV = "test";

/** 验 JWT 的签名，返回内容。 */
function readJwt(jwt: string, key: KeyObject, algorithm: "ES256" | "RS256") {
  const [header, claims, signature] = jwt.split(".");
  const ok = verify(
    "sha256",
    Buffer.from(`${header}.${claims}`),
    algorithm === "ES256" ? { key, dsaEncoding: "ieee-p1363" } : key,
    Buffer.from(signature, "base64url"),
  );
  expect(ok).toBe(true);
  return {
    header: JSON.parse(Buffer.from(header, "base64url").toString()),
    claims: JSON.parse(Buffer.from(claims, "base64url").toString()),
  };
}

const message: PushMessage = { id: "m-1", from: "desktop-1", body: "c2VhbGVk" };

describe("push config", () => {
  it("reads credentials from the environment and skips what is missing", () => {
    expect(pushConfigFromEnv({})).toEqual({ apns: null, fcm: null });
    const config = pushConfigFromEnv({
      APNS_KEY_P8: "-----BEGIN PRIVATE KEY-----\\nabc\\n-----END PRIVATE KEY-----",
      APNS_KEY_ID: "KEY123",
      APNS_TEAM_ID: "TEAM123",
      APNS_TOPIC: "io.duolo.app",
    });
    expect(config.apns?.key).toBe("-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----");
    expect(pushConfigFromEnv({ APNS_KEY_P8: "x", APNS_KEY_ID: "k" }).apns).toBeNull();
  });

  it("goes without a kind whose credentials can't be used, instead of not starting", async () => {
    const broken = createPushSender({
      apns: { key: "-----BEGIN PRIVATE KEY-----\nnot a key\n-----END PRIVATE KEY-----", keyId: "K", teamId: "T", topic: "io.duolo.app" },
      fcm: "{ not json",
    });
    const message = { id: "m1", from: "mac", body: "sealed" };
    expect(await broken.send({ kind: "apns", token: "t", sandbox: false, locale: null }, message)).toBe("unavailable");
    expect(await broken.send({ kind: "fcm", token: "t", sandbox: false, locale: null }, message)).toBe("unavailable");
  });

  it("limits each key within the window", () => {
    const limit = new RateLimiter(2, 1000);
    expect([limit.allow("a", 0), limit.allow("a", 10), limit.allow("a", 20), limit.allow("b", 20)]).toEqual([true, true, false, true]);
    expect(limit.allow("a", 1005)).toBe(true);
  });
});

describe("APNs", () => {
  const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const requests: { headers: http2.IncomingHttpHeaders; body: any }[] = [];
  /** 按令牌决定怎么回答。 */
  const answers: Record<string, [number, object?]> = {
    good: [200],
    flaky: [200],
    gone: [410, { reason: "Unregistered" }],
    bad: [400, { reason: "BadDeviceToken" }],
    busy: [503, { reason: "ServiceUnavailable" }],
  };
  const server = http2.createServer();
  // The first push to "flaky" finds its connection gone.
  let flaky = 0;
  server.on("stream", (stream, headers) => {
    let body = "";
    stream.setEncoding("utf8");
    stream.on("data", (c: string) => (body += c));
    stream.on("end", () => {
      requests.push({ headers, body: JSON.parse(body) });
      const token = String(headers[":path"]).split("/").pop()!;
      if (token === "flaky" && flaky++ === 0) return stream.session?.socket.destroy();
      // Taken, but answered too late.
      if (token === "slow") return;
      const [status, reply] = answers[token] ?? [400, { reason: "BadDeviceToken" }];
      stream.respond({ ":status": status, "content-type": "application/json" });
      stream.end(reply ? JSON.stringify(reply) : "");
    });
  });
  let sender: ApnsSender;

  beforeAll(async () => {
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const key = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
    sender = new ApnsSender({ key, keyId: "KEY123", teamId: "TEAM123", topic: "io.duolo.app" }, { production: origin, sandbox: origin });
  });
  afterAll(() => {
    sender.close();
    server.close();
  });

  const target = (token: string): PushTarget => ({ kind: "apns", token, sandbox: false, locale: "zh-CN" });

  it("sends an encrypted alert the extension can rewrite, signed with the team's key", async () => {
    expect(await sender.send(target("good"), message)).toBe("sent");
    const { headers, body } = requests.at(-1)!;
    expect(headers[":path"]).toBe("/3/device/good");
    expect(headers["apns-topic"]).toBe("io.duolo.app");
    expect(headers["apns-push-type"]).toBe("alert");
    const jwt = readJwt(String(headers.authorization).replace(/^bearer /, ""), publicKey, "ES256");
    expect(jwt.header).toMatchObject({ alg: "ES256", kid: "KEY123" });
    expect(jwt.claims.iss).toBe("TEAM123");
    expect(body.aps["mutable-content"]).toBe(1);
    // 解不开时显示的通用文案，按手机的语言。
    expect(body.aps.alert.body).toBe("有任务更新了，打开 Duolo 查看。");
    expect(body.duolo).toEqual(message);
  });

  it("keeps only the newest push of a task when asked to", async () => {
    expect(await sender.send(target("good"), message, { collapse: "Zm9vYmFyYmF6cXV4cXV1eA" })).toBe("sent");
    expect(requests.at(-1)!.headers["apns-collapse-id"]).toBe("Zm9vYmFyYmF6cXV4cXV1eA");
    expect(await sender.send(target("good"), message)).toBe("sent");
    expect(requests.at(-1)!.headers["apns-collapse-id"]).toBeUndefined();
  });

  it("sends again on a new connection when the kept one was dropped while idle", async () => {
    expect(await sender.send(target("good"), message)).toBe("sent");
    const before = requests.length;
    expect(await sender.send(target("flaky"), message)).toBe("sent");
    expect(requests.length - before).toBe(2);
  });

  it("doesn't send again a push that timed out: APNs may have taken it", async () => {
    const origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const key = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
    const impatient = new ApnsSender(
      { key, keyId: "KEY123", teamId: "TEAM123", topic: "io.duolo.app" },
      { production: origin, sandbox: origin },
      200,
    );
    expect(await impatient.send(target("good"), message)).toBe("sent");
    const before = requests.length;
    await expect(impatient.send(target("slow"), message)).rejects.toThrow();
    expect(requests.length - before).toBe(1);
    impatient.close();
  });

  it("reports dead tokens so the server can forget them", async () => {
    expect(await sender.send(target("gone"), message)).toBe("invalidToken");
    expect(await sender.send(target("bad"), message)).toBe("invalidToken");
    expect(await sender.send(target("busy"), message)).toBe("failed");
  });
});

describe("FCM", () => {
  const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const sent: { auth: string; body: any }[] = [];
  let assertions = 0;
  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      res.setHeader("content-type", "application/json");
      if (req.url === "/token") {
        const assertion = new URLSearchParams(body).get("assertion")!;
        const jwt = readJwt(assertion, publicKey, "RS256");
        expect(jwt.claims).toMatchObject({ iss: "push@duolo-test.iam.gserviceaccount.com", scope: "https://www.googleapis.com/auth/firebase.messaging" });
        assertions++;
        return res.end(JSON.stringify({ access_token: "access-1", expires_in: 3600 }));
      }
      expect(req.url).toBe("/v1/projects/duolo-test/messages:send");
      const json = JSON.parse(body);
      sent.push({ auth: req.headers.authorization ?? "", body: json });
      if (json.message.token === "gone") {
        res.statusCode = 404;
        return res.end(JSON.stringify({ error: { status: "NOT_FOUND", details: [{ errorCode: "UNREGISTERED" }] } }));
      }
      res.end(JSON.stringify({ name: "projects/duolo-test/messages/1" }));
    });
  });
  let sender: FcmSender;

  beforeAll(async () => {
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const account = {
      type: "service_account",
      project_id: "duolo-test",
      client_email: "push@duolo-test.iam.gserviceaccount.com",
      private_key: privateKey.export({ type: "pkcs8", format: "pem" }).toString(),
      token_uri: `${base}/token`,
    };
    sender = new FcmSender(JSON.stringify(account), base);
  });
  afterAll(() => server.close());

  const target = (token: string): PushTarget => ({ kind: "fcm", token, sandbox: false, locale: null });

  it("sends a data-only message and reuses the access token", async () => {
    expect(await sender.send(target("phone-token"), message)).toBe("sent");
    expect(await sender.send(target("phone-token"), message)).toBe("sent");
    expect(assertions).toBe(1);
    expect(sent[0].auth).toBe("Bearer access-1");
    expect(sent[0].body.message).toMatchObject({ token: "phone-token", data: message, android: { priority: "HIGH" } });
    expect(sent[0].body.message.notification).toBeUndefined();
  });

  it("reports unregistered tokens", async () => {
    expect(await sender.send(target("gone"), message)).toBe("invalidToken");
  });
});

// ---- 接口 ----

const ADMIN_URL = process.env.TEST_DATABASE_URL ?? "postgres://duolo:duolo@localhost:54329/duolo";
const dbName = `duolo_test_${randomUUID().replace(/-/g, "").slice(0, 12)}`;

/** 假的发送器：记下要发的，按令牌决定结果。 */
class FakeSender implements PushSender {
  readonly sent: { target: PushTarget; message: PushMessage; options?: PushOptions }[] = [];
  async send(target: PushTarget, message: PushMessage, options?: PushOptions): Promise<PushResult> {
    this.sent.push({ target, message, ...(options?.collapse ? { options } : {}) });
    return target.token === "dead" ? "invalidToken" : "sent";
  }
}

describe("push API", () => {
  const fake = new FakeSender();
  const mailer = new MemoryMailer();
  let base = "";
  let wsBase = "";
  let close: () => Promise<void>;
  let macToken = "";
  let phoneToken = "";
  let macId = "";
  let phoneId = "";

  async function call(path: string, init: { method?: string; body?: unknown; token?: string } = {}) {
    const headers: Record<string, string> = { "content-type": "application/json" };
    if (init.token) headers.authorization = `Bearer ${init.token}`;
    const res = await fetch(base + path, {
      method: init.method ?? (init.body ? "POST" : "GET"),
      headers,
      body: init.body ? JSON.stringify(init.body) : undefined,
    });
    const text = await res.text();
    return { status: res.status, json: text ? JSON.parse(text) : null };
  }

  const key = (c: string) => Buffer.alloc(32, c).toString("base64");

  beforeAll(async () => {
    const admin = new pg.Client({ connectionString: ADMIN_URL });
    await admin.connect();
    await admin.query(`create database ${dbName}`);
    await admin.end();
    const databaseUrl = ADMIN_URL.replace(/\/[^/]*$/, `/${dbName}`);
    const pool = new pg.Pool({ connectionString: databaseUrl });
    const config = { ...loadConfig({ NODE_ENV: "test" }), databaseUrl, publicUrl: "http://localhost" };
    await migrate(pool, authOptions(config, pool, mailer));
    const app = await buildApp({ config, pool, auth: createAuth(config, pool, mailer), push: fake });
    await app.listen({ port: 0, host: "127.0.0.1" });
    const { port } = app.server.address() as AddressInfo;
    base = `http://127.0.0.1:${port}`;
    wsBase = `ws://127.0.0.1:${port}`;
    close = async () => {
      await app.close();
      await pool.end();
      const admin = new pg.Client({ connectionString: ADMIN_URL });
      await admin.connect();
      await admin.query(`drop database if exists ${dbName} with (force)`);
      await admin.end();
    };

    // 电脑匿名登录、登记，手机扫码配对。
    const signedIn = await call("/v1/auth/sign-in/anonymous", { body: {} });
    macToken = signedIn.json.token;
    macId = (await call("/v1/devices", { token: macToken, body: { name: "MacBook", platform: "mac", publicKey: key("m") } })).json.device.id;
    const pairing = await call("/v1/pairings", { token: macToken, method: "POST" });
    const claim = await call("/v1/pairings/claim", {
      body: { code: pairing.json.code, device: { name: "iPhone", platform: "ios", publicKey: key("p") } },
    });
    phoneToken = claim.json.token;
    phoneId = claim.json.device.id;
  });
  afterAll(async () => close?.());

  const push = (id: string, token = macToken, to = phoneId) => call("/v1/push", { token, body: { to, id, body: "c2VhbGVk" } });

  it("does nothing until the phone reports a token", async () => {
    expect(await push("n-0")).toEqual({ status: 200, json: { sent: false } });
    expect(fake.sent).toHaveLength(0);
  });

  it("pushes the sealed body to the phone with its token, environment and language", async () => {
    const reported = await call("/v1/devices/me/push", {
      method: "PUT",
      token: phoneToken,
      body: { kind: "apns", token: "apns-token", sandbox: true, locale: "ja" },
    });
    expect(reported.json).toEqual({ ok: true });
    expect(await push("n-1")).toEqual({ status: 200, json: { sent: true } });
    expect(fake.sent.at(-1)).toEqual({
      target: { kind: "apns", token: "apns-token", sandbox: true, locale: "ja" },
      message: { id: "n-1", from: macId, body: "c2VhbGVk" },
    });
  });

  it("skips phones that are open right now", async () => {
    const socket = new WebSocket(`${wsBase}/v1/connect`, { headers: { authorization: `Bearer ${phoneToken}` } });
    await new Promise((resolve) => socket.once("message", resolve));
    const before = fake.sent.length;
    expect((await push("n-2")).json).toEqual({ sent: false });
    expect(fake.sent).toHaveLength(before);
    socket.close();
    await new Promise((resolve) => socket.once("close", resolve));
    await new Promise((r) => setTimeout(r, 50));
  });

  it("passes the collapse id on, and refuses one APNs can't take", async () => {
    const sent = await call("/v1/push", { token: macToken, body: { to: phoneId, id: "n-c1", body: "c2VhbGVk", collapse: "abc_-123" } });
    expect(sent.json).toEqual({ sent: true });
    expect(fake.sent.at(-1)?.options).toEqual({ collapse: "abc_-123" });
    const bad = await call("/v1/push", { token: macToken, body: { to: phoneId, id: "n-c2", body: "c2VhbGVk", collapse: "x".repeat(65) } });
    expect(bad.status).toBe(400);
  });

  it("only desktops push, only to their own account's phones", async () => {
    expect((await push("n-3", phoneToken, macId)).json).toEqual({ error: "desktopOnly" });
    expect((await push("n-4", macToken, macId)).status).toBe(404);
    const other = (await call("/v1/auth/sign-in/anonymous", { body: {} })).json.token;
    await call("/v1/devices", { token: other, body: { name: "PC", platform: "windows", publicKey: key("w") } });
    expect((await push("n-5", other)).status).toBe(404);
    expect((await call("/v1/push", { token: macToken, body: { to: phoneId, id: "n-6", body: "x".repeat(5000) } })).status).toBe(400);
  });

  it("forgets dead tokens", async () => {
    await call("/v1/devices/me/push", { method: "PUT", token: phoneToken, body: { kind: "fcm", token: "dead" } });
    expect((await push("n-7")).json).toEqual({ sent: false });
    const before = fake.sent.length;
    expect((await push("n-8")).json).toEqual({ sent: false });
    expect(fake.sent).toHaveLength(before);
  });

  it("stops when the phone turns notifications off", async () => {
    await call("/v1/devices/me/push", { method: "PUT", token: phoneToken, body: { kind: "fcm", token: "fcm-token" } });
    expect((await push("n-9")).json).toEqual({ sent: true });
    await call("/v1/devices/me/push", { method: "DELETE", token: phoneToken });
    expect((await push("n-10")).json).toEqual({ sent: false });
  });

  it("rate-limits each computer", async () => {
    let limited = 0;
    for (let i = 0; i < 40; i++) if ((await push(`r-${i}`)).status === 429) limited++;
    expect(limited).toBeGreaterThan(0);
  });
});
