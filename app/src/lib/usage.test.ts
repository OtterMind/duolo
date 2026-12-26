import { describe, expect, it } from "vitest";
import en from "../../../locales/en.json";
import { fill, type Translate } from "../i18n";
import type { UsageWindow } from "./api";
import {
  compactSummary,
  compactSummaryText,
  extraLabelKey,
  extraText,
  shortName,
  spanName,
  summaryWindows,
  urgentWindow,
  windowName,
} from "./usage";

const t: Translate = (key, vars) => (vars ? fill("en", en[key], vars) : en[key]);

function window(
  minutes: number,
  percent: number,
  model: string | null = null,
  level: UsageWindow["level"] = "normal",
): UsageWindow {
  return { minutes, percent, model, resetsAt: null, runsOutAt: null, level };
}

describe("summaryWindows", () => {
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

  it("keeps the tightest model window for each distinct window length", () => {
    const g5 = window(300, 27, "Gemini");
    const c5 = window(300, 0, "Claude & GPT");
    const g7 = window(10080, 7, "Gemini");
    const c7 = window(10080, 0, "Claude & GPT");
    expect(summaryWindows([g5, c5, g7, c7])).toEqual([g5, g7]);
  });
});

describe("shortName, spanName, and windowName contracts", () => {
  it("preserves existing compact and full window labels", () => {
    const five = window(300, 20);
    const week = window(10080, 30, "Claude & GPT");
    const month = window(43200, 42, "Completions");
    const short = window(30, 10, "Opus");
    expect(spanName(t, five)).toBe("5h");
    expect(shortName(t, five)).toBe("5h");
    expect(shortName(t, week)).toBe("Claude & GPT 7d");
    expect(shortName(t, month)).toBe("Completions 30d");
    expect(shortName(t, short)).toBe("Opus 30 min");
    expect(windowName(t, five)).toBe("5 hours");
    expect(windowName(t, week)).toBe("Claude & GPT · Weekly");
    expect(windowName(t, month)).toBe("Completions · 30 days");
  });
});

describe("compactSummary and compactSummaryText", () => {
  it("hoists a shared model prefix across dual Antigravity windows", () => {
    const g5 = window(300, 27, "Gemini");
    const c5 = window(300, 12, "Claude & GPT");
    const g7 = window(10080, 7, "Gemini");
    const c7 = window(10080, 4, "Claude & GPT");
    const summary = compactSummary(t, [g5, c5, g7, c7]);
    expect(summary.prefix).toBe("Gemini");
    expect(summary.items).toEqual([
      { window: g5, span: "5h", model: null, label: "5h" },
      { window: g7, span: "7d", model: null, label: "7d" },
    ]);
    expect(compactSummaryText(t, [g5, c5, g7, c7])).toBe("Gemini 5h 27% · 7d 7%");
  });

  it("hoists Claude & GPT when it leads both durations", () => {
    const wins = [
      window(300, 12, "Gemini"),
      window(300, 27, "Claude & GPT"),
      window(10080, 7, "Gemini"),
      window(10080, 19, "Claude & GPT"),
    ];
    expect(compactSummaryText(t, wins)).toBe("Claude & GPT 5h 27% · 7d 19%");
  });

  it("keeps individual model labels when summarized windows belong to different models", () => {
    const flash = window(1440, 42, "2.5 Flash Lite");
    const pro = window(10080, 68, "3.1 Pro");
    const summary = compactSummary(t, [flash, pro]);
    expect(summary.prefix).toBeNull();
    expect(summary.items).toEqual([
      { window: flash, span: "1d", model: "2.5 Flash Lite", label: "2.5 Flash Lite 1d" },
      { window: pro, span: "7d", model: "3.1 Pro", label: "3.1 Pro 7d" },
    ]);
    expect(compactSummaryText(t, [flash, pro])).toBe("2.5 Flash Lite 1d 42% · 3.1 Pro 7d 68%");
  });

  it("extracts pool prefix for single-window Copilot and Cursor quotas", () => {
    const copilot = [window(43200, 42, "Completions")];
    const cursor = [window(43200, 15, "On-demand")];
    expect(compactSummary(t, copilot)).toEqual({
      prefix: "Completions",
      items: [{ window: copilot[0], span: "30d", model: null, label: "30d" }],
    });
    expect(compactSummaryText(t, copilot)).toBe("Completions 30d 42%");
    expect(compactSummaryText(t, cursor)).toBe("On-demand 30d 15%");
  });

  it("omits prefix for account-wide dual windows (Claude/Codex/MiniMax/Kimi/Grok/Muse/OpenCode)", () => {
    const five = window(300, 20);
    const week = window(10080, 83, null, "warning");
    const summary = compactSummary(t, [five, week]);
    expect(summary.prefix).toBeNull();
    expect(summary.items).toEqual([
      { window: five, span: "5h", model: null, label: "5h" },
      { window: week, span: "7d", model: null, label: "7d" },
    ]);
    expect(compactSummaryText(t, [five, week])).toBe("5h 20% · 7d 83%");
  });

  it("returns empty summary when there are no windows", () => {
    expect(compactSummary(t, [])).toEqual({ prefix: null, items: [] });
    expect(compactSummaryText(t, [])).toBe("");
  });
});

describe("urgentWindow", () => {
  it("returns null for empty input", () => {
    expect(urgentWindow([])).toBeNull();
  });

  it("prioritizes alert level over raw percent", () => {
    const normalHigh = window(300, 99, null, "normal");
    const warning = window(10080, 80, null, "warning");
    const critical = window(1440, 75, null, "critical");
    expect(urgentWindow([normalHigh, warning])).toBe(warning);
    expect(urgentWindow([warning, critical, normalHigh])).toBe(critical);
  });

  it("breaks ties within the same alert level by higher percent then shorter window", () => {
    const a = window(300, 40, "Gemini", "normal");
    const b = window(10080, 65, "Gemini", "normal");
    expect(urgentWindow([a, b])).toBe(b);

    const shortTie = window(300, 65, "Gemini", "normal");
    const longTie = window(10080, 65, "Gemini", "normal");
    expect(urgentWindow([longTie, shortTie])).toBe(shortTie);
  });
});

describe("extraLabelKey", () => {
  it("maps extra usage kinds to their i18n keys", () => {
    expect(extraLabelKey({ kind: "balance", currency: "CNY", balance: 88 })).toBe("usage.extraBalance");
    expect(extraLabelKey({ kind: "spend", currency: "USD", spent: 12.34, limit: 50 })).toBe("usage.extraSpend");
    expect(extraLabelKey({ kind: "credits", balance: 500, unlimited: false })).toBe("usage.extraCredits");
  });
});

it("keeps both spend amounts in compact notation and preserves full precision for details", () => {
  const spend = { kind: "spend", currency: "USD", spent: 12345678, limit: 50000000 } as const;
  expect(extraText(t, spend, "en")).toBe("$12,345,678.00 of $50,000,000.00");
  expect(extraText(t, spend, "en", true)).toBe("$12.35M of $50M");
});
