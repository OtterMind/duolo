// 数据库：PostgreSQL。
//
// - better-auth 的表（user、session、verification…）用它自带的迁移建；
// - 我们自己的表：设备、配对码、离线信箱、加密的图片，在下面的 SCHEMA 里，可以重复执行；语音用量在 voice.ts。

import { getMigrations } from "better-auth/db/migration";
import type { BetterAuthOptions } from "better-auth";
import pg from "pg";

import { VOICE_SCHEMA } from "./voice.js";

export function createPool(databaseUrl: string) {
  return new pg.Pool({ connectionString: databaseUrl, max: 10 });
}

const SCHEMA = `
-- 一台设备（Mac、Windows、Linux 电脑，iPhone、Android 手机），绑定一个登录会话。
create table if not exists device (
  id text primary key,
  user_id text not null,
  session_id text not null unique,
  name text not null,
  platform text not null check (platform in ('mac', 'windows', 'linux', 'ios', 'android', 'client')),
  -- End-to-end encryption public key (X25519, base64). The server never decrypts payloads.
  public_key text not null,
  push_kind text check (push_kind in ('apns', 'fcm')),
  push_token text,
  created_at timestamptz not null default now(),
  last_seen timestamptz not null default now()
);
-- Idempotently widen the platform check constraint on existing databases without taking an unconditional lock on restarts.
do $$
begin
  if not exists (
    select 1
    from pg_constraint
    where conrelid = 'device'::regclass
      and conname = 'device_platform_check'
      and pg_get_constraintdef(oid) like '%client%'
  ) then
    alter table device drop constraint if exists device_platform_check;
    alter table device add constraint device_platform_check
      check (platform in ('mac', 'windows', 'linux', 'ios', 'android', 'client'));
  end if;
end $$;
create index if not exists device_user on device (user_id);
-- 推送：iOS 开发版的令牌要发到苹果的测试环境；语言用来选解不开时的通用文案。
alter table device add column if not exists push_sandbox boolean not null default false;
alter table device add column if not exists push_locale text;

-- 手机扫码配对用的一次性配对码（只存哈希）。
create table if not exists pairing (
  code_hash text primary key,
  user_id text not null,
  desktop_device_id text not null references device (id) on delete cascade,
  expires_at timestamptz not null,
  kind text not null default 'phone' check (kind in ('phone', 'client'))
);
alter table pairing add column if not exists kind text not null default 'phone' check (kind in ('phone', 'client'));

-- 离线信箱：每条消息先存这里，收件设备确认收到后删除。
create table if not exists mailbox (
  to_device text not null references device (id) on delete cascade,
  id text not null,
  from_device text not null,
  body text not null,
  created_at timestamptz not null default now(),
  primary key (to_device, id)
);
create index if not exists mailbox_created on mailbox (created_at);
-- How long a message may wait, as its sender asked (null: as long as the mailbox keeps anything), and the kind a newer
-- one replaces (see relay.ts).
alter table mailbox add column if not exists expires_at timestamptz;
alter table mailbox add column if not exists collapse text;
create index if not exists mailbox_expires on mailbox (expires_at) where expires_at is not null;

-- Images sent with messages, sealed by the sending device with a key only the recipient gets (inside an end-to-end
-- encrypted command): the recipient takes one and deletes it. See docs/design/attachments.md.
create table if not exists blob (
  id text primary key,
  user_id text not null,
  from_device text not null references device (id) on delete cascade,
  to_device text not null references device (id) on delete cascade,
  size integer not null,
  -- SHA-256 of body, as last put (a retry may put it sealed anew).
  digest bytea,
  body bytea not null,
  created_at timestamptz not null default now()
);
alter table blob add column if not exists digest bytea;
create index if not exists blob_user on blob (user_id);
create index if not exists blob_created on blob (created_at);

-- 发给连在别的实例上的设备的 transient 消息（本机网页隧道）：那台取走就删，见 relay.ts。
create table if not exists relay_transient (
  to_device text not null references device (id) on delete cascade,
  id text not null,
  from_device text not null,
  body text not null,
  created_at timestamptz not null default now(),
  seq bigserial not null,
  primary key (to_device, id)
);
alter table relay_transient add column if not exists seq bigserial;
create index if not exists relay_transient_order on relay_transient (to_device, seq);

-- A phone signing in with Google or GitHub in the system browser (see account.ts): the challenge the phone made, then
-- the session it gets, taken once with the matching verifier.
create table if not exists native_sign_in (
  id text primary key,
  challenge text not null,
  token text,
  expires_at timestamptz not null
);
`;

/** 建表：better-auth 的表和我们自己的表。 */
export async function migrate(pool: pg.Pool, authOptions: BetterAuthOptions) {
  const { runMigrations } = await getMigrations(authOptions);
  await runMigrations();
  await pool.query(SCHEMA);
  await pool.query(VOICE_SCHEMA);
}
