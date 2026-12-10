import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";
import { api, type AppAction, type NativeView, type PluginWidget, type ProjectAction } from "./api";

let enabled: ReadonlySet<string> = new Set();
let widgets: PluginWidget[] = [];
/** Native view → the plugin drawing it. */
let views: ReadonlyMap<NativeView, string> = new Map();
let projectActions: ProjectAction[] = [];
let appActions: AppAction[] = [];
/** `<point>:<native>` of the native contributions that a plugin which is on offers now → that plugin. */
let natives: ReadonlyMap<string, string> = new Map();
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
  if (JSON.stringify(result.appActions ?? []) !== JSON.stringify(appActions)) appActions = result.appActions ?? [];
  const nextNatives = new Map((result.natives ?? []).map((n) => [`${n.point}:${n.native}`, n.plugin] as const));
  if (nextNatives.size !== natives.size || [...nextNatives].some(([n, plugin]) => natives.get(n) !== plugin)) natives = nextNatives;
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

/** A plugin that is on offers the native contribution (`task_sources:github_issues`, `naming_providers:branch_names`). */
export function useNative(point: "task_sources" | "naming_providers", native: string): boolean {
  return useNativePlugin(point, native) != null;
}

/** The plugin offering the native contribution now, or null; its UI is called as that plugin. */
export function useNativePlugin(point: "task_sources" | "naming_providers", native: string): string | null {
  return useSyncExternalStore(subscribe, () => natives.get(`${point}:${native}`) ?? null);
}

/** Every native view with the plugin drawing it now. */
export function useViews(): ReadonlyMap<NativeView, string> {
  return useSyncExternalStore(subscribe, () => views);
}

/** Items the active plugins add to the sidebar's project and task menus. */
export function useProjectActions(): ProjectAction[] {
  return useSyncExternalStore(subscribe, () => projectActions);
}

/** Buttons the active built-in plugins add to the bottom of the sidebar. */
export function useAppActions(): AppAction[] {
  return useSyncExternalStore(subscribe, () => appActions);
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
