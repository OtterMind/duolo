import { useEffect, useState } from "react";

import { useI18n, type Translate } from "../i18n";
import { api, type AccountUsage, type UsageWindow } from "../lib/api";
import { pluginName } from "../lib/plugins";

/** 多久问一次后端（后端按账号缓存，过一两分钟才真的重新查）。 */
const POLL_MS = 60_000;

/** 换了账号：左下角马上重新查，不等下一次轮询。 */
const ACCOUNTS_CHANGED = "duolo:accounts-changed";
export function accountsChanged() {
  window.dispatchEvent(new Event(ACCOUNTS_CHANGED));
}

/**
 * 侧边栏左下角的额度：当前任务的 Agent 用的账号（在跑的是它启动时用的，没在跑的是现在选的），
 * 当前 5 小时窗口、本周各用了多少（和 Claude Code 的 `/usage` 一样），排成一行。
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
    window.addEventListener(ACCOUNTS_CHANGED, load);
    return () => {
      live = false;
      window.clearInterval(timer);
      window.removeEventListener(ACCOUNTS_CHANGED, load);
    };
  }, [task]);

  // 切到别的任务时，查到它的之前不显示上一个任务的。
  if (task === null || !usage || usage.task !== task || usage.data.windows.length === 0) return null;
  const { data } = usage;
  const tip = [t("usage.account", { agent: pluginName(data.agent), account: accountName(t, data) }), ...windowLines(t, locale, data.windows)].join("\n");
  return <UsageBars windows={data.windows} title={tip} className="usage-meter" />;
}

/** 一行小进度条：`5h ▮▮▯ 72%  7d ▮▯ 31%`。设置里每个账号后面也用它。 */
export function UsageBars({ windows, title, className }: { windows: UsageWindow[]; title?: string; className?: string }) {
  const { t, locale } = useI18n();
  const tip = title ?? windowLines(t, locale, windows).join("\n");
  return (
    <span className={`usage-bars ${className ?? ""}`} title={tip} aria-label={tip} role="img">
      {windows.map((w) => (
        <span key={w.minutes} className={`usage-row usage-${w.level}`}>
          <span className="usage-label">{shortName(t, w)}</span>
          <span className="usage-bar">
            <span style={{ width: `${Math.min(100, Math.max(0, w.percent))}%` }} />
          </span>
          <span className="usage-pct">{Math.round(w.percent)}%</span>
        </span>
      ))}
    </span>
  );
}

/** 很短的窗口名：5h、7d。 */
function shortName(t: Translate, w: UsageWindow) {
  return w.minutes % 1440 === 0
    ? t("usage.daysShort", { n: w.minutes / 1440 })
    : t("usage.hoursShort", { n: Math.round(w.minutes / 60) });
}

function accountName(t: Translate, data: AccountUsage) {
  return (
    data.email ||
    (data.source === "default"
      ? t("account.default")
      : data.source === "duolo"
        ? t("account.sourceDuolo")
        : t("account.sourceApp", { app: data.source }))
  );
}

/** 悬停提示：每个窗口用了多少、什么时候重新计算。 */
function windowLines(t: Translate, locale: string, windows: UsageWindow[]) {
  return windows.map((w) => {
    const window =
      w.minutes === 10080
        ? t("usage.week")
        : w.minutes % 1440 === 0
          ? t("usage.days", { n: w.minutes / 1440 })
          : t("usage.hours", { n: Math.round(w.minutes / 60) });
    const percent = Math.round(w.percent);
    return w.resetsAt
      ? t("usage.usedResets", { window, percent, time: resetTime(w.resetsAt, locale) })
      : t("usage.used", { window, percent });
  });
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
