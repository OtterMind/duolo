import { invoke as call, type InvokeArgs } from "@tauri-apps/api/core";

/** Commands whose failing is an answer, or that report failures themselves. */
const UNRECORDED = new Set(["log", "ui_error", "command_failed"]);

/** Not failures of the command: whatever is asked of a host that isn't connected gets this, every few seconds while a
 *  task of its is shown. That the connection was lost is recorded where that happens. */
const EXPECTED = new Set(["hostNotConnected"]);

/** What a terminal sends. An agent that ended keeps its last screen, and refuses the keys, mouse and focus reports
 *  that still come from there: once per move of the mouse, with nothing gone wrong. */
const INPUT = new Set(["write", "newline"]);

const text = (value: unknown) => (typeof value === "string" ? value : null);
const number = (value: unknown) => (typeof value === "number" ? value : null);

/** Runs a backend command. One that fails is recorded by its name and the kind of error, never what it was given
 *  (docs/error-reporting.md); a remote host's command under its own name. What the error said is for the log on this
 *  computer, the task for looking up its agent: neither is in the record. */
export function invoke<T>(cmd: string, args?: InvokeArgs): Promise<T> {
  const result = call<T>(cmd, args);
  if (UNRECORDED.has(cmd)) return result;
  return result.catch((err: unknown) => {
    // Tauri's own refusals (no such command, arguments that don't fit) are plain text, and always Duolo's fault.
    const kind = err && typeof err === "object" ? err : { code: "internal", cause: "refused", message: String(err) };
    const { code, cause, message } = kind as { code?: unknown; cause?: unknown; message?: unknown };
    if (typeof code === "string" && EXPECTED.has(code)) throw err;
    const given = (args ?? {}) as Record<string, unknown>;
    // A remote host's tasks have numbers of their own.
    const remote = cmd === "host_call";
    const name = (remote && text(given.method)) || cmd;
    if (code === "agentNotRunning" && INPUT.has(name)) throw err;
    const plugin = cmd === "plugin_call" ? text(given.plugin) : null;
    const params = given.params as { command?: unknown } | null | undefined;
    const failed = {
      name,
      code: text(code) ?? "refused",
      cause: text(cause),
      message: text(message),
      task: remote ? null : number(given.task),
      agent: remote ? null : number(given.agent),
      plugin,
      call: plugin && ((given.method === "command/run" && text(params?.command)) || text(given.method)),
    };
    void Promise.resolve(call("command_failed", { failed })).catch(() => {});
    throw err;
  });
}
