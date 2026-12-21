import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { VoiceBar } from "../components/VoiceBar";
import { api } from "./api";
import { useVoice, type Voice } from "./voice";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const bus = vi.hoisted(() => ({ listener: (_event: { payload: string }) => {} }));
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...await original<typeof import("@tauri-apps/api/event")>(),
  listen: async (_key: string, listener: typeof bus.listener) => {
    bus.listener = listener;
    return () => {};
  },
}));
vi.mock("./terminals", () => ({
  inputBlock: () => null,
  onInputBlockChange: () => () => {},
}));
vi.mock("./platform", async (original) => ({ ...await original<typeof import("./platform")>(), isMac: true }));

afterEach(() => vi.restoreAllMocks());

it.each(["permission", "connection", "ready"])("reports microphone activity and handles cancellation during %s", async (stage) => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  let resume!: () => void;
  const delay = new Promise<void>((resolve) => { resume = resolve; });
  const error = vi.fn();
  vi.spyOn(api, "requestSystemPermission").mockImplementation(async () => {
    if (stage === "permission") await delay;
    return "granted" as const;
  });
  const start = vi.spyOn(api, "voiceStart").mockReturnValue(delay);
  const finish = vi.spyOn(api, "voiceFinish");
  const cancel = vi.spyOn(api, "voiceCancel").mockResolvedValue(undefined);
  let voice!: Voice;
  function Probe() {
    voice = useVoice({
      ready: true, context: {}, target: () => ({kind: "agent", ref: {task: 1, agent: 0}}),
      onError: error, onInserted: vi.fn(), onNoTarget: vi.fn(),
    });
    return <VoiceBar voice={voice} agent={{task: 1, agent: 0}} onError={error} />;
  }
  try {
    act(() => root.render(<Probe />));
    const now = vi.spyOn(Date, "now").mockReturnValue(1000);
    await act(async () => bus.listener({payload: "down"}));
    expect(voice.phase.kind).toBe("starting");
    expect(div.querySelector(".rec-dot")).toBeNull();
    if (stage !== "permission") {
      const capture = start.mock.calls[0][0];
      act(() => capture(true));
      expect(voice.phase).toEqual({kind: "connecting", since: 1000});
      expect(div.querySelector(".rec-dot")).not.toBeNull();
      expect(div.querySelector(".voice-placeholder")?.textContent).toContain("Recording");
      act(() => capture(false));
      expect(div.querySelector(".rec-dot")).toBeNull();
      expect(voice.phase.kind).toBe("starting");
      now.mockReturnValue(1200);
      act(() => capture(true));
      expect(voice.phase).toEqual({kind: "connecting", since: 1200});
    }
    now.mockReturnValue(2000);
    if (stage === "ready") {
      await act(async () => resume());
      expect(voice.phase).toEqual({kind: "recording", since: 1200});
      act(() => voice.cancel());
    } else {
      await act(async () => bus.listener({payload: stage === "connection" ? "escape" : "up"}));
    }
    expect(voice.phase.kind).toBe("idle");
    if (stage !== "permission") {
      expect(cancel).toHaveBeenCalled();
      act(() => start.mock.calls[0][0](true));
      expect(voice.phase.kind).toBe("idle");
    }
    await act(async () => resume());
    expect(start).toHaveBeenCalledTimes(stage === "permission" ? 0 : 1);
    expect(finish).not.toHaveBeenCalled();
    expect(error).not.toHaveBeenCalled();
    expect(voice.phase.kind).toBe("idle");
  } finally {
    act(() => root.unmount());
    div.remove();
  }
});

it.each(["release", "enter", "microphone", "text", "escape", "offline", "stop failure"])(
  "stops capturing before the handshake resolves on %s", async (action) => {
    const div = document.body.appendChild(document.createElement("div"));
    const root = createRoot(div);
    let resume!: () => void;
    let fail!: (err: unknown) => void;
    const handshake = new Promise<void>((resolve, reject) => { resume = resolve; fail = reject; });
    const ref = { task: 1, agent: 0 };
    const insert = vi.fn();
    const error = vi.fn();
    vi.spyOn(api, "requestSystemPermission").mockResolvedValue("granted");
    const start = vi.spyOn(api, "voiceStart").mockReturnValue(handshake);
    const stop = vi.spyOn(api, "voiceStopCapture").mockResolvedValue(undefined);
    const cancel = vi.spyOn(api, "voiceCancel").mockResolvedValue(undefined);
    const finish = vi.spyOn(api, "voiceFinish").mockResolvedValue({ raw: "hello", organized: null });
    const send = vi.spyOn(api, "sendText").mockResolvedValue(undefined);
    const dictated = vi.spyOn(api, "sendDictated").mockResolvedValue(true);
    let voice!: Voice;
    function Probe() {
      voice = useVoice({
        ready: true, context: {},
        target: () => action === "text" ? {kind: "text", insert, replace: vi.fn()} : {kind: "agent", ref},
        onError: error, onInserted: vi.fn(), onNoTarget: vi.fn(),
      });
      return <VoiceBar voice={voice} agent={ref} onError={error} />;
    }
    try {
      act(() => root.render(<Probe />));
      const now = vi.spyOn(Date, "now").mockReturnValue(1000);
      await act(async () => bus.listener({payload: "down"}));
      const capture = start.mock.calls[0][0];
      act(() => capture(true));
      expect(voice.phase.kind).toBe("connecting");
      now.mockReturnValue(2000);
      let stopped!: () => void;
      if (action === "text") stop.mockReturnValueOnce(new Promise<void>((resolve) => { stopped = resolve; }));
      if (action === "stop failure") stop.mockRejectedValueOnce({ code: "notRecording" });
      await act(async () => {
        if (action === "microphone") voice.toggle();
        else if (action === "text") bus.listener({payload: "enter"});
        else if (action === "enter") window.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
        else bus.listener({payload: "up"});
      });
      expect(stop).toHaveBeenCalledTimes(1);
      expect(finish).not.toHaveBeenCalled();
      expect(div.querySelector(".rec-dot")).toBeNull();
      if (action !== "stop failure") {
        expect(voice.phase.kind).toBe("stopping");
        expect(cancel).not.toHaveBeenCalled();
        act(() => {
          capture(true);
          voice.toggle();
          bus.listener({payload: "enter"});
        });
        expect(voice.phase.kind).toBe("stopping");
      }
      if (action === "escape") act(() => bus.listener({payload: "escape"}));
      await act(async () => {
        if (action === "offline") fail({ code: "voiceOffline" });
        else resume();
      });
      if (action === "text") {
        // A fast server can reply before the desktop acknowledges the stop.
        expect(voice.phase.kind).toBe("stopping");
        expect(finish).not.toHaveBeenCalled();
        await act(async () => stopped());
      }
      expect(voice.phase.kind).toBe("idle");
      expect(stop).toHaveBeenCalledTimes(1);
      if (action === "offline" || action === "stop failure" || action === "escape") {
        expect(finish).not.toHaveBeenCalled();
        expect(send).not.toHaveBeenCalled();
        expect(cancel).toHaveBeenCalled();
        if (action === "escape") expect(error).not.toHaveBeenCalled();
        else expect(error.mock.calls).toEqual([[{code: action === "offline" ? "voiceOffline" : "notRecording"}]]);
      } else {
        expect(cancel).not.toHaveBeenCalled();
        expect(error).not.toHaveBeenCalled();
        expect(finish).toHaveBeenCalledTimes(1);
        if (action === "text") {
          expect(insert.mock.calls).toEqual([["hello", true]]);
          expect(send).not.toHaveBeenCalled();
        } else if (action === "enter") {
          // Sent as typing would be: into the box and Enter, not as a message Duolo queues.
          expect(dictated.mock.calls).toEqual([[ref, "hello"]]);
          expect(send).not.toHaveBeenCalled();
        } else {
          expect(send.mock.calls).toEqual([[ref, "hello", false]]);
          expect(dictated).not.toHaveBeenCalled();
        }
      }
    } finally {
      act(() => root.unmount());
      div.remove();
    }
  },
);

it("sends dictation to an older remote host the way it did before", async () => {
  const root = createRoot(document.body.appendChild(document.createElement("div")));
  const ref = { task: 1, agent: 0 };
  const error = vi.fn();
  vi.spyOn(api, "requestSystemPermission").mockResolvedValue("granted");
  const start = vi.spyOn(api, "voiceStart").mockResolvedValue(undefined);
  vi.spyOn(api, "voiceFinish").mockResolvedValue({ raw: "hello", organized: null });
  vi.spyOn(api, "sendDictated").mockRejectedValue({ code: "internal", message: "unknown method send_dictated" });
  const send = vi.spyOn(api, "sendText").mockResolvedValue(undefined);
  let voice!: Voice;
  function Probe() {
    voice = useVoice({
      ready: true, context: {}, target: () => ({kind: "agent", ref}),
      onError: error, onInserted: vi.fn(), onNoTarget: vi.fn(),
    });
    return null;
  }
  try {
    act(() => root.render(<Probe />));
    await act(async () => bus.listener({payload: "down"}));
    act(() => start.mock.calls[0][0](true));
    expect(voice.phase.kind).toBe("recording");
    await act(async () => bus.listener({payload: "enter"}));
    expect(send.mock.calls).toEqual([[ref, "hello", true]]);
    expect(error).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
  }
});

it("says the words were left in the box when a dialog took the Enter", async () => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  const ref = { task: 1, agent: 0 };
  const error = vi.fn();
  vi.spyOn(api, "requestSystemPermission").mockResolvedValue("granted");
  const start = vi.spyOn(api, "voiceStart").mockResolvedValue(undefined);
  vi.spyOn(api, "voiceFinish").mockResolvedValue({ raw: "hello", organized: null });
  vi.spyOn(api, "sendDictated").mockResolvedValue(false);
  let voice!: Voice;
  function Probe() {
    voice = useVoice({
      ready: true, context: {}, target: () => ({kind: "agent", ref}),
      onError: error, onInserted: vi.fn(), onNoTarget: vi.fn(),
    });
    return null;
  }
  try {
    act(() => root.render(<Probe />));
    await act(async () => bus.listener({payload: "down"}));
    act(() => start.mock.calls[0][0](true));
    expect(voice.phase.kind).toBe("recording");
    await act(async () => bus.listener({payload: "enter"}));
    expect(error.mock.calls).toEqual([[{code: "voiceLeftUnsent"}]]);
  } finally {
    act(() => root.unmount());
    div.remove();
  }
});
