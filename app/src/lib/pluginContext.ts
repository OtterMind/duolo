// Builds a built-in plugin's `PanelContext` (app/src/ui/context.ts). Every call goes to the plugin host as the
// plugin (`plugin_call`), where its capabilities are checked as for a plugin program; components that need the
// backend are handed over ready to use.
import { AgentTerminal } from "../components/AgentTerminal";
import { Markdown } from "../components/Markdown";
import { MergeDialog, PrDialog } from "../components/PublishDialogs";
import type { PanelContext } from "../ui/context";
import { api } from "./api";

const contexts = new Map<string, PanelContext>();

/** The context of `plugin`'s panels; the same object every time. */
export function panelContext(plugin: string): PanelContext {
  let ctx = contexts.get(plugin);
  if (!ctx) {
    const call = <T>(method: string, params: unknown) => api.pluginCall(plugin, method, params) as Promise<T>;
    ctx = {
      plugin,
      call,
      command: (name, args) => call("command/run", { command: name, args: [JSON.stringify(args ?? {})] }),
      run: (name, args) => call("command/run", { command: name, args }),
      changes: (task) => call("git/changes", { task }),
      fileDiff: (task, from, to, path, oldPath) => call("git/fileDiff", { task, from, to, path, oldPath }),
      sendComments: (task, comments) => call("comments/send", { task, comments }),
      startReview: (task, reviewer) => call("review/start", { task, reviewer: reviewer ?? null }),
      cancelReview: (task) => call("review/cancel", { task }),
      decideFinding: (task, item, decision) => call("review/decide", { task, item, decision }),
      sendText: (task, agent, text) => call("message/send", { task, agent, text }),
      openShell: (task) => call("shell/open", { task }),
      closeShell: (task, agent) => call("shell/close", { task, agent }),
      components: { Terminal: AgentTerminal, MergeDialog, PrDialog, Markdown },
    };
    contexts.set(plugin, ctx);
  }
  return ctx;
}
