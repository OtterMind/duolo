// Coordinates active pane-divider drags so terminals avoid resizing the PTY and
// redrawing mid-drag, then converge to the final container dimensions once released.

let activeResizes = 0;
const endListeners = new Set<() => void>();

/** Returns whether any sidebar, dock, or pane divider drag is currently active. */
export function isPaneResizing(): boolean {
  return activeResizes > 0;
}

/**
 * Marks a pane-divider drag as active and returns an idempotent cleanup function.
 * Subscribers are notified when the last active drag ends.
 */
export function beginPaneResize(): () => void {
  activeResizes += 1;
  let ended = false;
  return () => {
    if (ended) return;
    ended = true;
    if (activeResizes > 0) activeResizes -= 1;
    if (activeResizes === 0) {
      for (const listener of [...endListeners]) listener();
    }
  };
}

/** Subscribes to pane-divider drag completion. Returns an unsubscribe function. */
export function onPaneResizeEnd(listener: () => void): () => void {
  endListeners.add(listener);
  return () => {
    endListeners.delete(listener);
  };
}

export interface ResizeTimers {
  setTimeout(handler: () => void, timeout: number): number;
  clearTimeout(handle: number): void;
  requestAnimationFrame(handler: () => void): number;
  cancelAnimationFrame(handle: number): void;
}

/**
 * Coordinates ResizeObserver updates for a terminal element: suppresses resize work while a
 * divider is being dragged, runs one final resize on drag release, and debounces normal
 * container resizes (such as window resizing) by `settleMs`.
 */
export function createTerminalResizeController(
  onResize: () => void,
  settleMs: number,
  timers: ResizeTimers = window,
) {
  let timer = 0;
  let settleFrame = 0;
  let deferredWhileResizing = false;

  const clearScheduled = () => {
    if (timer) {
      timers.clearTimeout(timer);
      timer = 0;
    }
    if (settleFrame) {
      timers.cancelAnimationFrame(settleFrame);
      settleFrame = 0;
    }
  };

  const offResizeEnd = onPaneResizeEnd(() => {
    if (!deferredWhileResizing) return;
    deferredWhileResizing = false;
    clearScheduled();
    settleFrame = timers.requestAnimationFrame(() => {
      settleFrame = 0;
      if (isPaneResizing()) {
        deferredWhileResizing = true;
        return;
      }
      onResize();
    });
  });

  return {
    notifyContainerResize() {
      if (isPaneResizing()) {
        clearScheduled();
        deferredWhileResizing = true;
        return;
      }
      if (settleFrame) return;
      if (timer) {
        timers.clearTimeout(timer);
      }
      timer = timers.setTimeout(() => {
        timer = 0;
        if (isPaneResizing()) {
          deferredWhileResizing = true;
          return;
        }
        onResize();
      }, settleMs);
    },
    dispose() {
      deferredWhileResizing = false;
      clearScheduled();
      offResizeEnd();
    },
  };
}

/**
 * Runs a horizontal mouse-drag resize on `window`, managing `body.is-resizing`,
 * terminal resize suppression, and `blur` / released-button cleanup.
 */
export function startEdgeResize(
  e: Pick<MouseEvent, "button" | "buttons" | "clientX" | "preventDefault">,
  onMove: (deltaX: number) => void,
  onEnd: () => void,
): (() => void) | null {
  if (e.button !== 0) return null;
  e.preventDefault();
  const startX = e.clientX;
  let sawButtons = (e.buttons ?? 0) !== 0;
  const finishPaneResize = beginPaneResize();
  document.body.classList.add("is-resizing");
  let done = false;
  const stop = () => {
    if (done) return;
    done = true;
    document.body.classList.remove("is-resizing");
    window.removeEventListener("mousemove", move);
    window.removeEventListener("mouseup", stop);
    window.removeEventListener("blur", stop);
    try {
      onEnd();
    } finally {
      finishPaneResize();
    }
  };
  const move = (ev: MouseEvent) => {
    if (ev.buttons !== 0) sawButtons = true;
    // WebKit can miss mouseup if released outside the window; recover once no button is held.
    if (sawButtons && ev.buttons === 0) {
      stop();
      return;
    }
    onMove(ev.clientX - startX);
  };
  window.addEventListener("mousemove", move);
  window.addEventListener("mouseup", stop);
  window.addEventListener("blur", stop);
  return stop;
}
