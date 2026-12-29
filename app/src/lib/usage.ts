// 额度的显示：窗口叫什么、多久后重新计算、多久前查到的、金额。左下角的摘要和详情、设置里的账号列表共用。

import type { Translate } from "../i18n";
import type { AccountUsage, ExtraUsage, UsageWindow } from "./api";

const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** Compact window duration alone: 5h, 7d, 30m (without any model prefix). */
export function spanName(t: Translate, w: Pick<UsageWindow, "minutes">) {
  return w.minutes < 60
    ? t("usage.durationMinutes", { m: Math.max(1, Math.round(w.minutes)) })
    : w.minutes % 1440 === 0
      ? t("usage.daysShort", { n: w.minutes / 1440 })
      : t("usage.hoursShort", { n: Math.round(w.minutes / 60) });
}

/** A window's duration as it fits inside its ball: `5h`, `7d`; only the number when the unit is a longer word (`30 min`). */
export function ballLabel(span: string) {
  const tight = span.replace(/\s+/g, "");
  // Chinese, Japanese and Korean characters are twice as wide as the digits.
  const width = [...tight].reduce((sum, c) => sum + (c > "\u2e80" ? 2 : 1), 0);
  return width > 4 ? (tight.match(/\d+/)?.[0] ?? tight) : tight;
}

/** Compact window label: 5h, 7d, 30m; prefixed with the model name when scoped (`Opus 7d`). */
export function shortName(t: Translate, w: UsageWindow) {
  const span = spanName(t, w);
  return w.model ? `${w.model} ${span}` : span;
}

/** Full window label: 5 hours, Weekly; prefixed with the model name when scoped (`Opus · Weekly`). */
export function windowName(t: Translate, w: UsageWindow) {
  const span =
    w.minutes < 60
      ? t("usage.durationMinutes", { m: Math.max(1, Math.round(w.minutes)) })
      : w.minutes === 10080
        ? t("usage.windowWeek")
        : w.minutes % 1440 === 0
          ? t("usage.windowDays", { n: w.minutes / 1440 })
          : t("usage.windowHours", { n: Math.round(w.minutes / 60) });
  return w.model ? t("usage.windowModel", { model: w.model, window: span }) : span;
}

/** 一段时间：3 天 4 小时、2 小时 14 分、9 分钟。 */
export function duration(t: Translate, seconds: number) {
  const s = Math.max(0, Math.round(seconds));
  if (s >= DAY) return t("usage.durationDays", { d: Math.floor(s / DAY), h: Math.floor((s % DAY) / HOUR) });
  if (s >= HOUR) return t("usage.durationHours", { h: Math.floor(s / HOUR), m: Math.floor((s % HOUR) / MINUTE) });
  return t("usage.durationMinutes", { m: Math.max(1, Math.ceil(s / MINUTE)) });
}

/** 具体时间：今天之内只写几点，之后的写上星期几和日期。 */
export function clock(at: number, locale: string) {
  const date = new Date(at * 1000);
  const today = date.toDateString() === new Date().toDateString();
  const options: Intl.DateTimeFormatOptions = today
    ? { hour: "numeric", minute: "2-digit" }
    : { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" };
  return new Intl.DateTimeFormat(locale, options).format(date);
}

/** 日期：12月20日。 */
export function day(at: number, locale: string) {
  return new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" }).format(new Date(at * 1000));
}

/** 多久以前：刚刚、5 分钟前、2 小时前（按当前语言）。 */
export function ago(at: number, locale: string, now = Date.now() / 1000) {
  const s = Math.max(0, now - at);
  const format = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  if (s < MINUTE) return format.format(0, "second");
  if (s < HOUR) return format.format(-Math.floor(s / MINUTE), "minute");
  if (s < DAY) return format.format(-Math.floor(s / HOUR), "hour");
  return format.format(-Math.floor(s / DAY), "day");
}

/** 什么时候重新计算："2 小时 14 分后重置"；5 小时窗口还没开始用时没有重置时间。 */
export function resetCaption(t: Translate, w: UsageWindow, now = Date.now() / 1000) {
  if (w.resetsAt == null) return w.percent > 0 ? null : t("usage.notStarted");
  return t("usage.resetsIn", { duration: duration(t, w.resetsAt - now) });
}

/** 金额，按币种格式化（$12.34）。 */
export function money(amount: number, currency: string, locale: string, compact = false) {
  try {
    return new Intl.NumberFormat(locale, { style: "currency", currency, ...(compact && { notation: "compact", maximumSignificantDigits: 4 }) }).format(amount);
  } catch {
    return `${amount.toFixed(2)} ${currency}`;
  }
}

/** Formatted extra spend, credits, or prepaid balance line. */
export function extraText(t: Translate, extra: ExtraUsage, locale: string, compact = false) {
  if (extra.kind === "credits") {
    return extra.unlimited
      ? t("usage.creditsUnlimited")
      : t("usage.creditsBalance", { n: new Intl.NumberFormat(locale, compact ? { notation: "compact" } : {}).format(extra.balance) });
  }
  if (extra.kind === "balance") {
    return money(extra.balance, extra.currency, locale, compact);
  }
  const spent = money(extra.spent, extra.currency, locale, compact);
  return extra.limit != null
    ? t("usage.spentOf", { spent, limit: money(extra.limit, extra.currency, locale, compact) })
    : t("usage.spentNoLimit", { spent });
}

/** What an account is called: the name the user gave it, the email, or where it came from. */
export function accountName(t: Translate, usage: Pick<AccountUsage, "name" | "email" | "source">) {
  return (
    usage.name ||
    usage.email ||
    (usage.source === "default"
      ? t("account.default")
      : usage.source === "duolo"
        ? t("account.sourceDuolo")
        : t("account.sourceApp", { app: usage.source }))
  );
}

/** Prefer account-wide limits. When only model/pool limits exist, show the most used one per window duration. */
export function summaryWindows(windows: UsageWindow[]) {
  const account = windows.filter((w) => !w.model);
  if (account.length || !windows.length) return account;
  const byMinutes = new Map<number, UsageWindow>();
  for (const w of windows) {
    const prev = byMinutes.get(w.minutes);
    if (!prev || w.percent > prev.percent) byMinutes.set(w.minutes, w);
  }
  return Array.from(byMinutes.values());
}

export interface CompactWindow {
  window: UsageWindow;
  /** Compact duration span alone (`5h`, `7d`, `30d`). */
  span: string;
  /** Per-window model label when summarized windows belong to different models; null when hoisted to `prefix` or account-wide. */
  model: string | null;
  /** Display label for this window once any shared prefix has been extracted. */
  label: string;
}

export interface CompactSummary {
  /** Shared model/pool prefix when every summarized window carries the same `model`. */
  prefix: string | null;
  items: CompactWindow[];
}

/**
 * Summarize quota windows into a shared model/pool prefix (when all summarized windows share one)
 * plus compact per-window entries so long model names are not repeated across durations.
 */
export function compactSummary(t: Translate, windows: UsageWindow[]): CompactSummary {
  const picked = summaryWindows(windows);
  if (picked.length === 0) return { prefix: null, items: [] };
  const firstModel = picked[0].model?.trim() || null;
  const shared = !!firstModel && picked.every((w) => (w.model?.trim() || null) === firstModel);
  const prefix = shared ? firstModel : null;
  const items = picked.map((w) => {
    const span = spanName(t, w);
    const model = shared ? null : w.model?.trim() || null;
    return {
      window: w,
      span,
      model,
      label: model ? `${model} ${span}` : span,
    };
  });
  return { prefix, items };
}

/** Single-line summary with any shared model prefix shown once (`Claude & GPT 5h 27% · 7d 19%`). */
export function compactSummaryText(t: Translate, windows: UsageWindow[]) {
  const { prefix, items } = compactSummary(t, windows);
  if (items.length === 0) return "";
  const body = items.map((item) => `${item.label} ${Math.round(item.window.percent)}%`).join(" · ");
  return prefix ? `${prefix} ${body}` : body;
}

const LEVEL_RANK: Record<UsageWindow["level"], number> = {
  normal: 0,
  warning: 1,
  critical: 2,
};

/** Pick the most urgent window for narrow layouts: highest alert level, then highest usage percent, then shortest duration. */
export function urgentWindow(windows: UsageWindow[]): UsageWindow | null {
  if (windows.length === 0) return null;
  return windows.reduce((best, w) => {
    const levelDiff = LEVEL_RANK[w.level] - LEVEL_RANK[best.level];
    if (levelDiff !== 0) return levelDiff > 0 ? w : best;
    if (w.percent !== best.percent) return w.percent > best.percent ? w : best;
    return w.minutes < best.minutes ? w : best;
  });
}

/** Locale key for the label of an ExtraUsage section. */
export function extraLabelKey(extra: ExtraUsage) {
  return extra.kind === "spend"
    ? "usage.extraSpend"
    : extra.kind === "balance"
      ? "usage.extraBalance"
      : "usage.extraCredits";
}

/** Extra usage as one phrase among others: a number of credits says what it is, an amount of money doesn't. */
export const extraLine = (t: Translate, extra: ExtraUsage, locale: string) =>
  extra.kind === "credits" && !extra.unlimited
    ? extraText(t, extra, locale)
    : t("usage.extraLine", { label: t(extraLabelKey(extra)), value: extraText(t, extra, locale) });
