// What a built-in plugin's panel gets from Duolo: calls made as the plugin, which go through the plugin host's
// capability check like a plugin program's requests.
import type { Project } from "../lib/api";

export interface PanelContext {
  /** The plugin this panel belongs to. */
  plugin: string;
  /** Any plugin method by name (see `duolo_plugin_api::protocol::method`). */
  call<T = unknown>(method: string, params: unknown): Promise<T>;
  /** One of the plugin's own commands (`command/run`), its arguments as one JSON object. */
  command<T = unknown>(name: string, args?: unknown): Promise<T>;
  /** One of the plugin's own commands with its arguments as they are, for commands that take plain strings. */
  run<T = unknown>(name: string, args: string[]): Promise<T>;
  /** Opens a web address (`https://` only) in the user's browser. */
  openUrl(url: string): Promise<void>;
}

/** What a built-in plugin's window gets (`views` in `plugins/<folder>/index.tsx`): its context, and the project
 *  (and task) when opened for one, from a project's menu or a task's toolbar; none from the bottom of the sidebar. */
export interface PluginWindowProps {
  ctx: PanelContext;
  project?: Project;
  task?: number | null;
  onDone(): void;
}
