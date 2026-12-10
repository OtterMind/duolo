// Feedback from Duolo users who have no signed-in GitHub CLI (docs/feedback.md): the desktop's feedback plugin
// sends here what it would otherwise send with `gh`, and this service acts on GitHub with a bot token kept only on
// the server (`FEEDBACK_GITHUB_TOKEN`, a fine-grained token with read and write access to the repository's
// issues). No sign-in: requests are limited per address and per installation, and in total per day.
//
//   POST /v1/feedback                      { title, body, kind?, install } → { number, url }   files an issue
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
    dailyPerSender: Number(env.FEEDBACK_DAILY_PER_SENDER ?? 10),
    dailyTotal: Number(env.FEEDBACK_DAILY_TOTAL ?? 300),
  };
}

export const FEEDBACK_SCHEMA = `
-- "Me too" on a feedback issue: one row per installation, counted in the bot's comment on the issue.
create table if not exists feedback_plus_one (
  issue integer not null,
  install text not null,
  created_at timestamptz not null default now(),
  primary key (issue, install)
);
-- The bot's comment that carries the count, one per issue.
create table if not exists feedback_comment (
  issue integer primary key,
  comment_id bigint not null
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

const Install = z.string().regex(/^[A-Za-z0-9_-]{8,64}$/);
const FileInput = z.object({
  title: z.string().trim().min(1).max(120),
  body: z.string().trim().min(1).max(6000),
  kind: z.enum(["bug", "feature"]).nullish(),
  install: Install,
});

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

  async editComment(id: number, body: string) {
    await this.call("PATCH", `/repos/${this.config.repo}/issues/comments/${id}`, { body });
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
  const perSender = new RateLimiter(config.dailyPerSender, DAY_MS);
  const total = new RateLimiter(config.dailyTotal, DAY_MS);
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
    const { title, body, kind, install } = input.data;
    if (!perSender.allow(`ip:${request.ip}`) || !perSender.allow(`install:${install}`) || !total.allow("all")) {
      return reply.status(429).send({ error: "rateLimited" });
    }
    try {
      const labels = kind === "bug" ? ["bug"] : kind === "feature" ? ["enhancement"] : [];
      return await github.createIssue(title, body, labels);
    } catch (err) {
      request.log.warn({ err }, "feedback: filing the issue failed");
      return reply.status(502).send({ error: "feedbackFailed" });
    }
  });

  app.post<{ Params: { number: string } }>("/v1/feedback/:number/plus-one", async (request, reply) => {
    if (!available()) return reply.status(503).send({ error: "feedbackUnavailable" });
    const number = Number(request.params.number);
    const install = Install.safeParse((request.body as { install?: unknown } | undefined)?.install);
    if (!Number.isSafeInteger(number) || number <= 0 || !install.success) return reply.status(400).send({ error: "badRequest" });
    if (!plusOnes.allow(`ip:${request.ip}`)) return reply.status(429).send({ error: "rateLimited" });
    try {
      if (!(await github.isIssue(number))) return reply.status(404).send({ error: "notFound" });
      const added = await pool.query(
        "insert into feedback_plus_one (issue, install) values ($1, $2) on conflict do nothing",
        [number, install.data],
      );
      const { rows } = await pool.query("select count(*)::int as count from feedback_plus_one where issue = $1", [number]);
      const count = rows[0].count as number;
      if (added.rowCount) await keepCount(number, count);
      return { count };
    } catch (err) {
      request.log.warn({ err }, "feedback: me too failed");
      return reply.status(502).send({ error: "feedbackFailed" });
    }
  });

  /** One comment per issue carries the count: made the first time, edited after. */
  async function keepCount(number: number, count: number) {
    const { rows } = await pool.query("select comment_id from feedback_comment where issue = $1", [number]);
    const body = countComment(count);
    if (rows[0]) return github.editComment(Number(rows[0].comment_id), body);
    const id = await github.comment(number, body);
    await pool.query(
      "insert into feedback_comment (issue, comment_id) values ($1, $2) on conflict (issue) do update set comment_id = excluded.comment_id",
      [number, id],
    );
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
