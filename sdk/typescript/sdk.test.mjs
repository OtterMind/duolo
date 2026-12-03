import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import test from "node:test";
import messages from "./errors.mjs";

test("callbacks can await host replies while events stay in order", { timeout: 5000 }, async t => {
  const sdk = new URL("./index.mjs", import.meta.url).href;
  const program = `import {definePlugin} from ${JSON.stringify(sdk)};
    definePlugin({activate(api) {
      api.events.on("status", async e => {
        if (e.seq === 1) await api.storage.get("previous");
        api.log("info", String(e.seq));
      });
      api.schedules.on("daily", async () => {
        try { await api.notify({ title: "Test", body: "" }); }
        catch (err) { api.log("warn", err.message); }
      });
    }});`;
  const child = spawn(process.execPath, ["--input-type=module", "--eval", program], { stdio: ["pipe", "pipe", "inherit"] });
  t.after(() => child.kill());
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const next = async () => JSON.parse((await lines.next()).value);
  const send = msg => child.stdin.write(JSON.stringify({ jsonrpc: "2.0", ...msg }) + "\n");

  send({ id: 1, method: "initialize", params: { api: [1, 0], locale: "en" } });
  assert.deepEqual((await next()).result.events, ["status"]);
  for (const seq of [1, 2]) send({ method: "event", params: { events: [{ type: "status", seq }] } });
  const read = await next();
  assert.equal(read.method, "storage/get");
  send({ id: read.id, result: { value: null } });
  assert.equal((await next()).params.message, "1");
  assert.equal((await next()).params.message, "2");

  send({ method: "locale/changed", params: { locale: "de" } });
  send({ id: 2, method: "schedule/fire", params: { schedule: "daily", run: 1 } });
  const notify = await next();
  assert.equal(notify.method, "notify");
  send({ id: notify.id, error: { code: -32000, data: { code: "capabilityDenied" }, message: "notify was refused" } });
  assert.equal((await next()).params.message, messages.de.capabilityDenied);
  assert.deepEqual(await next(), { jsonrpc: "2.0", id: 2, result: null });
  send({ id: 3, method: "shutdown" });
  assert.equal((await next()).id, 3);
  child.stdin.end();
});
