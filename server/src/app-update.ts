// `GET /v1/app/latest`: the newest phone app for each system, which the apps ask to offer an update.
//
// The phone asks this server rather than the App Store or GitHub itself: GitHub is slow or blocked from mainland China
// and limits unauthenticated calls per address, and the App Store lookup answers per country. Fields are only ever
// added; a server without this route answers 404 and the phone stays quiet.

import type { FastifyInstance } from "fastify";

import type { ApkMirror } from "./apk.js";
import type { Releases } from "./releases.js";

export const APP_STORE_ID = "6839929556";
export const APP_STORE = `https://apps.apple.com/app/id${APP_STORE_ID}`;
export const PLAY_STORE = "https://play.google.com/store/apps/details?id=io.duolo.app";

const FRESH_MS = 60 * 60_000;
const RETRY_MS = 5 * 60_000;
const TIMEOUT_MS = 5_000;
/** Storefronts asked in turn until one lists the app. */
const COUNTRIES = ["us", "cn"];

/** The version on the App Store, read at most once an hour. */
export class AppStoreVersion {
  private version: string | null = null;
  private retryAt = 0;
  private pending: Promise<void> | null = null;

  constructor(
    private readonly fetcher: typeof fetch = (input, init) => fetch(input, init),
    private readonly now: () => number = Date.now,
  ) {}

  /** The version as last read, without waiting; starts a new read when it is old. */
  known(): string | null {
    if (this.now() >= this.retryAt) this.pending ??= this.read().finally(() => (this.pending = null));
    return this.version;
  }

  /** Waits for a read that is running (for tests and the first request). */
  async latest(): Promise<string | null> {
    this.known();
    await this.pending;
    return this.version;
  }

  private async read() {
    try {
      for (const country of COUNTRIES) {
        const res = await this.fetcher(`https://itunes.apple.com/lookup?id=${APP_STORE_ID}&country=${country}`, {
          signal: AbortSignal.timeout(TIMEOUT_MS),
        });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const version = ((await res.json()) as { results?: { version?: unknown }[] }).results?.[0]?.version;
        if (typeof version === "string" && /^\d+(\.\d+){0,2}$/.test(version)) {
          this.version = version;
          this.retryAt = this.now() + FRESH_MS;
          return;
        }
      }
      throw new Error("not listed");
    } catch (err) {
      this.retryAt = this.now() + RETRY_MS;
      console.error(`[app-update] App Store version: ${String(err)}`);
    }
  }
}

export interface LatestApps {
  /** Opened by the iPhone app; it updates through the App Store only. */
  ios: { version: string; url: string } | null;
  /** For an Android app not installed by Google Play: the .apk this server holds (the latest release's on GitHub when
   *  it keeps none; null while its first download is pending). */
  android: { version: string; url: string; sha256?: string } | null;
}

export function registerAppUpdates(
  app: FastifyInstance,
  publicUrl: string,
  releases: Releases,
  appStore: AppStoreVersion,
  apk?: ApkMirror,
) {
  const origin = new URL(publicUrl).origin;
  // Read both now, so the first phone already gets an answer.
  void releases.latest();
  void appStore.latest();
  app.get("/v1/app/latest", async (_, reply) => {
    const iosVersion = appStore.known();
    const held = apk?.current() ?? null;
    // With a mirror, only the .apk it holds: /download/apk sends anything else to GitHub, which phones using it can't reach.
    const androidVersion = apk ? held?.version : releases.known();
    const body: LatestApps = {
      ios: iosVersion ? { version: iosVersion, url: APP_STORE } : null,
      android: androidVersion
        ? { version: androidVersion, url: `${origin}/download/apk`, ...(held ? { sha256: held.sha256 } : {}) }
        : null,
    };
    return reply.header("cache-control", "public, max-age=600").send(body);
  });
}
