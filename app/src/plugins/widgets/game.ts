export type Direction = "left" | "right" | "up" | "down";

export function spawnTile(board: number[]): number[] {
  const free = board.map((value, i) => value === 0 ? i : -1).filter((i) => i >= 0);
  if (!free.length) return board;
  const next = [...board];
  next[free[Math.floor(Math.random() * free.length)]] = Math.random() < 0.9 ? 2 : 4;
  return next;
}

export function newBoard() {
  return spawnTile(spawnTile(Array<number>(16).fill(0)));
}

/** Each tile merges only once per move, starting at the edge it is sliding towards. */
export function slide(board: number[], direction: Direction): number[] {
  const next = [...board];
  const horizontal = direction === "left" || direction === "right";
  const reverse = direction === "down" || direction === "right";
  for (let line = 0; line < 4; line++) {
    const cells = [0, 1, 2, 3].map((n) => {
      const col = reverse ? 3 - n : n;
      return horizontal ? line * 4 + col : col * 4 + line;
    });
    const filled = cells.map((i) => board[i]).filter(Boolean);
    const merged: number[] = [];
    for (let i = 0; i < filled.length; i++) {
      if (filled[i] === filled[i + 1]) {
        merged.push(filled[i] * 2);
        i++;
      } else merged.push(filled[i]);
    }
    cells.forEach((index, i) => { next[index] = merged[i] ?? 0; });
  }
  return next.every((value, i) => board[i] === value) ? board : next;
}
