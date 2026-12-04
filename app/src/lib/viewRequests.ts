// Views that open as a window over the app (the database's) are mounted by the sidebar; anything else asks it
// to open one through here: a toolbar button of a task, a menu item.
import type { NativeView } from "./api";

const EVENT = "duolo:view";

/** Opens `view` for the task's project, with `task` first. */
export function openViewFor(view: NativeView, task: number) {
  window.dispatchEvent(new CustomEvent(EVENT, { detail: { view, task } }));
}

/** The sidebar: called with each request. */
export function onViewRequest(handle: (view: NativeView, task: number) => void): () => void {
  const listener = (e: Event) => {
    const { view, task } = (e as CustomEvent<{ view: NativeView; task: number }>).detail;
    handle(view, task);
  };
  window.addEventListener(EVENT, listener);
  return () => window.removeEventListener(EVENT, listener);
}
