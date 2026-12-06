// Whether voice input is on (Settings → Voice input), and its shortcut. Voice is part of Duolo, not a plugin; both
// live in settings.json and the backend announces a switch with `voice-switch`.
import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";

import { api } from "./api";
import { kbd, VOICE_SHORTCUTS } from "./platform";

let on = true;
let shortcut: string = VOICE_SHORTCUTS[0].id;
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
  setVoiceShortcut(settings.shortcut);
}

export function setVoiceShortcut(id: string | undefined) {
  if (!id || id === shortcut) return;
  shortcut = id;
  listeners.forEach((notify) => notify());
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

/** The voice shortcut in use, the way this system writes it (⌥Space, Alt+Space). */
export function useTalkKey() {
  const id = useSyncExternalStore(subscribe, () => shortcut);
  return kbd(VOICE_SHORTCUTS.find((s) => s.id === id)?.keys ?? VOICE_SHORTCUTS[0].keys);
}
