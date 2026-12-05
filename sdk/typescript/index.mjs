// JSON-RPC over stdin/stdout is identical in a worker and a standalone process.
import { createInterface } from "node:readline";
import messages from "./errors.mjs";
import { randomUUID } from "node:crypto";

export function definePlugin(plugin) {
  const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
  const pending = new Map();
  const commands = new Map(), events = new Map(), hooks = new Map(), schedules = new Map(), tools = new Map(), botTools = new Map();
  const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
  let context;
  let closed = false;
  let eventBatch = Promise.resolve();

  function call(method, params = {}) {
    if (closed) return Promise.reject(new Error("hostClosed"));
    const id = randomUUID();
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      try {
        send({ method, params, id });
      } catch (err) {
        pending.delete(id);
        reject(err);
      }
    });
  }

  async function dispatch(method, params) {
    switch (method) {
      case "initialize": {
        if (params.api[0] !== 1 || context) throw new Error("unsupportedInitialize");
        context = {
          ...params,
          overview: () => call("overview"),
          eventsSince: (task, after) => call("events/since", { task, after }),
          execute: (command, id = randomUUID()) => call("execute", { id, command }),
          notify: (options) => call("notify", options),
          log: (level, message) => send({ method: "log", params: { level, message } }),
          terminal: {
            open: (task) => call("terminal/open", { task }),
            write: (task, terminal, text) => call("terminal/write", { task, terminal, text }),
          },
          taskActions: { setState: (options) => call("taskActions/setState", options) },
          storage: {
            get: async (key) => (await call("storage/get", { key })).value,
            set: (key, value) => call("storage/set", { key, value }),
            delete: (key) => call("storage/delete", { key }),
            keys: async () => (await call("storage/keys")).keys,
          },
          secrets: {
            get: async (key) => (await call("secrets/get", { key })).value,
            set: (key, value) => call("secrets/set", { key, value }),
            delete: (key) => call("secrets/delete", { key }),
          },
          grants: {
            get: (project) => call("grants/get", { project }),
            set: (grant) => call("grants/set", grant),
            inherit: (task, resource) => call("grants/inherit", { task, resource }),
          },
          commands: { register: (id, handler) => commands.set(id, handler) },
          tools: { register: (name, handler) => tools.set(name, handler) },
          botTools: { register: (name, handler) => botTools.set(name, handler) },
          events: { on: (type, handler) => events.set(type, handler) },
          hooks: { on: (name, handler) => hooks.set(name, handler) },
          schedules: { on: (id, handler) => schedules.set(id, handler) },
        };
        await plugin.activate(context);
        return { commands: [...commands.keys()], events: [...events.keys()], hooks: [...hooks.keys()] };
      }
      case "initialized": break;
      case "event":
        for (const event of params.events) {
          try {
            await events.get(event.type)?.(event, params.dropped ?? 0);
          } catch (err) {
            context.log("error", String(err));
          }
        }
        break;
      case "command/run": {
        const handler = commands.get(params.command);
        if (!handler) throw new Error("unknownCommand");
        return handler(params);
      }
      case "hook/run": {
        const payload = await hooks.get(params.hook)?.(params.payload);
        return { decision: "continue", payload: payload ?? params.payload };
      }
      case "schedule/fire": return schedules.get(params.schedule)?.(params);
      case "tool/call": {
        const handler = tools.get(params.tool);
        if (!handler) throw new Error("unknownTool");
        return handler(params);
      }
      case "botTool/run": {
        const handler = botTools.get(params.tool);
        if (!handler) throw new Error("unknownTool");
        const answer = await handler(params.params ?? {});
        return { note: typeof answer === "string" ? answer : String(answer?.note ?? "") };
      }
      case "locale/changed": context.locale = params.locale; break;
      case "shutdown": await plugin.deactivate?.(); break;
      default: throw new Error("unknownMethod");
    }
  }

  lines.on("line", async line => {
    let msg;
    try { msg = JSON.parse(line); } catch { return; }
    if (msg?.jsonrpc !== "2.0") return;
    if (!msg.method) {
      const waiter = pending.get(msg.id);
      if (!waiter) return;
      pending.delete(msg.id);
      if (msg.error) {
        const code = msg.error.data?.code;
        const catalog = messages[context?.locale] ?? messages.en;
        const text = Object.hasOwn(catalog, code) ? catalog[code].replace("{code}", () => msg.error.message) : msg.error.message;
        waiter.reject(Object.assign(new Error(text), { code, detail: msg.error.message }));
      } else {
        waiter.resolve(msg.result);
      }
      return;
    }
    try {
      // Serialize event batches while still accepting replies to calls made by event handlers.
      if (msg.method === "event") {
        eventBatch = eventBatch.catch(() => {}).then(() => dispatch(msg.method, msg.params));
        await eventBatch;
      } else {
        const result = await dispatch(msg.method, msg.params);
        if (msg.id != null) send({ id: msg.id, result: result ?? null });
      }
    } catch (err) {
      // A command's or tool's own failure: its message goes to the user or the agent as it is.
      const own = msg.method === "command/run" || msg.method === "tool/call" || msg.method === "botTool/run";
      const error = own
        ? { code: -32000, message: err?.message ?? String(err), data: { code: "commandFailed" } }
        : { code: -32000, message: String(err) };
      if (msg.id != null) send({ id: msg.id, error });
      else console.error(err);
    }
  });
  lines.on("close", () => {
    closed = true;
    for (const waiter of pending.values()) waiter.reject(new Error("hostClosed"));
    pending.clear();
  });
  return plugin;
}
