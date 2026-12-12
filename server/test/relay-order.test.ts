import { EventEmitter } from "node:events";

import { describe, expect, it } from "vitest";
import type { WebSocket } from "ws";

import { BUFFER_HIGH, BUFFER_LOW, Hub } from "../src/relay.js";
import type { Device, Store } from "../src/store.js";

/** A socket that keeps what is sent to it. */
class FakeSocket extends EventEmitter {
  readonly OPEN = 1;
  readyState = 1;
  bufferedAmount = 0;
  /** Counts what is sent as waiting to be read, as a slow device's socket does. */
  counts = false;
  sent: Record<string, unknown>[] = [];
  send(text: string) {
    this.sent.push(JSON.parse(text));
    if (this.counts) this.bufferedAmount += text.length;
  }
  close() {}
  terminate() {}
  ping() {}
}

const device = (id: string): Device => ({ id, userId: "u", name: id, platform: "mac", lastSeen: new Date() }) as Device;

describe("Hub", () => {
  it("stores and passes on a device's messages in the order they came, even when the first is slower", async () => {
    let first = true;
    let release = () => {};
    const store = {
      touch: async () => {},
      devicesOf: async () => [device("phone"), device("mac")],
      pendingFor: async () => [],
      device: async (id: string) => device(id),
      pendingCount: async () => 0,
      async putMessage() {
        if (first) {
          first = false;
          await new Promise<void>((done) => (release = done));
        }
        return new Date();
      },
    } as unknown as Store;
    const hub = new Hub(store, 1_000_000);
    const mac = new FakeSocket();
    const phone = new FakeSocket();
    await hub.connect(mac as unknown as WebSocket, device("mac"));
    await hub.connect(phone as unknown as WebSocket, device("phone"));
    for (const id of ["first", "second"]) phone.emit("message", JSON.stringify({ type: "send", to: "mac", id, body: "x" }));
    await new Promise((done) => setTimeout(done, 20));
    release();
    await new Promise((done) => setTimeout(done, 20));
    const got = mac.sent.filter((m) => m.type === "message").map((m) => m.id);
    expect(got).toEqual(["first", "second"]);
  });

  it("doesn't say a device that came back meanwhile is gone (a phone moving to another network)", async () => {
    let slow: (() => void) | undefined;
    let held = false;
    const store = {
      touch: async () => {},
      async devicesOf() {
        // The peers read as the old connection closes come back last.
        if (held) {
          held = false;
          await new Promise<void>((done) => (slow = done));
        }
        return [device("phone"), device("mac")];
      },
      pendingFor: async () => [],
      device: async (id: string) => device(id),
      pendingCount: async () => 0,
    } as unknown as Store;
    const hub = new Hub(store, 1_000_000);
    const mac = new FakeSocket();
    const old = new FakeSocket();
    await hub.connect(mac as unknown as WebSocket, device("mac"));
    await hub.connect(old as unknown as WebSocket, device("phone"));
    held = true;
    old.emit("close");
    await hub.connect(new FakeSocket() as unknown as WebSocket, device("phone"));
    slow?.();
    await new Promise((done) => setTimeout(done, 20));
    const said = mac.sent.filter((m) => m.type === "presence").map((m) => m.online);
    expect(said).toEqual([true, true]);
  });

  it("keeps what comes for a device that is behind, and sends it in order once it reads, without holding up the sender", async () => {
    const store = mailboxStore();
    const hub = new Hub(store, 1_000_000);
    const mac = new FakeSocket();
    const phone = new FakeSocket();
    await hub.connect(mac as unknown as WebSocket, device("mac"));
    await hub.connect(phone as unknown as WebSocket, device("phone"));
    mac.emit("message", JSON.stringify({ type: "send", to: "phone", id: "first", body: "x" }));
    await new Promise((done) => setTimeout(done, 20));
    phone.bufferedAmount = BUFFER_HIGH + 1;
    for (const id of ["second", "third"]) mac.emit("message", JSON.stringify({ type: "send", to: "phone", id, body: "x" }));
    // The computer's ping is answered at once, though the phone is behind.
    mac.emit("message", JSON.stringify({ type: "ping" }));
    await new Promise((done) => setTimeout(done, 50));
    const got = () => phone.sent.filter((m) => m.type === "message").map((m) => m.id);
    expect(got()).toEqual(["first"]);
    expect(mac.sent.some((m) => m.type === "pong")).toBe(true);
    expect(mac.sent.filter((m) => m.type === "sent").map((m) => m.id)).toEqual(["first", "second", "third"]);
    phone.bufferedAmount = BUFFER_LOW;
    await new Promise((done) => setTimeout(done, 80));
    expect(got()).toEqual(["first", "second", "third"]);
  });

  it("sends a long backlog as fast as the device reads it, not all at once", async () => {
    const store = mailboxStore();
    const big = "x".repeat(128 * 1024);
    for (let i = 0; i < 100; i++) await store.putMessage({ id: `m${i}`, from: "mac", to: "phone", body: big });
    const hub = new Hub(store, 1_000_000);
    const phone = new FakeSocket();
    phone.counts = true;
    let closed = false;
    phone.terminate = () => {
      closed = true;
    };
    await hub.connect(phone as unknown as WebSocket, device("phone"));
    const got = () => phone.sent.filter((m) => m.type === "message").length;
    // A batch up to BUFFER_HIGH, then nothing until it is read.
    expect(got()).toBeLessThan(5);
    let reads = 0;
    while (got() < 100 && reads++ < 200) {
      phone.bufferedAmount = 0;
      await new Promise((done) => setTimeout(done, 30));
    }
    expect(got()).toBe(100);
    expect(closed).toBe(false);
    expect(new Set(phone.sent.filter((m) => m.type === "message").map((m) => m.id)).size).toBe(100);
  });
});

/** A store with a mailbox in memory. */
function mailboxStore() {
  const mailbox: { id: string; from: string; to: string; body: string; createdAt: Date }[] = [];
  return {
    touch: async () => {},
    devicesOf: async () => [device("phone"), device("mac")],
    device: async (id: string) => device(id),
    pendingCount: async () => 0,
    async putMessage(e: { id: string; from: string; to: string; body: string }) {
      if (mailbox.some((m) => m.to === e.to && m.id === e.id)) return null;
      const createdAt = new Date();
      mailbox.push({ ...e, createdAt });
      return createdAt;
    },
    pendingFor: async (to: string, limit = 500) => mailbox.filter((m) => m.to === to).slice(0, limit),
    async ack(to: string, ids: string[]) {
      for (const id of ids) {
        const i = mailbox.findIndex((m) => m.to === to && m.id === id);
        if (i >= 0) mailbox.splice(i, 1);
      }
    },
  } as unknown as Store & { putMessage(e: { id: string; from: string; to: string; body: string }): Promise<Date | null> };
}
