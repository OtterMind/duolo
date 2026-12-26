// Verify localized pages, legal documents, and JSON errors for unknown API routes.

import { existsSync, readFileSync, readdirSync } from "node:fs";

import Fastify from "fastify";
import { describe, expect, it } from "vitest";

import { Releases } from "../src/releases.js";
import { registerSite } from "../src/site.js";

// GitHub's latest.json, answered without the network; `reachable` turns it off.
let reachable = true;
const latest = async () => (reachable ? Response.json({ version: "0.2.38" }) : new Response("", { status: 502 }));

const app = Fastify();
const publicUrl = "https://relay.example.org:9443";
registerSite(app, publicUrl + "/", undefined, new Releases(latest as typeof fetch));

const get = (url: string, headers: Record<string, string> = {}) => app.inject({ method: "GET", url, headers });

describe("site", () => {
  it("shows the home page in the visitor's language", async () => {
    const en = await get("/");
    expect(en.statusCode).toBe(200);
    expect(en.headers["content-type"]).toContain("text/html");
    expect(en.body).toContain("Download for Mac");
    expect((await get("/", { "accept-language": "ja-JP,ja;q=0.9" })).body).toContain("Mac 版をダウンロード");
    expect((await get("/?lang=zh-CN", { "accept-language": "en" })).body).toContain("下载 Mac 版");
  });

  it("offers the visitor's own system first", async () => {
    const windows = { "user-agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64)" };
    expect((await get("/", windows)).body).toMatch(/id="[\w-]+-windows" checked/);
    expect((await get("/")).body).toMatch(/id="[\w-]+-mac" checked/);
    const phone = (await get("/", { "user-agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)" })).body;
    expect(phone).toContain("https://apps.apple.com/");
    expect(phone).toContain("relay.example.org:9443/download");
  });

  it("lists every package on the download page, with the latest version once known", async () => {
    await get("/download");
    const page = (await get("/download?lang=de")).body;
    expect(page).toContain("Neueste Version v0.2.38");
    for (const name of ["mac", "windows", "windows-msi", "appimage", "deb", "rpm", "cli", "apk"]) {
      expect(page).toContain(`href="/download/${name}"`);
    }
  });

  it("sends a download link straight to the file of the latest release", async () => {
    const to = async (url: string) => (await get(url)).headers.location;
    const release = "https://github.com/OtterMind/duolo/releases";
    expect(await to("/download/mac")).toBe(`${release}/download/v0.2.38/Duolo_0.2.38_universal.dmg`);
    expect(await to("/download/rpm-arm64")).toBe(`${release}/download/v0.2.38/Duolo-0.2.38-1.aarch64.rpm`);
    expect(await to("/download/mac-app")).toBe(`${release}/latest/download/Duolo.app.tar.gz`);
    expect(await to("/download/nothing")).toBe("/download");
    expect(await to("/download/__proto__")).toBe("/download");
  });

  it("serves cached downloads while one background refresh is pending", async () => {
    let now = 0;
    let calls = 0;
    let finish!: (response: Response) => void;
    const pending = new Promise<Response>(resolve => { finish = resolve; });
    const releases = new Releases(async () => ++calls === 1 ? Response.json({ version: "1.0.0" }) : pending, () => now);
    await releases.latest();
    now = 601_000;
    expect(await releases.url("mac")).toContain("/v1.0.0/");
    expect(await releases.url("windows")).toContain("/v1.0.0/");
    expect(calls).toBe(2);
    finish(Response.json({ version: "1.0.1" }));
    expect(await releases.latest()).toBe("1.0.1");
  });

  it("serves crawler metadata and icon aliases", async () => {
    expect((await get("/robots.txt")).body).toContain("Disallow: /v1/");
    expect((await get("/favicon.ico")).headers.location).toBe("/favicon.png");
    expect((await get("/apple-touch-icon.png")).headers.location).toBe("/icon.png");
  });

  it("uses the published tag if the updater download times out", async () => {
    const versions = new Releases(async url => {
      if (String(url).startsWith("https://api.github.com/")) {
        return Response.json({ tag_name: "v1.2.3", assets: [{ name: "latest.json" }] });
      }
      throw new Error("timeout");
    });
    expect(await versions.latest()).toBe("1.2.3");
  });

  it("falls back to the release page when GitHub can't be reached", async () => {
    reachable = false;
    try {
      const offline = Fastify();
      registerSite(offline, publicUrl, undefined, new Releases(latest as typeof fetch));
      const res = await offline.inject({ method: "GET", url: "/download/windows" });
      expect(res.headers.location).toBe("https://github.com/OtterMind/duolo/releases/latest");
      expect((await offline.inject({ method: "GET", url: "/download" })).body).not.toContain("v0.2.38");
    } finally {
      reachable = true;
    }
  });

  it("sends the QR code to the phone's own store, or offers Android both Google Play and the .apk", async () => {
    const to = async (ua: string) => (await get("/app", { "user-agent": ua })).headers.location;
    expect(await to("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)")).toMatch(/^https:\/\/apps\.apple\.com\//);
    expect(await to("Mozilla/5.0 (Macintosh; Intel Mac OS X 15_0)")).toBe("/download#phone");

    const android = "Mozilla/5.0 (Linux; Android 15; Pixel 9)";
    const en = await get("/app", { "user-agent": android });
    expect(en.statusCode).toBe(200);
    expect(en.headers["cache-control"]).toBe("no-store");
    expect(en.body).toContain("https://play.google.com/");
    expect(en.body).toContain('href="/download/apk"');
    // Google Play first, except in Chinese, where most phones have none.
    expect(en.body.indexOf("play.google.com/store")).toBeLessThan(en.body.indexOf('href="/download/apk"'));
    const zh = (await get("/app", { "user-agent": android, "accept-language": "zh-CN" })).body;
    expect(zh).toContain("下载 .apk");
    expect(zh.indexOf('href="/download/apk"')).toBeLessThan(zh.indexOf("play.google.com/store"));
  });

  it("asks a chat app's built-in browser to open the QR code's page in the browser", async () => {
    const wechat = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148 MicroMessenger/8.0.50";
    const ios = await get("/app", { "user-agent": wechat, "accept-language": "zh-CN" });
    expect(ios.statusCode).toBe(200);
    expect(ios.body).toContain("请在浏览器中打开");
    expect(ios.body).toContain("https://apps.apple.com/");
    expect(ios.body).not.toContain("/download/apk");
    expect(ios.body).not.toContain("安装 Android 版");
    const android = (await get("/app", { "user-agent": "Mozilla/5.0 (Linux; Android 14) MicroMessenger/8.0.49", "accept-language": "zh-CN" })).body;
    expect(android).toContain("请在浏览器中打开");
    expect(android).toContain('href="/download/apk"');
    // WeChat on a computer is no phone: the download page, as in any desktop browser.
    const desktop = await get("/app", { "user-agent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) MacWechat/3.8.10 MicroMessenger/6.8.0" });
    expect(desktop.statusCode).toBe(302);
    expect(desktop.headers.location).toBe("/download#phone");
  });

  it("serves the privacy policy and terms in English and Simplified Chinese", async () => {
    expect((await get("/privacy")).body).toContain("<h1>Privacy Policy</h1>");
    expect((await get("/privacy", { "accept-language": "zh-CN" })).body).toContain("<h1>隐私政策</h1>");
    expect((await get("/terms", { "accept-language": "zh-TW" })).body).toContain("<h1>使用条款</h1>");
    // 没有译本的语言：英文版，并说明有哪些语言。
    for (const route of ["/privacy", "/terms", "/privacy?lang=zh-CN", "/terms?lang=zh-CN"]) {
      const doc = (await get(route)).body;
      expect(doc).toContain("relay.example.org:9443");
      expect(doc).not.toContain("{{siteHost}}");
    }
    const fr = (await get("/privacy", { "accept-language": "fr" })).body;
    expect(fr).toContain("<h1>Privacy Policy</h1>");
    expect(fr).toContain("anglais et en chinois simplifié");
  });

  it("keeps the stores' account deletion link usable in both privacy policies", async () => {
    for (const lang of ["en", "zh-CN"]) {
      const doc = (await get(`/privacy?lang=${lang}`)).body;
      expect(doc).toContain('href="#deletion"');
      expect(doc).toContain('<h2 id="deletion">');
      expect(doc).toContain('href="https://github.com/OtterMind/duolo/issues/new"');
    }
  });

  it("serves the support page and icons", async () => {
    expect((await get("/support")).body).toContain("https://github.com/OtterMind/duolo/issues");
    const icon = await get("/icon.png");
    expect(icon.statusCode).toBe(200);
    expect(icon.headers["content-type"]).toBe("image/png");
  });

  it("uses the same agent icons as the plugins", async () => {
    const plugins = new URL("../../crates/duolo-agent/agents/", import.meta.url);
    const ids = readdirSync(plugins).filter((id) => existsSync(new URL(`${id}/icon.svg`, plugins)));
    expect(ids.length).toBeGreaterThanOrEqual(16);
    for (const id of ids) {
      const res = await get(`/agents/${id}.svg`);
      expect(res.headers["content-type"]).toBe("image/svg+xml");
      expect(res.body).toBe(readFileSync(new URL(`../../crates/duolo-agent/agents/${id}/icon.svg`, import.meta.url), "utf8"));
    }
  });

  it("calls the agents what the plugins do", () => {
    const plugins = new URL("../../crates/duolo-agent/agents/", import.meta.url);
    const field = (toml: string, name: string) => toml.match(new RegExp(`^${name} = "(.*?)"`, "m"))![1];
    const declared = readdirSync(plugins).filter((id) => existsSync(new URL(`${id}/agent.toml`, plugins))).map((id) => {
      const toml = readFileSync(new URL(`${id}/agent.toml`, plugins), "utf8");
      return [field(toml, "id"), field(toml, "name")];
    });
    // Out of date? Add the agent to server/site/agents/names.json.
    expect(JSON.parse(readFileSync(new URL("../site/agents/names.json", import.meta.url), "utf8"))).toEqual(Object.fromEntries(declared));
  });

  it("serves the install scripts and shows how to use them", async () => {
    for (const name of ["install.sh", "install.ps1"]) {
      const res = await get(`/${name}`);
      expect(res.statusCode).toBe(200);
      expect(res.headers["content-type"]).toBe("text/plain; charset=utf-8");
      expect(res.body).toContain(`'${publicUrl}' # @public-url`);
    }
    const home = (await get("/?lang=zh-CN", { host: "untrusted.example.org" })).body;
    expect(home).toContain(`content="${publicUrl}/icon.png"`);
    expect(home).toContain(`curl -fsSL ${publicUrl}/install.sh | sh`);
    expect(home).toContain(`irm ${publicUrl}/install.ps1 | iex`);
    expect(home).toContain("或者在终端里安装");
  });

  it("serves the Search Console verification file", async () => {
    expect((await get("/google469b369ac3a3a00d.html")).body).toBe("google-site-verification: google469b369ac3a3a00d.html");
  });

  it("keeps JSON 404s for the API and shows a page to browsers", async () => {
    const api = await get("/v1/nothing", { accept: "text/html" });
    expect(api.statusCode).toBe(404);
    expect(api.json()).toEqual({ error: "notFound" });
    const page = await get("/nothing", { accept: "text/html" });
    expect(page.statusCode).toBe(404);
    expect(page.body).toContain("Page not found.");
    expect(page.body).toContain(">relay.example.org:9443</a>");
  });
});
