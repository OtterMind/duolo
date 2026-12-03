import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";
import { api } from "./api";

let current = { revision: 0, meter: false };
const listeners = new Set<() => void>();

function update(meter: boolean) {
  current = { revision: current.revision + 1, meter };
  listeners.forEach((listener) => listener());
}

export async function loadAccountPlugins() {
  await listen<boolean>("account-plugins-changed", ({ payload }) => update(payload));
  const previous = current;
  const meter = await api.usageMeterEnabled();
  if (previous === current) update(meter);
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** Key quota consumers by revision so late responses from disabled providers are discarded. */
export function useAccountPlugins() {
  return useSyncExternalStore(subscribe, () => current);
}
