// Accounts, as phones use them (docs/design/mobile-sign-in.md). better-auth signs in (auth.ts); this adds what a native
// app needs around it:
//
//   GET    /v1/account/options         Whether a phone must sign in to pair, and the ways it can
//   GET    /v1/account/native/start    The phone's browser starts signing in with Google or GitHub, on to `begin`
//   GET    /v1/account/native/begin    …at `PUBLIC_URL`, off to the provider
//   GET    /v1/account/native/done     …and back here: on to `duolo://signed-in?flow=…`
//   POST   /v1/account/native/exchange The phone takes its session, with the verifier of the challenge it started with
//   GET    /v1/account                 Who is signed in
//   POST   /v1/account/adopt           Takes a computer paired before signing in (by the phone's token for it) into the account
//   POST   /v1/account/sign-out        Ends this session
//   DELETE /v1/account                 Deletes the account and all that is in it
//
// A computer never signs in: it is anonymous until a signed-in phone pairs with it, and then joins that phone's account.

import { createHash, randomBytes } from "node:crypto";

import type { FastifyInstance, FastifyReply, FastifyRequest } from "fastify";
import { fromNodeHeaders } from "better-auth/node";
import { z } from "zod";

import { signInMethods, type Auth } from "./auth.js";
import type { Config } from "./config.js";
import { RateLimiter } from "./push.js";
import type { Hub } from "./relay.js";
import type { Store } from "./store.js";

/** How long signing in in the browser may take. */
const NATIVE_TTL_MS = 10 * 60 * 1000;
/** Sign-ins an address may start or finish in ten minutes. */
const NATIVE_LIMIT = 30;
const NATIVE_WINDOW_MS = 10 * 60 * 1000;
/** base64url of a SHA-256: the challenge (and the flow id, 32 random bytes). */
const B64URL_32 = /^[A-Za-z0-9_-]{43}$/;

const b64url = (data: Buffer) => data.toString("base64url");

export interface AccountDeps {
  config: Config;
  auth: Auth;
  store: Store;
  hub: Hub;
}

export function registerAccount(app: FastifyInstance, { config, auth, store, hub }: AccountDeps) {
  const nativeLimit = new RateLimiter(NATIVE_LIMIT, NATIVE_WINDOW_MS);

  /** The request's session when it is of a signed-in (not anonymous) non-client user. */
  async function signedIn(headers: FastifyRequest["headers"]) {
    const session = await auth.api.getSession({ headers: fromNodeHeaders(headers) });
    if (!session || (session.user as { isAnonymous?: boolean | null }).isAnonymous) return null;
    if ((await store.deviceBySession(session.session.id))?.platform === "client") return null;
    return session;
  }

  /** Rejects remote desktop `"client"` sessions from account inspection or mutation endpoints. */
  async function requireSignedInAccount(request: FastifyRequest, reply: FastifyReply) {
    const session = await auth.api.getSession({ headers: fromNodeHeaders(request.headers) });
    if (!session) {
      reply.status(401).send({ error: "unauthorized" });
      return null;
    }
    const bound = await store.deviceBySession(session.session.id);
    if (bound?.platform === "client") {
      reply.status(403).send({ error: "forbidden" });
      return null;
    }
    if ((session.user as { isAnonymous?: boolean | null }).isAnonymous) {
      reply.status(401).send({ error: "unauthorized" });
      return null;
    }
    return session;
  }

  /** Takes user `from` into account `into`: true when it is in it now. Only an anonymous user can be taken in; its
   * devices reconnect as the account's. */
  async function takeIn(from: string, into: string) {
    if (from === into) return true;
    const moved = await store.devicesOf(from);
    if (!(await store.mergeAnonymous(from, into))) return false;
    for (const device of moved) hub.reconnect(device.id);
    return true;
  }

  app.get("/v1/account/options", async () => ({ required: config.account.required, methods: signInMethods(config) }));

  // ---- Google and GitHub, in the phone's browser ----
  //
  // The phone makes a verifier and opens `start` with its SHA-256. better-auth goes to the provider and back to `done`,
  // which makes the phone a session of its own (the browser's is ended) and hands the browser on to the app. The app
  // takes the session with the verifier: another app that catches `duolo://` can't, and the token is never in a URL.

  const publicUrl = config.publicUrl.replace(/\/$/, "");

  const browserInput = z.object({
    provider: z.enum(["google", "github"]).refine(provider => signInMethods(config).includes(provider)),
    challenge: z.string().regex(B64URL_32),
  });
  function failed(request: FastifyRequest, reply: FastifyReply, status: 400 | 502) {
    request.log.warn({ stage: status === 400 ? "invalid_input" : "provider_start" }, "native sign-in failed");
    reply.header("cache-control", "no-store");
    // Return browsers to the app's localized retry UI. Keep API errors for non-browser callers.
    if (request.headers.accept?.includes("text/html")) return reply.redirect("duolo://signed-in?error=signInFailed");
    return reply.status(status).send({ error: status === 400 ? "badRequest" : "server" });
  }

  // The phone opens `start` by the name it pairs with, which may be another name for this server. The provider calls
  // back at `PUBLIC_URL`, and better-auth checks a cookie there that ties its answer to this browser, so the browser
  // goes on to `PUBLIC_URL` first. Always, as the server can't tell by which name it was reached (the gateway may
  // rewrite `Host`).
  app.get("/v1/account/native/start", async (request, reply) => {
    const input = browserInput.safeParse(request.query);
    if (!input.success) return failed(request, reply, 400);
    const query = new URLSearchParams(input.data);
    return reply.header("cache-control", "no-store").redirect(`${publicUrl}/v1/account/native/begin?${query}`);
  });

  app.get("/v1/account/native/begin", async (request, reply) => {
    const query = browserInput.safeParse(request.query);
    if (!query.success) return failed(request, reply, 400);
    if (!nativeLimit.allow(request.ip)) return reply.status(429).send({ error: "rateLimited" });
    const flow = b64url(randomBytes(32));
    await store.startNativeSignIn(flow, query.data.challenge, NATIVE_TTL_MS);
    const done = `${publicUrl}/v1/account/native/done?flow=${flow}`;
    const response = await auth.handler(
      new Request(`${publicUrl}/v1/auth/sign-in/social`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ provider: query.data.provider, callbackURL: done, errorCallbackURL: done, disableRedirect: true }),
      }),
    );
    const body = (await response.json().catch(() => null)) as { url?: string } | null;
    if (!response.ok || !body?.url) return failed(request, reply, 502);
    request.log.info({ provider: query.data.provider, stage: "redirect" }, "native sign-in");
    // The cookie that ties the provider's answer to this browser.
    reply.header("set-cookie", response.headers.getSetCookie());
    return reply.redirect(body.url);
  });

  app.get("/v1/account/native/done", async (request, reply) => {
    const { flow = "", error } = request.query as { flow?: string; error?: string };
    const back = (params: Record<string, string>) =>
      reply.header("cache-control", "no-store").redirect(`duolo://signed-in?${new URLSearchParams({ flow, ...params })}`);
    if (request.headers.authorization) {
      request.log.warn({ stage: "bearer_rejected" }, "native sign-in failed");
      return back({ error: "signInFailed" });
    }
    const session = await auth.api.getSession({ headers: fromNodeHeaders(request.headers) });
    if (
      !session ||
      error ||
      (session.user as { isAnonymous?: boolean | null }).isAnonymous ||
      (await store.deviceBySession(session.session.id)) !== null
    ) {
      request.log.warn({ stage: error ? "provider_error" : "missing_session" }, "native sign-in failed");
      return back({ error: "signInFailed" });
    }
    const ctx = await auth.$context;
    // The browser's session ends here; the phone gets its own.
    await ctx.internalAdapter.deleteSession(session.session.token);
    if (!B64URL_32.test(flow)) return back({ error: "signInFailed" });
    const own = await ctx.internalAdapter.createSession(session.user.id, false);
    if (!own || !(await store.finishNativeSignIn(flow, own.token))) {
      if (own) await ctx.internalAdapter.deleteSession(own.token);
      return back({ error: "signInExpired" });
    }
    return back({});
  });

  app.post("/v1/account/native/exchange", async (request, reply) => {
    if (!nativeLimit.allow(request.ip)) return reply.status(429).send({ error: "rateLimited" });
    const input = z.object({ flow: z.string().regex(B64URL_32), verifier: z.string().min(43).max(128) }).safeParse(request.body);
    if (!input.success) return reply.status(400).send({ error: "badRequest" });
    // Taken once, right or wrong: a verifier can't be guessed at.
    const taken = await store.takeNativeSignIn(input.data.flow);
    if (!taken) return reply.status(404).send({ error: "signInExpired" });
    if (b64url(createHash("sha256").update(input.data.verifier).digest()) !== taken.challenge) {
      const ctx = await auth.$context;
      await ctx.internalAdapter.deleteSession(taken.token);
      return reply.status(403).send({ error: "signInFailed" });
    }
    request.log.info({ stage: "exchange" }, "native sign-in");
    return { token: taken.token };
  });

  // ---- The account ----

  app.get("/v1/account", async (request, reply) => {
    const session = await requireSignedInAccount(request, reply);
    if (!session) return;
    const { id, email, name } = session.user;
    return { user: { id, email, name } };
  });

  app.post("/v1/account/adopt", async (request, reply) => {
    const session = await requireSignedInAccount(request, reply);
    if (!session) return;
    const input = z.object({ token: z.string().min(1).max(512) }).safeParse(request.body);
    if (!input.success) return reply.status(400).send({ error: "badRequest" });
    const owner = await store.userOfToken(input.data.token);
    if (!owner) return reply.status(404).send({ error: "notFound" });
    if (!(await takeIn(owner, session.user.id))) return reply.status(409).send({ error: "pairingOtherAccount" });
    return { ok: true };
  });

  app.post("/v1/account/sign-out", async (request, reply) => {
    const session = await auth.api.getSession({ headers: fromNodeHeaders(request.headers) });
    if (!session) return reply.status(401).send({ error: "unauthorized" });
    // A device's session ends by removing the device (`DELETE /v1/devices/:id`), which also tells its computer.
    const bound = await store.deviceBySession(session.session.id);
    if (bound?.platform === "client") return reply.status(403).send({ error: "forbidden" });
    if (bound) return reply.status(409).send({ error: "badRequest" });
    const ctx = await auth.$context;
    await ctx.internalAdapter.deleteSession(session.session.token);
    return { ok: true };
  });

  app.delete("/v1/account", async (request, reply) => {
    const session = await requireSignedInAccount(request, reply);
    if (!session) return;
    const devices = await store.devicesOf(session.user.id);
    await store.deleteUser(session.user.id);
    // Computers sign in anew, anonymously, as they do whenever their device is removed.
    for (const device of devices) hub.disconnect(device.id, device.userId);
    return { ok: true };
  });

  return { signedIn, takeIn };
}
