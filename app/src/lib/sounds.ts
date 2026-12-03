// Plugin sounds: the backend says which kinds of alert just happened (`alert-sound`, at the same moments as
// system notifications); this picks a file for each and plays it at the user's volume.

import { listen } from "@tauri-apps/api/event";

import type { Appearance, PluginSound, SoundEvent } from "./api";
import { pluginFileUrl } from "./platform";
import { currentAppearance, shownTheme } from "./theme";

/**
 * The sound for an event: the shown theme's plugin first (a theme pack's sounds go with its look), then the
 * first plugin that has one.
 */
export function pickSound(sounds: PluginSound[], event: SoundEvent, themePlugin: string | undefined) {
  const matching = sounds.filter((s) => s.event === event);
  return matching.find((s) => s.plugin === themePlugin) ?? matching[0];
}

/** Plays a sound now, at the given volume (0–100). */
export function playSound(sound: PluginSound, volume: number) {
  const audio = new Audio(pluginFileUrl(sound.plugin, sound.file));
  audio.volume = Math.min(1, Math.max(0, volume / 100));
  void audio.play().catch(() => {});
}

function play(appearance: Appearance | null, events: SoundEvent[]) {
  if (!appearance || appearance.soundMuted || appearance.soundVolume === 0) return;
  for (const event of events) {
    const sound = pickSound(appearance.sounds, event, shownTheme()?.plugin);
    if (sound) playSound(sound, appearance.soundVolume);
  }
}

/** Starts listening for alerts. Call once at startup. */
export function listenForSounds() {
  void listen<{ events: SoundEvent[] }>("alert-sound", (e) => play(currentAppearance(), e.payload.events));
}
