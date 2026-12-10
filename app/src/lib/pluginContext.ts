// Builds a built-in plugin's `PanelContext` (app/src/ui/context.ts). Every call goes to the plugin host as the
// plugin (`plugin_call`), where its capabilities are checked as for a plugin program.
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
      openUrl: (url) => (url.startsWith("https://") ? api.openUrl(url) : Promise.reject(new Error(`not a web address: ${url}`))),
    };
    contexts.set(plugin, ctx);
  }
  return ctx;
}
