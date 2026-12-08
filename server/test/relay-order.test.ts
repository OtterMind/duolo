import { EventEmitter } from "node:events";

import { describe, expect, it } from "vitest";
import type { WebSocket } from "ws";

import { Hub } from "../src/relay.js";
import type { Device, Store } from "../src/store.js";

/** A socket that keeps what is sent to it. */
class FakeSocket extends EventEmitter {
  readonly OPEN = 1;
  readyState = 1;
  sent: Record<string, unknown>[] = [];
  send(text: string) {
    this.sent.push(JSON.parse(text));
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
});
