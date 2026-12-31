import { afterEach, describe, expect, it, vi } from "vitest";

import { applyPendingBotAsk, askBot, peekBotAsk, prefillBot, takeBotAsk } from "./botHome";

afterEach(() => {
  takeBotAsk();
  vi.restoreAllMocks();
});

describe("applyPendingBotAsk", () => {
  it("clears prefill pending when bot is missing or in terminal mode without chat", () => {
    const setSurface = vi.fn(async () => {});
    const sendMessage = vi.fn(async () => {});
    const onError = vi.fn();

    prefillBot("Discuss exchange", "Cue");
    expect(peekBotAsk()?.prefillOnly).toBe(true);
    applyPendingBotAsk(null, { setSurface, sendMessage, onError });
    expect(peekBotAsk()).toBeNull();

    prefillBot("Discuss exchange", "Cue");
    applyPendingBotAsk(
      { id: 7, surface: "terminal", hasChat: false },
      { setSurface, sendMessage, onError },
    );
    expect(peekBotAsk()).toBeNull();
    expect(setSurface).not.toHaveBeenCalled();
    expect(sendMessage).not.toHaveBeenCalled();
    expect(onError).not.toHaveBeenCalled();
  });

  it("clears prefill pending when setSurface rejects and keeps it armed when setSurface succeeds", async () => {
    const boom = new Error("surface switch failed");
    const setSurfaceFail = vi.fn(async () => {
      throw boom;
    });
    const sendMessage = vi.fn(async () => {});
    const onError = vi.fn();

    prefillBot("Discuss exchange", "Cue");
    applyPendingBotAsk(
      { id: 7, surface: "terminal", hasChat: true },
      { setSurface: setSurfaceFail, sendMessage, onError },
    );
    await Promise.resolve();
    await Promise.resolve();
    expect(setSurfaceFail).toHaveBeenCalledWith(7, "chat");
    expect(onError).toHaveBeenCalledWith(boom);
    expect(peekBotAsk()).toBeNull();

    const setSurfaceOk = vi.fn(async () => {});
    prefillBot("Discuss exchange 2", "Cue");
    applyPendingBotAsk(
      { id: 7, surface: "terminal", hasChat: true },
      { setSurface: setSurfaceOk, sendMessage, onError },
    );
    await Promise.resolve();
    expect(setSurfaceOk).toHaveBeenCalledWith(7, "chat");
    expect(peekBotAsk()?.text).toBe("Discuss exchange 2");
  });

  it("consumes and sends askBot text when bot is in terminal mode", async () => {
    const setSurface = vi.fn(async () => {});
    const sendMessage = vi.fn(async () => {});
    const onError = vi.fn();

    askBot("Run task");
    applyPendingBotAsk(
      { id: 9, surface: "terminal", hasChat: false },
      { setSurface, sendMessage, onError },
    );
    expect(peekBotAsk()).toBeNull();
    expect(sendMessage).toHaveBeenCalledWith(9, "Run task");
  });
});
