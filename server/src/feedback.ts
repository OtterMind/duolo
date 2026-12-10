// Feedback from Duolo users who have no signed-in GitHub CLI (docs/feedback.md): the desktop's feedback plugin
// sends here what it would otherwise send with `gh`, and this service acts on GitHub with a bot token kept only on
// the server (`FEEDBACK_GITHUB_TOKEN`, a fine-grained token with read and write access to the repository's
// issues). No sign-in: requests are limited per address and per installation, and in total per day.
//
//   POST /v1/feedback                      { title, body, kind?, install, key? } → { number, url }   files an issue;
//                                          the same key again answers with the same issue (`feedbackPending` while
//                                          the first try is still at GitHub)
//   POST /v1/feedback/:number/plus-one     { install } → { count }    "me too": one count per installation, kept
//                                                                     in a single comment the bot keeps up to date
//   GET  /v1/feedback/search?q=            → { issues: [{ number, title, url, state }] }     similar issues
//   GET  /v1/feedback/states?numbers=1,2   → { states: { "1": "open" | "done" | "declined" | "duplicate" } }
//
// Errors are codes (`{ error: "feedbackUnavailable" }`) the desktop shows in the user's language.

import type { FastifyInstance } from "fastify";
import type { Pool } from "pg";
import { z } from "zod";

import { RateLimiter } from "./push.js";

export interface FeedbackConfig {
  /** The bot's token; feedback through the server is off without it. */
  token: string;
  /** `owner/name` of the repository issues go to. */
  repo: string;
  /** GitHub's REST and GraphQL address (a fake one in tests). */
  apiUrl: string;
  /** Issues one address or one installation may file a day. */
  dailyPerSender: number;
  /** Issues the service files a day in all. */
  dailyTotal: number;
}

export function feedbackConfigFromEnv(env: NodeJS.ProcessEnv): FeedbackConfig {
  return {
    token: env.FEEDBACK_GITHUB_TOKEN ?? "",
    repo: env.FEEDBACK_REPO ?? "OtterMind/duolo",
    apiUrl: (env.FEEDBACK_GITHUB_API ?? "https://api.github.com").replace(/\/+$/, ""),
    dailyPerSender: count(env.FEEDBACK_DAILY_PER_SENDER, 10),
    dailyTotal: count(env.FEEDBACK_DAILY_TOTAL, 300),
  };
}

/** A limit from the environment; the default when it is unset or not a whole number (a typo must not lift it). */
function count(text: string | undefined, fallback: number) {
  const value = Number(text);
  return text !== undefined && text.trim() !== "" && Number.isInteger(value) && value >= 0 ? value : fallback;
}

export const FEEDBACK_SCHEMA = `
-- "Me too" on a feedback issue: one row per installation, counted in the bot's comment on the issue.
create table if not exists feedback_plus_one (
  issue integer not null,
  install text not null,
  created_at timestamptz not null default now(),
  primary key (issue, install)
);
-- The bot's comment that carries the count, one per issue, and the count it shows now.
create table if not exists feedback_comment (
  issue integer primary key,
  comment_id bigint not null
);
alter table feedback_comment add column if not exists shown integer not null default 0;
-- Issues filed today per sender (address, installation) and in all: shared by every instance, taken before GitHub
-- is asked and given back when it fails, so two requests at once can't both use the last one.
create table if not exists feedback_quota (
  key text not null,
  day date not null,
  used integer not null,
  primary key (key, day)
);
-- One issue per submission: a retry with the same key gets the issue the first try filed (or is still filing).
create table if not exists feedback_filed (
  key text primary key,
  number integer,
  url text,
  created_at timestamptz not null default now()
);
`;

const DAY_MS = 24 * 60 * 60 * 1000;
/** Searches and status lookups an address may make a minute (typing pauses, opening My feedback). */
const LOOKUP_LIMIT = 30;
const LOOKUP_WINDOW_MS = 60 * 1000;
/** "Me too"s an address may add a day. */
const PLUS_ONE_DAILY = 30;
/** How long search results and issue states are reused. */
const CACHE_MS = 5 * 60 * 1000;
const SIMILAR = 6;
const MAX_STATES = 50;
/** Marks the bot's counting comment. */
const COUNT_MARK = "<!-- duolo-feedback-count -->";
/** The first key of the advisory lock one issue's count is kept under. */
const COUNT_LOCK = 0x6662;

const Install = z.string().regex(/^[A-Za-z0-9_-]{8,64}$/);
const FileInput = z.object({
  title: z.string().trim().min(1).max(120),
  body: z.string().trim().min(1).max(6000),
  kind: z.enum(["bug", "feature"]).nullish(),
  install: Install,
  key: z.string().regex(/^[A-Za-z0-9_-]{8,64}$/).nullish(),
});
/** A submission still filing after this long was dropped (its instance stopped): a retry may take it over. */
const PENDING_FOR = "2 minutes";
/** How long a submission's issue is remembered for retries. */
const FILED_FOR = "7 days";

export type IssueState = "open" | "done" | "declined" | "duplicate";
export interface Similar {
  number: number;
  title: string;
  url: string;
  state: "open" | "closed";
}

class GitHubError extends Error {
  constructor(readonly status: number, message: string) {
    super(message);
  }
}

/** The few GitHub calls the service makes, as the bot. */
export class GitHub {
  constructor(
    private readonly config: FeedbackConfig,
    private readonly fetcher: typeof fetch = fetch,
  ) {}

  private async call<T>(method: string, path: string, body?: unknown): Promise<T> {
    const response = await this.fetcher(`${this.config.apiUrl}${path}`, {
      method,
      headers: {
        authorization: `Bearer ${this.config.token}`,
        accept: "application/vnd.github+json",
        "x-github-api-version": "2022-11-28",
        "user-agent": "duolo-feedback",
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(15_000),
    });
    if (!response.ok) throw new GitHubError(response.status, `${method} ${path}: ${response.status}`);
    return (await response.json()) as T;
  }

  async createIssue(title: string, body: string, labels: string[]) {
    const issue = await this.call<{ number: number; html_url: string }>("POST", `/repos/${this.config.repo}/issues`, {
      title,
      body,
      labels,
    });
    return { number: issue.number, url: issue.html_url };
  }

  /** Whether `number` is an issue (not a pull request) of the repository. */
  async isIssue(number: number) {
    try {
      const issue = await this.call<{ pull_request?: unknown }>("GET", `/repos/${this.config.repo}/issues/${number}`);
      return issue.pull_request === undefined;
    } catch (err) {
      if (err instanceof GitHubError && (err.status === 404 || err.status === 410)) return false;
      throw err;
    }
  }

  async comment(number: number, body: string) {
    const made = await this.call<{ id: number }>("POST", `/repos/${this.config.repo}/issues/${number}/comments`, { body });
    return made.id;
  }

  /** False when the comment is gone (someone deleted it). */
  async editComment(id: number, body: string) {
    try {
      await this.call("PATCH", `/repos/${this.config.repo}/issues/comments/${id}`, { body });
      return true;
    } catch (err) {
      if (err instanceof GitHubError && (err.status === 404 || err.status === 410)) return false;
      throw err;
    }
  }

  async search(text: string): Promise<Similar[]> {
    const q = `repo:${this.config.repo} is:issue ${text}`;
    const found = await this.call<{ items: { number: number; title: string; html_url: string; state: string }[] }>(
      "GET",
      `/search/issues?per_page=${SIMILAR}&q=${encodeURIComponent(q)}`,
    );
    return found.items.map((i) => ({ number: i.number, title: i.title, url: i.html_url, state: i.state === "open" ? "open" : "closed" }));
  }

  /** Each issue's state in one query. Issues that can't be had come back null and are left out. */
  async states(numbers: number[]): Promise<Record<number, IssueState>> {
    const [owner, name] = this.config.repo.split("/");
    const fields = numbers.map((n) => `i${n}: issue(number: ${n}) { number state stateReason }`).join(" ");
    const query = `query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { ${fields} } }`;
    const answer = await this.call<{ data?: { repository?: Record<string, { number: number; state: string; stateReason: string | null } | null> } }>(
      "POST",
      "/graphql",
      { query, variables: { owner, name } },
    );
    const states: Record<number, IssueState> = {};
    for (const issue of Object.values(answer.data?.repository ?? {})) {
      if (!issue) continue;
      states[issue.number] =
        issue.state === "OPEN" ? "open" : issue.stateReason === "NOT_PLANNED" ? "declined" : issue.stateReason === "DUPLICATE" ? "duplicate" : "done";
    }
    return states;
  }
}

/** Remembers answers for a while, dropping the oldest past a size. */
class Cache<T> {
  private readonly entries = new Map<string, { at: number; value: T }>();
  get(key: string, now = Date.now()) {
    const hit = this.entries.get(key);
    return hit && now - hit.at < CACHE_MS ? hit.value : undefined;
  }
  set(key: string, value: T, now = Date.now()) {
    this.entries.delete(key);
    this.entries.set(key, { at: now, value });
    if (this.entries.size > 5_000) this.entries.delete(this.entries.keys().next().value!);
  }
}

export function countComment(count: number) {
  const people = count === 1 ? "1 more Duolo user has" : `${count} more Duolo users have`;
  return `${COUNT_MARK}\n${people} run into this too.`;
}

export function registerFeedback(app: FastifyInstance, pool: Pool, config: FeedbackConfig, fetcher: typeof fetch = fetch) {
  const github = new GitHub(config, fetcher);
  const plusOnes = new RateLimiter(PLUS_ONE_DAILY, DAY_MS);
  const lookups = new RateLimiter(LOOKUP_LIMIT, LOOKUP_WINDOW_MS);
  const searches = new Cache<Similar[]>();
  const states = new Cache<IssueState>();

  /** Off without a token: the desktop then says feedback needs gh. */
  const available = () => config.token !== "";

  app.post("/v1/feedback", async (request, reply) => {
    if (!available()) return reply.status(503).send({ error: "feedbackUnavailable" });
    const input = FileInput.safeParse(request.body);
    if (!input.success) return reply.status(400).send({ error: "badRequest" });
    const { title, body, kind, install, key } = input.data;
    if (key) {
      const earlier = await claim(key);
      if (earlier === "pending") return reply.status(409).send({ error: "feedbackPending" });
      if (earlier) return earlier;
    }
    const quota: [string, number][] = [
      [`${config.repo}:ip:${request.ip}`, config.dailyPerSender],
      [`${config.repo}:install:${install}`, config.dailyPerSender],
      [`${config.repo}:all`, config.dailyTotal],
    ];
    if (!(await take(quota))) {
      if (key) await pool.query("delete from feedback_filed where key = $1 and number is null", [key]);
      return reply.status(429).send({ error: "rateLimited" });
    }
    try {
      const labels = kind === "bug" ? ["bug"] : kind === "feature" ? ["enhancement"] : [];
      const filed = await github.createIssue(title, body, labels);
      if (key) await pool.query("update feedback_filed set number = $2, url = $3 where key = $1", [key, filed.number, filed.url]);
      return filed;
    } catch (err) {
      request.log.warn({ err }, "feedback: filing the issue failed");
      await giveBack(quota.map(([k]) => k));
      if (key) await pool.query("delete from feedback_filed where key = $1 and number is null", [key]);
      return reply.status(502).send({ error: "feedbackFailed" });
    }
  });

  /**
   * Starts filing submission `key`: null when this request files it, the issue when an earlier try filed it, or
   * `pending` while an earlier try is still at GitHub. A try that stopped long ago is taken over.
   */
  async function claim(key: string): Promise<{ number: number; url: string } | "pending" | null> {
    await pool.query(`delete from feedback_filed where created_at < now() - interval '${FILED_FOR}'`);
    const mine = await pool.query(
      `insert into feedback_filed (key) values ($1)
       on conflict (key) do update set created_at = now()
         where feedback_filed.number is null and feedback_filed.created_at < now() - interval '${PENDING_FOR}'
       returning key`,
      [key],
    );
    if (mine.rowCount) return null;
    const { rows } = await pool.query("select number, url from feedback_filed where key = $1", [key]);
    return rows[0]?.number ? { number: rows[0].number as number, url: rows[0].url as string } : "pending";
  }

  /** Takes one from each of today's limits at once, or none when any is used up. */
  async function take(quota: [string, number][]) {
    if (quota.some(([, limit]) => limit <= 0)) return false;
    const client = await pool.connect();
    try {
      await client.query("begin");
      for (const [key, limit] of quota) {
        const taken = await client.query(
          `insert into feedback_quota (key, day, used) values ($1, current_date, 1)
           on conflict (key, day) do update set used = feedback_quota.used + 1 where feedback_quota.used < $2
           returning used`,
          [key, limit],
        );
        if (!taken.rowCount) {
          await client.query("rollback");
          return false;
        }
      }
      await client.query("commit");
      return true;
    } catch (err) {
      await client.query("rollback").catch(() => {});
      throw err;
    } finally {
      client.release();
    }
  }

  async function giveBack(keys: string[]) {
    await pool.query("update feedback_quota set used = used - 1 where key = any($1) and day = current_date and used > 0", [keys]);
  }

  app.post<{ Params: { number: string } }>("/v1/feedback/:number/plus-one", async (request, reply) => {
    if (!available()) return reply.status(503).send({ error: "feedbackUnavailable" });
    const number = Number(request.params.number);
    const install = Install.safeParse((request.body as { install?: unknown } | undefined)?.install);
    if (!Number.isSafeInteger(number) || number <= 0 || !install.success) return reply.status(400).send({ error: "badRequest" });
    if (!plusOnes.allow(`ip:${request.ip}`)) return reply.status(429).send({ error: "rateLimited" });
    try {
      if (!(await github.isIssue(number))) return reply.status(404).send({ error: "notFound" });
      await pool.query("insert into feedback_plus_one (issue, install) values ($1, $2) on conflict do nothing", [
        number,
        install.data,
      ]);
      return { count: await keepCount(number) };
    } catch (err) {
      request.log.warn({ err }, "feedback: me too failed");
      return reply.status(502).send({ error: "feedbackFailed" });
    }
  });

  /**
   * One comment per issue carries the count, brought up to date with the rows every time (so a retry after a failed
   * GitHub call mends it): made the first time, edited after, made again when someone deleted it. One request per
   * issue at a time (an advisory lock, across instances), so two first "me too"s don't make two comments.
   */
  async function keepCount(number: number) {
    const client = await pool.connect();
    try {
      await client.query("begin");
      await client.query("select pg_advisory_xact_lock($1, $2)", [COUNT_LOCK, number]);
      const counted = await client.query("select count(*)::int as count from feedback_plus_one where issue = $1", [number]);
      const count = counted.rows[0].count as number;
      const kept = (await client.query("select comment_id, shown from feedback_comment where issue = $1", [number])).rows[0];
      const body = countComment(count);
      let id = kept ? Number(kept.comment_id) : null;
      if (id !== null && kept.shown !== count && !(await github.editComment(id, body))) id = null;
      if (id === null) id = await github.comment(number, body);
      await client.query(
        `insert into feedback_comment (issue, comment_id, shown) values ($1, $2, $3)
         on conflict (issue) do update set comment_id = excluded.comment_id, shown = excluded.shown`,
        [number, id, count],
      );
      await client.query("commit");
      return count;
    } catch (err) {
      await client.query("rollback").catch(() => {});
      throw err;
    } finally {
      client.release();
    }
  }

  app.get<{ Querystring: { q?: string } }>("/v1/feedback/search", async (request, reply) => {
    if (!available()) return reply.status(503).send({ error: "feedbackUnavailable" });
    const text = (request.query.q ?? "").trim().slice(0, 120);
    if (text.length < 4) return { issues: [] };
    const cached = searches.get(text);
    if (cached) return { issues: cached };
    if (!lookups.allow(`ip:${request.ip}`)) return reply.status(429).send({ error: "rateLimited" });
    try {
      const issues = await github.search(text);
      searches.set(text, issues);
      return { issues };
    } catch (err) {
      request.log.warn({ err }, "feedback: search failed");
      return reply.status(502).send({ error: "feedbackFailed" });
    }
  });

  app.get<{ Querystring: { numbers?: string } }>("/v1/feedback/states", async (request, reply) => {
    if (!available()) return reply.status(503).send({ error: "feedbackUnavailable" });
    const numbers = [...new Set((request.query.numbers ?? "").split(",").map(Number))].filter((n) => Number.isSafeInteger(n) && n > 0);
    if (numbers.length > MAX_STATES) return reply.status(400).send({ error: "badRequest" });
    const known: Record<number, IssueState> = {};
    const missing: number[] = [];
    for (const n of numbers) {
      const state = states.get(String(n));
      if (state) known[n] = state;
      else missing.push(n);
    }
    if (missing.length) {
      if (!lookups.allow(`ip:${request.ip}`)) return reply.status(429).send({ error: "rateLimited" });
      try {
        for (const [n, state] of Object.entries(await github.states(missing))) {
          states.set(n, state);
          known[Number(n)] = state;
        }
      } catch (err) {
        request.log.warn({ err }, "feedback: issue states failed");
        return reply.status(502).send({ error: "feedbackFailed" });
      }
    }
    return { states: known };
  });
}
