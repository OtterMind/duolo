// 额度的显示：窗口叫什么、多久后重新计算、多久前查到的、金额。左下角的摘要和详情、设置里的账号列表共用。

import type { Translate } from "../i18n";
import type { AccountUsage, ExtraUsage, UsageWindow } from "./api";

const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** 很短的窗口名：5h、7d；按模型的加上模型名（Opus 7d）。 */
export function shortName(t: Translate, w: UsageWindow) {
  const span =
    w.minutes % 1440 === 0
      ? t("usage.daysShort", { n: w.minutes / 1440 })
      : t("usage.hoursShort", { n: Math.round(w.minutes / 60) });
  return w.model ? `${w.model} ${span}` : span;
}

/** 窗口名：5 小时、每周；按模型的写成"Opus · 每周"。 */
export function windowName(t: Translate, w: UsageWindow) {
  const span =
    w.minutes === 10080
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
export function money(amount: number, currency: string, locale: string) {
  try {
    return new Intl.NumberFormat(locale, { style: "currency", currency }).format(amount);
  } catch {
    return `${amount.toFixed(2)} ${currency}`;
  }
}

/** 超额用量 / 余额的一行字。 */
export function extraText(t: Translate, extra: ExtraUsage, locale: string) {
  if (extra.kind === "credits") {
    return extra.unlimited
      ? t("usage.creditsUnlimited")
      : t("usage.creditsBalance", { n: new Intl.NumberFormat(locale).format(extra.balance) });
  }
  const spent = money(extra.spent, extra.currency, locale);
  return extra.limit != null
    ? t("usage.spentOf", { spent, limit: money(extra.limit, extra.currency, locale) })
    : t("usage.spentNoLimit", { spent });
}

/** 账号叫什么：邮箱，没有时按来源。 */
export function accountName(t: Translate, usage: Pick<AccountUsage, "email" | "source">) {
  return (
    usage.email ||
    (usage.source === "default"
      ? t("account.default")
      : usage.source === "duolo"
        ? t("account.sourceDuolo")
        : t("account.sourceApp", { app: usage.source }))
  );
}

/** Prefer account-wide limits. When only model limits exist, show the most used one in the summary. */
export function summaryWindows(windows: UsageWindow[]) {
  const account = windows.filter((w) => !w.model);
  if (account.length || !windows.length) return account;
  return [windows.reduce((best, w) => w.percent > best.percent ? w : best)];
}
