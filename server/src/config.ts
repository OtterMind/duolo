// 服务端配置，全部来自环境变量。开发时的默认值能直接配合 docker-compose.yml 里的数据库跑起来。

import { pushConfigFromEnv, type PushConfig } from "./push.js";
import type { ReportsConfig } from "./reports.js";
import type { VoiceConfig } from "./voice.js";

export interface Config {
  port: number;
  host: string;
  /** PostgreSQL 连接串。 */
  databaseUrl: string;
  /** 对外的地址（登录库生成链接、二维码里都用它）。 */
  publicUrl: string;
  /** 登录会话签名用的密钥，生产环境必须设置。 */
  authSecret: string;
  /** 离线信箱里的消息最多存多久。 */
  mailboxTtlMs: number;
  /** 一条消息最大多少字节（加密后的内容）。 */
  maxMessageBytes: number;
  /** Largest sealed image a device may upload (`/v1/blobs`, see docs/design/attachments.md). */
  blobMaxBytes: number;
  /** How much of a user's sealed images may wait to be taken at once. */
  blobQuotaBytes: number;
  /** 多久 ping 一次在线设备，连着两次没回应的算断了（见 relay.ts 的 `Hub`）。 */
  heartbeatMs: number;
  /** How often an instance names its connected devices to the others; one silent for three times that is gone. */
  presenceMs: number;
  /** 前面有反向代理（Nginx → APISIX），客户端的地址按 X-Forwarded-For 最左边的算（限流用）。
   * 生产环境默认信任：deploy/ 里的 Nginx 会用真实地址覆盖这个头。 */
  trustProxy: boolean;
  /** 语音识别（豆包），见 voice.ts。 */
  voice: VoiceConfig;
  /** 推送通知的凭据（APNs、FCM），见 push.ts。没配置的不发。 */
  push: PushConfig;
  /** An HTTP proxy for the outside services this server can't reach directly (Google from mainland China), and the
   * domains that go through it (see proxy.ts). Empty: none. */
  outboundProxy: string;
  outboundProxyDomains: string[];
  /** Where this server keeps the Android .apk of the latest release and serves `/download/apk` from (see apk.ts), for
   * phones that can't reach GitHub. Empty: `/download/apk` sends them to GitHub. */
  apkDir: string;
  /** Who may read the usage statistics at `/admin/stats` (see admin.ts), in lower case. Empty: there is no such page. */
  adminEmails: string[];
  /** Sign-in: whether a phone must be signed in to pair, and the ways to sign in (see auth.ts). */
  account: AccountConfig;
  /** Error reports (see reports.ts). */
  reports: ReportsConfig;
}

export interface AccountConfig {
  /** A phone pairs only while signed in (not anonymously) to an account. */
  required: boolean;
  /** OAuth apps; a provider without its id and secret is not offered. */
  google: { clientId: string; clientSecret: string };
  github: { clientId: string; clientSecret: string };
  /** Sign in with Apple from the iPhone app: the id token's audience is the app's bundle id. */
  apple: { bundleId: string; clientId: string; clientSecret: string };
  /** How sign-in codes are mailed (`smtp://` or `smtps://`); empty prints them to the log. */
  smtpUrl: string;
  mailFrom: string;
  /** An account for app review: this address always takes this code, and gets no mail. Empty for none. */
  reviewEmail: string;
  reviewCode: string;
}

// Both the application pool and the relay LISTEN connection consume this URL.
function databaseUrl(env: NodeJS.ProcessEnv): string {
  const value = env.DATABASE_URL ?? "postgres://duolo:duolo@localhost:54329/duolo";
  if (!env.DATABASE_TLS_CA_FILE) return value;
  const url = new URL(value);
  if (!url.hostname || url.searchParams.has("host") || url.searchParams.has("connectionString") ||
      env.NODE_TLS_REJECT_UNAUTHORIZED === "0") {
    throw new Error("A verified database connection requires a single trusted host and TLS verification");
  }
  url.searchParams.delete("ssl");
  url.searchParams.set("sslmode", "verify-full");
  url.searchParams.set("sslrootcert", env.DATABASE_TLS_CA_FILE);
  return url.href;
}

export function loadConfig(env: NodeJS.ProcessEnv = process.env): Config {
  const production = env.NODE_ENV === "production";
  const authSecret = env.BETTER_AUTH_SECRET ?? (production ? "" : "dev-secret-change-me-dev-secret-change-me");
  if (!authSecret) throw new Error("BETTER_AUTH_SECRET must be set in production");
  const port = Number(env.PORT ?? 8787);
  if (env.REVIEW_EMAIL && !/^\d{6}$/.test(env.REVIEW_CODE ?? "")) throw new Error("REVIEW_CODE must be 6 digits");
  const adminEmails = (env.ADMIN_EMAILS ?? "")
    .split(",")
    .map((email) => email.trim().toLowerCase())
    // App review's code never changes and is given to others.
    .filter((email) => email && email !== (env.REVIEW_EMAIL ?? "").trim().toLowerCase());
  // Without mail the codes go to the log, and whoever reads that could sign in as an admin.
  if (production && adminEmails.length && !env.SMTP_URL) throw new Error("ADMIN_EMAILS needs SMTP_URL in production");
  return {
    port,
    host: env.HOST ?? "0.0.0.0",
    databaseUrl: databaseUrl(env),
    publicUrl: env.PUBLIC_URL ?? `http://localhost:${port}`,
    authSecret,
    mailboxTtlMs: Number(env.MAILBOX_TTL_DAYS ?? 7) * 24 * 60 * 60 * 1000,
    maxMessageBytes: Number(env.MAX_MESSAGE_BYTES ?? 256 * 1024),
    blobMaxBytes: Number(env.BLOB_MAX_MB ?? 10) * 1024 * 1024,
    blobQuotaBytes: Number(env.BLOB_QUOTA_MB ?? 200) * 1024 * 1024,
    heartbeatMs: Number(env.RELAY_HEARTBEAT_SECONDS ?? 30) * 1000,
    presenceMs: Number(env.RELAY_PRESENCE_SECONDS ?? 30) * 1000,
    trustProxy: env.TRUST_PROXY ? env.TRUST_PROXY === "true" : production,
    voice: {
      url: env.DOUBAO_ASR_URL ?? "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
      apiKey: env.DOUBAO_ASR_API_KEY ?? "",
      resourceId: env.DOUBAO_ASR_RESOURCE_ID ?? "volc.seedasr.sauc.duration",
      dailySeconds: Number(env.VOICE_DAILY_MINUTES ?? 120) * 60,
      anonymousDailySeconds: Number(env.VOICE_ANONYMOUS_DAILY_MINUTES ?? 30) * 60,
      organize: {
        baseUrl: env.VOICE_ORGANIZE_BASE_URL ?? "",
        apiKey: env.VOICE_ORGANIZE_API_KEY ?? "",
        model: env.VOICE_ORGANIZE_MODEL ?? "",
        timeoutMs: Number(env.VOICE_ORGANIZE_TIMEOUT_MS ?? 4000),
      },
    },
    push: pushConfigFromEnv(env),
    outboundProxy: env.OUTBOUND_PROXY ?? "",
    outboundProxyDomains: (env.OUTBOUND_PROXY_DOMAINS ?? "google.com,googleapis.com,github.com")
      .split(",")
      .map((d) => d.trim().toLowerCase())
      .filter(Boolean),
    apkDir: env.APK_DIR ?? "",
    reports: { adminToken: env.REPORTS_ADMIN_TOKEN ?? "", webhookUrl: env.REPORTS_WEBHOOK_URL ?? "" },
    adminEmails,
    account: {
      required: env.AUTH_REQUIRED !== "false",
      google: { clientId: env.GOOGLE_CLIENT_ID ?? "", clientSecret: env.GOOGLE_CLIENT_SECRET ?? "" },
      github: { clientId: env.GITHUB_CLIENT_ID ?? "", clientSecret: env.GITHUB_CLIENT_SECRET ?? "" },
      apple: {
        bundleId: env.APPLE_APP_BUNDLE_ID ?? "",
        clientId: env.APPLE_CLIENT_ID ?? env.APPLE_APP_BUNDLE_ID ?? "",
        clientSecret: env.APPLE_CLIENT_SECRET ?? "",
      },
      smtpUrl: env.SMTP_URL ?? "",
      mailFrom: env.MAIL_FROM ?? "",
      reviewEmail: (env.REVIEW_EMAIL ?? "").trim().toLowerCase(),
      reviewCode: env.REVIEW_CODE ?? "",
    },
  };
}
