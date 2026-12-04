import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";
import { api, type NativeView, type PluginWidget, type ProjectAction } from "./api";

let enabled: ReadonlySet<string> = new Set();
let widgets: PluginWidget[] = [];
/** Native view → the plugin drawing it. */
let views: ReadonlyMap<NativeView, string> = new Map();
let projectActions: ProjectAction[] = [];
/** `<point>:<native>` of the native contributions that a plugin which is on offers now. */
let natives: ReadonlySet<string> = new Set();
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
  const nextNatives = new Set((result.natives ?? []).map((n) => `${n.point}:${n.native}`));
  if (nextNatives.size !== natives.size || [...nextNatives].some((n) => !natives.has(n))) natives = nextNatives;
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

/** A plugin that is on offers the native contribution (`task_sources:github_issues`, `naming_providers:branch_names`). */
export function useNative(point: "task_sources" | "naming_providers", native: string): boolean {
  return useSyncExternalStore(subscribe, () => natives.has(`${point}:${native}`));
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
