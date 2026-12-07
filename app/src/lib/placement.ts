// Where a menu hung off an element fits: above or below it, and how tall it may grow without leaving the window.

/** A vertical stretch of the window, in pixels from its top. */
export interface Span {
  top: number;
  bottom: number;
}

/** The part of the window `el` can paint in: the viewport, cut by every ancestor that clips its overflow. */
export function visibleSpan(el: Element): Span {
  let span = { top: 0, bottom: window.innerHeight };
  for (let node = el.parentElement; node; node = node.parentElement) {
    if (getComputedStyle(node).overflowY === "visible") continue;
    const r = node.getBoundingClientRect();
    span = { top: Math.max(span.top, r.top), bottom: Math.min(span.bottom, r.bottom) };
  }
  return span;
}

/**
 * Upward when the menu's natural height fits above `anchor` or there is more room above than below, downward
 * otherwise; `maxHeight` keeps it inside `span` (the menu scrolls past that).
 */
export function placeMenu(anchor: Span, span: Span, natural: number): { up: boolean; maxHeight: number } {
  const above = Math.max(0, anchor.top - span.top);
  const below = Math.max(0, span.bottom - anchor.bottom);
  const up = natural <= above || above >= below;
  return { up, maxHeight: up ? above : below };
}
