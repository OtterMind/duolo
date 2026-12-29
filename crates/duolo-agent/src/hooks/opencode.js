import { realpathSync } from "node:fs";
import { relative } from "node:path";

// Sessions that ran out of usage and are tried again by OpenCode itself (V1): "waiting", then "trying".
const duoloLimited = new Map();

// OpenCode V2 sends data on the server stream; V1 passes properties to the event hook.
function duoloEvent({ type, data, properties }) {
  const p = data ?? properties ?? {};
  if (type === "session.created") {
    // Only the top-level session can be resumed by the task.
    const id = p.sessionID ?? p.info?.id;
    if (id && !p.parentID && !p.info?.parentID && duoloWanted("SessionStart")) {
      duoloReport({ hook_event_name: "SessionStart", session_id: id });
    }
  } else if (type === "permission.asked") {
    const tool = p.action ?? p.permission;
    if (!duoloWanted("PermissionRequest", tool)) return;
    const input = { ...p.metadata, patterns: p.resources ?? p.patterns };
    duoloReport({ hook_event_name: "PermissionRequest", session_id: p.sessionID, tool_name: tool, tool_input: input });
  } else if (type === "session.status") {
    // V1 doesn't fail when the usage ran out: it waits to try again, and says why.
    const reason = p.status?.type === "retry" ? p.status.action?.reason : undefined;
    if (reason) duoloLimited.set(p.sessionID, "waiting");
    else if (p.status?.type === "busy" && duoloLimited.has(p.sessionID)) duoloLimited.set(p.sessionID, "trying");
    if (reason && duoloWanted("StopFailure")) {
      duoloReport({ hook_event_name: "StopFailure", session_id: p.sessionID, error: reason });
    }
  } else if (type === "message.part.updated") {
    // Tried again, and it answers: it goes on by itself.
    const part = p.part ?? {};
    const answers = part.type === "tool" || part.type === "step-finish" || !!part.text;
    if (!answers || duoloLimited.get(part.sessionID) !== "trying") return;
    duoloLimited.delete(part.sessionID);
    if (duoloWanted("UsageBack")) duoloReport({ hook_event_name: "UsageBack", session_id: part.sessionID });
  } else if (type === "session.execution.failed" || type === "session.error") {
    const error = data?.error?.type ?? p.error?.name;
    if (error && duoloWanted("StopFailure")) {
      duoloReport({ hook_event_name: "StopFailure", session_id: p.sessionID, error });
    }
  }
}

function duoloTool(name, event, input) {
  if (!duoloWanted(name, event.tool)) return;
  duoloReport({
    hook_event_name: name, session_id: event.sessionID, tool_name: event.tool,
    tool_use_id: event.id ?? event.callID, tool_input: input,
  });
}

// An account of its own is a data folder of its own (XDG_DATA_HOME, and XDG_STATE_HOME in it from V2 on): only for
// OpenCode, so the commands it runs get the user's back.
function duoloUsersFolders(env) {
  const data = process.env.DUOLO_USER_DATA_HOME;
  if (!data) return;
  env.XDG_DATA_HOME = data;
  if (process.env.OPENCODE_DB === `${process.env.XDG_DATA_HOME}/opencode/opencode.db`) delete env.OPENCODE_DB;
  const state = process.env.XDG_STATE_HOME;
  if (state && state === `${process.env.XDG_DATA_HOME}/state`) delete env.XDG_STATE_HOME;
  if (!env.OPENCODE_AUTH_CONTENT) delete env.OPENCODE_AUTH_CONTENT;
}

export default {
  id: "duolo-hooks",
  async setup(ctx) {
    await ctx.shell?.hook?.("create.before", (event) => {
      if (event?.env) duoloUsersFolders(event.env);
    });
    if (!DUOLO_MINE) return;
    // V2 loads one instance per location, but broadcasts events to every instance on the server.
    // Compared as real paths: OpenCode may report the folder through a symlink (/tmp is /private/tmp on macOS).
    const real = (path) => {
      try {
        return realpathSync(path);
      } catch {
        return path;
      }
    };
    const cwd = real(process.cwd());
    const elsewhere = (location) => location?.directory && relative(cwd, real(location.directory)) !== "";
    if (elsewhere(ctx.location)) return;

    await ctx.tool.hook("execute.before", (event) => duoloTool("PreToolUse", event, event.input));
    await ctx.tool.hook("execute.after", (event) => duoloTool("PostToolUse", event));

    const controller = new AbortController();
    const types = ["session.created", "permission.asked", "session.execution.failed"];
    const events = ctx.event.subscribe({ types, signal: controller.signal });
    void (async () => {
      try {
        for await (const event of events) {
          if (controller.signal.aborted) break;
          if (!elsewhere(event.location ?? event.data?.location)) duoloEvent(event);
        }
      } catch {
        // The plugin unloaded or the server closed the stream.
      }
    })();
    return () => controller.abort();
  },

  // V1 calls server() on the same default export and ignores setup().
  async server() {
    const shell = { "shell.env": async (_input, output) => duoloUsersFolders(output.env) };
    if (!DUOLO_MINE) return shell;
    return {
      ...shell,
      event: async ({ event }) => duoloEvent(event),
      "tool.execute.before": async (event, output) => duoloTool("PreToolUse", event, output?.args),
      "tool.execute.after": async (event) => duoloTool("PostToolUse", event),
    };
  },
};
