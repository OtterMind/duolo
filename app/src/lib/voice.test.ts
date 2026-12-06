import { describe, expect, it } from "vitest";
import { voiceKeyAction, type Press } from "./voice";

describe("voiceKeyAction", () => {
  const press = (): Press => ({ held: false, at: 0, started: false });

  it("starts on a tap and inserts on the next", () => {
    const p = press();
    expect(voiceKeyAction("down", "idle", p, 0)).toBe("start");
    expect(voiceKeyAction("down", "recording", p, 50)).toBeNull(); // key repeat
    expect(voiceKeyAction("up", "recording", p, 120)).toBeNull();
    expect(voiceKeyAction("down", "recording", p, 3000)).toBe("insert");
    expect(voiceKeyAction("up", "processing", p, 3100)).toBeNull();
  });

  it("inserts on letting go after holding it while talking", () => {
    const p = press();
    expect(voiceKeyAction("down", "idle", p, 0)).toBe("start");
    expect(voiceKeyAction("up", "recording", p, 2000)).toBe("insert");
  });

  it("sends with ↵ and discards with Esc, only while recording", () => {
    expect(voiceKeyAction("enter", "recording", press(), 0)).toBe("send");
    expect(voiceKeyAction("escape", "recording", press(), 0)).toBe("discard");
    expect(voiceKeyAction("enter", "idle", press(), 0)).toBeNull();
    expect(voiceKeyAction("escape", "processing", press(), 0)).toBeNull();
  });

  it("does nothing while the last recording is still being processed", () => {
    expect(voiceKeyAction("down", "processing", press(), 0)).toBeNull();
  });
});
