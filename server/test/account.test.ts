// Accounts (docs/design/mobile-sign-in.md), on a real PostgreSQL as server.test.ts: a phone must sign in to pair, takes
// the anonymous computer into its account, signs in in the browser and takes its session with a verifier, and can
// delete everything.

import { createHash, randomBytes, randomUUID } from "node:crypto";
import type { AddressInfo } from "node:net";

import pg from "pg";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import WebSocket from "ws";

import { authOptions, createAuth } from "../src/auth.js";
import { buildApp } from "../src/app.js";
import { loadConfig } from "../src/config.js";
import { migrate } from "../src/db.js";
import { MemoryMailer } from "../src/mailer.js";

process.env.NODE_ENV = "test";
const ADMIN_URL = process.env.TEST_DATABASE_URL ?? "postgres://duolo:duolo@localhost:54329/duolo";
const dbName = `duolo_test_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
const mailer = new MemoryMailer();
let base = "";
let wsBase = "";
let db: pg.Pool;
let close: () => Promise<void>;

beforeAll(async () => {
  const admin = new pg.Client({ connectionString: ADMIN_URL });
  await admin.connect();
  await admin.query(`create database ${dbName}`);
  await admin.end();
  const databaseUrl = ADMIN_URL.replace(/\/[^/]*$/, `/${dbName}`);
  db = new pg.Pool({ connectionString: databaseUrl });
  const env = {
    NODE_ENV: "test",
    GITHUB_CLIENT_ID: "gh-client",
    GITHUB_CLIENT_SECRET: "gh-secret",
    REVIEW_EMAIL: "Review@Example.com",
    REVIEW_CODE: "246810",
  };
  const config = { ...loadConfig(env), databaseUrl, publicUrl: "http://localhost" };
  await migrate(db, authOptions(config, db, mailer));
  const app = await buildApp({ config, pool: db, auth: createAuth(config, db, mailer) });
  await app.listen({ port: 0, host: "127.0.0.1" });
  const { port } = app.server.address() as AddressInfo;
  base = `http://127.0.0.1:${port}`;
  wsBase = `ws://127.0.0.1:${port}`;
  close = async () => {
    await app.close();
    await db.end();
    const admin = new pg.Client({ connectionString: ADMIN_URL });
    await admin.connect();
    await admin.query(`drop database if exists ${dbName} with (force)`);
    await admin.end();
  };
});

afterAll(async () => close?.());

async function call(path: string, init: { method?: string; body?: unknown; token?: string; cookie?: string } = {}) {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (init.token) headers.authorization = `Bearer ${init.token}`;
  if (init.cookie) headers.cookie = init.cookie;
  const res = await fetch(base + path, {
    method: init.method ?? (init.body ? "POST" : "GET"),
    headers,
    body: init.body ? JSON.stringify(init.body) : undefined,
    redirect: "manual",
  });
  const text = await res.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {}
  return { status: res.status, json, headers: res.headers };
}

async function signIn(email: string) {
  await call("/v1/auth/email-otp/send-verification-otp", { body: { email, type: "sign-in" } });
  await new Promise((r) => setTimeout(r, 20));
  const otp = mailer.sent.filter((m) => m.to === email).at(-1)!.text.match(/\b\d{6}\b/)![0];
  const res = await call("/v1/auth/sign-in/email-otp", { body: { email, otp } });
  expect(res.status, JSON.stringify(res.json)).toBe(200);
  return { token: res.json.token as string, cookie: res.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ") };
}

const key = (c: string) => Buffer.alloc(32, c).toString("base64");

/** A computer as the desktop app makes one: anonymous, registered, with a pairing code. */
async function computer(name: string) {
  const { json } = await call("/v1/auth/sign-in/anonymous", { body: {} });
  const token = json.token as string;
  const device = (await call("/v1/devices", { token, body: { name, platform: "mac", publicKey: key(name[0]) } })).json.device;
  const code = async () => (await call("/v1/pairings", { token, method: "POST" })).json.code as string;
  return { token, id: device.id as string, userId: json.user.id as string, code };
}

const claim = (code: string, token?: string) =>
  call("/v1/pairings/claim", { token, body: { code, device: { name: "iPhone", platform: "ios", publicKey: key("p") } } });

function connect(token: string) {
  const socket = new WebSocket(`${wsBase}/v1/connect`, { headers: { authorization: `Bearer ${token}` } });
  const state = { hello: false, closed: null as number | null };
  socket.on("message", (data) => JSON.parse(data.toString()).type === "hello" && (state.hello = true));
  socket.on("close", (code) => (state.closed = code));
  return state;
}

async function until(what: string, done: () => boolean) {
  for (let i = 0; i < 100 && !done(); i++) await new Promise((r) => setTimeout(r, 20));
  expect(done(), what).toBe(true);
}

describe("accounts", () => {
  it("says sign-in is required and how", async () => {
    expect((await call("/v1/account/options")).json).toEqual({ required: true, methods: ["github", "email"] });
  });

  it("pairs only a signed-in phone, and the computer joins its account", async () => {
    const mac = await computer("Mac");
    const socket = connect(mac.token);
    await until("mac connected", () => socket.hello);
    const code = await mac.code();
    expect((await claim(code)).json).toEqual({ error: "signInRequired" });
    // Anonymous is not signed in.
    expect((await claim(code, mac.token)).json).toEqual({ error: "signInRequired" });

    const ada = await signIn("ada@example.com");
    const paired = await claim(code, ada.token);
    expect(paired.status, JSON.stringify(paired.json)).toBe(200);
    expect(paired.json.desktop.id).toBe(mac.id);
    // Its own session, not the one it signed in with.
    expect(paired.json.token).not.toBe(ada.token);

    // The computer reconnects as the account's; its token still works, and its anonymous user is gone.
    await until("mac moved", () => socket.closed === 4002);
    const devices = await call("/v1/devices", { token: mac.token });
    expect(devices.json.devices.map((d: { platform: string }) => d.platform).sort()).toEqual(["ios", "mac"]);
    const { rows } = await db.query('select id from "user" where id = $1', [mac.userId]);
    expect(rows).toEqual([]);
    expect((await call("/v1/account", { token: ada.token })).json.user).toMatchObject({ email: "ada@example.com" });
    expect((await call("/v1/account", { token: mac.token })).status).toBe(200);

    // Another phone of the same account pairs too.
    expect((await claim(await mac.code(), ada.token)).status).toBe(200);

    // Even when a signed-in host later invites a remote desktop `"client"`, that client token cannot read or wipe the
    // owner's account, list sessions, or hijack `/v1/account/native/done`.
    const clientInvite = await call("/v1/pairings/client", { token: mac.token, method: "POST" });
    expect(clientInvite.status).toBe(200);
    const clientClaim = await call("/v1/pairings/claim-client", {
      body: { code: clientInvite.json.code, device: { name: "Guest Client", publicKey: key("g") } },
    });
    expect(clientClaim.status).toBe(200);
    const guestToken = clientClaim.json.token as string;
    expect((await call("/v1/account", { token: guestToken })).status).toBe(403);
    expect((await call("/v1/account", { token: guestToken, method: "DELETE" })).status).toBe(403);
    expect((await call("/v1/auth/list-sessions", { token: guestToken })).status).toBe(403);
    const hijackDone = await call("/v1/account/native/done?flow=" + "a".repeat(43), { token: guestToken });
    expect(hijackDone.headers.get("location")).toContain("error=signInFailed");
    // And the guest's session was not deleted by a rejected `/native/done` probe.
    expect((await call("/v1/devices", { token: guestToken })).status).toBe(200);
  });

  it("keeps a computer in its account: another account can't pair, and the code is not used up", async () => {
    const mac = await computer("Mini");
    const code = await mac.code();
    const ada = await signIn("ada2@example.com");
    expect((await claim(code, ada.token)).status).toBe(200);
    const next = await mac.code();
    const bob = await signIn("bob@example.com");
    expect(await claim(next, bob.token)).toMatchObject({ status: 409, json: { error: "pairingOtherAccount" } });
    expect((await claim(next, ada.token)).status).toBe(200);
  });

  it("takes in a computer paired before signing in", async () => {
    const mac = await computer("Studio");
    const ada = await signIn("ada3@example.com");
    expect((await call("/v1/account/adopt", { body: { token: mac.token } })).status).toBe(401);
    expect(await call("/v1/account/adopt", { token: ada.token, body: { token: "nope" } })).toMatchObject({ status: 404 });
    expect((await call("/v1/account/adopt", { token: ada.token, body: { token: mac.token } })).json).toEqual({ ok: true });
    // Again is fine; another account's is not.
    expect((await call("/v1/account/adopt", { token: ada.token, body: { token: mac.token } })).json).toEqual({ ok: true });
    const bob = await signIn("bob2@example.com");
    expect((await call("/v1/account/adopt", { token: bob.token, body: { token: mac.token } })).status).toBe(409);
    expect((await call("/v1/devices", { token: mac.token })).status).toBe(200);
  });

  it("signs in in the phone's browser and hands the session over for the verifier only", async () => {
    const verifier = randomBytes(32).toString("base64url");
    const challenge = createHash("sha256").update(verifier).digest("base64url");
    // `start`, by whatever name the phone uses, goes on to `begin` at `PUBLIC_URL`, where the provider calls back.
    const malformed = await fetch(base + "/v1/account/native/start?provider=github", {
      headers: { accept: "text/html" }, redirect: "manual",
    });
    expect(malformed.headers.get("location")).toBe("duolo://signed-in?error=signInFailed");
    expect((await call("/v1/account/native/begin")).status).toBe(400);
    const hop = await call(`/v1/account/native/start?provider=github&challenge=${challenge}`);
    expect(hop.status).toBe(302);
    expect(hop.headers.get("location")).toBe(`http://localhost/v1/account/native/begin?provider=github&challenge=${challenge}`);
    const begin = (provider: string, challenge: string) => call(`/v1/account/native/begin?provider=${provider}&challenge=${challenge}`);
    expect((await begin("google", challenge)).status).toBe(400);
    expect((await begin("github", "short")).status).toBe(400);
    const start = await begin("github", challenge);
    expect(start.status).toBe(302);
    const to = new URL(start.headers.get("location")!);
    expect(to.origin + to.pathname).toBe("https://github.com/login/oauth/authorize");
    expect(to.searchParams.get("redirect_uri")).toBe("http://localhost/v1/auth/callback/github");
    expect(start.headers.getSetCookie().join()).toContain("state");
    const { rows } = await db.query("select id from native_sign_in where challenge = $1", [challenge]);
    const flow = rows[0].id as string;

    // Back without signing in (the user said no).
    const refused = await call(`/v1/account/native/done?flow=${flow}&error=access_denied`);
    expect(refused.headers.get("location")).toBe(`duolo://signed-in?flow=${flow}&error=signInFailed`);

    // Back signed in: the browser's session (as the callback leaves it) ends, and the phone gets one of its own.
    const browser = await signIn("eve@example.com");
    const done = await call(`/v1/account/native/done?flow=${flow}`, { cookie: browser.cookie });
    expect(done.status).toBe(302);
    expect(done.headers.get("location")).toBe(`duolo://signed-in?flow=${flow}`);
    expect((await call("/v1/account", { token: browser.token })).status).toBe(401);

    const wrong = await call("/v1/account/native/exchange", { body: { flow, verifier: "x".repeat(43) } });
    expect(wrong.json).toEqual({ error: "signInFailed" });
    // Taken: even the right verifier is too late now.
    expect((await call("/v1/account/native/exchange", { body: { flow, verifier } })).json).toEqual({ error: "signInExpired" });

    const again = (await begin("github", challenge)).headers.get("location");
    expect(again).toBeTruthy();
    const second = (await db.query("select id from native_sign_in where challenge = $1 and token is null", [challenge])).rows[0].id;
    await call(`/v1/account/native/done?flow=${second}`, { cookie: (await signIn("eve@example.com")).cookie });
    const ok = await call("/v1/account/native/exchange", { body: { flow: second, verifier } });
    expect(ok.status).toBe(200);
    expect((await call("/v1/account", { token: ok.json.token })).json.user).toMatchObject({ email: "eve@example.com" });
  });

  it("joins GitHub to an account, or makes one, only for an address GitHub has verified", async () => {
    // GitHub as better-auth asks it: a token for the code, the user, and the user's addresses.
    let emails: { email: string; primary: boolean; verified: boolean }[] = [];
    let githubId = 4000;
    const realFetch = globalThis.fetch;
    const github = vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      const url = String(input instanceof Request ? input.url : input);
      const json = (body: unknown) => new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });
      if (url.startsWith("https://github.com/login/oauth/access_token")) return json({ access_token: "gho_secret", token_type: "bearer", scope: "user:email" });
      if (url === "https://api.github.com/user") return json({ id: githubId, login: "someone", name: "Someone", email: null, avatar_url: "" });
      if (url === "https://api.github.com/user/emails") return json(emails);
      return realFetch(input, init);
    });
    try {
      /** Signs in with GitHub as `email`; where the callback sends the browser. */
      const signInWithGitHub = async (email: string, verified: boolean) => {
        emails = [{ email, primary: true, verified }];
        githubId++;
        const challenge = createHash("sha256").update(randomBytes(32)).digest("base64url");
        const start = await call(`/v1/account/native/begin?provider=github&challenge=${challenge}`);
        const state = new URL(start.headers.get("location")!).searchParams.get("state")!;
        const cookie = start.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ");
        const back = await call(`/v1/auth/callback/github?code=from-github&state=${state}`, { cookie });
        return back.headers.get("location") ?? "";
      };
      const githubOf = async (email: string) =>
        (await db.query(`select a.* from account a join "user" u on u.id = a."userId" where u.email = $1 and a."providerId" = 'github'`, [email])).rows;

      // Someone adds ada's address to their GitHub, unconfirmed: it doesn't get them into her account.
      const ada = await signIn("linked-ada@example.com");
      expect(await signInWithGitHub("linked-ada@example.com", false)).toContain("error=");
      expect(await githubOf("linked-ada@example.com")).toEqual([]);
      // Nor does it make an account for an address that has none, for its owner to sign in to later.
      expect(await signInWithGitHub("nobody-yet@example.com", false)).toContain("error=");
      expect((await db.query(`select 1 from "user" where email = 'nobody-yet@example.com'`)).rowCount).toBe(0);

      // Verified by GitHub: the same account, and GitHub's token is kept encrypted.
      expect(await signInWithGitHub("linked-ada@example.com", true)).not.toContain("error=");
      const [linked] = await githubOf("linked-ada@example.com");
      expect(linked.userId).toBe((await call("/v1/account", { token: ada.token })).json.user.id);
      expect(linked.accessToken).toBeTruthy();
      expect(linked.accessToken).not.toContain("gho_secret");
    } finally {
      github.mockRestore();
    }
  });

  it("sends an address only so many codes, from wherever asked", async () => {
    const send = () => call("/v1/auth/email-otp/send-verification-otp", { body: { email: "Flooded@Example.com", type: "sign-in" } });
    for (let i = 0; i < 5; i++) expect((await send()).status).toBe(200);
    const refused = await send();
    expect(refused.status).toBe(429);
    expect(refused.json).toEqual({ error: "tooManyCodes" });
    expect(Number(refused.headers.get("retry-after"))).toBeGreaterThan(0);
    expect((await call("/v1/auth/email-otp/send-verification-otp", { body: { email: "flooded@example.com", type: "sign-in" } })).status).toBe(429);
  });

  it("signs app review in with its code, without mail", async () => {
    const before = mailer.sent.length;
    expect((await call("/v1/auth/email-otp/send-verification-otp", { body: { email: "review@example.com", type: "sign-in" } })).status).toBe(200);
    const res = await call("/v1/auth/sign-in/email-otp", { body: { email: "review@example.com", otp: "246810" } });
    expect(res.status).toBe(200);
    expect(mailer.sent.length).toBe(before);
  });

  it("signs out, but not a device", async () => {
    const ada = await signIn("ada4@example.com");
    const mac = await computer("Old Mac");
    const paired = await claim(await mac.code(), ada.token);
    expect((await call("/v1/account/sign-out", { token: paired.json.token, method: "POST" })).status).toBe(409);
    expect((await call("/v1/account/sign-out", { token: ada.token, method: "POST" })).json).toEqual({ ok: true });
    expect((await call("/v1/account", { token: ada.token })).status).toBe(401);
    expect((await call("/v1/devices", { token: paired.json.token })).status).toBe(200);
  });

  it("deletes the account with its devices", async () => {
    const ada = await signIn("ada5@example.com");
    const mac = await computer("Laptop");
    const paired = await claim(await mac.code(), ada.token);
    const socket = connect(mac.token);
    await until("mac connected", () => socket.hello);
    expect((await call("/v1/account", { token: ada.token, method: "DELETE" })).json).toEqual({ ok: true });
    await until("mac unlinked", () => socket.closed === 4401);
    for (const token of [ada.token, mac.token, paired.json.token]) {
      expect((await call("/v1/devices", { token })).status).toBe(401);
    }
    const { rows } = await db.query('select 1 from "user" where email = $1', ["ada5@example.com"]);
    expect(rows).toEqual([]);
  });
});
