import { expect, it } from "vitest";
import { slide } from "./game";

it("merges from the destination edge and never merges a new tile twice", () => {
  const input = [2, 2, 4, 0, 4, 4, 4, 4, 0, 0, 0, 0, 0, 0, 0, 0];
  expect(slide(input, "left").slice(0, 8)).toEqual([4, 4, 0, 0, 8, 8, 0, 0]);
  expect(slide(input, "right").slice(0, 8)).toEqual([0, 0, 4, 4, 0, 0, 8, 8]);
  expect(slide(input, "down").slice(12)).toEqual([4, 4, 8, 4]);
  expect(slide(input, "up").slice(0, 4)).toEqual([2, 2, 8, 4]);
  const empty = Array(16).fill(0);
  expect(slide(empty, "left")).toBe(empty);
});
