// Verify localized pages, legal documents, and JSON errors for unknown API routes.

import { existsSync, readFileSync, readdirSync } from "node:fs";

import Fastify from "fastify";
import { describe, expect, it } from "vitest";

import { registerSite } from "../src/site.js";

const app = Fastify();
const publicUrl = "https://relay.example.org:9443";
registerSite(app, publicUrl + "/");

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
