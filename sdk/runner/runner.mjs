// The shared runner for third-party JS plugins (docs/plugin-p0.md, "Plugin host" → "Processes").
//
// One Node process, one worker thread per plugin. Duolo talks to this process with line-based JSON-RPC on
// stdin/stdout, exactly as it talks to a plugin with its own process, except that every message carries a
// `plugin` field. The runner hands each line to that plugin's worker on the worker's own stdin, and writes
// each line the worker prints on its stdout back to Duolo with `plugin` set to the worker's id. The id is set
// here, never by plugin code, so a plugin cannot speak for another one.
//
// So a plugin is the same program in both places: it reads requests from stdin and writes answers to stdout
// (the @duolo/plugin SDK does this). Lines that are not JSON (a stray console.log) are passed on too, and
// Duolo writes them to the plugin's log, as it does for a plugin with its own process.
//
// Messages for the runner itself have no top-level `plugin`:
//   Duolo → runner  runner/load   { plugin, main, env }   start a worker running the file `main`
//                   runner/unload { plugin }              end that worker
//   runner → Duolo  runner/exited { plugin, code, error } a worker ended (it crashed, or was unloaded)
//                   runner/output { plugin, stream, line } a line from the worker that is not a message
//
// This file is shipped inside Duolo and written to ~/.duolo/runtime/runner/ when needed; it has no
// dependencies besides Node itself.

import { Worker } from "node:worker_threads";

/** Heap limit of one plugin, in MB. */
const HEAP_MB = 256;
/** Longest line read from Duolo or from a worker; longer ones are dropped (Duolo's own limit is lower). */
const MAX_LINE = Number(process.env.DUOLO_RUNNER_MAX_LINE) || 4 * 1024 * 1024;
/** A worker that leaves this much of its input unread has stopped reading: it is ended as hung. */
const MAX_UNREAD = Number(process.env.DUOLO_RUNNER_MAX_UNREAD) || 8 * 1024 * 1024;

/** plugin id → { worker, ended } */
const workers = new Map();

function send(message) {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
}

// Splits a stream into lines without ever holding more than MAX_LINE of one (readline has no limit).
function lines(stream, onLine) {
  let parts = [];
  let size = 0;
  let skipping = false;
  stream.on("data", (chunk) => {
    let start = 0;
    for (let i = chunk.indexOf(10); i !== -1; i = chunk.indexOf(10, start)) {
      if (!skipping && size + i - start <= MAX_LINE) {
        parts.push(chunk.subarray(start, i));
        let line = Buffer.concat(parts).toString("utf8");
        if (line.endsWith("\r")) line = line.slice(0, -1);
        onLine(line);
      }
      parts = [];
      size = 0;
      skipping = false;
      start = i + 1;
    }
    const rest = chunk.subarray(start);
    if (skipping || size + rest.length > MAX_LINE) {
      parts = [];
      size = 0;
      skipping = true;
    } else if (rest.length > 0) {
      parts.push(rest);
      size += rest.length;
    }
  });
}

function load({ plugin, worker: token, main, env }) {
  if (typeof plugin !== "string" || typeof main !== "string") return;
  unload({ plugin });
  let worker;
  try {
    worker = new Worker(main, {
      env: { ...process.env, ...(env ?? {}) },
      stdin: true,
      stdout: true,
      stderr: true,
      resourceLimits: { maxOldGenerationSizeMb: HEAP_MB },
    });
  } catch (err) {
    send({ method: "runner/exited", params: { plugin, worker: token, code: null, error: String(err?.message ?? err) } });
    return;
  }
  const entry = { worker, token, ended: false };
  workers.set(plugin, entry);
  lines(worker.stdout, (line) => {
    if (workers.get(plugin) !== entry) return;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      message = undefined;
    }
    if (message && typeof message === "object" && !Array.isArray(message)) {
      message.plugin = plugin;
      message.worker = token;
      process.stdout.write(JSON.stringify(message) + "\n");
    } else {
      // Not a message: Duolo keeps it in the plugin's log.
      send({ method: "runner/output", params: { plugin, stream: "stdout", line } });
    }
  });
  lines(worker.stderr, (line) => send({ method: "runner/output", params: { plugin, stream: "stderr", line } }));
  let error = null;
  worker.on("error", (err) => {
    error = String(err?.stack ?? err);
  });
  worker.on("exit", (code) => {
    entry.ended = true;
    if (workers.get(plugin) !== entry) return;
    workers.delete(plugin);
    send({ method: "runner/exited", params: { plugin, worker: token, code, error } });
  });
}

function unload({ plugin, worker: token }) {
  const entry = workers.get(plugin);
  if (!entry || (token != null && token !== entry.token)) return;
  workers.delete(plugin);
  if (!entry.ended) {
    entry.worker.stdin.end();
    entry.worker.terminate();
  }
}

lines(process.stdin, (line) => {
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    return;
  }
  if (!message || typeof message !== "object") return;
  if (typeof message.plugin === "string") {
    const entry = workers.get(message.plugin);
    if (entry && !entry.ended && entry.token === message.worker) {
      if (entry.worker.stdin.writableLength > MAX_UNREAD) {
        // Its input piles up in this process's memory, outside the worker's heap limit: end it.
        entry.ended = true;
        workers.delete(message.plugin);
        entry.worker.terminate();
        send({ method: "runner/exited", params: { plugin: message.plugin, worker: entry.token, code: null, error: "stopped reading its input" } });
      } else {
        entry.worker.stdin.write(line + "\n");
      }
    }
    return;
  }
  if (message.method === "runner/load") load(message.params ?? {});
  else if (message.method === "runner/unload") unload(message.params ?? {});
});

// Duolo closed our stdin: it is quitting or no plugin is left. End every worker and exit.
process.stdin.on("end", () => {
  for (const plugin of [...workers.keys()]) unload({ plugin });
  setTimeout(() => process.exit(0), 200).unref();
});
