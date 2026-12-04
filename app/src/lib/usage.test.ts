import { expect, it } from "vitest";
import type { UsageWindow } from "./api";
import { summaryWindows } from "./usage";

function window(minutes: number, percent: number, model: string | null = null): UsageWindow {
  return { minutes, percent, model, resetsAt: null, runsOutAt: null, level: "normal" };
}

it("preserves the account-wide windows and their provider order", () => {
  const fiveHours = window(300, 20), week = window(10080, 30);
  expect(summaryWindows([fiveHours, window(10080, 98, "Model A"), week])).toEqual([fiveHours, week]);
});

it("keeps the quota summary visible when a provider only reports model limits", () => {
  const mostUsed = window(10080, 91, "Model B");
  expect(summaryWindows([window(10080, 23, "Model A"), mostUsed])).toEqual([mostUsed]);
});

it("handles an unused model window and an empty report", () => {
  const unused = window(10080, 0, "Model A");
  expect(summaryWindows([unused])).toEqual([unused]);
  expect(summaryWindows([])).toEqual([]);
});
