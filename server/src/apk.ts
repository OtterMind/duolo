// The Android app's .apk, kept on this server's disk so phones that can't reach GitHub (mainland China) can still
// download it: `/download/apk` serves the copy here and only falls back to GitHub while there is none.
//
// The copy follows the latest release (the version `Releases` reads). A new one is downloaded once in the background,
// checked against the SHA-256 GitHub records for it (its `.sha256` file, or the asset's digest from the API), and only
// then put in place, so a half-written or tampered file is never served. The previous version is kept until the next
// one is ready. Every instance keeps its own copy; nothing is shared between them.

import { createHash } from "node:crypto";
import { createReadStream, createWriteStream, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";

import type { FastifyReply, FastifyRequest } from "fastify";

import { REPO, type Releases } from "./releases.js";

/** An .apk this server has, checked and ready to serve. */
export interface HeldApk {
  version: string;
  path: string;
  size: number;
  sha256: string;
}

const FILE = /^Duolo-(\d+\.\d+\.\d+)\.apk$/;
/** After a failed download, how long until the next try. */
const RETRY_MS = 10 * 60_000;
/** One download may take this long (a slow link from mainland China to GitHub). */
const DOWNLOAD_MS = 15 * 60_000;
const LOOKUP_MS = 10_000;
/** Larger than any build we ship; stops a wrong file from filling the disk. */
const MAX_BYTES = 400 * 1024 * 1024;

/** -1, 0 or 1 as `a` is older, the same as or newer than `b` (both `x.y.z`). */
export function compareVersions(a: string, b: string): number {
  const x = a.split(".").map(Number);
  const y = b.split(".").map(Number);
  for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i]! < y[i]! ? -1 : 1;
  return 0;
}

export class ApkMirror {
  private held: HeldApk | null = null;
  private pending: Promise<void> | null = null;
  private failed: { version: string; at: number } | null = null;

  constructor(
    private readonly dir: string,
    private readonly releases: Releases,
    private readonly fetcher: typeof fetch = (input, init) => fetch(input, init),
    private readonly now: () => number = Date.now,
  ) {
    mkdirSync(dir, { recursive: true });
    this.held = this.newestOnDisk();
    if (this.held) console.log(`[apk] serving ${this.held.version} from ${dir}`);
    this.update();
  }

  /** The newest .apk here, or null; also starts fetching a newer release when there is one. */
  current(): HeldApk | null {
    this.update();
    return this.held;
  }

  /** Finishes the download that is running, if any (for tests). */
  async settled(): Promise<void> {
    while (this.pending) await this.pending;
  }

  /** Downloads the latest release's .apk when this server doesn't have it yet (the version is read again every few
   *  minutes; reading it again costs nothing in between). */
  private update() {
    if (this.pending) return;
    this.pending = this.releases
      .latest()
      .then(async (version) => {
        if (!version || (this.held && compareVersions(this.held.version, version) >= 0)) return;
        if (this.failed?.version === version && this.now() < this.failed.at + RETRY_MS) return;
        try {
          this.held = await this.download(version);
          this.failed = null;
          this.prune();
          console.log(`[apk] downloaded ${version} (${this.held.size} bytes)`);
        } catch (err) {
          this.failed = { version, at: this.now() };
          console.error(`[apk] ${version}: ${String(err)}`);
        }
      })
      .finally(() => (this.pending = null));
  }

  private async download(version: string): Promise<HeldApk> {
    const name = `Duolo-${version}.apk`;
    const url = `${REPO}/releases/download/v${version}/${name}`;
    const expected = await this.expectedSha256(version, name, url);
    const res = await this.fetcher(url, { signal: AbortSignal.timeout(DOWNLOAD_MS) });
    if (!res.ok || !res.body) throw new Error(`HTTP ${res.status}`);
    const declared = Number(res.headers.get("content-length") ?? 0);
    if (declared > MAX_BYTES) throw new Error(`too large: ${declared} bytes`);

    const part = join(this.dir, `.${name}.part`);
    const hash = createHash("sha256");
    let size = 0;
    try {
      await pipeline(
        Readable.fromWeb(res.body as import("node:stream/web").ReadableStream),
        async function* (chunks: AsyncIterable<Buffer>) {
          for await (const chunk of chunks) {
            size += chunk.length;
            if (size > MAX_BYTES) throw new Error("too large");
            hash.update(chunk);
            yield chunk;
          }
        },
        createWriteStream(part),
      );
      const sha256 = hash.digest("hex");
      if (sha256 !== expected) throw new Error(`SHA-256 is ${sha256}, the release says ${expected}`);
      const path = join(this.dir, name);
      // The checksum first: a file without one is never picked up after a restart.
      writeFileSync(`${path}.sha256`, `${sha256}  ${name}\n`);
      renameSync(part, path);
      return { version, path, size, sha256 };
    } finally {
      rmSync(part, { force: true });
    }
  }

  /** The SHA-256 the release records for the file: its `.sha256` next to it, else the asset's digest in the API. */
  private async expectedSha256(version: string, name: string, url: string): Promise<string> {
    const sidecar = await this.fetcher(`${url}.sha256`, { signal: AbortSignal.timeout(LOOKUP_MS) }).catch(() => null);
    if (sidecar?.ok) {
      const hex = /^[0-9a-f]{64}\b/i.exec((await sidecar.text()).trim())?.[0];
      if (hex) return hex.toLowerCase();
    }
    const res = await this.fetcher(`https://api.github.com/repos/OtterMind/duolo/releases/tags/v${version}`, {
      signal: AbortSignal.timeout(LOOKUP_MS),
    });
    if (!res.ok) throw new Error(`release v${version}: HTTP ${res.status}`);
    const release = (await res.json()) as { assets?: { name: string; digest?: string | null }[] };
    const digest = release.assets?.find((asset) => asset.name === name)?.digest;
    const hex = /^sha256:([0-9a-f]{64})$/i.exec(digest ?? "")?.[1];
    if (!hex) throw new Error(`no SHA-256 recorded for ${name}`);
    return hex.toLowerCase();
  }

  /** The newest .apk on disk that has its checksum next to it. */
  private newestOnDisk(): HeldApk | null {
    let best: HeldApk | null = null;
    for (const entry of readdirSync(this.dir)) {
      const version = FILE.exec(entry)?.[1];
      if (!version || (best && compareVersions(version, best.version) <= 0)) continue;
      const path = join(this.dir, entry);
      try {
        const sha256 = readFileSync(`${path}.sha256`, "utf8").slice(0, 64);
        if (!/^[0-9a-f]{64}$/.test(sha256)) continue;
        best = { version, path, size: statSync(path).size, sha256 };
      } catch {
        // No checksum: not one this mirror finished.
      }
    }
    return best;
  }

  /** Keeps the one served and the one before it (a phone may be halfway through downloading that one). */
  private prune() {
    const versions = readdirSync(this.dir)
      .map((entry) => FILE.exec(entry)?.[1])
      .filter((v): v is string => !!v)
      .sort((a, b) => compareVersions(b, a));
    for (const version of versions.slice(2)) {
      const path = join(this.dir, `Duolo-${version}.apk`);
      rmSync(path, { force: true });
      rmSync(`${path}.sha256`, { force: true });
    }
  }
}

/** Sends the .apk, with one byte range when asked (a phone resuming a download on a weak connection). */
export function sendApk(request: FastifyRequest, reply: FastifyReply, apk: HeldApk) {
  const name = `Duolo-${apk.version}.apk`;
  reply
    .header("content-type", "application/vnd.android.package-archive")
    .header("content-disposition", `attachment; filename="${name}"`)
    .header("cache-control", "public, max-age=300")
    .header("accept-ranges", "bytes")
    .header("etag", `"${apk.sha256}"`)
    .header("x-content-type-options", "nosniff");
  const range = /^bytes=(\d*)-(\d*)$/.exec(request.headers.range ?? "");
  const ifRange = request.headers["if-range"];
  if (range && (range[1] || range[2]) && (!ifRange || ifRange === `"${apk.sha256}"`)) {
    let start = range[1] ? Number(range[1]) : apk.size - Number(range[2]);
    let end = range[1] && range[2] ? Number(range[2]) : apk.size - 1;
    start = Math.max(0, start);
    end = Math.min(end, apk.size - 1);
    if (start > end) return reply.status(416).header("content-range", `bytes */${apk.size}`).send();
    reply.status(206).header("content-range", `bytes ${start}-${end}/${apk.size}`).header("content-length", end - start + 1);
    return reply.send(request.method === "HEAD" ? undefined : createReadStream(apk.path, { start, end }));
  }
  reply.header("content-length", apk.size);
  return reply.send(request.method === "HEAD" ? undefined : createReadStream(apk.path));
}
