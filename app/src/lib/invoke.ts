import { invoke as call, type InvokeArgs } from "@tauri-apps/api/core";

/** Commands whose failing is an answer, or that report failures themselves. */
const UNRECORDED = new Set(["log", "ui_error", "command_failed"]);

/** Not failures of the command: whatever is asked of a host that isn't connected gets this, every few seconds while a
 *  task of its is shown. That the connection was lost is recorded where that happens. */
const EXPECTED = new Set(["hostNotConnected"]);

/** Runs a backend command. One that fails is recorded by its name and the kind of error, never what it was given or
 *  said (docs/error-reporting.md); a remote host's command under its own name. */
export function invoke<T>(cmd: string, args?: InvokeArgs): Promise<T> {
  const result = call<T>(cmd, args);
  if (UNRECORDED.has(cmd)) return result;
  return result.catch((err: unknown) => {
    // Tauri's own refusals (no such command, arguments that don't fit) are plain text, and always Duolo's fault.
    const kind = err && typeof err === "object" ? err : { code: "internal", cause: "refused" };
    const { code, cause } = kind as { code?: unknown; cause?: unknown };
    if (typeof code === "string" && EXPECTED.has(code)) throw err;
    const method = cmd === "host_call" && (args as Record<string, unknown>).method;
    const failed = {
      name: typeof method === "string" ? method : cmd,
      code: typeof code === "string" ? code : "refused",
      cause: typeof cause === "string" ? cause : null,
    };
    void Promise.resolve(call("command_failed", failed)).catch(() => {});
    throw err;
  });
}
