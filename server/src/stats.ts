// Usage statistics from desktops whose users didn't turn them off (crates/duolo-host/src/stats.rs): the days Duolo was used and
// the tokens its tasks used, by agent. No sign-in: an installation is a random id, kept apart from accounts, devices
// and addresses.
//
// A desktop sends each day's totals, again when a request failed or more was used since, so a row keeps the biggest
// it was told: sending twice counts once. Anyone can post here, so the numbers are capped and are estimates.
//
// Admins read them at /admin/stats (admin.ts), or with SQL, one row per day (server/README.md): select * from
// stats_daily; select * from stats_daily_tokens;

import type { FastifyInstance } from "fastify";
import type { Pool } from "pg";
import { z } from "zod";

import { RateLimiter } from "./push.js";
import { file } from "./site.js";

export const STATS_SCHEMA = `
-- A day (the user's local one) an installation told about.
create table if not exists stats_day (
  install uuid not null,
  day date not null,
  opened boolean not null default false,
  active boolean not null default false,
  version text not null,
  platform text not null,
  primary key (install, day)
);
create index if not exists stats_day_day on stats_day (day);
create table if not exists stats_tokens (
  install uuid not null,
  day date not null,
  agent text not null,
  input bigint not null default 0,
  cache_read bigint not null default 0,
  cache_write bigint not null default 0,
  output bigint not null default 0,
  primary key (install, day, agent)
);
create index if not exists stats_tokens_day on stats_tokens (day);
-- Tokens per day and agent, and how many installations used it.
create or replace view stats_daily_tokens as
  select day, agent, count(*) as installs, sum(input) as input, sum(cache_read) as cache_read,
         sum(cache_write) as cache_write, sum(output) as output,
         sum(input + cache_read + cache_write + output) as total
  from stats_tokens group by day, agent;
-- Daily use: active (the user did something), opened (the window came to the front), and all tokens.
create or replace view stats_daily as
  select d.day, d.active, d.opened, coalesce(t.input, 0) as input, coalesce(t.cache_read, 0) as cache_read,
         coalesce(t.cache_write, 0) as cache_write, coalesce(t.output, 0) as output, coalesce(t.total, 0) as tokens
  from (select day, count(*) filter (where active) as active, count(*) filter (where opened) as opened
        from stats_day group by day) d
  left join (select day, sum(input) as input, sum(cache_read) as cache_read, sum(cache_write) as cache_write,
                    sum(output) as output, sum(total) as total
             from stats_daily_tokens group by day) t using (day)
  order by d.day desc;
`;

/** Requests an address may send in an hour: an office behind one address, each computer sending a few a day. */
const LIMIT = 120;
const WINDOW_MS = 60 * 60 * 1000;
/** Installations an address may add in a day. An installation has at most a row for each day and agent known here, so
 * this bounds what one address can fill the database with. */
const NEW_LIMIT = 50;
const NEW_WINDOW_MS = 24 * 60 * 60 * 1000;
/** A desktop names no more (`MOST_AGENTS` in stats.rs). */
const MOST_AGENTS = 24;
const DAY_MS = 24 * 60 * 60 * 1000;
/** A desktop keeps 30 days; a clock may be a little off, and local days run ahead of UTC. */
const OLDEST_DAYS = 32;
const AHEAD_DAYS = 2;

/** More than anyone uses in a day: what an installation's day counts for at most, all agents together, so that a made-up
 * report can't drown the others. A bigger number is taken as this much rather than refused: the desktop's other days
 * still get in. */
const MOST_TOKENS = 2e10;
const count = z.number().int().min(0).max(Number.MAX_SAFE_INTEGER).transform((n) => Math.min(n, MOST_TOKENS));

const Report = z.object({
  install: z.string().uuid(),
  version: z.string().regex(/^[0-9A-Za-z][0-9A-Za-z.+_-]{0,39}$/),
  platform: z.enum(["mac", "windows", "linux"]),
  days: z
    .array(
      z.object({
        day: z.string().regex(/^\d{4}-\d{2}-\d{2}$/),
        opened: z.boolean(),
        active: z.boolean(),
        tokens: z
          .array(
            z.object({
              agent: z.string().regex(/^[a-z0-9][a-z0-9._-]{0,39}$/),
              input: count,
              cacheRead: count,
              cacheWrite: count,
              output: count,
            }),
          )
          .max(MOST_AGENTS),
      }),
    )
    .min(1)
    .max(40),
});

/** What agents not known here are counted as: the user's own (the desktop sends them as this), those of a desktop newer
 * than this server, and made-up names, which would otherwise add rows without end. */
const OTHER = "other";
const AGENTS = new Set(Object.keys(JSON.parse(file("agents/names.json")) as object));

type Used = z.infer<typeof Report>["days"][number]["tokens"][number];

/** A day's tokens with each agent once, the unknown ones added up. */
function byAgent(tokens: Used[]): Used[] {
  const found = new Map<string, Used>();
  for (const [name, t] of new Map(tokens.map((t) => [t.agent, t]))) {
    const agent = AGENTS.has(name) ? name : OTHER;
    const had = found.get(agent);
    const sum = (key: "input" | "cacheRead" | "cacheWrite" | "output") => (had?.[key] ?? 0) + t[key];
    found.set(agent, { agent, input: sum("input"), cacheRead: sum("cacheRead"), cacheWrite: sum("cacheWrite"), output: sum("output") });
  }
  return [...found.values()];
}

/** Whether `day` is one a desktop would send now (and a real date). */
export function plausible(day: string, now: number) {
  const at = Date.parse(`${day}T00:00:00Z`);
  if (Number.isNaN(at) || new Date(at).toISOString().slice(0, 10) !== day) return false;
  return at > now - OLDEST_DAYS * DAY_MS && at < now + AHEAD_DAYS * DAY_MS;
}

export function registerStats(app: FastifyInstance, pool: Pool) {
  const limit = new RateLimiter(LIMIT, WINDOW_MS);
  const newLimit = new RateLimiter(NEW_LIMIT, NEW_WINDOW_MS);
  // Not logged: the log has addresses, which these numbers are kept apart from.
  app.post("/v1/stats", { logLevel: "silent", bodyLimit: 256 * 1024 }, async (request, reply) => {
    if (!limit.allow(request.ip)) return reply.status(429).send({ error: "rateLimited" });
    const parsed = Report.safeParse(request.body);
    if (!parsed.success) return reply.status(400).send({ error: "invalidRequest" });
    const { install, version, platform } = parsed.data;
    // Days out of range are left out rather than refused: the rest would never get here.
    const days = parsed.data.days.filter((d) => plausible(d.day, Date.now()));
    // One statement for all rows; a day or agent named twice would hit the same row twice in it.
    const byDay = [...new Map(days.map((d) => [d.day, d])).values()];
    const tokens = byDay.flatMap((d) => byAgent(d.tokens).map((t) => ({ day: d.day, ...t })));
    if (!byDay.length) return { ok: true };
    try {
      const known = await pool.query("select 1 from stats_day where install = $1 limit 1", [install]);
      if (!known.rowCount && !newLimit.allow(request.ip)) return reply.status(429).send({ error: "rateLimited" });
      await keep(pool, { install, version, platform }, byDay, tokens);
    } catch (err) {
      // By the app's own log, as this route's is silent; without the row the error quotes, which has the installation.
      const { code, message } = err as { code?: string; message?: string };
      app.log.error({ code, message }, "usage statistics not stored");
      return reply.status(500).send({ error: "server" });
    }
    return { ok: true };
  });
}

type Day = z.infer<typeof Report>["days"][number];
type From = Pick<z.infer<typeof Report>, "install" | "version" | "platform">;

async function keep(pool: Pool, { install, version, platform }: From, byDay: Day[], tokens: (Day["tokens"][number] & { day: string })[]) {
  const client = await pool.connect();
  try {
    await client.query("begin");
    await client.query(
      `insert into stats_day (install, day, opened, active, version, platform)
       select $1, d.day, d.opened, d.active, $2, $3
       from unnest($4::date[], $5::boolean[], $6::boolean[]) as d (day, opened, active)
       on conflict (install, day) do update set
         opened = stats_day.opened or excluded.opened, active = stats_day.active or excluded.active,
         version = excluded.version, platform = excluded.platform`,
      [install, version, platform, byDay.map((d) => d.day), byDay.map((d) => d.opened), byDay.map((d) => d.active)],
    );
    await client.query(
      `insert into stats_tokens (install, day, agent, input, cache_read, cache_write, output)
       select $1, t.* from unnest($2::date[], $3::text[], $4::bigint[], $5::bigint[], $6::bigint[], $7::bigint[])
         as t (day, agent, input, cache_read, cache_write, output)
       on conflict (install, day, agent) do update set
         input = greatest(stats_tokens.input, excluded.input),
         cache_read = greatest(stats_tokens.cache_read, excluded.cache_read),
         cache_write = greatest(stats_tokens.cache_write, excluded.cache_write),
         output = greatest(stats_tokens.output, excluded.output)`,
      [
        install,
        tokens.map((t) => t.day),
        tokens.map((t) => t.agent),
        tokens.map((t) => t.input),
        tokens.map((t) => t.cacheRead),
        tokens.map((t) => t.cacheWrite),
        tokens.map((t) => t.output),
      ],
    );
    // Over all requests so far: each agent's biggest numbers may have come in different ones.
    await client.query(
      `update stats_tokens t
       set input = floor(t.input * d.share), cache_read = floor(t.cache_read * d.share),
           cache_write = floor(t.cache_write * d.share), output = floor(t.output * d.share)
       from (select day, $3::numeric / sum(input + cache_read + cache_write + output) as share
             from stats_tokens where install = $1 and day = any($2::date[]) group by day
             having sum(input + cache_read + cache_write + output) > $3::numeric) d
       where t.install = $1 and t.day = d.day`,
      [install, byDay.map((d) => d.day), MOST_TOKENS],
    );
    await client.query("commit");
  } catch (err) {
    await client.query("rollback").catch(() => {});
    throw err;
  } finally {
    client.release();
  }
}
