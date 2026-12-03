import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";
import { api, type PluginWidget } from "./api";

let enabled: ReadonlySet<string> = new Set();
let widgets: PluginWidget[] = [];
let revision = 0;
const listeners = new Set<() => void>();

async function refresh() {
  const request = ++revision;
  const result = await api.plugins();
  const { plugins } = result;
  if (request !== revision) return;
  const next = new Set(plugins.filter((p) => p.ok && p.enabled && p.origin === "builtin").map((p) => p.id));
  if (next.size !== enabled.size || [...next].some((id) => !enabled.has(id))) enabled = next;
  widgets = result.widgets ?? [];
  listeners.forEach((notify) => notify());
}

export async function loadBundledPlugins() {
  await listen("plugins-changed", () => void refresh().catch(console.error));
  await refresh();
}

function subscribe(notify: () => void) {
  listeners.add(notify);
  return () => { listeners.delete(notify); };
}

export function usePluginWidgets() {
  return useSyncExternalStore(subscribe, () => widgets);
}

export function useBundledPlugins() {
  return useSyncExternalStore(subscribe, () => enabled);
}

export function bundledPluginEnabled(id: string) {
  return enabled.has(id);
}

export function useBundledPlugin(id: string) {
  return useBundledPlugins().has(id);
}
