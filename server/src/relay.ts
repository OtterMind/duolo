// 转发：每台设备连一条 WebSocket，服务器只在同一个用户的设备之间转发消息。
//
// 协议（JSON，一条 WebSocket 消息一个对象）：
//
// 设备 → 服务器
//   { type: "send", to, id, body }   发给自己账号下的另一台设备。body 是加密后的内容（base64），服务器不解析。
//     加上 transient: true 的不进离线信箱（手机打开电脑本机网页的请求和响应，晚到了也没用）：
//     对方在线就推，不回 sent；不在线回 { type: "error", code: "offline", id }。
//     Optional `ttl` (ms): kept in the mailbox only this long, at most MAX_TTL_MS; `ttl: 0` is the same as transient.
//     Optional `collapse`: a newer message from the same sender to the same device with the same `collapse` takes the
//     place of one not acknowledged yet. Without them a message is kept as long as the mailbox keeps anything.
//   { type: "ack", ids: [...] }      确认收到这些消息，服务器从离线信箱删除。
//   { type: "ping" }
// 服务器 → 设备
//   { type: "hello", device, peers }  连上后先发：自己是谁，账号下其他设备和是否在线。
//   { type: "message", id, from, body, at }
//   { type: "sent", id }              服务器已经收下（对方可能还离线，上线后补发）。
//   { type: "presence", device, online }
//   { type: "removed", device }       That device of the account was removed (unlinked, signed out): forget it.
//   { type: "pong", at } / { type: "error", code, id? }
//     `at` in a pong: the server's time (Unix ms), for a device to tell how far its own clock is off.
//
// 可靠送达：每条消息都先存进离线信箱，对方在线就立刻推，收到 ack 才删；对方上线时补发没确认的
// （一次最多 BACKLOG_PAGE 条，确认得差不多了再发下一批）。一台设备的信箱最多 MAILBOX_LIMIT 条，满了回
// { type: "error", code: "mailboxFull", id }。
//
// 多个实例：设备可能连在不同的实例上（主备切换、发布时轮流重启）。消息照样先进共享的离线信箱，再通过
// PostgreSQL 的 LISTEN/NOTIFY（见 PgBus）告诉别的实例"给某台设备来了消息"，对方连着的那台从信箱取出来推。
// 在线状态、断开连接（解除设备、同一台设备在别处连上）也这样转告。transient 的消息不进信箱：对方连在别的实例上时
// 放进 relay_transient 表、通知那台取走推送（取走就删，没人取的过几分钟清掉）。

import pg from "pg";
import type { RawData, WebSocket } from "ws";
import { randomUUID } from "node:crypto";
import { z } from "zod";

import { DESKTOP_PLATFORMS, type Device, type Store } from "./store.js";

/** Whether `viewer` is permitted to see `peer` in device lists and presence notifications.
 *  Remote desktop `'client'` peers belong to independent users of a shared server host: they may only see the host
 *  computer(s), never other tenants' `'client'` devices or the host operator's phones. */
function canSeePeer(viewer: Device["platform"], peer: Device["platform"]): boolean {
  if (viewer === "client") return DESKTOP_PLATFORMS.includes(peer);
  if (viewer === "ios" || viewer === "android") return peer !== "client";
  return true;
}

/** 一台设备的离线信箱最多存多少条。正常使用远远到不了，防的是出错的客户端把数据库塞满。 */
export const MAILBOX_LIMIT = 10_000;
/** How many mailbox messages are looked at a time when sending what waits (`Hub.pump`). */
export const BACKLOG_PAGE = 500;
/** The longest a sender may ask a message to be kept. */
export const MAX_TTL_MS = 7 * 24 * 60 * 60 * 1000;
/** How often the mailbox is counted while it has room: once every this many messages to a device. */
const MAILBOX_CHECK_EVERY = 100;
/** Close code for a device that moved to another user (see `Hub.reconnect`). */
const CLOSE_MOVED = 4002;
/** How long a device looked up to pass a message on is used again without asking the database. */
const TARGET_CACHE_MS = 60_000;
/** Backpressure (docs/design/realtime-sync.md, C4): past HIGH bytes waiting to go to a device, what comes for it is only
 *  kept in its mailbox, and goes once it has read down to LOW (`Hub.pump`); the sender is never held up, so its pings
 *  are answered, and a full mailbox tells it to slow down. A connection with more than MAX_BUFFERED waiting is closed. */
export const BUFFER_HIGH = 256 * 1024;
export const BUFFER_LOW = 64 * 1024;
export const MAX_BUFFERED = 8 * 1024 * 1024;
/** How often a device that is behind is looked at to see whether it has read down to BUFFER_LOW. */
const DRAIN_CHECK_MS = 20;

const Incoming = z.discriminatedUnion("type", [
  z.object({
    type: z.literal("send"),
    to: z.string().min(1),
    id: z.string().min(1).max(100),
    body: z.string(),
    transient: z.boolean().optional(),
    ttl: z.number().int().min(0).optional(),
    collapse: z.string().min(1).max(200).optional(),
  }),
  z.object({ type: z.literal("ack"), ids: z.array(z.string()).max(1000) }),
  z.object({ type: z.literal("ping") }),
]);

export interface PeerView {
  id: string;
  name: string;
  platform: Device["platform"];
  online: boolean;
  lastSeen: string;
}

/** 实例之间转告的事。 */
export type BusEvent =
  | { kind: "deliver"; to: string; id: string }
  | { kind: "transient"; to: string; id: string }
  /** `instance`: the one it is (was) connected to; older servers leave it out. */
  | { kind: "presence"; user: string; device: string; online: boolean; instance?: string; platform?: Device["platform"] }
  /** Every `presenceMs` (and answering a rollcall): the devices connected to `instance`, still there. */
  | { kind: "present"; instance: string; devices: { user: string; device: string; platform?: Device["platform"] }[] }
  /** `user`: whose device was removed (code 4401), for its peers there to forget it; older servers leave it out. */
  | { kind: "disconnect"; device: string; code: number; reason: string; user?: string; platform?: Device["platform"] }
  /** 刚开始监听的实例点名：别的实例把自己连着的设备重新报一遍在线。 */
  | { kind: "rollcall" };

/** 实例之间的通知。只有一个实例时可以不给。 */
export interface Bus {
  /** Settles once sent (or failed): an instance closing waits for its last words. */
  publish(event: BusEvent): Promise<void> | void;
  subscribe(handler: (event: BusEvent) => void): void;
  /** 每次（重新）开始监听时调用：断开期间别处的变化收不到，要重新问一遍。 */
  onListening(handler: () => void): void;
  close(): void;
}

const CHANNEL = "duolo_relay";

/** 用 PostgreSQL 的 LISTEN/NOTIFY 在实例之间转告。监听的连接断了自动重连。 */
export class PgBus implements Bus {
  private readonly instance = randomUUID();
  private readonly handlers: ((event: BusEvent) => void)[] = [];
  private readonly listening: (() => void)[] = [];
  private client: pg.Client | null = null;
  private closed = false;

  constructor(
    private readonly databaseUrl: string,
    private readonly pool: pg.Pool,
  ) {
    void this.listen();
  }

  private async listen() {
    while (!this.closed) {
      const client = new pg.Client({ connectionString: this.databaseUrl });
      try {
        const ended = new Promise<void>((resolve) => {
          client.on("end", resolve);
          client.on("error", (err) => {
            console.error("[bus]", err.message);
            void client.end().catch(() => {});
          });
        });
        client.on("notification", (message) => this.dispatch(message.payload));
        await client.connect();
        await client.query(`listen ${CHANNEL}`);
        this.client = client;
        for (const handler of this.listening) handler();
        if (this.closed) await client.end();
        await ended;
      } catch (err) {
        console.error("[bus] cannot listen", (err as Error).message);
        void client.end().catch(() => {});
      }
      this.client = null;
      if (!this.closed) await new Promise((r) => setTimeout(r, 2000));
    }
  }

  private dispatch(payload: string | undefined) {
    let message: { from?: string; event?: BusEvent };
    try {
      message = JSON.parse(payload ?? "");
    } catch {
      return;
    }
    if (message.from === this.instance || !message.event) return;
    for (const handler of this.handlers) handler(message.event);
  }

  publish(event: BusEvent) {
    const payload = JSON.stringify({ from: this.instance, event });
    return this.pool
      .query("select pg_notify($1, $2)", [CHANNEL, payload])
      .then(() => {})
      .catch((err) => console.error("[bus]", err.message));
  }

  subscribe(handler: (event: BusEvent) => void) {
    this.handlers.push(handler);
  }

  onListening(handler: () => void) {
    this.listening.push(handler);
  }

  close() {
    this.closed = true;
    void this.client?.end().catch(() => {});
  }
}

/** 一条连接：补发到哪儿了。 */
interface Connection {
  socket: WebSocket;
  device: Device;
  /** Messages sent on this connection and not acknowledged yet: not sent again by `pump`. */
  sent: Set<string>;
  /** Mailbox messages wait to go on this connection: what comes for it is kept and goes after them, in order. */
  behind: boolean;
  /** `pump` is running; `again` asks it to look once more before it stops (a message came meanwhile). */
  pumping: boolean;
  again: boolean;
  /** 上次检查以来收到过回应（pong 或消息）。 */
  alive: boolean;
}

/** How many devices one `present` names: a NOTIFY payload stays under PostgreSQL's 8000 bytes. */
const PRESENT_CHUNK = 50;

/** A device connected to another instance, as the bus said: which one (none from older servers) and when it last did. */
interface Elsewhere {
  user: string;
  platform?: Device["platform"];
  instance?: string;
  at: number;
}

export class Hub {
  /** 在线设备的连接，每台设备一条（新连接顶掉旧的）。 */
  private readonly sockets = new Map<string, Connection>();
  /** This instance on the bus: what it says of its devices is known to be its own. */
  private readonly instance = randomUUID();
  /** Devices connected to other instances, as the bus told: one not named again for three `presenceMs` (its instance
   * went away without a word) counts as gone. */
  private readonly elsewhere = new Map<string, Elsewhere>();
  /** Devices looked up to pass messages on (see TARGET_CACHE_MS). */
  private readonly targets = new Map<string, { device: Device; at: number }>();
  /** For each device sent to: messages since its mailbox was last counted, and whether it was full then. */
  private readonly mailboxes = new Map<string, { sends: number; full: boolean }>();
  /** Serializes cross-instance transient drains per recipient device so bursty PgBus notifications stay ordered. */
  private readonly transientDraining = new Set<string>();
  private readonly transientAgain = new Set<string>();
  private readonly heartbeat: NodeJS.Timeout;
  private readonly presence: NodeJS.Timeout;
  private closing = false;

  /** `heartbeatMs`: how often each connection is pinged; one that didn't answer the last ping is closed. A device whose
   * network went away quietly (another network, a proxy gone) would otherwise count as online until the system timed
   * it out, and what is sent to it meanwhile would be lost.
   * `presenceMs`: how often this instance names its devices on the bus, and forgets those of another one not named
   * for three times as long. */
  constructor(
    private readonly store: Store,
    private readonly maxMessageBytes: number,
    private readonly bus?: Bus,
    heartbeatMs = 30_000,
    private readonly presenceMs = 30_000,
  ) {
    bus?.subscribe((event) => void this.onBus(event).catch((err) => console.error("[relay]", err)));
    bus?.onListening(() => bus.publish({ kind: "rollcall" }));
    this.heartbeat = setInterval(() => this.sweep(), heartbeatMs);
    this.heartbeat.unref();
    this.presence = setInterval(() => {
      this.announce();
      this.forgetSilent();
    }, presenceMs);
    this.presence.unref();
  }

  /** Names this instance's devices on the bus, a chunk at a time. */
  private announce() {
    const devices = [...this.sockets.values()].map((c) => ({
      user: c.device.userId,
      device: c.device.id,
      platform: c.device.platform,
    }));
    for (let i = 0; i < devices.length; i += PRESENT_CHUNK) {
      void this.bus?.publish({ kind: "present", instance: this.instance, devices: devices.slice(i, i + PRESENT_CHUNK) });
    }
  }

  /** Devices of another instance not named for three `presenceMs`: it went away without saying; they are gone. */
  private forgetSilent() {
    const now = Date.now();
    for (const [device, seen] of this.elsewhere) {
      if (seen.instance && now - seen.at > 3 * this.presenceMs) {
        this.elsewhere.delete(device);
        this.tellUser(seen.user, device, false, seen.platform);
      }
    }
  }

  /** Online on another instance, as the bus last said. */
  private onlineElsewhere(deviceId: string) {
    return this.elsewhere.has(deviceId);
  }

  /** This instance's devices of `user` (but `device` itself) learn that it came or went. */
  private tellUser(user: string, device: string, online: boolean, peerPlatform?: Device["platform"]) {
    for (const conn of this.sockets.values()) {
      if (
        conn.device.userId === user &&
        conn.device.id !== device &&
        (peerPlatform === undefined ? conn.device.platform !== "client" : canSeePeer(conn.device.platform, peerPlatform))
      ) {
        send(conn.socket, { type: "presence", device, online });
      }
    }
  }

  /** 没回应的连接断掉（关闭时照常广播离线），其余的再 ping 一次。 */
  private sweep() {
    for (const conn of this.sockets.values()) {
      if (!conn.alive) {
        conn.socket.terminate();
        continue;
      }
      conn.alive = false;
      conn.socket.ping();
    }
  }

  isOnline(deviceId: string) {
    return this.sockets.has(deviceId) || this.onlineElsewhere(deviceId);
  }

  /** Online here or on another instance (`elsewhere`, from the bus): a phone that lands on another instance than its
   * computer is told the computer is there, not offline until it next comes or goes. */
  peerView(d: Device): PeerView {
    const online = this.isOnline(d.id);
    return { id: d.id, name: d.name, platform: d.platform, online, lastSeen: d.lastSeen.toISOString() };
  }

  /** 设备连上来了（身份已经验证过）。`early` 是验证身份期间已经收到的消息，按顺序先处理。 */
  async connect(socket: WebSocket, device: Device, early: RawData[] = []) {
    this.sockets.get(device.id)?.socket.close(4000, "replaced");
    const conn: Connection = { socket, device, sent: new Set(), behind: false, pumping: false, again: false, alive: true };
    socket.on("pong", () => (conn.alive = true));
    // A phone that moved here must not look online elsewhere after this connection closes.
    this.elsewhere.delete(device.id);
    this.sockets.set(device.id, conn);
    // 同一台设备连在别的实例上的旧连接也断开。
    this.bus?.publish({ kind: "disconnect", device: device.id, code: 4000, reason: "replaced" });
    // 先挂上处理函数：客户端连上就发的消息不能丢。
    // One after another, in the order they came: two messages sent in order are put in the mailbox and passed on in
    // that order, even when the first takes longer to store.
    let handled = Promise.resolve();
    const handle = (data: RawData) => {
      conn.alive = true;
      const text = data.toString();
      // Answered at once, not after what came before it: a ping says whether the connection works, whatever waits.
      if (isPing(text)) return send(socket, { type: "pong", at: Date.now() });
      handled = handled.then(() => this.onMessage(device, text)).catch((err) => this.fail(socket, err));
    };
    socket.on("message", handle);
    for (const data of early) handle(data);
    socket.on("close", () => {
      if (this.sockets.get(device.id)?.socket !== socket) return;
      this.sockets.delete(device.id);
      void this.store.touch(device.id);
      void this.broadcastPresence(
        device,
        false,
        () => !this.sockets.has(device.id) && !this.onlineElsewhere(device.id),
      );
    });
    await this.store.touch(device.id);
    const peers = (await this.store.devicesOf(device.userId)).filter(
      (d) => d.id !== device.id && canSeePeer(device.platform, d.platform),
    );
    send(socket, { type: "hello", device: this.peerView(device), peers: peers.map((p) => this.peerView(p)) });
    await this.broadcastPresence(device, true, () => this.sockets.get(device.id)?.socket === socket);
    // What came while it was away; as fast as it reads, so not waited for here.
    void this.pump(conn).catch((err) => this.fail(socket, err));
  }

  /**
   * Sends what waits in a device's mailbox and wasn't sent on this connection, oldest first, as fast as it reads: a
   * batch goes until BUFFER_HIGH waits, the next once it is down to BUFFER_LOW. A page of messages all sent and not
   * acknowledged yet waits for the acknowledgements (see "ack"). While it runs, what comes for the device only waits in
   * the mailbox, so it goes in order.
   */
  private async pump(conn: Connection) {
    if (conn.pumping) {
      conn.again = true;
      return;
    }
    conn.pumping = true;
    try {
      while (this.sockets.get(conn.device.id) === conn && conn.socket.readyState === conn.socket.OPEN) {
        if (conn.socket.bufferedAmount > BUFFER_LOW) {
          conn.behind = true;
          await new Promise((r) => setTimeout(r, DRAIN_CHECK_MS));
          continue;
        }
        conn.again = false;
        const pending = await this.store.pendingFor(conn.device.id, BACKLOG_PAGE);
        const fresh = pending.filter((e) => !conn.sent.has(e.id));
        if (fresh.length === 0) {
          if (conn.again) continue;
          conn.behind = pending.length >= BACKLOG_PAGE;
          return;
        }
        conn.behind = true;
        for (const e of fresh) {
          conn.sent.add(e.id);
          send(conn.socket, { type: "message", id: e.id, from: e.from, body: e.body, at: e.createdAt.toISOString() });
          if (conn.socket.bufferedAmount > BUFFER_HIGH) break;
        }
      }
    } finally {
      conn.pumping = false;
    }
  }

  /** A message kept in the device's mailbox goes now, unless older ones wait to go before it. */
  private deliver(conn: Connection, message: { type: "message"; id: string; from: string; body: string; at: string }) {
    if (conn.behind || conn.pumping || conn.socket.bufferedAmount > BUFFER_HIGH) {
      void this.pump(conn).catch((err) => console.error("[relay]", err));
      return;
    }
    conn.sent.add(message.id);
    send(conn.socket, message);
  }

  /** A device of `userId` was removed (unlinked, signed out): its connection closes, here or on another instance, and
   * the user's other devices learn it is gone (a computer would list it until it next connects). */
  disconnect(deviceId: string, userId: string) {
    const cachedPlatform = this.sockets.get(deviceId)?.device.platform ?? this.targets.get(deviceId)?.device.platform;
    this.targets.delete(deviceId);
    this.sockets.get(deviceId)?.socket.close(4401, "unlinked");
    this.tellRemoved(userId, deviceId, cachedPlatform);
    this.bus?.publish({
      kind: "disconnect",
      device: deviceId,
      code: 4401,
      reason: "unlinked",
      user: userId,
      platform: cachedPlatform,
    });
  }

  private tellRemoved(user: string, device: string, peerPlatform?: Device["platform"]) {
    for (const conn of this.sockets.values()) {
      if (
        conn.device.userId === user &&
        conn.device.id !== device &&
        (peerPlatform === undefined ? conn.device.platform !== "client" : canSeePeer(conn.device.platform, peerPlatform))
      ) {
        send(conn.socket, { type: "removed", device });
      }
    }
  }

  /** The device moved to another user (an anonymous one taken into an account): it connects again, to be known as
   * that user's. Clients reconnect after any close but 4401. */
  reconnect(deviceId: string) {
    this.targets.delete(deviceId);
    this.sockets.get(deviceId)?.socket.close(CLOSE_MOVED, "moved");
    this.bus?.publish({ kind: "disconnect", device: deviceId, code: CLOSE_MOVED, reason: "moved" });
  }

  private async onBus(event: BusEvent) {
    switch (event.kind) {
      case "deliver": {
        const conn = this.sockets.get(event.to);
        if (!conn) return;
        const e = await this.store.message(event.to, event.id);
        if (e) this.deliver(conn, { type: "message", id: e.id, from: e.from, body: e.body, at: e.createdAt.toISOString() });
        return;
      }
      case "transient": {
        await this.flushTransient(event.to);
        return;
      }
      case "presence": {
        if (!event.online && this.sockets.has(event.device)) return;
        if (event.online) {
          this.elsewhere.set(event.device, {
            user: event.user,
            platform: event.platform,
            instance: event.instance,
            at: Date.now(),
          });
        } else {
          const seen = this.elsewhere.get(event.device);
          if (seen?.instance && event.instance && seen.instance !== event.instance) return;
          this.elsewhere.delete(event.device);
        }
        this.tellUser(event.user, event.device, event.online, event.platform);
        return;
      }
      case "present":
        for (const { user, device, platform } of event.devices) {
          if (this.sockets.has(device)) continue;
          const known = this.elsewhere.has(device);
          this.elsewhere.set(device, { user, platform, instance: event.instance, at: Date.now() });
          if (!known) this.tellUser(user, device, true, platform);
        }
        return;
      case "rollcall":
        this.announce();
        return;
      case "disconnect": {
        if (event.code === 4401 || event.code === CLOSE_MOVED) this.targets.delete(event.device);
        if (event.code === 4401 && event.user) this.tellRemoved(event.user, event.device, event.platform);
        const conn = this.sockets.get(event.device);
        if (!conn) return;
        if (event.code === 4000) this.sockets.delete(event.device);
        conn.socket.close(event.code, event.reason);
        return;
      }
    }
  }

  private async onMessage(device: Device, raw: string) {
    const conn = this.sockets.get(device.id);
    if (!conn) return;
    const socket = conn.socket;
    let parsed: z.infer<typeof Incoming>;
    try {
      parsed = Incoming.parse(JSON.parse(raw));
    } catch {
      return send(socket, { type: "error", code: "badRequest" });
    }
    switch (parsed.type) {
      case "ping":
        // Answered on arrival (`connect`); one that got here anyway.
        return send(socket, { type: "pong", at: Date.now() });
      case "ack": {
        await this.store.ack(device.id, parsed.ids);
        for (const id of parsed.ids) conn.sent.delete(id);
        // Most of a page that waited on acknowledgements is acknowledged: the next.
        if (conn.behind && !conn.pumping && conn.sent.size < BACKLOG_PAGE / 5 && this.sockets.get(device.id) === conn) {
          await this.pump(conn);
        }
        return;
      }
      case "send": {
        const { to, id, body } = parsed;
        if (Buffer.byteLength(body) > this.maxMessageBytes) return send(socket, { type: "error", code: "tooLarge", id });
        const target = await this.target(to);
        if (!target || target.userId !== device.userId) return send(socket, { type: "error", code: "unknownDevice", id });
        if (device.platform === "client" && !DESKTOP_PLATFORMS.includes(target.platform)) {
          return send(socket, { type: "error", code: "unknownDevice", id });
        }
        if ((device.platform === "client" || target.platform === "client") && !(parsed.transient || parsed.ttl === 0)) {
          return send(socket, { type: "error", code: "badRequest", id });
        }
        if (parsed.transient || parsed.ttl === 0) {
          const online = this.sockets.get(to);
          if (online) {
            // Not kept, so not held back behind what waits: it is wanted now or not at all.
            send(online.socket, { type: "message", id, from: device.id, body, at: new Date().toISOString(), transient: true });
          } else if (this.bus && this.onlineElsewhere(to)) {
            await this.store.putTransient({ id, from: device.id, to, body });
            this.bus.publish({ kind: "transient", to, id });
          } else {
            send(socket, { type: "error", code: "offline", id });
          }
          return;
        }
        if (await this.mailboxFull(to)) return send(socket, { type: "error", code: "mailboxFull", id });
        const ttlMs = parsed.ttl === undefined ? null : Math.min(parsed.ttl, MAX_TTL_MS);
        const at = await this.store.putMessage({ id, from: device.id, to, body, ttlMs, collapse: parsed.collapse ?? null });
        send(socket, { type: "sent", id });
        // 重复发送的同一条消息不再推第二次。
        if (!at) return;
        const online = this.sockets.get(to);
        if (online) this.deliver(online, { type: "message", id, from: device.id, body, at: at.toISOString() });
        else this.bus?.publish({ kind: "deliver", to, id });
        return;
      }
    }
  }

  /** Drains cross-instance transient frames for `to` one batch at a time in strict `seq` order. */
  private async flushTransient(to: string) {
    if (!this.sockets.has(to)) return;
    if (this.transientDraining.has(to)) {
      this.transientAgain.add(to);
      return;
    }
    this.transientDraining.add(to);
    try {
      while (this.sockets.has(to)) {
        this.transientAgain.delete(to);
        const batch = await this.store.drainTransient(to);
        const conn = this.sockets.get(to);
        if (!conn) return;
        for (const e of batch) {
          send(conn.socket, {
            type: "message",
            id: e.id,
            from: e.from,
            body: e.body,
            at: e.createdAt.toISOString(),
            transient: true,
          });
        }
        if (batch.length === 0 && !this.transientAgain.has(to)) return;
      }
    } finally {
      this.transientDraining.delete(to);
      this.transientAgain.delete(to);
    }
  }

  /** The device a message is for, from the database at most once every TARGET_CACHE_MS. */
  private async target(id: string): Promise<Device | null> {
    const cached = this.targets.get(id);
    if (cached && Date.now() - cached.at < TARGET_CACHE_MS) return cached.device;
    const device = await this.store.device(id);
    if (device) this.targets.set(id, { device, at: Date.now() });
    else this.targets.delete(id);
    return device;
  }

  /** Whether a device's mailbox is full. Counted once every MAILBOX_CHECK_EVERY messages while it has room, and on every
   *  message while it is full, so it takes messages again as soon as some are acknowledged. */
  private async mailboxFull(to: string): Promise<boolean> {
    const state = this.mailboxes.get(to) ?? { sends: 0, full: false };
    if (state.full || state.sends % MAILBOX_CHECK_EVERY === 0) {
      state.full = (await this.store.pendingCount(to)) >= MAILBOX_LIMIT;
      state.sends = 0;
    }
    state.sends += 1;
    this.mailboxes.set(to, state);
    return state.full;
  }

  /** Tells the device's peers it came or went, if that is `still` so once its peers are read: one that went and came
   * back meanwhile (a phone moving to another network) isn't said to be gone after it was said to be back. */
  private async broadcastPresence(device: Device, online: boolean, still: () => boolean) {
    const peers = await this.store.devicesOf(device.userId);
    if (!still()) return;
    for (const peer of peers) {
      const conn = this.sockets.get(peer.id);
      if (conn && peer.id !== device.id && canSeePeer(conn.device.platform, device.platform)) {
        send(conn.socket, { type: "presence", device: device.id, online });
      }
    }
    if (this.closing) return;
    await this.bus?.publish({
      kind: "presence",
      user: device.userId,
      device: device.id,
      online,
      instance: this.instance,
      platform: device.platform,
    });
  }

  private fail(socket: WebSocket, err: unknown) {
    console.error("[relay]", err);
    send(socket, { type: "error", code: "internal" });
  }

  /** Says on the bus that this instance's devices are gone (they reconnect elsewhere), then closes them. Waits for the
   * bus, a second at most: the database goes once the server has closed. */
  async close() {
    this.closing = true;
    clearInterval(this.heartbeat);
    clearInterval(this.presence);
    const gone = [...this.sockets.values()].map((c) =>
      this.bus?.publish({ kind: "presence", user: c.device.userId, device: c.device.id, online: false, instance: this.instance }),
    );
    await Promise.race([Promise.all(gone), new Promise((r) => setTimeout(r, 1000))]);
    for (const { socket } of this.sockets.values()) socket.close(1001, "server shutting down");
    this.sockets.clear();
  }
}

/** Whether a frame is a ping, without parsing a large one. */
function isPing(text: string) {
  if (text.length > 64) return false;
  try {
    return JSON.parse(text)?.type === "ping";
  } catch {
    return false;
  }
}

function send(socket: WebSocket, message: object) {
  if (socket.readyState !== socket.OPEN) return;
  socket.send(JSON.stringify(message));
  // A device that stopped reading: close it rather than keep its backlog in memory; it gets the mailbox when back.
  if (socket.bufferedAmount > MAX_BUFFERED) {
    console.warn(`[relay] closing a connection with ${socket.bufferedAmount} bytes it hasn't read`);
    socket.terminate();
  }
}
