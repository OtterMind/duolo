import { afterAll, afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    constructor(public options: object) {}
    unicode = {};
    loadAddon() {}
    attachCustomKeyEventHandler() {}
    onData() {}
    onWriteParsed() {}
    onResize() {}
    reset = vi.fn();
    write = vi.fn();
    dispose = vi.fn();
  },
}));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class {} }));
vi.mock("@xterm/addon-unicode11", () => ({ Unicode11Addon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class {} }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));
vi.mock("./platform", () => ({ isMac: true }));
vi.mock("./api", () => ({
  agentKey: ({ task, agent }: { task: number; agent: number }) => `${task}:${agent}`,
  api: { attach: vi.fn() },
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
  const { options } = terminals.terminalFor(ref).term;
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

it("ignores queued output after a session restarts or its task closes", async () => {
  const { term } = terminals.terminalFor(ref);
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
