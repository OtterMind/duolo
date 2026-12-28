// The usage statistics page, `/admin/stats` (site/admin/stats.*), for the addresses in ADMIN_EMAILS.
//
// An admin signs in with a code mailed to their address, as to any account. That makes a cookie of its own, good for
// 12 hours and only here; the account's session (90 days, held by devices too) opens nothing. The cookie names the
// address, signed: every instance can check it, and each request checks the address is still an admin's.
//
// The page has totals only: installation ids never leave the database. It is in Chinese only: it is Duolo's own staff
// who read it, not users.

import { createHmac, timingSafeEqual } from "node:crypto";

import type { FastifyInstance, FastifyReply, FastifyRequest } from "fastify";
import type { Pool } from "pg";
import { z } from "zod";

import type { Auth } from "./auth.js";
import type { Config } from "./config.js";
import { RateLimiter } from "./push.js";
import { file } from "./site.js";
import { plausible } from "./stats.js";

const COOKIE = "duolo_admin";
const TTL_SECONDS = 12 * 60 * 60;
/** Codes an address may try in ten minutes. */
const SIGN_IN_LIMIT = 20;
const SIGN_IN_WINDOW_MS = 10 * 60 * 1000;
/** How many agents the page draws apart; it has as many colors (`COLORS` in stats.js). */
const DRAWN = 5;
const CSP =
  "default-src 'none'; script-src 'self'; connect-src 'self'; img-src 'self'; style-src 'self' 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const SignIn = z.object({ email: z.string().trim().toLowerCase().email().max(254), otp: z.string().regex(/^\d{6}$/) });

const Query = z.object({
  /** The day in Beijing, wherever the reader is: days are the users' local ones, and "today" is still being counted. */
  today: z.string().regex(/^\d{4}-\d{2}-\d{2}$/).refine((day) => plausible(day, Date.now())),
  range: z.enum(["7", "30", "90"]).transform(Number),
  platform: z.enum(["all", "mac", "windows", "linux"]),
});

export interface AdminDeps {
  config: Config;
  pool: Pool;
  auth: Auth;
}

export function registerAdmin(app: FastifyInstance, { config, pool, auth }: AdminDeps) {
  if (!config.adminEmails.length) return;
  const limit = new RateLimiter(SIGN_IN_LIMIT, SIGN_IN_WINDOW_MS);
  const secure = config.publicUrl.startsWith("https:") ? "; Secure" : "";
  const isAdmin = (email: string) => config.adminEmails.includes(email.toLowerCase());
  const sign = (payload: string) => createHmac("sha256", config.authSecret).update(`duolo-admin:${payload}`).digest();

  // The email-otp plugin's own call; `Auth`'s type doesn't list what plugins add.
  const { signInEmailOTP: signInWithCode } = auth.api as unknown as {
    signInEmailOTP(input: { body: { email: string; otp: string } }): Promise<{ token: string; user: { email: string } }>;
  };

  function setCookie(reply: FastifyReply, value: string, maxAge: number) {
    reply.header("set-cookie", `${COOKIE}=${value}; Path=/admin; Max-Age=${maxAge}; HttpOnly; SameSite=Strict${secure}`);
  }

  function newCookie(email: string) {
    const payload = Buffer.from(JSON.stringify({ email, until: Date.now() + TTL_SECONDS * 1000 })).toString("base64url");
    return `${payload}.${sign(payload).toString("base64url")}`;
  }

  /** The admin a request comes from; null when not signed in, or no longer an admin. */
  function adminOf(request: FastifyRequest): string | null {
    const value = request.headers.cookie?.split(/;\s*/).find((c) => c.startsWith(`${COOKIE}=`))?.slice(COOKIE.length + 1);
    const [payload, signature] = value?.split(".") ?? [];
    if (!payload || !signature) return null;
    const [given, wanted] = [Buffer.from(signature, "base64url"), sign(payload)];
    if (given.length !== wanted.length || !timingSafeEqual(given, wanted)) return null;
    const { email, until } = JSON.parse(Buffer.from(payload, "base64url").toString()) as { email: string; until: number };
    return until > Date.now() && isAdmin(email) ? email : null;
  }

  for (const [path, name, type] of [
    ["/admin/stats", "admin/stats.html", "text/html"],
    ["/admin/stats.js", "admin/stats.js", "text/javascript"],
    ["/admin/stats.css", "admin/stats.css", "text/css"],
  ]) {
    app.get(path, (_request, reply) =>
      reply
        .header("content-type", `${type}; charset=utf-8`)
        .header("cache-control", "no-cache")
        .header("content-security-policy", CSP)
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .header("x-robots-tag", "noindex")
        .send(file(name)),
    );
  }

  // The code itself is asked for at `/v1/auth/email-otp/send-verification-otp`, which limits how many an address gets.
  app.post("/admin/stats/sign-in", async (request, reply) => {
    if (!limit.allow(request.ip)) return reply.status(429).send({ error: "rateLimited" });
    const input = SignIn.safeParse(request.body);
    if (!input.success) return reply.status(400).send({ error: "badRequest" });
    let signedIn;
    try {
      signedIn = await signInWithCode({ body: input.data });
    } catch (err) {
      const status = (err as { statusCode?: number }).statusCode ?? 500;
      if (status >= 500) throw err;
      return reply.status(401).send({ error: "wrongCode" });
    }
    // Only the address was wanted: the account's session isn't used.
    await (await auth.$context).internalAdapter.deleteSession(signedIn.token);
    const { email } = signedIn.user;
    // Said only to who has shown the address is theirs: nobody can ask who the admins are.
    if (!isAdmin(email)) return reply.status(403).send({ error: "notAdmin" });
    request.log.info("admin signed in");
    setCookie(reply, newCookie(email), TTL_SECONDS);
    return { email };
  });

  app.post("/admin/stats/sign-out", async (_request, reply) => {
    setCookie(reply, "", 0);
    return { ok: true };
  });

  app.get("/admin/stats/data", async (request, reply) => {
    reply.header("cache-control", "no-store");
    const email = adminOf(request);
    if (!email) return reply.status(401).send({ error: "unauthorized" });
    const query = Query.safeParse(request.query);
    if (!query.success) return reply.status(400).send({ error: "badRequest" });
    return { email, ...(await readStats(pool, query.data)) };
  });
}

/** What the page shows: `range` days up to and including `today`. Counts are of installations. */
async function readStats(pool: Pool, { today, range, platform }: z.infer<typeof Query>) {
  // $1 today, $2 how many days, $3 platform. A desktop's row for a day says which system it was.
  const args = [today, range, platform];
  const inRange = "day > $1::date - $2::int and day <= $1::date";
  const rows = async (sql: string, values: unknown[] = args) => (await pool.query(sql, values)).rows;
  const [days, tokens, periods, platforms, versions, most] = await Promise.all([
    // Every day of the range, also those nobody used it. New: the first day an installation told about.
    rows(
      `with firsts as (select install, min(day) as day from stats_day group by install)
       select g.day::date::text as day, count(d.install) filter (where d.active)::int as active,
              count(d.install) filter (where d.opened)::int as opened, count(f.install)::int as fresh
       from generate_series($1::date - $2::int + 1, $1::date, interval '1 day') as g (day)
       left join stats_day d on d.day = g.day::date and ($3 = 'all' or d.platform = $3)
       left join firsts f on f.install = d.install and f.day = d.day
       group by g.day order by g.day`,
    ),
    // 12 days more than a week's range needs: the last whole day's tokens are compared with the week before.
    rows(
      `select t.day::text as day, t.agent, sum(t.input)::float8 as input, sum(t.cache_read)::float8 as "cacheRead",
              sum(t.cache_write)::float8 as "cacheWrite", sum(t.output)::float8 as output
       from stats_tokens t join stats_day d using (install, day)
       where t.day > $1::date - greatest($2::int, 12) and t.day <= $1::date and ($3 = 'all' or d.platform = $3)
       group by t.day, t.agent order by t.day, t.agent`,
    ),
    // Up to yesterday, as today isn't over, with the period before each to compare with.
    rows(
      `select count(distinct install) filter (where day = $1::date - 1)::int as day,
              count(distinct install) filter (where day = $1::date - 8)::int as "dayBefore",
              count(distinct install) filter (where day >= $1::date - 7)::int as week,
              count(distinct install) filter (where day between $1::date - 14 and $1::date - 8)::int as "weekBefore",
              count(distinct install) filter (where day >= $1::date - 30)::int as month,
              count(distinct install) filter (where day < $1::date - 30)::int as "monthBefore"
       from stats_day
       where active and day between $1::date - 60 and $1::date - 1 and ($2 = 'all' or platform = $2)`,
      [today, platform],
    ),
    rows(
      `select platform as name, count(distinct install)::int as installs from stats_day
       where active and ${inRange} and ($3 = 'all' or platform = $3) group by platform order by installs desc, name`,
    ),
    // Each installation's newest version in the range.
    rows(
      `select version as name, count(*)::int as installs from (
         select distinct on (install) install, version from stats_day
         where active and ${inRange} and ($3 = 'all' or platform = $3) order by install, day desc
       ) as latest group by version order by installs desc, name`,
    ),
    // The agents drawn in a color of their own: the most used in 90 days on all systems, so that no filter on the page
    // changes an agent's color.
    rows(
      `select agent from stats_tokens
       where day > $1::date - 90 and day <= $1::date and agent <> 'other'
       group by agent order by sum(input + cache_read + cache_write + output) desc, agent limit $2`,
      [today, DRAWN],
    ),
  ]);
  const drawn = most.map((row) => row.agent as string);
  // What the agents are called, as their plugins declare it; one this server doesn't know keeps its id.
  const known = new Map(Object.entries(JSON.parse(file("agents/names.json")) as Record<string, string>));
  const ids = new Set([...drawn, ...tokens.map((row) => row.agent as string)]);
  const names = Object.fromEntries([...ids].map((id) => [id, known.get(id) ?? id]));
  return { today, range, platform, days, tokens, periods: periods[0], platforms, versions, drawn, names };
}
