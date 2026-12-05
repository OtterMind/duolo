import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import test from "node:test";
import messages from "./errors.mjs";

function peer(t, plugin) {
  const sdk = new URL("./index.mjs", import.meta.url).href;
  const program = `import { definePlugin } from ${JSON.stringify(sdk)}; definePlugin(${plugin});`;
  const child = spawn(process.execPath, ["--input-type=module", "--eval", program], { stdio: ["pipe", "pipe", "inherit"] });
  t.after(() => child.kill());
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const next = async () => JSON.parse((await lines.next()).value);
  const send = msg => child.stdin.write(JSON.stringify({ jsonrpc: "2.0", ...msg }) + "\n");

  return { next, send, child };
}

test("callbacks can await host replies while events stay in order", { timeout: 5000 }, async t => {
  const { next, send, child } = peer(t, `{activate(api) {
      api.events.on("status", async e => {
        if (e.seq === 1) await api.storage.get("previous");
        api.log("info", String(e.seq));
      });
      api.schedules.on("daily", async () => {
        try { await api.notify({ title: "Test", body: "" }); }
        catch (err) { api.log("warn", err.message); }
      });
    }}`);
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

test("hooks preserve an unchanged payload and return an edited one", { timeout: 5000 }, async t => {
  const { send, next } = peer(t, `{ activate(api) {
    api.hooks.on("task.create.before", p => ({ ...p, prompt: p.prompt.trim() }));
  } }`);
  send({ id: 1, method: "initialize", params: { api: [1, 0], locale: "en" } });
  assert.deepEqual((await next()).result.hooks, ["task.create.before"]);
  const payload = { prompt: "  hello  ", project: "sample" };
  for (const [hook, expected] of [["agent.prompt.before", payload], ["task.create.before", { ...payload, prompt: "hello" }]]) {
    send({ id: 2, method: "hook/run", params: { hook, payload } });
    assert.deepEqual((await next()).result, { decision: "continue", payload: expected });
  }
});

test("unhandled commands return an error and later commands still work", { timeout: 5000 }, async t => {
  const { send, next } = peer(t, `{ activate(api) { api.commands.register("echo", p => p.args); } }`);
  send({ id: 1, method: "initialize", params: { api: [1, 0], locale: "en" } });
  assert.deepEqual((await next()).result.commands, ["echo"]);
  send({ id: 2, method: "command/run", params: { command: "unknown" } });
  assert.equal((await next()).error.code, -32000);
  send({ id: 3, method: "command/run", params: { command: "echo", args: ["hello"] } });
  assert.deepEqual(await next(), { jsonrpc: "2.0", id: 3, result: ["hello"] });
});

test("tools answer agents with the task's grants, and secrets go to the host", { timeout: 5000 }, async t => {
  const { send, next } = peer(t, `{ activate(api) {
    api.tools.register("keys_get", async p => {
      if (!p.grants.c1) throw new Error("This task may not use c1.");
      return { level: p.grants.c1, password: await api.secrets.get("c1") };
    });
  } }`);
  send({ id: 1, method: "initialize", params: { api: [1, 2], locale: "en" } });
  await next();
  send({ id: 2, method: "tool/call", params: { tool: "keys_get", task: 3, grants: { c1: "read" }, arguments: {} } });
  const secret = await next();
  assert.deepEqual([secret.method, secret.params], ["secrets/get", { key: "c1" }]);
  send({ id: secret.id, result: { value: "s3cret" } });
  assert.deepEqual((await next()).result, { level: "read", password: "s3cret" });
  send({ id: 3, method: "tool/call", params: { tool: "keys_get", task: 3, grants: {} } });
  const refused = (await next()).error;
  assert.deepEqual([refused.message, refused.data], ["This task may not use c1.", { code: "commandFailed" }]);
  send({ id: 4, method: "tool/call", params: { tool: "keys_drop", task: 3 } });
  assert.match((await next()).error.message, /unknownTool/);
});

test("bot tools answer with a note for the bot", { timeout: 5000 }, async t => {
  const { send, next } = peer(t, `{ activate(api) {
    api.botTools.register("post-standup", async p => "Posted to " + p.channel);
    api.botTools.register("fail", async () => { throw new Error("No channel set."); });
  } }`);
  send({ id: 1, method: "initialize", params: { api: [1, 2], locale: "en" } });
  await next();
  send({ id: 2, method: "botTool/run", params: { tool: "post-standup", params: { channel: "team" } } });
  assert.deepEqual((await next()).result, { note: "Posted to team" });
  send({ id: 3, method: "botTool/run", params: { tool: "fail", params: {} } });
  const refused = (await next()).error;
  assert.deepEqual([refused.message, refused.data], ["No channel set.", { code: "commandFailed" }]);
  send({ id: 4, method: "botTool/run", params: { tool: "nope" } });
  assert.match((await next()).error.message, /unknownTool/);
});

test("calls already pending and calls started after EOF both reject", { timeout: 5000 }, async t => {
  const { send, next, child } = peer(t, `{ activate(api) {
    api.commands.register("check", async () => {
      const errors = [];
      for (let attempt = 0; attempt < 2; attempt++) {
        try { await api.overview(); } catch (err) { errors.push(err.message); }
      }
      return errors;
    });
  } }`);
  send({ id: 1, method: "initialize", params: { api: [1, 0], locale: "en" } });
  await next();
  send({ id: 2, method: "command/run", params: { command: "check" } });
  assert.equal((await next()).method, "overview");
  child.stdin.end();
  assert.deepEqual(await next(), { jsonrpc: "2.0", id: 2, result: ["hostClosed", "hostClosed"] });
});
