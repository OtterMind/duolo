// The .apk kept on this server, and `GET /v1/app/latest`, against a fake GitHub and App Store.

import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import Fastify from "fastify";
import { afterEach, describe, expect, it } from "vitest";

import { ApkMirror, compareVersions } from "../src/apk.js";
import { AppStoreVersion, registerAppUpdates } from "../src/app-update.js";
import { Releases } from "../src/releases.js";
import { registerSite } from "../src/site.js";

const RELEASES = "https://github.com/OtterMind/duolo/releases";
const sha = (data: Buffer) => createHash("sha256").update(data).digest("hex");

/** A fake GitHub: `version` is the latest release; `files` what each release has; `sidecar` whether .sha256 files exist. */
function github(state: { version: string; files: Record<string, Buffer>; sidecar: boolean; digest?: string; calls: string[] }) {
  return (async (input: string | URL | Request) => {
    const url = String(input instanceof Request ? input.url : input);
    state.calls.push(url);
    if (url === `${RELEASES}/latest/download/latest.json`) return Response.json({ version: state.version });
    const tag = /\/releases\/tags\/v([\d.]+)$/.exec(url)?.[1];
    if (tag) {
      const name = `Duolo-${tag}.apk`;
      const data = state.files[tag];
      return data ? Response.json({ assets: [{ name, digest: state.digest ?? `sha256:${sha(data)}` }] }) : new Response("", { status: 404 });
    }
    const file = /\/releases\/download\/v([\d.]+)\/Duolo-[\d.]+\.apk(\.sha256)?$/.exec(url);
    if (file) {
      const data = state.files[file[1]!];
      if (!data) return new Response("", { status: 404 });
      if (file[2]) return state.sidecar ? new Response(`${sha(data)}  Duolo-${file[1]}.apk\n`) : new Response("", { status: 404 });
      return new Response(data, { headers: { "content-length": String(data.length) } });
    }
    return new Response("", { status: 404 });
  }) as typeof fetch;
}

const dirs: string[] = [];
const tempDir = () => {
  const dir = mkdtempSync(join(tmpdir(), "duolo-apk-"));
  dirs.push(dir);
  return dir;
};
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

describe("apk mirror", () => {
  it("compares versions as numbers", () => {
    expect(compareVersions("0.2.10", "0.2.9")).toBe(1);
    expect(compareVersions("0.2.9", "0.2.9")).toBe(0);
    expect(compareVersions("0.1.99", "0.2.0")).toBe(-1);
  });

  it("downloads the latest .apk, checks it, serves it with ranges, and follows the next release", async () => {
    const one = Buffer.from("apk one ".repeat(1000));
    const two = Buffer.from("apk two ".repeat(1200));
    const state = { version: "0.2.40", files: { "0.2.40": one } as Record<string, Buffer>, sidecar: true, calls: [] as string[] };
    const fetcher = github(state);
    let now = 0;
    const releases = new Releases(fetcher, () => now);
    const dir = tempDir();
    const apk = new ApkMirror(dir, releases, fetcher, () => now);
    await apk.settled();
    expect(apk.current()).toMatchObject({ version: "0.2.40", size: one.length, sha256: sha(one) });

    const app = Fastify();
    registerSite(app, "https://relay.example.org", undefined, releases, apk);
    const whole = await app.inject({ method: "GET", url: "/download/apk" });
    expect(whole.statusCode).toBe(200);
    expect(whole.headers["content-type"]).toBe("application/vnd.android.package-archive");
    expect(whole.headers["content-disposition"]).toContain("Duolo-0.2.40.apk");
    expect(whole.rawPayload.equals(one)).toBe(true);
    const part = await app.inject({ method: "GET", url: "/download/apk", headers: { range: "bytes=10-19" } });
    expect(part.statusCode).toBe(206);
    expect(part.headers["content-range"]).toBe(`bytes 10-19/${one.length}`);
    expect(part.rawPayload.equals(one.subarray(10, 20))).toBe(true);
    const tail = await app.inject({ method: "GET", url: "/download/apk", headers: { range: "bytes=-5" } });
    expect(tail.rawPayload.equals(one.subarray(one.length - 5))).toBe(true);
    expect((await app.inject({ method: "GET", url: "/download/apk", headers: { range: `bytes=${one.length}-` } })).statusCode).toBe(416);

    // A new release: the old file is served until the new one is checked and in place.
    state.version = "0.2.41";
    state.files["0.2.41"] = two;
    now += 11 * 60_000;
    expect(apk.current()?.version).toBe("0.2.40");
    await apk.settled();
    expect(apk.current()?.version).toBe("0.2.41");
    expect((await app.inject({ method: "GET", url: "/download/apk" })).rawPayload.equals(two)).toBe(true);

    // After a restart the checked file is picked up without downloading again.
    state.calls.length = 0;
    const again = new ApkMirror(dir, new Releases(fetcher, () => now), fetcher, () => now);
    expect(again.current()?.version).toBe("0.2.41");
    await again.settled();
    expect(state.calls.some((url) => url.endsWith(".apk"))).toBe(false);
  });

  it("takes the checksum from the API when the release has no .sha256, and never serves a file that doesn't match it", async () => {
    const data = Buffer.from("the real apk");
    const state = { version: "0.2.40", files: { "0.2.40": data } as Record<string, Buffer>, sidecar: false, calls: [] as string[] };
    const dir = tempDir();
    const good = new ApkMirror(dir, new Releases(github(state)), github(state));
    await good.settled();
    expect(good.current()?.sha256).toBe(sha(data));

    const bad = tempDir();
    const tampered = { ...state, digest: `sha256:${"0".repeat(64)}`, calls: [] as string[] };
    const mirror = new ApkMirror(bad, new Releases(github(tampered)), github(tampered));
    await mirror.settled();
    expect(mirror.current()).toBeNull();
    expect(readdirSync(bad)).toEqual([]);

    // Without a copy here, the download goes to GitHub.
    const app = Fastify();
    const releases = new Releases(github(tampered));
    registerSite(app, "https://relay.example.org", undefined, releases, mirror);
    await releases.latest();
    expect((await app.inject({ method: "GET", url: "/download/apk" })).headers.location).toBe(`${RELEASES}/download/v0.2.40/Duolo-0.2.40.apk`);
    // Nor is the .apk the page's first choice while it would come from GitHub.
    const page = (await app.inject({ method: "GET", url: "/app", headers: { "user-agent": "Mozilla/5.0 (Linux; Android 14)" } })).body;
    expect(page.indexOf("play.google.com/store")).toBeLessThan(page.indexOf('href="/download/apk"'));
  });

  it("ignores a file left without its checksum (a download cut off by a restart)", async () => {
    const dir = tempDir();
    writeFileSync(join(dir, "Duolo-0.2.39.apk"), "half");
    const state = { version: "0.2.40", files: {} as Record<string, Buffer>, sidecar: true, calls: [] as string[] };
    const mirror = new ApkMirror(dir, new Releases(github(state)), github(state));
    expect(mirror.current()).toBeNull();
    await mirror.settled();
    expect(existsSync(join(dir, "Duolo-0.2.39.apk"))).toBe(true);
  });
});

describe("GET /v1/app/latest", () => {
  it("gives the App Store version for iPhones and the .apk here for Android", async () => {
    const data = Buffer.from("apk");
    const state = { version: "0.2.41", files: { "0.2.41": data } as Record<string, Buffer>, sidecar: true, calls: [] as string[] };
    const releases = new Releases(github(state));
    const countries: string[] = [];
    const store = new AppStoreVersion((async (input: string | URL | Request) => {
      const country = new URL(String(input)).searchParams.get("country")!;
      countries.push(country);
      return Response.json({ results: country === "cn" ? [{ version: "0.2.40" }] : [] });
    }) as typeof fetch);
    const apk = new ApkMirror(tempDir(), releases, github(state));
    await Promise.all([apk.settled(), store.latest(), releases.latest()]);

    const app = Fastify();
    registerAppUpdates(app, "https://relay.example.org/", releases, store, apk);
    const res = await app.inject({ method: "GET", url: "/v1/app/latest" });
    expect(res.statusCode).toBe(200);
    expect(res.json()).toEqual({
      ios: { version: "0.2.40", url: "https://apps.apple.com/app/id6839929556" },
      android: { version: "0.2.41", url: "https://relay.example.org/download/apk", sha256: sha(data) },
    });
    expect(countries).toEqual(["us", "cn"]);
  });

  it("offers Android only the .apk the mirror holds, and the release's without a mirror", async () => {
    // The release is out, but its .apk can't be fetched yet.
    const state = { version: "0.2.41", files: {} as Record<string, Buffer>, sidecar: true, calls: [] as string[] };
    const releases = new Releases(github(state));
    const store = new AppStoreVersion((async () => new Response("", { status: 503 })) as typeof fetch);
    const apk = new ApkMirror(tempDir(), releases, github(state));
    await Promise.all([apk.settled(), store.latest(), releases.latest()]);
    expect(releases.known()).toBe("0.2.41");

    const mirrored = Fastify();
    registerAppUpdates(mirrored, "https://relay.example.org", releases, store, apk);
    expect((await mirrored.inject({ method: "GET", url: "/v1/app/latest" })).json()).toEqual({ ios: null, android: null });

    const plain = Fastify();
    registerAppUpdates(plain, "https://relay.example.org", releases, store);
    expect((await plain.inject({ method: "GET", url: "/v1/app/latest" })).json()).toEqual({
      ios: null,
      android: { version: "0.2.41", url: "https://relay.example.org/download/apk" },
    });
  });

  it("answers with nothing it doesn't know", async () => {
    const releases = new Releases((async () => new Response("", { status: 502 })) as typeof fetch);
    const store = new AppStoreVersion((async () => new Response("", { status: 503 })) as typeof fetch);
    await Promise.all([store.latest(), releases.latest()]);
    const app = Fastify();
    registerAppUpdates(app, "https://relay.example.org", releases, store);
    expect((await app.inject({ method: "GET", url: "/v1/app/latest" })).json()).toEqual({ ios: null, android: null });
  });
});
