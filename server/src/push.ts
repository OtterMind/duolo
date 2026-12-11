// 推送通知：电脑端请服务器提醒配对的手机（任务在等你、做完了）。
//
// 服务器看不到内容：电脑把要显示的东西加密好（和转发的消息同一套，见 docs/mobile.md），这里原样塞进推送，
// 手机收到后自己解开再显示。iOS 由 Notification Service Extension 解开，解不开时显示这里给的通用文案；
// Android 收到的是 data 消息，由应用自己解开、自己显示。
//
// - APNs：HTTP/2 + .p8 密钥签的令牌（ES256），见 https://developer.apple.com/documentation/usernotifications
// - FCM：HTTP v1 + 服务账号换来的访问令牌（RS256）
//
// 凭据全部来自环境变量（config.ts），没配置的那一种安静地跳过。

import { createPrivateKey, sign, type KeyObject } from "node:crypto";
import http2 from "node:http2";

import { matchLocale, t } from "./i18n.js";

export type PushKind = "apns" | "fcm";

/** 收推送的手机。 */
export interface PushTarget {
  kind: PushKind;
  token: string;
  /** iOS 开发版的令牌要发到苹果的测试环境。 */
  sandbox: boolean;
  /** 手机的界面语言，iOS 解不开时的通用文案用它。 */
  locale: string | null;
}

/** 推送里带的东西：和转发的消息一样，编号、发送设备、密文。 */
export interface PushMessage {
  id: string;
  from: string;
  body: string;
}

/**
 * How to deliver it, outside the sealed message. `collapse`: APNs shows only the newest push with the same one (the computer
 * derives it from a key the server doesn't have, so it doesn't say which task). FCM ignores it: a device keeps only four
 * collapse keys, and Android replaces a task's notification on its own.
 */
export interface PushOptions {
  collapse?: string;
}

/** `sent` 发出去了；`invalidToken` 令牌失效了（删掉）；`unavailable` 没配置这种推送；`failed` 别的错误。 */
export type PushResult = "sent" | "invalidToken" | "unavailable" | "failed";

export interface PushSender {
  send(target: PushTarget, message: PushMessage, options?: PushOptions): Promise<PushResult>;
  close?(): void;
}

export interface ApnsConfig {
  /** .p8 文件的内容（PEM）。 */
  key: string;
  keyId: string;
  teamId: string;
  /** 应用的 Bundle ID。 */
  topic: string;
}

export interface PushConfig {
  apns: ApnsConfig | null;
  /** 服务账号 JSON 的内容。 */
  fcm: string | null;
}

/** 从环境变量读推送的凭据；不全的那一种当作没配置。 */
export function pushConfigFromEnv(env: NodeJS.ProcessEnv): PushConfig {
  // 环境变量里不好放换行，允许写成 \n。
  const key = (env.APNS_KEY_P8 ?? "").replace(/\\n/g, "\n").trim();
  const keyId = env.APNS_KEY_ID ?? "";
  const teamId = env.APNS_TEAM_ID ?? "";
  const topic = env.APNS_TOPIC ?? "";
  const apns = key && keyId && teamId && topic ? { key, keyId, teamId, topic } : null;
  const fcm = (env.FCM_SERVICE_ACCOUNT_JSON ?? "").trim() || null;
  return { apns, fcm };
}

/** 一次请求最长等多久。 */
const TIMEOUT_MS = 10_000;
/** 推送最多在苹果、谷歌那边等多久（手机关机时）。过了一天的提醒没有意义。 */
const EXPIRE_SECONDS = 24 * 60 * 60;

const base64url = (data: Buffer | string) => Buffer.from(data).toString("base64url");

/** 签一个 JWT。`algorithm` 是 ES256 或 RS256。 */
export function signJwt(key: KeyObject, algorithm: "ES256" | "RS256", header: object, claims: object) {
  const input = `${base64url(JSON.stringify({ alg: algorithm, typ: "JWT", ...header }))}.${base64url(JSON.stringify(claims))}`;
  const signature =
    algorithm === "ES256" ? sign("sha256", Buffer.from(input), { key, dsaEncoding: "ieee-p1363" }) : sign("sha256", Buffer.from(input), key);
  return `${input}.${base64url(signature)}`;
}

/**
 * A sender of one kind from its credentials, saying in the log whether that kind is on: none when they are missing or
 * can't be used (a key the environment file mangled), so phones of that kind go without notifications instead of the
 * server not starting.
 */
function startSender<C, S>(name: string, config: C | null, make: (config: C) => S): S | null {
  if (!config) {
    console.log(`[push] ${name}: not configured, its notifications are off`);
    return null;
  }
  try {
    const sender = make(config);
    console.log(`[push] ${name}: on`);
    return sender;
  } catch (err) {
    console.error(`[push] ${name}: credentials can't be used, its notifications are off: ${(err as Error).message}`);
    return null;
  }
}

/** 按配置建发送器：两种都没配置时什么也不发。 */
export function createPushSender(config: PushConfig): PushSender {
  const apns = startSender("APNs", config.apns, (c) => new ApnsSender(c));
  const fcm = startSender("FCM", config.fcm, (c) => new FcmSender(c));
  return {
    async send(target, message, options) {
      const sender = target.kind === "apns" ? apns : fcm;
      if (!sender) return "unavailable";
      try {
        return await sender.send(target, message, options);
      } catch (err) {
        console.error(`[push] ${target.kind}:`, (err as Error).message);
        return "failed";
      }
    },
    close() {
      apns?.close();
    },
  };
}

// ---- APNs ----

export class ApnsSender implements PushSender {
  private readonly key: KeyObject;
  private jwt: { token: string; at: number } | null = null;
  private readonly sessions = new Map<string, http2.ClientHttp2Session>();

  constructor(
    private readonly config: ApnsConfig,
    /** 测试时换成本机的假服务器。 */
    private readonly hosts = { production: "https://api.push.apple.com", sandbox: "https://api.sandbox.push.apple.com" },
    private readonly timeoutMs = TIMEOUT_MS,
  ) {
    this.key = createPrivateKey(config.key);
  }

  /** 苹果要求令牌 20 到 60 分钟换一次，太频繁会被拒。 */
  private token(now = Date.now()) {
    if (!this.jwt || now - this.jwt.at > 50 * 60 * 1000) {
      const iat = Math.floor(now / 1000);
      this.jwt = { token: signJwt(this.key, "ES256", { kid: this.config.keyId }, { iss: this.config.teamId, iat }), at: now };
    }
    return this.jwt.token;
  }

  /** 每个地址一条 HTTP/2 连接，断了下次重连。 */
  private session(origin: string) {
    const existing = this.sessions.get(origin);
    if (existing && !existing.closed && !existing.destroyed) return existing;
    const session = http2.connect(origin);
    session.on("error", (err) => console.error("[push] apns connection:", err.message));
    session.on("close", () => this.sessions.get(origin) === session && this.sessions.delete(origin));
    // 闲着的连接不挡住进程退出。
    session.unref();
    this.sessions.set(origin, session);
    return session;
  }

  async send(target: PushTarget, message: PushMessage, options: PushOptions = {}): Promise<PushResult> {
    const locale = matchLocale(target.locale);
    const payload = {
      // 解不开时（扩展没跑起来、密钥没了）显示的通用文案；解开了由扩展换成任务名和状态。
      aps: { alert: { title: "Duolo", body: t(locale, "mobile.push.fallback") }, sound: "default", "mutable-content": 1 },
      duolo: message,
    };
    const origin = target.sandbox ? this.hosts.sandbox : this.hosts.production;
    const { status, body } = await this.post(origin, target.token, JSON.stringify(payload), options.collapse);
    if (status === 200) return "sent";
    const reason = (() => {
      try {
        return (JSON.parse(body) as { reason?: string }).reason ?? "";
      } catch {
        return "";
      }
    })();
    if (status === 410 || reason === "BadDeviceToken" || reason === "DeviceTokenNotForTopic" || reason === "Unregistered") {
      return "invalidToken";
    }
    if (reason === "ExpiredProviderToken" || reason === "InvalidProviderToken") this.jwt = null;
    console.error(`[push] apns answered ${status} ${reason}`);
    return "failed";
  }

  /** A connection kept from an earlier push may have been dropped while idle (by APNs, or a NAT on the way): the first
   * request on it then fails before any answer, and the push would be lost. It goes once more on a new connection. Not
   * one that timed out: APNs may have taken it and only been slow to say, and a push without a collapse id sent twice
   * shows twice. */
  private async post(origin: string, deviceToken: string, payload: string, collapse?: string) {
    const kept = this.sessions.get(origin);
    const reused = !!kept && !kept.closed && !kept.destroyed;
    try {
      return await this.request(origin, deviceToken, payload, collapse);
    } catch (err) {
      if (!reused || (err as { timedOut?: boolean }).timedOut) throw err;
      console.error("[push] apns: the kept connection failed, sending again on a new one:", (err as Error).message);
      this.sessions.get(origin)?.destroy();
      this.sessions.delete(origin);
      return this.request(origin, deviceToken, payload, collapse);
    }
  }

  private request(origin: string, deviceToken: string, payload: string, collapse?: string) {
    return new Promise<{ status: number; body: string }>((resolve, reject) => {
      const req = this.session(origin).request({
        ":method": "POST",
        ":path": `/3/device/${encodeURIComponent(deviceToken)}`,
        authorization: `bearer ${this.token()}`,
        "apns-topic": this.config.topic,
        "apns-push-type": "alert",
        "apns-priority": "10",
        "apns-expiration": String(Math.floor(Date.now() / 1000) + EXPIRE_SECONDS),
        "content-type": "application/json",
        ...(collapse ? { "apns-collapse-id": collapse } : {}),
      });
      let status = 0;
      let body = "";
      let timedOut = false;
      const failed = () => Object.assign(new Error(timedOut ? "APNs didn't answer in time" : "no response from APNs"), { timedOut });
      req.setEncoding("utf8");
      req.setTimeout(this.timeoutMs, () => {
        timedOut = true;
        req.close(http2.constants.NGHTTP2_CANCEL);
      });
      req.on("response", (headers) => (status = Number(headers[":status"] ?? 0)));
      req.on("data", (chunk: string) => (body += chunk));
      req.on("end", () => (status ? resolve({ status, body }) : reject(failed())));
      req.on("error", (err) => reject(Object.assign(err, { timedOut })));
      // Closed with the connection, neither ended nor failed: not left waiting for the timeout.
      req.on("close", () => reject(failed()));
      req.end(payload);
    });
  }

  close() {
    for (const session of this.sessions.values()) session.close();
    this.sessions.clear();
  }
}

// ---- FCM ----

interface ServiceAccount {
  project_id: string;
  client_email: string;
  private_key: string;
  token_uri?: string;
}

export class FcmSender implements PushSender {
  private readonly account: ServiceAccount;
  private readonly key: KeyObject;
  private access: { token: string; until: number } | null = null;

  constructor(
    serviceAccountJson: string,
    /** 测试时换成本机的假服务器。 */
    private readonly api = "https://fcm.googleapis.com",
  ) {
    this.account = JSON.parse(serviceAccountJson) as ServiceAccount;
    if (!this.account.project_id || !this.account.client_email || !this.account.private_key) {
      throw new Error("FCM_SERVICE_ACCOUNT_JSON is not a service account key");
    }
    this.key = createPrivateKey(this.account.private_key);
  }

  /** 用服务账号换一个访问令牌（一小时有效），快过期时再换。 */
  private async accessToken() {
    const now = Date.now();
    if (this.access && this.access.until > now + 60_000) return this.access.token;
    const tokenUri = this.account.token_uri ?? "https://oauth2.googleapis.com/token";
    const iat = Math.floor(now / 1000);
    const assertion = signJwt(this.key, "RS256", {}, {
      iss: this.account.client_email,
      scope: "https://www.googleapis.com/auth/firebase.messaging",
      aud: tokenUri,
      iat,
      exp: iat + 3600,
    });
    const res = await fetch(tokenUri, {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer", assertion }),
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
    if (!res.ok) throw new Error(`token endpoint answered ${res.status}`);
    const json = (await res.json()) as { access_token: string; expires_in?: number };
    this.access = { token: json.access_token, until: now + (json.expires_in ?? 3600) * 1000 };
    return json.access_token;
  }

  async send(target: PushTarget, message: PushMessage): Promise<PushResult> {
    const token = await this.accessToken();
    // 只发 data：通知由应用解开后自己显示，谷歌那边看不到要显示什么。
    const res = await fetch(`${this.api}/v1/projects/${encodeURIComponent(this.account.project_id)}/messages:send`, {
      method: "POST",
      headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
      body: JSON.stringify({
        message: { token: target.token, data: { ...message }, android: { priority: "HIGH", ttl: `${EXPIRE_SECONDS}s` } },
      }),
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
    if (res.ok) return "sent";
    const text = await res.text();
    if (res.status === 401) this.access = null;
    if (res.status === 404 || /UNREGISTERED|SENDER_ID_MISMATCH/.test(text)) return "invalidToken";
    console.error(`[push] fcm answered ${res.status}`);
    return "failed";
  }
}

// ---- 限流 ----

/** 每个键在 `windowMs` 内最多 `limit` 次（滑动窗口，只在内存里）。 */
export class RateLimiter {
  private readonly hits = new Map<string, number[]>();

  constructor(
    private readonly limit: number,
    private readonly windowMs: number,
  ) {}

  allow(key: string, now = Date.now()) {
    const recent = (this.hits.get(key) ?? []).filter((at) => now - at < this.windowMs);
    if (recent.length >= this.limit) {
      this.hits.set(key, recent);
      return false;
    }
    recent.push(now);
    this.hits.set(key, recent);
    // 偶尔清一下早就不动的键。
    if (this.hits.size > 10_000) {
      for (const [k, list] of this.hits) if (list.every((at) => now - at >= this.windowMs)) this.hits.delete(k);
    }
    return true;
  }
}
