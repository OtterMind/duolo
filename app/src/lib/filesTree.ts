// Pure tree width calculation and persistence helpers for the workspace Files panel.

export const FILES_TREE_WIDTH_KEY = "duolo.filesTreeWidth";
export const DEFAULT_TREE_WIDTH = 220;
export const MIN_TREE_WIDTH = 160;
export const MAX_TREE_WIDTH = 420;
export const MIN_VIEWER_WIDTH = 120;

export type TreePosition = "left" | "right";

export function clampTreeWidth(width: number, containerWidth = 0): number {
  const safe = Number.isFinite(width) ? width : DEFAULT_TREE_WIDTH;
  const maxAllowed =
    containerWidth > 0
      ? Math.max(MIN_TREE_WIDTH, Math.min(MAX_TREE_WIDTH, Math.floor(containerWidth - MIN_VIEWER_WIDTH)))
      : MAX_TREE_WIDTH;
  return Math.round(Math.min(maxAllowed, Math.max(MIN_TREE_WIDTH, safe)));
}

export function resizeTreeWidth(
  startWidth: number,
  deltaX: number,
  treePosition: TreePosition,
  containerWidth = 0,
): number {
  // When the tree sits on the right, dragging left (deltaX < 0) expands it; on the left, dragging right expands it.
  const raw = treePosition === "right" ? startWidth - deltaX : startWidth + deltaX;
  return clampTreeWidth(raw, containerWidth);
}

export function loadTreeWidth(): number {
  try {
    const raw = Number(localStorage.getItem(FILES_TREE_WIDTH_KEY));
    return Number.isFinite(raw) && raw > 0 ? clampTreeWidth(raw) : DEFAULT_TREE_WIDTH;
  } catch {
    return DEFAULT_TREE_WIDTH;
  }
}

export function saveTreeWidth(width: number): void {
  try {
    localStorage.setItem(FILES_TREE_WIDTH_KEY, String(clampTreeWidth(width)));
  } catch {
    // Storage unavailable (private mode or quota).
  }
}
