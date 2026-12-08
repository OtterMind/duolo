// 用手机端同样的密钥派生、认证头和消息格式走完整配对流程。
import { createCipheriv, createDecipheriv, createPublicKey, diffieHellman, generateKeyPairSync, hkdfSync, randomBytes, randomUUID } from "node:crypto";
import Fastify from "fastify";
import websocket from "@fastify/websocket";
import { expect, it } from "vitest";
import WebSocket from "ws";
import { registerDemo } from "../src/demo.js";
import { registerSite } from "../src/site.js";

it("isolates demo phones, consumes each invite once, and answers encrypted requests", async () => {
  const app = Fastify();
  await app.register(websocket);
  registerSite(app, "https://relay.example.org", registerDemo(app, "https://relay.example.org"));
  const base = await app.listen({ host: "127.0.0.1", port: 0 });
  const sockets: WebSocket[] = [];
  async function pair() {
    const html = await app.inject({ method: "POST", url: "/review-demo", headers: { "content-type": "text/plain" }, payload: "\r\n" });
    expect(html.headers["cache-control"]).toBe("no-store");
    const url = new URL(/href="(duolo:\/\/pair[^"]+)"/.exec(html.body)![1].replaceAll("&amp;", "&"));
    expect(url.searchParams.get("server")).toBe("https://relay.example.org/demo");
    const keys = generateKeyPairSync("x25519");
    const pub = keys.publicKey.export({ format: "der", type: "spki" }).subarray(-32);
    const desk = Buffer.from(url.searchParams.get("key")!, "base64url");
    const secret = Buffer.from(url.searchParams.get("secret")!, "base64url");
    const shared = diffieHellman({ privateKey: keys.privateKey, publicKey: createPublicKey({ format: "der", type: "spki", key: Buffer.concat([Buffer.from("302a300506032b656e032100", "hex"), desk]) }) });
    const key = (dir: string) => Buffer.from(hkdfSync("sha256", shared, secret, Buffer.concat([Buffer.from("duolo/v1 " + dir), desk, pub]), 32));
    const claim = () => app.inject({ method: "POST", url: "/demo/v1/pairings/claim", payload: { code: url.searchParams.get("code"),
      device: { name: "test", publicKey: pub.toString("base64"), platform: "android" } } });
    const { token, device, desktop } = (await claim()).json();
    expect((await claim()).statusCode).toBe(404);
    const ws = new WebSocket(base.replace("http:", "ws:") + "/demo/v1/connect", { headers: { authorization: "Bearer " + token } });
    sockets.push(ws);
    const queue: string[] = [];
    let wake: (() => void) | undefined;
    ws.on("message", raw => { queue.push(raw.toString()); wake?.(); });
    async function next() {
      if (!queue.length) await new Promise<void>(resolve => { wake = resolve; });
      wake = undefined;
      return JSON.parse(queue.shift()!);
    }
    expect((await next()).peers[0].id).toBe(desktop.id);
    function send(message: object) {
      const nonce = randomBytes(12), id = randomUUID(), text = Buffer.from(JSON.stringify({ v: 1, ...message }));
      const c = createCipheriv("chacha20-poly1305", key("phone->desktop"), nonce, { authTagLength: 16 });
      c.setAAD(Buffer.from(`duolo/v1\n${id}\n${device.id}\n${desktop.id}`), { plaintextLength: text.length });
      ws.send(JSON.stringify({ type: "send", id, to: desktop.id, body: Buffer.concat([Buffer.from([1]), nonce, c.update(text), c.final(), c.getAuthTag()]).toString("base64") }));
    }
    async function receive() {
      let m = await next();
      if (m.type === "sent") m = await next();
      const data = Buffer.from(m.body, "base64");
      const c = createDecipheriv("chacha20-poly1305", key("desktop->phone"), data.subarray(1, 13), { authTagLength: 16 });
      c.setAAD(Buffer.from(`duolo/v1\n${m.id}\n${desktop.id}\n${device.id}`), { plaintextLength: data.length - 29 });
      c.setAuthTag(data.subarray(-16));
      return JSON.parse(Buffer.concat([c.update(data.subarray(13, -16)), c.final()]).toString());
    }
    return { send, receive, token, device };
  }
  try {
    const a = await pair(), b = await pair();
    a.send({ type: "sync" });
    const first = (await a.receive()).tasks[0];
    expect(first.state).toBe("needs_you");
    a.send({ type: "command", id: randomUUID(), command: { type: "answer", task: first.id, option: 0, prompt: first.prompt.seq } });
    expect((await a.receive()).result.ok).toBe(true);
    expect((await a.receive()).events.at(-1).text).toBe("Allow");
    expect((await a.receive()).tasks[0].state).toBe("written");
    a.send({ type: "fetch", task: first.id, after: 0 });
    expect((await a.receive()).events.at(-1).text).toBe("Allow");
    b.send({ type: "sync" });
    expect((await b.receive()).tasks[0].state).toBe("needs_you");
    const unlink = (id: string) => app.inject({ method: "DELETE", url: "/demo/v1/devices/" + id, headers: { authorization: "Bearer " + a.token } });
    expect((await unlink(b.device.id)).statusCode).toBe(401);
    expect((await unlink(a.device.id)).statusCode).toBe(200);
  } finally {
    for (const ws of sockets) ws.terminate();
    await app.close();
  }
});
