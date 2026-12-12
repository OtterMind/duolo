import { useCallback, useSyncExternalStore } from "react";
import { api, type Diff } from "./api";
import { pollVisible } from "./visibility";

interface Watch {
  diff: Diff | null;
  listeners: Set<() => void>;
  stop(): void;
}

// UI task numbers already distinguish local and remote hosts. Only keep mounted tasks.
const watches = new Map<number, Watch>();

function watch(task: number): Watch {
  const listeners = new Set<() => void>();
  let pending = false;
  // Wait for the current React commit to finish subscribing before starting a read.
  const entry: Watch = { diff: null, listeners, stop: pollVisible(() => queueMicrotask(refresh), 3000) };

  async function refresh() {
    if (pending || watches.get(task) !== entry || document.hidden) return;
    pending = true;
    let next: Diff | null;
    try {
      next = await api.diffStat(task);
    } catch {
      // Keep the last count until the next poll succeeds.
      return;
    } finally {
      pending = false;
    }
    if (watches.get(task) !== entry || document.hidden) return;
    const prev = entry.diff;
    if (prev?.files === next?.files && prev?.insertions === next?.insertions && prev?.deletions === next?.deletions) return;
    entry.diff = next;
    listeners.forEach((notify) => notify());
  }

  watches.set(task, entry);
  return entry;
}

/** Share the current count between the sidebar and the task pane. */
export function useDiff(task: number | null) {
  const subscribe = useCallback((notify: () => void) => {
    if (task === null) return () => {};
    const entry = watches.get(task) ?? watch(task);
    entry.listeners.add(notify);
    return () => {
      entry.listeners.delete(notify);
      if (entry.listeners.size === 0) {
        entry.stop();
        watches.delete(task);
      }
    };
  }, [task]);
  return useSyncExternalStore(subscribe, () => task === null ? null : watches.get(task)?.diff ?? null);
}
