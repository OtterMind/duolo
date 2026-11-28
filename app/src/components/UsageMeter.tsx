import { useEffect, useState } from "react";

import { useI18n, type Translate } from "../i18n";
import { api, type AccountUsage, type UsageWindow } from "../lib/api";
import { pluginName } from "../lib/plugins";

/** 多久问一次后端（后端按账号缓存，过一两分钟才真的重新查）。 */
const POLL_MS = 60_000;

/**
 * 侧边栏左下角的额度：当前任务的 Agent 用的账号，当前 5 小时窗口、本周各用了多少（和 Claude Code 的 `/usage` 一样）。
 * 没选任务、Agent 不支持查额度、查不到时什么也不显示，不占位置。
 */
export function UsageMeter({ task }: { task: number | null }) {
  const { t, locale } = useI18n();
  const [usage, setUsage] = useState<{ task: number; data: AccountUsage } | null>(null);

  useEffect(() => {
    if (task === null) return;
    let live = true;
    const load = () =>
      api.accountUsage(task).then(
        (data) => live && setUsage(data ? { task, data } : null),
        () => live && setUsage(null),
      );
    void load();
    const timer = window.setInterval(load, POLL_MS);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [task]);

  // 切到别的任务时，查到它的之前不显示上一个任务的。
  if (task === null || !usage || usage.task !== task || usage.data.windows.length === 0) return null;
  const { data } = usage;
  const tip = tooltip(t, locale, data);
  return (
    <div className="usage-meter" title={tip} aria-label={tip} role="img">
      {data.windows.map((w) => {
        const percent = Math.round(w.percent);
        return (
          <span key={w.minutes} className={`usage-row usage-${w.level}`}>
            <span className="usage-label">{shortName(t, w)}</span>
            <span className="usage-bar">
              <span style={{ width: `${Math.min(100, Math.max(0, w.percent))}%` }} />
            </span>
            <span className="usage-pct">{percent}%</span>
          </span>
        );
      })}
    </div>
  );
}

/** 很短的窗口名：5h、7d。 */
function shortName(t: Translate, w: UsageWindow) {
  return w.minutes % 1440 === 0
    ? t("usage.daysShort", { n: w.minutes / 1440 })
    : t("usage.hoursShort", { n: Math.round(w.minutes / 60) });
}

/** 悬停提示：哪个账号；每个窗口用了多少、什么时候重新计算。 */
function tooltip(t: Translate, locale: string, data: AccountUsage) {
  const account =
    data.email ||
    (data.source === "default"
      ? t("account.default")
      : data.source === "duolo"
        ? t("account.sourceDuolo")
        : t("account.sourceApp", { app: data.source }));
  const lines = [t("usage.account", { agent: pluginName(data.agent), account })];
  for (const w of data.windows) {
    const window =
      w.minutes === 10080
        ? t("usage.week")
        : w.minutes % 1440 === 0
          ? t("usage.days", { n: w.minutes / 1440 })
          : t("usage.hours", { n: Math.round(w.minutes / 60) });
    const percent = Math.round(w.percent);
    lines.push(
      w.resetsAt
        ? t("usage.usedResets", { window, percent, time: resetTime(w.resetsAt, locale) })
        : t("usage.used", { window, percent }),
    );
  }
  return lines.join("\n");
}

/** 今天之内只写几点，之后的写上星期几和日期。 */
function resetTime(at: number, locale: string) {
  const date = new Date(at * 1000);
  const today = date.toDateString() === new Date().toDateString();
  const options: Intl.DateTimeFormatOptions = today
    ? { hour: "numeric", minute: "2-digit" }
    : { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" };
  return new Intl.DateTimeFormat(locale, options).format(date);
}
