// The HTTP API. Errors go to clients as codes (`{ error: "invalidPairingCode" }`), shown in their own language.
//
//   /v1/auth/*                  better-auth: signing in (see auth.ts)
//   /v1/account/*               Accounts as phones use them: ways to sign in, the browser's sign-in, deleting (see account.ts)
//   POST   /v1/devices          Registers this device (name, platform, encryption public key)
//   GET    /v1/devices          My devices and whether they are online
//   DELETE /v1/devices/:id      Removes a device (its session ends with it)
//   PUT    /v1/devices/me/push  Reports a push token (DELETE: no more pushes)
//   POST   /v1/push             A computer asks to notify a paired phone (encrypted, see push.ts)
//   POST   /v1/pairings         A computer makes a pairing code (for its QR code)
//   POST   /v1/pairings/claim   A phone pairs with the code and gets the computer's public key
//   GET    /v1/connect          WebSocket relay (see relay.ts)
//   GET    /v1/voice            WebSocket voice recognition (see voice.ts), anonymous sessions too
//   GET    /, /privacy, /terms, /support   Public website (see site.ts).

import Fastify, { type FastifyReply, type FastifyRequest } from "fastify";
import websocket from "@fastify/websocket";
import { fromNodeHeaders } from "better-auth/node";
import { z } from "zod";

import { registerAccount } from "./account.js";
import type { Auth } from "./auth.js";
import type { Config } from "./config.js";
import { createPushSender, RateLimiter, type PushSender } from "./push.js";
import { Hub, PgBus, type Bus } from "./relay.js";
import { registerDemo } from "./demo.js";
import { registerSite } from "./site.js";
import { DESKTOP_PLATFORMS, Store, type Device } from "./store.js";
import { bufferMessages, serveVoice } from "./voice.js";
import type { Pool } from "pg";

/** 配对码有效期。 */
const PAIRING_TTL_MS = 10 * 60 * 1000;

/** Per paired phone and computer. Leave headroom for the desktop's five notifications per minute. */
const PUSH_LIMIT = 60;
const PUSH_WINDOW_MS = 10 * 60 * 1000;
/** 推送里的密文最长多少：APNs、FCM 的上限都是 4 KB，还要留出别的字段。 */
const PUSH_MAX_BODY = 2048;

/** 每个地址一小时内最多领多少个匿名身份。正常每台电脑只领一次；防的是刷匿名账号白用语音额度。 */
const ANONYMOUS_LIMIT = 20;
const ANONYMOUS_WINDOW_MS = 60 * 60 * 1000;
/** 每个地址十分钟内最多试多少次配对码。 */
const CLAIM_LIMIT = 30;
const CLAIM_WINDOW_MS = 10 * 60 * 1000;
/** Sign-in codes an address may be sent in an hour, from anywhere: limits mail to someone else's address, and guessing
 * (each code takes 5 tries) with new codes from many addresses. */
const CODE_LIMIT = 5;
const CODE_WINDOW_MS = 60 * 60 * 1000;
/** How many images a device may upload a minute: nine a message, several messages in a row. */
const BLOB_LIMIT = 60;
const BLOB_WINDOW_MS = 60 * 1000;
/** Image ids: random base64url, as the clients make them (`Image::valid_id` in duolo-core). */
const BLOB_ID = /^[A-Za-z0-9_-]{16,64}$/;

/** 一个用户同时最多几路语音识别（电脑、手机各说一句也够）。 */
const VOICE_CONCURRENT = 3;

/** Exclude all query parameters, including provider-specific and encoded credentials. */
export function redactUrl(url: string) {
  return url.split(/[?#]/, 1)[0];
}

const DeviceInput = z.object({
  name: z.string().trim().min(1).max(80),
  platform: z.enum(["mac", "windows", "linux", "ios", "android"]),
  publicKey: z.string().min(16).max(200),
});

const ClientDeviceInput = z.object({
  name: z.string().trim().min(1).max(80),
  publicKey: z.string().min(16).max(200),
});

export interface AppDeps {
  config: Config;
  pool: Pool;
  auth: Auth;
  /** 发推送的；不给时按配置建（测试里换成假的）。 */
  push?: PushSender;
  /** 实例之间的通知；不给时用数据库的 LISTEN/NOTIFY。 */
  bus?: Bus;
}

export async function buildApp({
  config,
  pool,
  auth,
  push = createPushSender(config.push),
  bus = new PgBus(config.databaseUrl, pool),
}: AppDeps) {
  const logger =
    process.env.NODE_ENV !== "test" && {
      serializers: {
        req: (req: FastifyRequest) => ({ method: req.method, url: redactUrl(req.url), remoteAddress: req.ip }),
      },
    };
  const app = Fastify({ logger, bodyLimit: 1024 * 1024, trustProxy: config.trustProxy });
  const store = new Store(pool);
  const hub = new Hub(store, config.maxMessageBytes, bus, config.heartbeatMs, config.presenceMs);
  const pushLimit = new RateLimiter(PUSH_LIMIT, PUSH_WINDOW_MS);
  const anonymousLimit = new RateLimiter(ANONYMOUS_LIMIT, ANONYMOUS_WINDOW_MS);
  const claimLimit = new RateLimiter(CLAIM_LIMIT, CLAIM_WINDOW_MS);
  const codeLimit = new RateLimiter(CODE_LIMIT, CODE_WINDOW_MS);
  const blobLimit = new RateLimiter(BLOB_LIMIT, BLOB_WINDOW_MS);
  const voiceSessions = new Map<string, number>();
  await app.register(websocket, { options: { maxPayload: config.maxMessageBytes + 4096 } });

  // 没有请求体的 POST（例如生成配对码）也可能带着 JSON 的 content-type：当作没有内容，不报错。
  app.removeContentTypeParser("application/json");
  app.addContentTypeParser("application/json", { parseAs: "string" }, (_request, body, done) => {
    if (body === "") return done(null, undefined);
    try {
      done(null, JSON.parse(body as string));
    } catch (err) {
      done(Object.assign(err as Error, { statusCode: 400 }), undefined);
    }
  });

  // ---- better-auth ----
  app.route({
    method: ["GET", "POST"],
    url: "/v1/auth/*",
    async handler(request, reply) {
      const url = new URL(request.url, config.publicUrl);
      if (request.headers.authorization || request.headers.cookie) {
        const existing = await sessionOf(request.headers);
        if (existing) {
          const bound = await store.deviceBySession(existing.session.id);
          if (bound?.platform === "client") {
            return reply.status(403).send({ error: "forbidden" });
          }
          if (bound !== null && url.pathname !== "/v1/auth/get-session") {
            return reply.status(403).send({ error: "forbidden" });
          }
        }
      }
      if (request.method === "POST" && url.pathname === "/v1/auth/sign-in/anonymous" && !anonymousLimit.allow(request.ip)) {
        return reply.status(429).send({ error: "rateLimited" });
      }
      if (request.method === "POST" && url.pathname === "/v1/auth/email-otp/send-verification-otp") {
        const email = (request.body as { email?: unknown } | undefined)?.email;
        if (typeof email === "string") {
          const address = email.trim().toLowerCase();
          if (!codeLimit.allow(address)) {
            return reply.header("Retry-After", codeLimit.retryAfter(address)).status(429).send({ error: "tooManyCodes" });
          }
        }
      }
      const body = request.body === undefined ? undefined : JSON.stringify(request.body);
      const response = await auth.handler(
        new Request(url, { method: request.method, headers: fromNodeHeaders(request.headers), body }),
      );
      reply.status(response.status);
      response.headers.forEach((value, key) => reply.header(key, value));
      return reply.send(response.body ? await response.text() : null);
    },
  });

  /** 当前请求的登录会话；没有登录时为 null。 */
  async function sessionOf(headers: FastifyRequest["headers"]) {
    return auth.api.getSession({ headers: fromNodeHeaders(headers) });
  }

  /** 要求已登录并且登记过设备。 */
  async function requireDevice(request: FastifyRequest, reply: FastifyReply): Promise<Device | null> {
    const session = await sessionOf(request.headers);
    if (!session) {
      reply.status(401).send({ error: "unauthorized" });
      return null;
    }
    const device = await store.deviceBySession(session.session.id);
    if (!device) {
      reply.status(409).send({ error: "deviceNotRegistered" });
      return null;
    }
    return device;
  }

  // Asked every few seconds by the gateway's health checks: not logged, or it would be nearly all of the log.
  app.get("/health", { logLevel: "silent" }, async () => ({ ok: true }));
  registerSite(app, config.publicUrl, registerDemo(app, config.publicUrl));
  const account = registerAccount(app, { config, auth, store, hub });

  // ---- 设备 ----

  app.post("/v1/devices", async (request, reply) => {
    const session = await sessionOf(request.headers);
    if (!session) return reply.status(401).send({ error: "unauthorized" });
    const existing = await store.deviceBySession(session.session.id);
    if (existing?.platform === "client") return reply.status(403).send({ error: "desktopOnly" });
    const input = DeviceInput.safeParse(request.body);
    if (!input.success) return reply.status(400).send({ error: "badRequest" });
    const device = await store.upsertDevice({ userId: session.user.id, sessionId: session.session.id, ...input.data });
    return { device: hub.peerView(device), user: { id: session.user.id, email: session.user.email } };
  });

  app.get("/v1/devices", async (request, reply) => {
    const me = await requireDevice(request, reply);
    if (!me) return;
    const all = await store.devicesOf(me.userId);
    const visible =
      me.platform === "client"
        ? all.filter((d) => d.id === me.id || DESKTOP_PLATFORMS.includes(d.platform))
        : me.platform === "ios" || me.platform === "android"
          ? all.filter((d) => d.platform !== "client")
          : all;
    return { me: me.id, devices: visible.map((d) => ({ ...hub.peerView(d), publicKey: d.publicKey })) };
  });

  app.delete<{ Params: { id: string } }>("/v1/devices/:id", async (request, reply) => {
    const me = await requireDevice(request, reply);
    if (!me) return;
    const target = await store.device(request.params.id);
    if (!target || target.userId !== me.userId) return reply.status(404).send({ error: "notFound" });
    // 手机只能解除自己；解除别的设备（例如电脑）要在电脑上做。拿到配对码的人因此也解不掉你的电脑。
    if (target.id !== me.id && !DESKTOP_PLATFORMS.includes(me.platform)) {
      return reply.status(403).send({ error: "desktopOnly" });
    }
    const ctx = await auth.$context;
    await ctx.internalAdapter.deleteSession(await sessionToken(pool, target.sessionId));
    await store.deleteDevice(target.id);
    hub.disconnect(target.id, target.userId);
    return { ok: true };
  });

  app.put("/v1/devices/me/push", async (request, reply) => {
    const me = await requireDevice(request, reply);
    if (!me) return;
    if (me.platform === "client") return reply.status(403).send({ error: "forbidden" });
    const input = z
      .object({
        kind: z.enum(["apns", "fcm"]),
        token: z.string().min(1).max(4096),
        sandbox: z.boolean().optional(),
        locale: z.string().max(35).optional(),
      })
      .safeParse(request.body);
    if (!input.success) return reply.status(400).send({ error: "badRequest" });
    const { kind, token, sandbox = false, locale = null } = input.data;
    await store.setPushToken(me.id, kind, token, sandbox, locale);
    return { ok: true };
  });

  app.delete("/v1/devices/me/push", async (request, reply) => {
    const me = await requireDevice(request, reply);
    if (!me) return;
    if (me.platform === "client") return reply.status(403).send({ error: "forbidden" });
    await store.clearPushToken(me.id);
    return { ok: true };
  });

  // ---- 推送 ----

  // 电脑端请服务器提醒一台配对的手机。`body` 是加密好的（和转发的消息同一套），这里看不到内容。
  // 手机在线（开着应用）时不推：它已经在界面上看到了。
  app.post("/v1/push", async (request, reply) => {
    const me = await requireDevice(request, reply);
    if (!me) return;
    if (!DESKTOP_PLATFORMS.includes(me.platform)) return reply.status(403).send({ error: "desktopOnly" });
    const input = z
      .object({
        to: z.string().min(1).max(100),
        id: z.string().min(1).max(100),
        body: z.string().min(1).max(PUSH_MAX_BODY),
        // APNs keeps only the newest push with the same one (its limit is 64 bytes); see push.ts `PushOptions`.
        collapse: z.string().regex(/^[A-Za-z0-9_-]{1,64}$/).optional(),
      })
      .safeParse(request.body);
    if (!input.success) return reply.status(400).send({ error: "badRequest" });
    const { to, id, body, collapse } = input.data;
    const target = await store.device(to);
    if (!target || target.userId !== me.userId || DESKTOP_PLATFORMS.includes(target.platform) || target.platform === "client") {
      return reply.status(404).send({ error: "notFound" });
    }
    if (!target.push || hub.isOnline(target.id)) return { sent: false };
    const pair = `${me.id}:${target.id}`;
    if (!pushLimit.allow(pair)) {
      return reply.header("Retry-After", pushLimit.retryAfter(pair)).status(429).send({ error: "rateLimited" });
    }
    const result = await push.send(target.push, { id, from: me.id, body }, { collapse });
    request.log.info({ provider: target.push.kind, result }, "push delivery");
    if (result === "failed") return reply.status(424).send({ error: "server", sent: false });
    // 令牌失效（应用删了、换了手机）：删掉，手机下次打开会上报新的。
    if (result === "invalidToken") await store.clearPushToken(target.id, target.push.token);
    return { sent: result === "sent" };
  });

  // ---- 配对 ----

  app.post("/v1/pairings", async (request, reply) => {
    const me = await requireDevice(request, reply);
    if (!me) return;
    if (!DESKTOP_PLATFORMS.includes(me.platform)) return reply.status(403).send({ error: "desktopOnly" });
    const parsed = z.object({ kind: z.enum(["phone", "client"]).optional() }).safeParse(request.body ?? {});
    if (!parsed.success) return reply.status(400).send({ error: "badRequest" });
    const { code, expiresAt } = await store.createPairing(me.userId, me.id, PAIRING_TTL_MS, parsed.data.kind ?? "phone");
    return { code, expiresAt: expiresAt.toISOString(), server: config.publicUrl };
  });

  app.post("/v1/pairings/client", async (request, reply) => {
    const me = await requireDevice(request, reply);
    if (!me) return;
    if (!DESKTOP_PLATFORMS.includes(me.platform)) return reply.status(403).send({ error: "desktopOnly" });
    const { code, expiresAt } = await store.createPairing(me.userId, me.id, PAIRING_TTL_MS, "client");
    return { code, expiresAt: expiresAt.toISOString(), server: config.publicUrl };
  });

  app.post("/v1/pairings/claim", async (request, reply) => {
    if (!claimLimit.allow(request.ip)) return reply.status(429).send({ error: "rateLimited" });
    const input = z.object({ code: z.string().min(4).max(32), device: DeviceInput }).safeParse(request.body);
    if (!input.success) return reply.status(400).send({ error: "badRequest" });
    if (DESKTOP_PLATFORMS.includes(input.data.device.platform)) return reply.status(400).send({ error: "badRequest" });
    // Signed in, the phone takes the computer into its account; without, it joins the computer's (anonymous) user,
    // where the server allows that.
    const signedIn = await account.signedIn(request.headers);
    if (!signedIn && config.account.required) return reply.status(403).send({ error: "signInRequired" });
    const found = await store.pairing(input.data.code, "phone");
    const desktop = found && (await store.device(found.desktopDeviceId));
    if (!desktop) return reply.status(404).send({ error: "invalidPairingCode" });
    // Checked before the code is used up: the right account can still use it.
    if (signedIn && !(await account.takeIn(desktop.userId, signedIn.user.id))) {
      return reply.status(409).send({ error: "pairingOtherAccount" });
    }
    if (!(await store.consumePairing(input.data.code, "phone"))) return reply.status(404).send({ error: "invalidPairingCode" });
    const userId = signedIn?.user.id ?? desktop.userId;
    // The phone's own session for this computer, apart from the one it signed in with.
    const ctx = await auth.$context;
    const session = await ctx.internalAdapter.createSession(userId, false);
    if (!session) return reply.status(500).send({ error: "internal" });
    const device = await store.upsertDevice({ userId, sessionId: session.id, ...input.data.device });
    return {
      token: session.token,
      device: hub.peerView(device),
      desktop: { ...hub.peerView(desktop), publicKey: desktop.publicKey },
    };
  });

  // Remote desktop client claims a server's one-time pairing code and joins that server's relay namespace as a
  // non-privileged "client" peer (cannot create pairings or remove other devices).
  app.post("/v1/pairings/claim-client", async (request, reply) => {
    if (!claimLimit.allow(request.ip)) return reply.status(429).send({ error: "rateLimited" });
    const input = z.object({ code: z.string().min(4).max(32), device: ClientDeviceInput }).safeParse(request.body);
    if (!input.success) return reply.status(400).send({ error: "badRequest" });
    const found = await store.pairing(input.data.code, "client");
    const desktop = found && (await store.device(found.desktopDeviceId));
    if (!desktop) return reply.status(404).send({ error: "invalidPairingCode" });
    if (!(await store.consumePairing(input.data.code, "client"))) return reply.status(404).send({ error: "invalidPairingCode" });
    const ctx = await auth.$context;
    const session = await ctx.internalAdapter.createSession(desktop.userId, false);
    if (!session) return reply.status(500).send({ error: "internal" });
    const device = await store.upsertDevice({
      userId: desktop.userId,
      sessionId: session.id,
      name: input.data.device.name,
      platform: "client",
      publicKey: input.data.device.publicKey,
    });
    return {
      token: session.token,
      device: hub.peerView(device),
      desktop: { ...hub.peerView(desktop), publicKey: desktop.publicKey },
    };
  });

  // ---- Sealed images (docs/design/attachments.md) ----

  // The body is the image sealed by the sender; the key to open it goes only inside an end-to-end encrypted command.
  app.addContentTypeParser("application/octet-stream", { parseAs: "buffer" }, (_request, body, done) => done(null, body));

  // Who sends and to whom is settled before the body is read: a request that will be refused doesn't get to fill a
  // buffer of up to blobMaxBytes first.
  const uploads = new WeakMap<FastifyRequest, { from: Device; to: Device }>();
  app.put<{ Params: { id: string } }>(
    "/v1/blobs/:id",
    {
      bodyLimit: config.blobMaxBytes,
      onRequest: async (request, reply) => {
        const me = await requireDevice(request, reply);
        if (!me) return reply;
        if (me.platform === "client") return reply.status(403).send({ error: "forbidden" });
        if (!BLOB_ID.test(request.params.id)) return reply.status(400).send({ error: "badRequest" });
        const to = await store.device(String(request.headers["duolo-to"] ?? ""));
        if (!to || to.userId !== me.userId || to.id === me.id || to.platform === "client") {
          return reply.status(404).send({ error: "notFound" });
        }
        if (!blobLimit.allow(me.id)) return reply.status(429).send({ error: "rateLimited" });
        uploads.set(request, { from: me, to });
      },
    },
    async (request, reply) => {
      const upload = uploads.get(request);
      const body = request.body;
      if (!upload) return reply.status(401).send({ error: "unauthorized" });
      if (!Buffer.isBuffer(body) || body.length === 0) return reply.status(400).send({ error: "badRequest" });
      const { from, to } = upload;
      const put = { id: request.params.id, userId: from.userId, from: from.id, to: to.id, body };
      const result = await store.putBlob(put, config.blobQuotaBytes);
      if (result === "quota") return reply.status(413).send({ error: "blobQuotaExceeded" });
      if (result === "exists") return reply.status(409).send({ error: "exists" });
      return { ok: true };
    },
  );

  app.get<{ Params: { id: string } }>("/v1/blobs/:id", async (request, reply) => {
    const me = await requireDevice(request, reply);
    if (!me) return;
    if (me.platform === "client") return reply.status(403).send({ error: "forbidden" });
    const body = BLOB_ID.test(request.params.id) ? await store.blob(request.params.id, me.id) : null;
    if (!body) return reply.status(404).send({ error: "notFound" });
    return reply.type("application/octet-stream").send(body);
  });

  app.delete<{ Params: { id: string } }>("/v1/blobs/:id", async (request, reply) => {
    const me = await requireDevice(request, reply);
    if (!me) return;
    if (me.platform === "client") return reply.status(403).send({ error: "forbidden" });
    if (BLOB_ID.test(request.params.id)) await store.deleteBlob(request.params.id, me.id);
    return { ok: true };
  });

  // ---- 转发 ----

  app.get("/v1/connect", { websocket: true }, async (socket, request) => {
    // 验证身份要等数据库，这期间客户端发来的消息先收着，不能丢。
    const take = bufferMessages(socket);
    // 原生客户端用 Authorization 头；不方便设头的环境可以用 ?token=（日志里会去掉，见 redactUrl）。
    const token = (request.query as { token?: string }).token;
    const headers = token ? { ...request.headers, authorization: `Bearer ${token}` } : request.headers;
    const session = await sessionOf(headers);
    const device = session ? await store.deviceBySession(session.session.id) : null;
    if (!device) return socket.close(4401, session ? "deviceNotRegistered" : "unauthorized");
    await hub.connect(socket, device, take().map(([data]) => data));
  });

  // ---- 语音识别 ----

  app.get("/v1/voice", { websocket: true }, async (socket, request) => {
    const take = bufferMessages(socket);
    const token = (request.query as { token?: string }).token;
    const headers = token ? { ...request.headers, authorization: `Bearer ${token}` } : request.headers;
    const session = await sessionOf(headers);
    if (!session) return socket.close(4401, "unauthorized");
    const voiceDevice = await store.deviceBySession(session.session.id);
    if (voiceDevice?.platform === "client") return socket.close(4401, "forbidden");
    const user = session.user as { id: string; isAnonymous?: boolean | null };
    // 额度在开始时查、结束时记：同时开很多路就能超出去，所以限制同时几路。
    const running = voiceSessions.get(user.id) ?? 0;
    if (running >= VOICE_CONCURRENT) {
      socket.send(JSON.stringify({ type: "error", error: "voiceFailed" }));
      return socket.close(1000);
    }
    voiceSessions.set(user.id, running + 1);
    socket.on("close", () => {
      const left = (voiceSessions.get(user.id) ?? 1) - 1;
      if (left > 0) voiceSessions.set(user.id, left);
      else voiceSessions.delete(user.id);
    });
    await serveVoice(socket, { id: user.id, anonymous: user.isAnonymous === true }, config.voice, pool, take);
  });

  // 定时清理过期的离线消息和配对码。
  const purge = setInterval(() => void store.purge(config.mailboxTtlMs).catch(() => {}), 60 * 60 * 1000);
  app.addHook("onClose", async () => {
    clearInterval(purge);
    await hub.close();
    bus.close();
    push.close?.();
  });

  return app;
}

/** 会话编号对应的令牌（better-auth 按令牌删除会话）。 */
async function sessionToken(pool: Pool, sessionId: string) {
  const { rows } = await pool.query('select token from "session" where id = $1', [sessionId]);
  return (rows[0]?.token as string | undefined) ?? "";
}
