import { afterAll, afterEach, beforeAll, expect, it, vi } from "vitest";
import {
  beginPaneResize,
  createTerminalResizeController,
  isPaneResizing,
  onPaneResizeEnd,
  startEdgeResize,
  type ResizeTimers,
} from "./paneResize";

function fakeTimers(): ResizeTimers & {
  advance(ms: number): void;
  flushFrames(): void;
  pendingTimers(): number;
  pendingFrames(): number;
} {
  let nextId = 1;
  let now = 0;
  const timeouts = new Map<number, { at: number; handler: () => void }>();
  const frames = new Map<number, () => void>();
  return {
    setTimeout(handler, timeout) {
      const id = nextId++;
      timeouts.set(id, { at: now + timeout, handler });
      return id;
    },
    clearTimeout(handle) {
      timeouts.delete(handle);
    },
    requestAnimationFrame(handler) {
      const id = nextId++;
      frames.set(id, handler);
      return id;
    },
    cancelAnimationFrame(handle) {
      frames.delete(handle);
    },
    advance(ms) {
      now += ms;
      for (const [id, entry] of [...timeouts.entries()]) {
        if (entry.at <= now) {
          timeouts.delete(id);
          entry.handler();
        }
      }
    },
    flushFrames() {
      const batch = [...frames.entries()];
      frames.clear();
      for (const [, handler] of batch) handler();
    },
    pendingTimers() {
      return timeouts.size;
    },
    pendingFrames() {
      return frames.size;
    },
  };
}

let fakeWindow: EventTarget;
let bodyClasses: Set<string>;
let activeCleanups: Array<() => void> = [];

beforeAll(() => {
  fakeWindow = new EventTarget();
  bodyClasses = new Set();
  vi.stubGlobal("window", fakeWindow);
  vi.stubGlobal("document", {
    body: {
      classList: {
        add: (name: string) => bodyClasses.add(name),
        remove: (name: string) => bodyClasses.delete(name),
        contains: (name: string) => bodyClasses.has(name),
      },
    },
  });
});

afterEach(() => {
  for (const stop of activeCleanups.splice(0)) stop();
  bodyClasses.clear();
});

afterAll(() => {
  vi.unstubAllGlobals();
});

it("ref-counts active pane resizes and notifies listeners once when the last drag ends", () => {
  const onEnd = vi.fn();
  const off = onPaneResizeEnd(onEnd);
  try {
    expect(isPaneResizing()).toBe(false);
    const endA = beginPaneResize();
    const endB = beginPaneResize();
    expect(isPaneResizing()).toBe(true);
    endA();
    endA(); // idempotent
    expect(isPaneResizing()).toBe(true);
    expect(onEnd).not.toHaveBeenCalled();
    endB();
    expect(isPaneResizing()).toBe(false);
    expect(onEnd).toHaveBeenCalledTimes(1);
  } finally {
    off();
  }
});

it("suppresses terminal resize storms across slow pauses during a drag and converges once on release", () => {
  const timers = fakeTimers();
  const onResize = vi.fn();
  const controller = createTerminalResizeController(onResize, 150, timers);
  try {
    const stopDrag = beginPaneResize();
    activeCleanups.push(stopDrag);

    // Simulate slow divider drag with pauses longer than 150ms.
    controller.notifyContainerResize();
    timers.advance(300);
    controller.notifyContainerResize();
    timers.advance(500);
    controller.notifyContainerResize();
    timers.advance(250);

    expect(onResize).not.toHaveBeenCalled();
    expect(timers.pendingTimers()).toBe(0);

    // Release the divider: schedules a single animation-frame resize to the final size.
    stopDrag();
    expect(onResize).not.toHaveBeenCalled();
    expect(timers.pendingFrames()).toBe(1);

    timers.flushFrames();
    expect(onResize).toHaveBeenCalledTimes(1);
  } finally {
    controller.dispose();
  }
});

it("cancels an already-pending debounced resize when a divider drag begins", () => {
  const timers = fakeTimers();
  const onResize = vi.fn();
  const controller = createTerminalResizeController(onResize, 150, timers);
  try {
    // Non-drag resize (e.g. window resize) starts a 150ms settle timer.
    controller.notifyContainerResize();
    expect(timers.pendingTimers()).toBe(1);

    // Before 150ms elapses, user starts dragging a divider.
    const stopDrag = beginPaneResize();
    activeCleanups.push(stopDrag);
    timers.advance(200);
    expect(onResize).not.toHaveBeenCalled();

    stopDrag();
    timers.flushFrames();
    expect(onResize).toHaveBeenCalledTimes(1);
  } finally {
    controller.dispose();
  }
});

it("does not schedule a drag-end resize if the container never changed size during the drag", () => {
  const timers = fakeTimers();
  const onResize = vi.fn();
  const controller = createTerminalResizeController(onResize, 150, timers);
  try {
    const stopDrag = beginPaneResize();
    stopDrag();
    timers.flushFrames();
    expect(onResize).not.toHaveBeenCalled();
  } finally {
    controller.dispose();
  }
});

it("keeps debouncing normal non-drag container resizes (such as window resize)", () => {
  const timers = fakeTimers();
  const onResize = vi.fn();
  const controller = createTerminalResizeController(onResize, 150, timers);
  try {
    controller.notifyContainerResize();
    timers.advance(100);
    controller.notifyContainerResize();
    timers.advance(100);
    expect(onResize).not.toHaveBeenCalled();
    timers.advance(50);
    expect(onResize).toHaveBeenCalledTimes(1);
  } finally {
    controller.dispose();
  }
});

it("recovers from window blur and released mouse buttons during edge drag", () => {
  const onMove = vi.fn();
  const onEnd = vi.fn();
  const preventDefault = vi.fn();

  // Right-click does not start a drag.
  expect(startEdgeResize({ button: 2, buttons: 2, clientX: 200, preventDefault }, onMove, onEnd)).toBeNull();
  expect(isPaneResizing()).toBe(false);

  // Drag ended by window blur.
  const stopBlur = startEdgeResize({ button: 0, buttons: 1, clientX: 200, preventDefault }, onMove, onEnd)!;
  activeCleanups.push(stopBlur);
  expect(preventDefault).toHaveBeenCalledTimes(1);
  expect(isPaneResizing()).toBe(true);
  expect(bodyClasses.has("is-resizing")).toBe(true);

  fakeWindow.dispatchEvent(Object.assign(new Event("mousemove"), { clientX: 240, buttons: 1 }));
  expect(onMove).toHaveBeenCalledWith(40);

  fakeWindow.dispatchEvent(new Event("blur"));
  expect(isPaneResizing()).toBe(false);
  expect(bodyClasses.has("is-resizing")).toBe(false);
  expect(onEnd).toHaveBeenCalledTimes(1);

  // Drag recovered when mousemove reports buttons === 0 after mouseup was missed.
  const stopMissedUp = startEdgeResize({ button: 0, buttons: 1, clientX: 300, preventDefault }, onMove, onEnd)!;
  activeCleanups.push(stopMissedUp);
  expect(isPaneResizing()).toBe(true);
  fakeWindow.dispatchEvent(Object.assign(new Event("mousemove"), { clientX: 320, buttons: 0 }));
  expect(isPaneResizing()).toBe(false);
  expect(bodyClasses.has("is-resizing")).toBe(false);
  expect(onEnd).toHaveBeenCalledTimes(2);
});

it("restores isPaneResizing to false even if onEnd throws in startEdgeResize", () => {
  const onMove = vi.fn();
  const onEnd = vi.fn(() => {
    throw new Error("save failed");
  });
  const preventDefault = vi.fn();
  const stop = startEdgeResize({ button: 0, buttons: 1, clientX: 100, preventDefault }, onMove, onEnd)!;
  activeCleanups.push(stop);
  expect(isPaneResizing()).toBe(true);
  expect(bodyClasses.has("is-resizing")).toBe(true);

  expect(() => stop()).toThrow("save failed");
  expect(isPaneResizing()).toBe(false);
  expect(bodyClasses.has("is-resizing")).toBe(false);
  expect(onEnd).toHaveBeenCalledTimes(1);
});
