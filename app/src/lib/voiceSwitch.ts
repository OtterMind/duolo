// Whether voice input is on (Settings → Voice input). Voice is part of Duolo, not a plugin; the switch lives
// in settings.json and the backend announces changes with `voice-switch`.
import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";

import { api } from "./api";

let on = true;
const listeners = new Set<() => void>();

export function setVoiceEnabled(next: boolean) {
  if (next === on) return;
  on = next;
  listeners.forEach((notify) => notify());
}

export async function loadVoiceSwitch() {
  await listen<boolean>("voice-switch", (e) => setVoiceEnabled(e.payload));
  const settings = await api.getVoiceSettings();
  setVoiceEnabled(settings.enabled ?? true);
}

function subscribe(notify: () => void) {
  listeners.add(notify);
  return () => {
    listeners.delete(notify);
  };
}

export const voiceEnabled = () => on;

export function useVoiceEnabled() {
  return useSyncExternalStore(subscribe, voiceEnabled);
}
