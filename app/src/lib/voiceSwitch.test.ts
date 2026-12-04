import { describe, expect, it, vi } from "vitest";

const handlers: ((e: { payload: boolean }) => void)[] = [];
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (_name: string, handler: (e: { payload: boolean }) => void) => {
    handlers.push(handler);
    return () => {};
  }),
}));
vi.mock("./api", () => ({ api: { getVoiceSettings: vi.fn(async () => ({ enabled: false, organize: true, words: [] })) } }));

import { loadVoiceSwitch, voiceEnabled } from "./voiceSwitch";

describe("voice switch", () => {
  it("starts from the saved setting and follows the backend", async () => {
    expect(voiceEnabled()).toBe(true);
    await loadVoiceSwitch();
    expect(voiceEnabled()).toBe(false);
    handlers.forEach((h) => h({ payload: true }));
    expect(voiceEnabled()).toBe(true);
  });
});
