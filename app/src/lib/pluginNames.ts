// Plugin names in the user's language, by id, so error messages (`error.plugin*`) can name a plugin the way
// Settings → Plugins does instead of showing its id. Filled whenever the plugin list is read.

const names = new Map<string, string>();

export function rememberPluginNames(plugins: readonly { id: string; name: string }[]) {
  names.clear();
  for (const plugin of plugins) names.set(plugin.id, plugin.name);
}

/** The plugin's name when it is known, its id otherwise. */
export function pluginName(id: string): string {
  return names.get(id) ?? id;
}

/** A backend error's code and params, with the `plugin` param turned into the plugin's name. A plugin that is
 *  unavailable without an id means the plugin host has not started: that has its own text. */
export function withPluginName(code: string, params?: Record<string, string>): { code: string; params?: Record<string, string> } {
  if (params?.plugin === undefined) return { code, params };
  if (code === "pluginUnavailable" && !params.plugin) return { code: "pluginHostNotReady", params: {} };
  return { code, params: { ...params, plugin: pluginName(params.plugin) } };
}
