import { afterAll, afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    constructor(public options: object) {}
    unicode = {};
    modes = { synchronizedOutputMode: false };
    parser = { registerOscHandler() {} };
    loadAddon() {}
    registerLinkProvider() { return { dispose: vi.fn() }; }
    customKeyHandler: ((e: KeyboardEvent) => boolean) | null = null;
    attachCustomKeyEventHandler(handler: (e: KeyboardEvent) => boolean) {
      this.customKeyHandler = handler;
    }
    onData() {}
    onWriteParsed() {}
    onRender() {}
    onResize() {}
    input = vi.fn();
    reset = vi.fn();
    write = vi.fn();
    dispose = vi.fn();
  },
}));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class {} }));
vi.mock("@xterm/addon-unicode11", () => ({ Unicode11Addon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class {} }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));
vi.mock("./platform", () => ({
  isMac: true,
  isWindows: false,
  composing: (e: KeyboardEvent) => e.isComposing || e.keyCode === 229,
  forcesTerminalSelection: () => false,
  reflowsCursorLine: false,
}));
vi.mock("./api", () => ({
  agentKey: ({ task, agent }: { task: number; agent: number }) => `${task}:${agent}`,
  api: { attach: vi.fn(), closeShell: vi.fn() },
}));

import { api } from "./api";
let terminals: typeof import("./terminals");
const ref = { task: 12, agent: 0 };

beforeAll(async () => {
  vi.stubGlobal("window", new EventTarget());
  vi.stubGlobal("document", {
    documentElement: {},
    createElement: () => ({ dataset: {}, appendChild() {}, addEventListener() {} }),
  });
  vi.stubGlobal("getComputedStyle", () => ({ getPropertyValue: (name: string) => name }));
  terminals = await import("./terminals");
});
afterAll(() => vi.unstubAllGlobals());
beforeEach(() => { vi.mocked(api.attach).mockReset(); });
afterEach(() => {
  terminals.disposeTask(ref.task);
  terminals.setPluginTerminalFont(null);
});

it("keeps the default font, CJK fallback, size, and row spacing when a plugin font is removed", () => {
  const { options } = terminals.terminalFor(ref)!.term;
  expect(options.fontFamily).toMatch(/^Hack,.*"PingFang SC".*monospace$/);
  expect(options.fontSize).toBe(13);
  expect(options.lineHeight).toBe(1.2);
  expect(options.theme).toMatchObject({
    foreground: "--term-foreground",
    brightRed: "--term-bright-red",
    background: "rgba(0, 0, 0, 0)", // fixed: the input block shows through the terminal background
  });
  const original = options.fontFamily;
  terminals.setPluginTerminalFont("Example Mono");
  expect(options.fontFamily).toBe(`Example Mono, ${original}`);
  terminals.setPluginTerminalFont(null);
  expect(options.fontFamily).toBe(original);
});

it("keeps the terminal background transparent in the terminal's own color", () => {
  expect(terminals.transparentOf("#161616")).toBe("rgba(22, 22, 22, 0)"); // fixed: test data
  expect(terminals.transparentOf("#fff")).toBe("rgba(255, 255, 255, 0)"); // fixed: test data
  expect(terminals.transparentOf("rgb(1, 2, 3)")).toBe("rgba(1, 2, 3, 0)"); // fixed: test data
  expect(terminals.transparentOf("--bg")).toBe("rgba(0, 0, 0, 0)"); // fixed: test data
});

it("ignores queued output after a session restarts or its task closes", async () => {
  const { term } = terminals.terminalFor(ref)!;
  await terminals.attach(ref, 1);
  await terminals.attach(ref, 2);
  const [first, second] = vi.mocked(api.attach).mock.calls;
  expect(first[1]).toBe(1);
  expect(second[1]).toBe(2);
  first[2](Uint8Array.of(1));
  second[2](Uint8Array.of(2));
  terminals.disposeTask(ref.task);
  second[2](Uint8Array.of(3));
  expect(vi.mocked(term.write).mock.calls).toEqual([[Uint8Array.of(2)]]);
});

it("does not let a late attachment error clear a newer subscription", async () => {
  let fail!: (error: Error) => void;
  vi.mocked(api.attach).mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
  const old = terminals.attach(ref, 1);
  await terminals.attach(ref, 2);
  fail(new Error("old session exited"));
  await expect(old).resolves.toBeUndefined();
  await terminals.attach(ref, 2);
  expect(api.attach).toHaveBeenCalledTimes(2);
});

it("retries the current session after an attachment error", async () => {
  vi.mocked(api.attach).mockRejectedValueOnce(new Error("unavailable"));
  await expect(terminals.attach(ref, 1)).rejects.toThrow("unavailable");
  await terminals.attach(ref, 1);
  expect(api.attach).toHaveBeenCalledTimes(2);
});

it("drops only a successfully closed shell and ignores its late output", async () => {
  const shell = { ...ref, agent: 1 };
  const writer = terminals.terminalFor(ref)!;
  const entry = terminals.terminalFor(shell)!;
  await terminals.attach(shell, 3);
  const output = vi.mocked(api.attach).mock.calls[0][2];
  vi.mocked(api.closeShell).mockRejectedValueOnce(new Error("unavailable"));
  await expect(terminals.closeShell(shell.task, shell.agent)).rejects.toThrow("unavailable");
  expect(terminals.terminalFor(shell)).toBe(entry);
  output(Uint8Array.of(1));
  await terminals.closeShell(shell.task, shell.agent);
  output(Uint8Array.of(2));
  expect(entry.term.write).toHaveBeenCalledTimes(1);
  expect(entry.term.dispose).toHaveBeenCalledTimes(1);
  expect(terminals.terminalFor(shell)).toBeNull();
  expect(terminals.terminalFor(ref)).toBe(writer);
  expect(writer.term.dispose).not.toHaveBeenCalled();
});

it("remembers a closed shell even if its tab was never mounted", async () => {
  const shell = { ...ref, agent: 2 };
  await terminals.closeShell(shell.task, shell.agent);
  await terminals.attach(shell, 1);
  expect(api.attach).not.toHaveBeenCalled();
  expect(terminals.terminalFor(shell)).toBeNull();
  expect(terminals.terminalFor({ ...shell, agent: 3 })).not.toBeNull();
  terminals.disposeTask(shell.task);
  expect(terminals.terminalFor(shell)).not.toBeNull();
});

it("ignores a close reply that arrives after task disposal", async () => {
  let finish!: () => void;
  vi.mocked(api.closeShell).mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
  const shell = { ...ref, agent: 2 };
  const closing = terminals.closeShell(shell.task, shell.agent);
  terminals.disposeTask(shell.task);
  const next = terminals.terminalFor(shell);
  finish();
  await closing;
  expect(terminals.terminalFor(shell)).toBe(next);
});

it("passes Ctrl+Left/Right through on macOS while mapping Cmd/Option and Linux Ctrl navigation", async () => {
  const key = (k: "ArrowLeft" | "ArrowRight", extra: Partial<KeyboardEvent> = {}) => {
    const preventDefault = vi.fn();
    const ev = { type: "keydown", key: k, code: k, keyCode: k === "ArrowLeft" ? 37 : 39, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, isComposing: false, preventDefault, ...extra } as unknown as KeyboardEvent;
    return { ev, preventDefault };
  };

  // macOS (top-level mock)
  const macTerm = terminals.terminalFor(ref)!.term as unknown as { customKeyHandler: (e: KeyboardEvent) => boolean; input: ReturnType<typeof vi.fn> };
  for (const [init, expected, handled] of [
    [{ metaKey: true }, "\x01", false],
    [{ altKey: true }, "\x1bb", false],
    [{ ctrlKey: true }, null, true],
    [{ metaKey: true, altKey: true }, null, false],
    [{ metaKey: true, keyCode: 229 }, null, false],
    [{ altKey: true, isComposing: true }, null, false],
  ] as const) {
    const { ev, preventDefault } = key("ArrowLeft", init);
    expect(macTerm.customKeyHandler(ev)).toBe(handled);
    if (expected) {
      expect(preventDefault).toHaveBeenCalledTimes(1);
      expect(macTerm.input).toHaveBeenLastCalledWith(expected, true);
    } else {
      expect(preventDefault).not.toHaveBeenCalled();
    }
  }
  expect(macTerm.input).toHaveBeenCalledTimes(2);
  const { ev: macRight, preventDefault: macRightPrevent } = key("ArrowRight", { ctrlKey: true });
  expect(macTerm.customKeyHandler(macRight)).toBe(true);
  expect(macRightPrevent).not.toHaveBeenCalled();

  // Linux & Windows
  for (const [os, ctrlHandled, ctrlInput] of [
    [{ isMac: false, isWindows: false }, false, ["\x1bb", "\x1bf"]],
    [{ isMac: false, isWindows: true }, true, null],
  ] as const) {
    vi.resetModules();
    vi.doMock("./platform", () => ({
      ...os,
      composing: (e: KeyboardEvent) => e.isComposing || e.keyCode === 229,
      forcesTerminalSelection: () => false,
      reflowsCursorLine: os.isWindows,
    }));
    const mod = await import("./terminals");
    try {
      const term = mod.terminalFor(ref)!.term as unknown as { customKeyHandler: (e: KeyboardEvent) => boolean; input: ReturnType<typeof vi.fn> };
      const left = key("ArrowLeft", { ctrlKey: true });
      const right = key("ArrowRight", { ctrlKey: true });
      expect(term.customKeyHandler(left.ev)).toBe(ctrlHandled);
      expect(term.customKeyHandler(right.ev)).toBe(ctrlHandled);
      if (ctrlInput) {
        expect(term.input.mock.calls).toEqual([[ctrlInput[0], true], [ctrlInput[1], true]]);
      } else {
        expect(term.input).not.toHaveBeenCalled();
      }
      if (!os.isWindows) {
        expect(term.customKeyHandler(key("ArrowLeft", { ctrlKey: true, keyCode: 229 }).ev)).toBe(false);
        expect(term.input).toHaveBeenCalledTimes(2);
      }
    } finally {
      mod.disposeTask(ref.task);
    }
  }
});
