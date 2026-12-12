import { expect, it, vi } from "vitest";
import "../styles.css";
import { api } from "./api";
import { attach, closeShell, disposeTask, inputBlock, mount, terminalFor } from "./terminals";

it("keeps terminal output but defers input decorations while detached or hidden", async () => {
  const ref = { task: 12, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  const entry = terminalFor(ref)!;
  const write = (text: string) => new Promise<void>((resolve) => entry.term.write(text, resolve));
  const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  const rule = "─".repeat(30);
  const prompt = rule + "\r\ninput\r\n" + rule + "\x1b[A";
  const original = Object.getOwnPropertyDescriptor(document, "hidden");
  let hidden = false;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  const visibility = (value: boolean) => {
    hidden = value;
    document.dispatchEvent(new Event("visibilitychange"));
  };
  let unmount = mount(ref, host);
  try {
    await frame();
    unmount();
    await write(prompt);
    await frame();
    expect(entry.term.buffer.active.getLine(1)?.translateToString(true)).toBe("input");
    expect(entry.paintFrame).toBeNull();
    expect(inputBlock(ref)).toBeNull();
    unmount = mount(ref, host);
    await frame();
    expect(inputBlock(ref)).not.toBeNull();
    visibility(true);
    await write("\x1b[2J\x1b[Hnew output");
    await frame();
    expect(inputBlock(ref)).not.toBeNull();
    visibility(false);
    await frame();
    expect(inputBlock(ref)).toBeNull();
    expect(entry.term.buffer.active.getLine(0)?.translateToString(true)).toBe("new output");
  } finally {
    if (original) Object.defineProperty(document, "hidden", original);
    else Reflect.deleteProperty(document, "hidden");
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("does not recreate or reconnect a closed shell when a stale snapshot remounts its tab", async () => {
  const ref = { task: 13, agent: 1 };
  const host = document.body.appendChild(document.createElement("div"));
  const close = vi.spyOn(api, "closeShell").mockResolvedValue(undefined);
  const connect = vi.spyOn(api, "attach").mockResolvedValue(undefined);
  let unmount = mount(ref, host);
  const entry = terminalFor(ref)!;
  const dispose = vi.spyOn(entry.term, "dispose");
  try {
    await attach(ref, 4);
    await closeShell(ref.task, ref.agent);
    await attach(ref, 5);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(dispose).not.toHaveBeenCalled();
    unmount();
    expect(dispose).toHaveBeenCalledTimes(1);
    unmount = mount(ref, host);
    await attach(ref, 4);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(host.childElementCount).toBe(0);
    expect(terminalFor(ref)).toBeNull();
  } finally {
    connect.mockRestore();
    close.mockRestore();
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});
