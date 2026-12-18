// 设备、配对码、离线信箱的读写。全部是普通 SQL，没有 ORM。

import { createHash, randomBytes, randomUUID } from "node:crypto";
import type { Pool } from "pg";

import type { PushKind, PushTarget } from "./push.js";

export type Platform = "mac" | "windows" | "linux" | "ios" | "android" | "client";
export type PairingKind = "phone" | "client";

/** 电脑端（运行 Agent、显示配对码的一端）。 */
export const DESKTOP_PLATFORMS: readonly Platform[] = ["mac", "windows", "linux"];

export interface Device {
  id: string;
  userId: string;
  sessionId: string;
  name: string;
  platform: Platform;
  publicKey: string;
  lastSeen: Date;
  /** 推送令牌；没上报过时为空。 */
  push: PushTarget | null;
}

export interface Envelope {
  id: string;
  from: string;
  to: string;
  body: string;
  createdAt: Date;
}

const sha256 = (s: string) => createHash("sha256").update(s).digest("hex");

/** 配对码用的字母表：去掉了容易看错的 0/O、1/I/L。 */
const CODE_ALPHABET = "23456789ABCDEFGHJKMNPQRSTUVWXYZ";

type Row = Record<string, unknown>;
const toDevice = (r: Row): Device => ({
  id: r.id as string,
  userId: r.user_id as string,
  sessionId: r.session_id as string,
  name: r.name as string,
  platform: r.platform as Platform,
  publicKey: r.public_key as string,
  lastSeen: r.last_seen as Date,
  push:
    r.push_kind && r.push_token
      ? {
          kind: r.push_kind as PushKind,
          token: r.push_token as string,
          sandbox: r.push_sandbox === true,
          locale: (r.push_locale as string | null) ?? null,
        }
      : null,
});

export class Store {
  constructor(private readonly pool: Pool) {}

  // ---- 设备 ----

  /** 登记当前会话对应的设备；这个会话已经登记过时更新名字和公钥。平台登记以后不能改：
   * 电脑才能做的事（生成配对码、请求推送）按它判断，手机不能把自己改成电脑。 */
  async upsertDevice(input: { userId: string; sessionId: string; name: string; platform: Platform; publicKey: string }) {
    const { rows } = await this.pool.query(
      `insert into device (id, user_id, session_id, name, platform, public_key)
       values ($1, $2, $3, $4, $5, $6)
       on conflict (session_id) do update set name = excluded.name,
         public_key = excluded.public_key, last_seen = now()
       returning *`,
      [randomUUID(), input.userId, input.sessionId, input.name, input.platform, input.publicKey],
    );
    return toDevice(rows[0]);
  }

  async deviceBySession(sessionId: string) {
    const { rows } = await this.pool.query("select * from device where session_id = $1", [sessionId]);
    return rows[0] ? toDevice(rows[0]) : null;
  }

  async devicesOf(userId: string) {
    const { rows } = await this.pool.query("select * from device where user_id = $1 order by created_at", [userId]);
    return rows.map(toDevice);
  }

  async device(id: string) {
    const { rows } = await this.pool.query("select * from device where id = $1", [id]);
    return rows[0] ? toDevice(rows[0]) : null;
  }

  async deleteDevice(id: string) {
    await this.pool.query("delete from device where id = $1", [id]);
  }

  async touch(id: string) {
    await this.pool.query("update device set last_seen = now() where id = $1", [id]);
  }

  async setPushToken(id: string, kind: PushKind, token: string, sandbox = false, locale: string | null = null) {
    await this.pool.query(
      "update device set push_kind = $2, push_token = $3, push_sandbox = $4, push_locale = $5 where id = $1",
      [id, kind, token, sandbox, locale],
    );
  }

  /** 不再给这台设备推送（关掉了通知、令牌失效）。带 `token` 时只在还是这个令牌时删，免得删掉刚换上的新令牌。 */
  async clearPushToken(id: string, token?: string) {
    await this.pool.query(
      "update device set push_kind = null, push_token = null where id = $1 and ($2::text is null or push_token = $2)",
      [id, token ?? null],
    );
  }

  // ---- 配对码 ----

  /** Generates a one-time 8-character pairing code valid for `ttlMs` (only its SHA-256 hash is stored).
   *  Phone QR pairings replace the computer's previous phone QR code; client invite codes allow up to 32 concurrent
   *  unclaimed multi-user invites per server host without invalidating earlier invites. */
  async createPairing(userId: string, desktopDeviceId: string, ttlMs: number, kind: PairingKind = "phone") {
    const limit = 256 - (256 % CODE_ALPHABET.length);
    let code = "";
    while (code.length < 8) {
      for (const b of randomBytes(16)) {
        if (b < limit && code.length < 8) code += CODE_ALPHABET[b % CODE_ALPHABET.length];
      }
    }
    const expiresAt = new Date(Date.now() + ttlMs);
    if (kind === "phone") {
      await this.pool.query("delete from pairing where desktop_device_id = $1 and kind = 'phone'", [desktopDeviceId]);
    } else {
      await this.pool.query(
        `delete from pairing
         where desktop_device_id = $1
           and kind = 'client'
           and (
             expires_at <= now()
             or code_hash in (
               select code_hash from pairing
               where desktop_device_id = $1 and kind = 'client'
               order by expires_at desc
               offset 31
             )
           )`,
        [desktopDeviceId],
      );
    }
    await this.pool.query(
      "insert into pairing (code_hash, user_id, desktop_device_id, expires_at, kind) values ($1, $2, $3, $4, $5)",
      [sha256(code), userId, desktopDeviceId, expiresAt, kind],
    );
    return { code, expiresAt };
  }

  /** The pairing a code is for, without using it up. */
  async pairing(code: string, kind: PairingKind = "phone") {
    const { rows } = await this.pool.query(
      "select desktop_device_id from pairing where code_hash = $1 and kind = $2 and expires_at > now()",
      [sha256(code.trim().toUpperCase()), kind],
    );
    return rows[0] ? { desktopDeviceId: rows[0].desktop_device_id as string } : null;
  }

  async consumePairing(code: string, kind: PairingKind = "phone") {
    const { rows } = await this.pool.query(
      "delete from pairing where code_hash = $1 and kind = $2 and expires_at > now() returning user_id, desktop_device_id",
      [sha256(code.trim().toUpperCase()), kind],
    );
    return rows[0] ? { userId: rows[0].user_id as string, desktopDeviceId: rows[0].desktop_device_id as string } : null;
  }

  // ---- 离线信箱 ----

  /** Keeps a message; one sent again with the same id is kept once. `ttlMs`: kept only this long (null: as long as the
   *  mailbox keeps anything). `collapse`: takes the place of the sender's messages to this device with the same
   *  `collapse`. */
  async putMessage(e: Omit<Envelope, "createdAt"> & { ttlMs?: number | null; collapse?: string | null }) {
    const { rows } = await this.pool.query(
      `with replaced as (
         delete from mailbox where $5::text is not null and to_device = $1 and from_device = $3 and collapse = $5 and id <> $2
       )
       insert into mailbox (to_device, id, from_device, body, collapse, expires_at)
       values ($1, $2, $3, $4, $5, case when $6::bigint is null then null else now() + $6::bigint * interval '1 millisecond' end)
       on conflict (to_device, id) do nothing returning created_at`,
      [e.to, e.id, e.from, e.body, e.collapse ?? null, e.ttlMs ?? null],
    );
    return rows[0] ? (rows[0].created_at as Date) : null;
  }

  /** 发给 `device` 还没确认的消息，按时间先后。 */
  async pendingFor(device: string, limit = 500): Promise<Envelope[]> {
    const { rows } = await this.pool.query(
      "select * from mailbox where to_device = $1 and (expires_at is null or expires_at > now()) order by created_at, id limit $2",
      [device, limit],
    );
    return rows.map((r) => ({
      id: r.id,
      from: r.from_device,
      to: r.to_device,
      body: r.body,
      createdAt: r.created_at,
    }));
  }

  /** 信箱里的一条消息（别的实例收下、要这里推给连着的设备时取）。 */
  async message(device: string, id: string): Promise<Envelope | null> {
    const { rows } = await this.pool.query(
      "select * from mailbox where to_device = $1 and id = $2 and (expires_at is null or expires_at > now())",
      [device, id],
    );
    const r = rows[0];
    return r ? { id: r.id, from: r.from_device, to: r.to_device, body: r.body, createdAt: r.created_at } : null;
  }

  /** 转给别的实例上的设备的 transient 消息，等那台取走。 */
  async putTransient(e: Omit<Envelope, "createdAt">) {
    await this.pool.query(
      `insert into relay_transient (to_device, id, from_device, body) values ($1, $2, $3, $4)
       on conflict (to_device, id) do nothing`,
      [e.to, e.id, e.from, e.body],
    );
  }

  /** Takes and deletes one transient message by id (at most one instance wins). */
  async takeTransient(device: string, id: string): Promise<Envelope | null> {
    const { rows } = await this.pool.query(
      "delete from relay_transient where to_device = $1 and id = $2 returning *",
      [device, id],
    );
    const r = rows[0];
    return r ? { id: r.id, from: r.from_device, to: r.to_device, body: r.body, createdAt: r.created_at } : null;
  }

  /** Atomically drains queued cross-instance transient messages for `device` in strict insertion order. */
  async drainTransient(device: string, limit = 128): Promise<Envelope[]> {
    const { rows } = await this.pool.query(
      `with taken as (
         select id, seq
         from relay_transient
         where to_device = $1
         order by seq asc
         limit $2
       ),
       deleted as (
         delete from relay_transient rt
         using taken
         where rt.to_device = $1 and rt.id = taken.id
         returning rt.id, rt.from_device, rt.to_device, rt.body, rt.created_at, taken.seq
       )
       select * from deleted order by seq asc`,
      [device, limit],
    );
    return rows.map((r) => ({
      id: r.id as string,
      from: r.from_device as string,
      to: r.to_device as string,
      body: r.body as string,
      createdAt: r.created_at as Date,
    }));
  }

  /** 信箱里有多少条还没确认的。 */
  /** How many messages wait for a device: as `pendingFor` sees them, so expired ones don't fill a mailbox before the
   *  hourly purge takes them out. */
  async pendingCount(device: string) {
    const { rows } = await this.pool.query(
      "select count(*)::int as n from mailbox where to_device = $1 and (expires_at is null or expires_at > now())",
      [device],
    );
    return rows[0].n as number;
  }

  async ack(device: string, ids: string[]) {
    if (ids.length === 0) return;
    await this.pool.query("delete from mailbox where to_device = $1 and id = any($2)", [device, ids]);
  }

  // ---- Sealed images ----

  /**
   * Keeps a sealed image within the user's quota. The sender may put the same id again (a retry, sealed anew): it
   * takes the place of what was there, counted once, and is kept as long again from now. Another device can't take the
   * id. Uploads of one user go one at a time, so two can't both pass the quota check.
   */
  async putBlob(b: { id: string; userId: string; from: string; to: string; body: Buffer }, quota: number) {
    const digest = createHash("sha256").update(b.body).digest();
    const client = await this.pool.connect();
    try {
      await client.query("begin");
      await client.query("select pg_advisory_xact_lock(hashtext('blob:' || $1))", [b.userId]);
      const { rows } = await client.query("select from_device, to_device, size from blob where id = $1", [b.id]);
      const old = rows[0] as { from_device: string; to_device: string; size: number } | undefined;
      let result: "ok" | "exists" | "quota" = "ok";
      if (old && (old.from_device !== b.from || old.to_device !== b.to)) {
        result = "exists";
      } else {
        const { rows: used } = await client.query(
          "select coalesce(sum(size), 0)::bigint as n from blob where user_id = $1",
          [b.userId],
        );
        if (Number(used[0].n) - (old?.size ?? 0) + b.body.length > quota) result = "quota";
        else {
          await client.query(
            `insert into blob (id, user_id, from_device, to_device, size, digest, body) values ($1, $2, $3, $4, $5, $6, $7)
             on conflict (id) do update set size = excluded.size, digest = excluded.digest, body = excluded.body,
               created_at = now()`,
            [b.id, b.userId, b.from, b.to, b.body.length, digest, b.body],
          );
        }
      }
      await client.query("commit");
      return result;
    } catch (e) {
      await client.query("rollback").catch(() => {});
      throw e;
    } finally {
      client.release();
    }
  }

  /** A sealed image, for its sender or recipient. */
  async blob(id: string, device: string): Promise<Buffer | null> {
    const { rows } = await this.pool.query(
      "select body from blob where id = $1 and (from_device = $2 or to_device = $2)",
      [id, device],
    );
    return (rows[0]?.body as Buffer | undefined) ?? null;
  }

  async deleteBlob(id: string, device: string) {
    await this.pool.query("delete from blob where id = $1 and (from_device = $2 or to_device = $2)", [id, device]);
  }

  /** 清理过期的消息和配对码。 */
  async purge(mailboxTtlMs: number) {
    await this.pool.query("delete from mailbox where created_at < $1 or expires_at < now()", [new Date(Date.now() - mailboxTtlMs)]);
    await this.pool.query("delete from pairing where expires_at < now()");
    // Images wait as long as the commands they go with.
    await this.pool.query("delete from blob where created_at < $1", [new Date(Date.now() - mailboxTtlMs)]);
    // 没人取走的 transient 消息（对方在那边已经断开了）：晚到了也没用。
    await this.pool.query("delete from relay_transient where created_at < now() - interval '5 minutes'");
    // 语音用量只用来算每天的额度，留 90 天（隐私政策里写明的期限）。
    await this.pool.query("delete from voice_usage where day < current_date - 90");
    await this.pool.query("delete from native_sign_in where expires_at < now()");
  }

  // ---- Accounts (see account.ts) ----

  /** Whether a user is anonymous; null when there is no such user. */
  async isAnonymous(userId: string) {
    const { rows } = await this.pool.query('select "isAnonymous" from "user" where id = $1', [userId]);
    return rows[0] ? rows[0].isAnonymous === true : null;
  }

  /** The user a live non-client session token is of. Remote `'client'` tokens cannot adopt the host's account. */
  async userOfToken(token: string) {
    const { rows } = await this.pool.query(
      `select s."userId"
       from "session" s
       left join device d on d.session_id = s.id
       where s.token = $1 and s."expiresAt" > now() and (d.platform is null or d.platform <> 'client')`,
      [token],
    );
    return (rows[0]?.userId as string | undefined) ?? null;
  }

  /** Moves everything of anonymous user `from` (its devices and their sessions, pairing codes, images waiting, voice
   * usage) to `into`, and removes `from`. Tokens stay valid. False when `from` is not anonymous (any more) or hosts
   * multi-user remote desktop clients. */
  async mergeAnonymous(from: string, into: string) {
    const client = await this.pool.connect();
    try {
      await client.query("begin");
      const { rowCount } = await client.query('select 1 from "user" where id = $1 and "isAnonymous" = true for update', [from]);
      if (!rowCount) {
        await client.query("rollback");
        return false;
      }
      const { rowCount: hasClients } = await client.query(
        `select 1 from device where user_id = $1 and platform = 'client'
         union all
         select 1 from pairing where user_id = $1 and kind = 'client'
         limit 1`,
        [from],
      );
      if (hasClients) {
        await client.query("rollback");
        return false;
      }
      // Sessions first: removing the user would remove them with it.
      await client.query('update "session" set "userId" = $2 where "userId" = $1', [from, into]);
      await client.query("update device set user_id = $2 where user_id = $1", [from, into]);
      await client.query("update pairing set user_id = $2 where user_id = $1", [from, into]);
      await client.query("update blob set user_id = $2 where user_id = $1", [from, into]);
      await client.query(
        `insert into voice_usage (user_id, day, seconds) select $2, day, seconds from voice_usage where user_id = $1
         on conflict (user_id, day) do update set seconds = voice_usage.seconds + excluded.seconds`,
        [from, into],
      );
      await client.query("delete from voice_usage where user_id = $1", [from]);
      await client.query('delete from "user" where id = $1', [from]);
      await client.query("commit");
      return true;
    } catch (err) {
      await client.query("rollback");
      throw err;
    } finally {
      client.release();
    }
  }

  /** Removes a user and all that is theirs: devices (and with them messages, pairing codes, images), sessions, sign-in
   * methods, voice usage. */
  async deleteUser(userId: string) {
    const client = await this.pool.connect();
    try {
      await client.query("begin");
      await client.query("delete from device where user_id = $1", [userId]);
      await client.query("delete from blob where user_id = $1", [userId]);
      await client.query("delete from voice_usage where user_id = $1", [userId]);
      await client.query('delete from "session" where "userId" = $1', [userId]);
      await client.query('delete from "account" where "userId" = $1', [userId]);
      await client.query('delete from "user" where id = $1', [userId]);
      await client.query("commit");
    } catch (err) {
      await client.query("rollback");
      throw err;
    } finally {
      client.release();
    }
  }

  // ---- Signing in from the phone's browser (see account.ts) ----

  async startNativeSignIn(id: string, challenge: string, ttlMs: number) {
    await this.pool.query("insert into native_sign_in (id, challenge, expires_at) values ($1, $2, $3)", [
      id,
      challenge,
      new Date(Date.now() + ttlMs),
    ]);
  }

  /** Records the session the phone gets for a sign-in still waiting; false when there is none (unknown, expired, done). */
  async finishNativeSignIn(id: string, token: string) {
    const { rowCount } = await this.pool.query(
      "update native_sign_in set token = $2 where id = $1 and token is null and expires_at > now()",
      [id, token],
    );
    return rowCount === 1;
  }

  /** Takes a finished sign-in: its challenge and token, once. */
  async takeNativeSignIn(id: string) {
    const { rows } = await this.pool.query(
      "delete from native_sign_in where id = $1 and token is not null and expires_at > now() returning challenge, token",
      [id],
    );
    return rows[0] ? { challenge: rows[0].challenge as string, token: rows[0].token as string } : null;
  }
}
