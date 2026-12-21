// 演示电脑只在内存中处理示例任务；配对、会话和指令都与用户账号及真实中继隔离。
import { createCipheriv, createDecipheriv, createPublicKey, diffieHellman, generateKeyPairSync, hkdfSync, randomBytes, randomUUID } from "node:crypto";
import type { FastifyInstance, FastifyRequest } from "fastify";
import type { WebSocket } from "ws";
import { z } from "zod";
import { t, type Locale } from "./i18n.js";

const minute = 60_000;
const prefix = "/demo/v1";
const agent = { kind: "demo", name: "Duolo" };
const project = { id: "demo", name: "Duolo", branch: "main", branches: ["main"] };
type Fields = Record<string, unknown>;
type Event = Fields & { seq: number; at: number };
type Task = { id: number; title: string; events: Event[]; waiting: boolean; reviewed: boolean };
type Result = { ok: boolean; task?: number; error?: string };

class Workspace {
  private revision = Date.now();
  private next = 1;
  private tasks: Task[] = [];
  private results = new Map<string, Result>();
  constructor(private locale: Locale) {
    const task = this.addTask("README.md");
    task.waiting = true;
    this.record(task, "tool", { tool: "Read", target: "README.md" });
    this.record(task, "prompt", this.prompt());
  }
  private prompt() {
    return { question: t(this.locale, "chat.asks", { agent: agent.name }), detail: "README.md",
      options: [t(this.locale, "chat.allow"), t(this.locale, "chat.deny")] };
  }
  private record(task: Task, type: string, fields: Fields) {
    task.events.push({ type, agent: 0, task: task.id, at: Date.now(), seq: task.events.length + 1, ...fields });
  }
  private addTask(title: string) {
    const task: Task = { id: this.next++, title, waiting: false, reviewed: false, events: [] };
    this.tasks.push(task);
    this.record(task, "task_created", { title, branch: "main" });
    return task;
  }
  private overview() {
    return { v: 1, type: "overview", rev: this.revision, projects: [project], agents: [agent], writer: agent.kind, reviewer: agent.kind,
      tasks: this.tasks.map(task => {
        const last = task.events.at(-1)!;
        return { id: task.id, project: project.id, title: task.title, untitled: false, repo: "", branch: "main",
          status: task.waiting ? "needs_input" : "idle", state: task.waiting ? "needs_you" : task.reviewed ? "passed" : "written",
          writer: agent, reviewer: agent, since: last.at, updatedAt: last.at, seq: last.seq,
          last: task.events.findLast(e => e.type === "message")?.text ?? "",
          ...(task.waiting ? { prompt: { seq: last.seq, ...this.prompt() } } : {}),
          ...(task.reviewed ? { review: { finishedAt: last.at, ok: true, verdict: "pass", issues: 0, summary: "README.md" } } : {}) };
      }) };
  }
  private execute(c: Fields): Result {
    if (c.type === "create_task" && c.project === project.id && typeof c.prompt === "string" && this.tasks.length < 20) {
      const task = this.addTask(c.prompt.slice(0, 80));
      this.record(task, "message", { speaker: "user", text: c.prompt.slice(0, 1024) });
      return { ok: true, task: task.id };
    }
    const task = this.tasks.find(item => item.id === c.task);
    if (!task) return { ok: false, error: "taskNotFound" };
    if (task.events.length >= 100 && c.type !== "close_task") return { ok: false, error: "server" };
    switch (c.type) {
      case "answer":
        if (!task.waiting || c.prompt !== task.events.at(-1)?.seq || (c.option !== 0 && c.option !== 1)) return { ok: false, error: "promptChanged" };
        this.record(task, "message", { speaker: "user", text: this.prompt().options[c.option] });
        break;
      case "send_message":
        if (typeof c.text !== "string") return { ok: false, error: "badRequest" };
        this.record(task, "message", { speaker: "user", text: c.text.slice(0, 1024) });
        break;
      case "start_review":
        this.record(task, "review_finished", { ok: true, verdict: "pass", issues: 0, summary: "README.md" });
        break;
      case "close_task": this.tasks = this.tasks.filter(item => item !== task); break;
      case "interrupt": this.record(task, "status", { status: "idle" }); break;
      default: return { ok: false, error: "badRequest" };
    }
    task.waiting = false;
    task.reviewed = c.type === "start_review";
    return { ok: true };
  }
  handle(m: Fields): object[] {
    if (m.type === "sync") return [this.overview()];
    if (m.type === "fetch") {
      const task = this.tasks.find(task => task.id === m.task);
      if (!task) return [];
      // The first page names the fetch it answers, as the computer does.
      const request = typeof m.request === "string" ? { request: m.request } : {};
      const items: object[] = [{ v: 1, type: "events", task: task.id, latest: task.events.length, events: task.events.filter(e => e.seq > Number(m.after)), ...request }];
      if (task.reviewed) items.push({ v: 1, type: "review", task: task.id, finishedAt: task.events.at(-1)!.at, output: "README.md" });
      return items;
    }
    if (m.type !== "command" || typeof m.id !== "string" || m.id.length > 100 || !m.command || typeof m.command !== "object") return [];
    const command = m.command as Fields;
    const changed = this.tasks.find(task => task.id === command.task);
    const previous = changed?.events.length ?? 0;
    let result = this.results.get(m.id);
    if (!result) {
      result = this.results.size < 200 ? this.execute(command) : { ok: false, error: "server" };
      if (this.results.size < 200) this.results.set(m.id, result);
      if (result.ok) this.revision++;
    }
    const replies: object[] = [{ v: 1, type: "result", id: m.id, result }];
    if (changed && changed.events.length > previous) {
      replies.push({ v: 1, type: "events", task: changed.id, events: changed.events.slice(previous), latest: changed.events.length });
    }
    return [...replies, this.overview()];
  }
}

function invitation(locale: Locale) {
  const keys = generateKeyPairSync("x25519");
  return { keys, raw: keys.publicKey.export({ format: "der", type: "spki" }).subarray(-32), secret: randomBytes(32), locale, expires: Date.now() + 10 * minute };
}
type Invite = ReturnType<typeof invitation>;
function session(invite: Invite, phoneKey: Buffer, platform: "ios" | "android") {
  const pub = createPublicKey({ format: "der", type: "spki", key: Buffer.concat([Buffer.from("302a300506032b656e032100", "hex"), phoneKey]) });
  const shared = diffieHellman({ privateKey: invite.keys.privateKey, publicKey: pub });
  const key = (dir: string) => Buffer.from(hkdfSync("sha256", shared, invite.secret, Buffer.concat([Buffer.from("duolo/v1 " + dir), invite.raw, phoneKey]), 32));
  return { phone: randomUUID(), platform, desktop: randomUUID(), publicKey: invite.raw.toString("base64"), name: t(invite.locale, "site.demo"),
    expires: Date.now() + 90 * minute, read: key("phone->desktop"), write: key("desktop->phone"), workspace: new Workspace(invite.locale), socket: undefined as WebSocket | undefined };
}
type Session = ReturnType<typeof session>;
const peer = (s: Session) => ({ id: s.desktop, name: s.name, publicKey: s.publicKey, platform: "linux", online: true });
const aad = (id: string, from: string, to: string) => Buffer.from(`duolo/v1\n${id}\n${from}\n${to}`);
function receive(s: Session, id: string, body: string) {
  const bytes = Buffer.from(body, "base64");
  if (bytes.length < 29 || bytes[0] !== 1) throw Error("bad frame");
  const cipher = createDecipheriv("chacha20-poly1305", s.read, bytes.subarray(1, 13), { authTagLength: 16 });
  cipher.setAAD(aad(id, s.phone, s.desktop), { plaintextLength: bytes.length - 29 });
  cipher.setAuthTag(bytes.subarray(-16));
  return JSON.parse(Buffer.concat([cipher.update(bytes.subarray(13, -16)), cipher.final()]).toString());
}
function outgoing(s: Session, message: object) {
  const id = randomUUID(), nonce = randomBytes(12), text = Buffer.from(JSON.stringify(message));
  const cipher = createCipheriv("chacha20-poly1305", s.write, nonce, { authTagLength: 16 });
  cipher.setAAD(aad(id, s.desktop, s.phone), { plaintextLength: text.length });
  const body = Buffer.concat([Buffer.from([1]), nonce, cipher.update(text), cipher.final(), cipher.getAuthTag()]);
  return { type: "message", id, from: s.desktop, at: new Date().toISOString(), body: body.toString("base64") };
}
const claim = z.object({ code: z.string().length(24), device: z.object({ name: z.string().max(80), platform: z.enum(["ios", "android"]), publicKey: z.string().length(44) }) });

export function registerDemo(app: FastifyInstance, publicUrl: string) {
  const invites = new Map<string, Invite>();
  const sessions = new Map<string, Session>();
  const expire = () => {
    for (const [k, v] of invites) if (v.expires <= Date.now()) invites.delete(k);
    for (const [k, v] of sessions) if (v.expires <= Date.now()) { sessions.delete(k); v.socket?.close(4401); }
  };
  const timer = setInterval(expire, minute).unref();
  app.addHook("onClose", async () => { clearInterval(timer); });
  const token = (r: FastifyRequest) => r.headers.authorization?.match(/^Bearer ([\w-]+)$/)?.[1] ?? "";
  app.post(prefix + "/pairings/claim", { bodyLimit: 2048 }, (r, reply) => {
    expire();
    const input = claim.safeParse(r.body);
    if (!input.success) return reply.code(400).send({ error: "badRequest" });
    const { code, device } = input.data;
    const invite = invites.get(code);
    if (!invite) return reply.code(404).send({ error: "invalidPairingCode" });
    if (sessions.size >= 96) return reply.code(429).send({ error: "rateLimited" });
    let s: Session;
    try { s = session(invite, Buffer.from(device.publicKey, "base64"), device.platform); } catch { return reply.code(400).send({ error: "badRequest" }); }
    invites.delete(code);
    const auth = "demo_http_" + randomBytes(32).toString("base64url");
    sessions.set(auth, s);
    return reply.header("cache-control", "no-store").send({ token: auth, device: { id: s.phone, name: device.name, platform: device.platform, online: true }, desktop: peer(s) });
  });
  app.delete<{ Params: { id: string } }>(prefix + "/devices/:id", (r, reply) => {
    const auth = token(r), s = sessions.get(auth);
    if (!s || s.phone !== r.params.id) return reply.code(401).send({ error: "unauthorized" });
    sessions.delete(auth);
    s.socket?.close(4401);
    return { ok: true };
  });
  app.get(prefix + "/account/options", async () => ({ required: false, methods: [] }));
  // Demo sessions never store a push token or contact a notification provider.
  app.route({
    method: ["PUT", "DELETE"], url: prefix + "/devices/me/push",
    handler(r, reply) {
      expire();
      if (!sessions.has(token(r))) return reply.code(401).send({ error: "unauthorized" });
      return { ok: true };
    },
  });

  const hello = (s: Session) => ({
    type: "hello", device: { id: s.phone, name: s.name, platform: s.platform, online: true }, peers: [peer(s)],
  });
  function frames(s: Session, m: Fields): object[] {
    if (m.type === "ping") return [{ type: "pong", at: Date.now() }];
    if (m.type === "ack") return [];
    if (m.type !== "send" || m.to !== s.desktop || typeof m.id !== "string" || m.id.length > 100 ||
        typeof m.body !== "string" || m.body.length > 16384) return [{ type: "error", code: "badRequest" }];
    const responses = s.workspace.handle(receive(s, m.id, m.body));
    return [{ type: "sent", id: m.id }, ...responses.map(response => outgoing(s, response))];
  }

  // The simulated computer only ever replies to requests. A single POST per frame works through proxies
  // that strip Upgrade, with the same encryption and ordering as the original WebSocket transport.
  app.post<{ Body: Fields }>(prefix + "/connect", { bodyLimit: 20 * 1024 }, (r, reply) => {
    expire();
    const s = sessions.get(token(r));
    if (!s) return reply.code(401).send({ error: "unauthorized" });
    reply.header("cache-control", "no-store");
    try {
      const response = r.body.type === "hello" ? [hello(s)] : frames(s, r.body);
      return response.map(frame => JSON.stringify(frame));
    } catch {
      return reply.code(400).send({ error: "badRequest" });
    }
  });
  app.route({
    method: "GET", url: prefix + "/connect",
    handler: (_, reply) => reply.header("Upgrade", "websocket").code(426).send({ error: "badRequest" }),
    wsHandler(socket, r) {
      expire();
      const s = sessions.get(token(r));
      if (!s) return socket.close(4401);
      s.socket?.close(4000);
      s.socket = socket;
      socket.send(JSON.stringify(hello(s)));
      socket.on("close", () => { if (s.socket === socket) s.socket = undefined; });
      socket.on("message", raw => {
        if (s.socket !== socket || Date.now() >= s.expires) return socket.close(4401);
        try {
          for (const frame of frames(s, JSON.parse(raw.toString()))) socket.send(JSON.stringify(frame));
        } catch { socket.close(1008); }
      });
    },
  });
  return (locale: Locale) => {
    expire();
    if (invites.size >= 256) return null;
    const code = randomBytes(12).toString("hex").toUpperCase(), invite = invitation(locale);
    invites.set(code, invite);
    return "duolo://pair?" + new URLSearchParams({ v: "1", server: publicUrl.replace(/\/$/, "") + "/demo", code,
      key: invite.raw.toString("base64url"), secret: invite.secret.toString("base64url") });
  };
}
