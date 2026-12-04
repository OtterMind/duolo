import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";
import { api, type NativeView, type PluginWidget, type ProjectAction } from "./api";

let enabled: ReadonlySet<string> = new Set();
let widgets: PluginWidget[] = [];
/** Native view → the plugin drawing it. */
let views: ReadonlyMap<NativeView, string> = new Map();
let projectActions: ProjectAction[] = [];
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
  const nextViews = new Map((result.views ?? []).map((v) => [v.view, v.plugin] as const));
  if (nextViews.size !== views.size || [...nextViews].some(([view, plugin]) => views.get(view) !== plugin)) views = nextViews;
  if (JSON.stringify(result.projectActions ?? []) !== JSON.stringify(projectActions)) projectActions = result.projectActions ?? [];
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

/** The plugin drawing `view` now, or null when none that offers it is on. */
export function useViewPlugin(view: NativeView): string | null {
  return useSyncExternalStore(subscribe, () => views.get(view) ?? null);
}

/** Every native view with the plugin drawing it now. */
export function useViews(): ReadonlyMap<NativeView, string> {
  return useSyncExternalStore(subscribe, () => views);
}

/** Items the active plugins add to the sidebar's project and task menus. */
export function useProjectActions(): ProjectAction[] {
  return useSyncExternalStore(subscribe, () => projectActions);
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
