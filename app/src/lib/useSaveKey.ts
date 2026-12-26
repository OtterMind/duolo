// ⌘S for the whole of a panel that shows a file, not just while the cursor is in its text.

import { useEffect, useRef, type RefObject } from "react";

import { matches } from "./platform";

/** The panel last clicked in: clicking a button or a preview gives the keyboard to the page, not to the panel. */
let lastUsed: HTMLElement | null = null;

export function useSaveKey(root: RefObject<HTMLElement | null>, save: () => void) {
  const latest = useRef(save);
  latest.current = save;
  useEffect(() => {
    const el = root.current;
    if (!el) return;
    const onPointer = (e: PointerEvent) => {
      lastUsed = e.target instanceof Node && el.contains(e.target) ? el : lastUsed === el ? null : lastUsed;
    };
    const onKey = (e: KeyboardEvent) => {
      // The editor's own ⌘S has done it. Anywhere else the key belongs to what has the keyboard, such as a terminal.
      if (e.defaultPrevented || !matches(e, "⌘S")) return;
      const at = e.target instanceof Node ? e.target : null;
      if (!(at && el.contains(at)) && !(at === document.body && lastUsed === el)) return;
      e.preventDefault();
      latest.current();
    };
    window.addEventListener("pointerdown", onPointer, true);
    window.addEventListener("keydown", onKey);
    return () => {
      if (lastUsed === el) lastUsed = null;
      window.removeEventListener("pointerdown", onPointer, true);
      window.removeEventListener("keydown", onKey);
    };
  }, []);
}
