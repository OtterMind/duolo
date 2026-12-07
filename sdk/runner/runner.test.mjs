import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";

const script = new URL("./runner.mjs", import.meta.url).pathname;

function runner(t, env = {}) {
  const child = spawn(process.execPath, [script], { stdio: ["pipe", "pipe", "inherit"], env: { ...process.env, ...env } });
  t.after(() => child.kill());
  // A test may still have writes buffered when it ends the runner: their EPIPE is expected, not a failure.
  child.stdin.on("error", () => {});
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const next = async () => JSON.parse((await lines.next()).value);
  const send = (msg) => child.stdin.write(JSON.stringify({ jsonrpc: "2.0", ...msg }) + "\n");
  return { next, send, child };
}

function plugin(source) {
  const dir = mkdtempSync(join(tmpdir(), "duolo-runner-"));
  const main = join(dir, "main.mjs");
  writeFileSync(main, source);
  return main;
}

// Echoes each line back as a message, so the test sees what reached the worker.
const ECHO = `import { createInterface } from "node:readline";
createInterface({ input: process.stdin }).on("line", (line) => {
  const m = JSON.parse(line);
  if (m.method === "hang") { process.stdout.write(JSON.stringify({ id: m.id, result: "hanging" }) + "\\n", () => { for (;;) {} }); return; }
  process.stdout.write(JSON.stringify({ id: m.id, result: m.method.length }) + "\\n");
});`;

test("lines reach the worker with the right token, and answers carry it", { timeout: 30000 }, async (t) => {
  const { next, send } = runner(t);
  send({ method: "runner/load", params: { plugin: "a.b", worker: "tok", main: plugin(ECHO) } });
  send({ plugin: "a.b", worker: "wrong", id: 1, method: "ignored" });
  send({ plugin: "a.b", worker: "tok", id: 2, method: "ping" });
  const answer = await next();
  assert.deepEqual([answer.id, answer.plugin, answer.worker], [2, "a.b", "tok"], "the wrong token was not delivered");
});

test("overlong lines are dropped and reading goes on", { timeout: 30000 }, async (t) => {
  const { next, send, child } = runner(t, { DUOLO_RUNNER_MAX_LINE: "1000" });
  send({ method: "runner/load", params: { plugin: "a.b", worker: "tok", main: plugin(ECHO) } });
  send({ plugin: "a.b", worker: "tok", id: 1, method: "x".repeat(5000) });
  child.stdin.write("y".repeat(3000));
  child.stdin.write("z".repeat(3000) + "\n");
  send({ plugin: "a.b", worker: "tok", id: 2, method: "ok" });
  assert.equal((await next()).id, 2);
});

test("a worker that stops reading is ended as hung", { timeout: 60000 }, async (t) => {
  const { next, send } = runner(t, { DUOLO_RUNNER_MAX_UNREAD: "100000" });
  send({ method: "runner/load", params: { plugin: "a.b", worker: "tok", main: plugin(ECHO) } });
  send({ plugin: "a.b", worker: "tok", id: 1, method: "hang" });
  assert.equal((await next()).result, "hanging");
  const big = "e".repeat(10000);
  let exited;
  const timer = setInterval(() => {
    for (let i = 0; i < 20; i++) send({ plugin: "a.b", worker: "tok", method: "event", params: { big } });
  }, 10);
  try {
    for (;;) {
      const message = await next();
      if (message.method === "runner/exited") {
        exited = message.params;
        break;
      }
    }
  } finally {
    clearInterval(timer);
  }
  assert.equal(exited.plugin, "a.b");
  assert.match(exited.error, /stopped reading/);
});
