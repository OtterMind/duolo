// What a built-in plugin's panel gets from Duolo: calls made as the plugin, which go through the plugin host's
// capability check like a plugin program's requests.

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
