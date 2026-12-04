import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { createPortal } from "react-dom";
import { Check, LogIn, RefreshCw } from "lucide-react";

import { useI18n } from "../i18n";
import { api, type ProviderUsage, type AccountUsage, type AgentAccount, type UsageWindow } from "../lib/api";
import { pluginName } from "../lib/plugins";
import { requestSetup } from "../lib/setup";
import { accountName, ago, clock, day, duration, extraText, resetCaption, shortName, windowName } from "../lib/usage";
import { AgentIcon } from "./AgentIcon";

/** 多久问一次后端（后端按账号缓存，过几分钟才真的重新查）。 */
const POLL_MS = 60_000;
const PENDING_POLL_MS = 500;

/** 换了账号：左下角马上重新查，不等下一次轮询。 */
const ACCOUNTS_CHANGED = "duolo:accounts-changed";
export function accountsChanged() {
  window.dispatchEvent(new Event(ACCOUNTS_CHANGED));
}

/** Third-party sources report their own windows independently of the selected task. */
export function ProviderUsageRows() {
  const { t, locale } = useI18n();
  const [reports, setReports] = useState<ProviderUsage[]>([]);
  useEffect(() => {
    let revision = 0;
    let mounted = true;
    const reload = () => {
      const version = ++revision;
      void api.reportedUsage().then((rows) => {
        if (mounted && version === revision) setReports(rows);
      }).catch(console.error);
    };
    const listeners = Promise.all([listen("reported-usage-changed", reload), listen("plugins-changed", reload)]);
    void listeners.then(reload).catch(console.error);
    const timer = window.setInterval(reload, POLL_MS);
    return () => {
      mounted = false;
      window.clearInterval(timer);
      void listeners.then((stops) => stops.forEach((stop) => stop())).catch(console.error);
    };
  }, []);
  if (!reports.some((source) => source.windows.length)) return null;
  return (
    <div className="provider-usage">
      {reports.map((source) => source.windows.map((w) => (
        <div key={JSON.stringify([source.plugin, source.id, w.minutes])} className="provider-usage-row"
             title={[source.plugin, w.resetsAt && t("usage.resetsAt", { time: clock(w.resetsAt, locale) })].filter(Boolean).join(" · ")}>
          <span className="ellipsis">{source.title}</span>
          <span>{duration(t, w.minutes * 60)}</span>
          <span className="usage-pct">{Math.round(w.percent)}%</span>
        </div>
      )))}
    </div>
  );
}

/**
 * 侧边栏左下角的额度：当前任务的 Agent 用的账号（在跑的是它启动时用的，没在跑的是现在选的），每个窗口用了多少
 * （和 Claude Code 的 `/usage` 一样），排成一行，快用完变黄、用完变红。点一下打开详情（[`UsagePanel`]）。
 * 没选任务、Agent 不支持查额度时什么也不显示，不占位置。
 */
export function UsageMeter({ task, onManage }: { task: number | null; onManage(): void }) {
  const { t } = useI18n();
  const [usage, setUsage] = useState<{ task: number; data: AccountUsage } | null>(null);
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);

  const request = useRef(0);
  const timer = useRef<number>();

  const load = useCallback(
    async (force = false) => {
      if (task === null) return;
      const version = ++request.current;
      window.clearTimeout(timer.current);
      let data: AccountUsage | null = null;
      try {
        data = await api.accountUsage(task, force);
      } catch {
        // Retry IPC failures at the ordinary polling interval.
      }
      if (version !== request.current) return;
      setUsage(data ? { task, data } : null);
      const pending = data && data.checkedAt === null && !data.problem;
      timer.current = window.setTimeout(() => void load(), pending ? PENDING_POLL_MS : POLL_MS);
    },
    [task],
  );

  useEffect(() => {
    void load();
    const reload = () => void load();
    window.addEventListener("focus", reload);
    window.addEventListener(ACCOUNTS_CHANGED, reload);
    return () => {
      ++request.current;
      window.clearTimeout(timer.current);
      window.removeEventListener("focus", reload);
      window.removeEventListener(ACCOUNTS_CHANGED, reload);
    };
  }, [load]);

  useEffect(() => setOpen(false), [task]);

  if (task === null || !usage || usage.task !== task) return null;
  const { data } = usage;
  const title = t("usage.open", { agent: pluginName(data.agent), account: accountName(t, data) });
  return (
    <>
      <button
        ref={button}
        className={open ? "usage-meter is-open" : "usage-meter"}
        title={title}
        aria-label={title}
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        {data.windows.length === 0 ? (
          <span className="usage-row usage-unknown">
            <span className="usage-label">{t("usage.title")}</span>
            <span className="usage-pct">{data.problem ? "–" : t("usage.checking")}</span>
          </span>
        ) : (
          data.windows
            .filter((w) => !w.model)
            .map((w) => (
              <span key={w.minutes} className={`usage-row usage-${w.level}`}>
                <span className="usage-label">{shortName(t, w)}</span>
                <Bar window={w} />
                <span className="usage-pct">{Math.round(w.percent)}%</span>
              </span>
            ))
        )}
      </button>
      {open && (
        <UsagePanel
          anchor={button.current}
          usage={data}
          onRefresh={() => load(true)}
          onManage={() => {
            setOpen(false);
            onManage();
          }}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}

function Bar({ window: w, wide = false }: { window: UsageWindow; wide?: boolean }) {
  return (
    <span className={wide ? "usage-bar is-wide" : "usage-bar"}>
      <span style={{ width: `${Math.min(100, Math.max(0, w.percent))}%` }} />
    </span>
  );
}

/**
 * 额度详情（点左下角打开）：账号、套餐、多久前查到的、刷新；每个窗口用了多少、多久后重置、照现在的速度什么时候用完；
 * 超额用量 / 余额；同一种 Agent 的其他账号和各自的用量，可以直接换；额度用完时自动换账号的开关；管理账号。
 */
function UsagePanel({
  anchor,
  usage,
  onRefresh,
  onManage,
  onClose,
}: {
  anchor: HTMLElement | null;
  usage: AccountUsage;
  onRefresh(): Promise<void>;
  onManage(): void;
  onClose(): void;
}) {
  const { t, locale } = useI18n();
  const panel = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ left: number; bottom: number } | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [others, setOthers] = useState<AccountUsage[] | null>(null);
  const [accounts, setAccounts] = useState<AgentAccount[]>([]);
  const [auto, setAuto] = useState<boolean | null>(null);
  const [, tick] = useState(0);
  const agent = usage.agent;

  // Keep the panel above its button as the window or sidebar changes size.
  useLayoutEffect(() => {
    if (!anchor || !panel.current) return;
    const update = () => {
      const rect = anchor.getBoundingClientRect();
      const width = panel.current!.offsetWidth;
      setPlace({ left: Math.max(8, Math.min(rect.left, window.innerWidth - width - 8)), bottom: window.innerHeight - rect.top + 6 });
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(anchor.parentElement ?? anchor);
    observer.observe(anchor);
    window.addEventListener("resize", update);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", update);
    };
  }, [anchor]);

  const loadAccounts = useCallback(
    (force = false) =>
      Promise.all([api.agentUsage(agent, force), api.agentAccounts(agent)]).then(
        ([list, accounts]) => {
          setOthers(list.filter((u) => u.account !== usage.account));
          setAccounts(accounts);
        },
        () => setOthers([]),
      ),
    [agent, usage.account],
  );

  useEffect(() => {
    // 打开时查一次最新的（后端限制了最短间隔），顺便查其他账号。
    void onRefresh();
    void loadAccounts();
    api.autoSwitchAccount().then(setAuto, () => {});
    // 重置倒计时每分钟走一下。
    const timer = window.setInterval(() => tick((n) => n + 1), 60_000);
    return () => window.clearInterval(timer);
    // 只在打开时做一次。
  }, []);

  useEffect(() => {
    const close = (e: MouseEvent) => {
      const target = e.target as Node;
      if (!panel.current?.contains(target) && !anchor?.contains(target)) onClose();
    };
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("mousedown", close, true);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("mousedown", close, true);
      window.removeEventListener("keydown", key);
    };
  }, [anchor, onClose]);

  const refresh = () => {
    setRefreshing(true);
    void Promise.all([onRefresh(), loadAccounts(true)]).finally(() => setRefreshing(false));
  };
  const choose = (id: string) =>
    api.chooseAccount(agent, id).then(() => {
      setAccounts((list) => list.map((a) => ({ ...a, chosen: a.id === id })));
      accountsChanged();
    }, () => {});
  const now = Date.now() / 1000;
  const chosen = accounts.find((a) => a.chosen)?.id;

  return createPortal(
    <div
      ref={panel}
      className="usage-panel"
      role="dialog"
      aria-label={t("usage.title")}
      style={place ? { left: place.left, bottom: place.bottom } : { visibility: "hidden" }}
    >
      <div className="usage-panel-head">
        <AgentIcon kind={agent} size={14} />
        <div className="grow usage-who">
          <div className="usage-who-line">
            <span className="ellipsis">{accountName(t, usage)}</span>
            {usage.plan && <span className="usage-plan">{usage.plan}</span>}
          </div>
          <div className="meta">
            {pluginName(agent)}
            {usage.checkedAt != null && ` · ${t("usage.updated", { time: ago(usage.checkedAt, locale, now) })}`}
          </div>
        </div>
        <button className="icon-btn" title={t("usage.refresh")} aria-label={t("usage.refresh")} onClick={refresh} disabled={refreshing}>
          <RefreshCw size={13} strokeWidth={1.75} className={refreshing ? "spin" : ""} />
        </button>
      </div>

      {usage.problem && <Problem usage={usage} now={now} />}
      {usage.windows.length === 0 && !usage.problem && <div className="usage-note meta">{t("usage.checking")}</div>}

      {usage.windows.length > 0 && (
        <div className="usage-section">
          {usage.windows.map((w) => (
            <div key={`${w.minutes}-${w.model ?? ""}`} className={`usage-window usage-${w.level}`}>
              <div className="usage-window-line">
                <span className="usage-window-name">{windowName(t, w)}</span>
                <span
                  className="grow meta ellipsis"
                  title={w.resetsAt != null ? t("usage.resetsAt", { time: clock(w.resetsAt, locale) }) : undefined}
                >
                  {resetCaption(t, w, now)}
                </span>
                <span className="usage-window-pct">{Math.round(w.percent)}%</span>
              </div>
              <Bar window={w} wide />
              {!w.model && w.resetsAt != null && w.percent > 0 && (
                <div className={w.runsOutAt != null ? "usage-pace is-fast" : "usage-pace"}>
                  {w.runsOutAt != null
                    ? w.percent >= 100
                      ? t("usage.paceUsedUp", { time: clock(w.resetsAt, locale) })
                      : t("usage.paceFast", { time: clock(w.runsOutAt, locale) })
                    : t("usage.paceSteady")}
                </div>
              )}
            </div>
          ))}
        </div>
      )}

      {(usage.extra || usage.resetCredits != null || usage.renewsAt != null) && (
        <div className="usage-section usage-facts">
          {usage.extra && (
            <div className="usage-fact">
              <span className="grow">{t(usage.extra.kind === "spend" ? "usage.extraSpend" : "usage.extraCredits")}</span>
              <span>{extraText(t, usage.extra, locale)}</span>
            </div>
          )}
          {usage.extra?.kind === "spend" && usage.extra.limit != null && usage.extra.limit > 0 && (
            <Bar
              wide
              window={{
                minutes: 0,
                model: null,
                percent: (usage.extra.spent / usage.extra.limit) * 100,
                resetsAt: null,
                level: "normal",
                runsOutAt: null,
              }}
            />
          )}
          {usage.resetCredits != null && usage.resetCredits > 0 && (
            <div className="usage-fact meta">{t("usage.resetCredits", { n: usage.resetCredits })}</div>
          )}
          {usage.renewsAt != null && <div className="usage-fact meta">{t("usage.renews", { date: day(usage.renewsAt, locale) })}</div>}
        </div>
      )}

      {others && others.length > 0 && (
        <div className="usage-section">
          <div className="usage-section-title meta">{t("usage.otherAccounts")}</div>
          {others.map((o) => (
            <div key={o.account} className="usage-other">
              <div className="grow usage-other-main">
                <div className="usage-who-line">
                  <span className="ellipsis">{accountName(t, o)}</span>
                  {o.plan && <span className="usage-plan">{o.plan}</span>}
                </div>
                <div className="meta usage-other-windows">
                  {o.windows.length > 0
                    ? o.windows
                        .filter((w) => !w.model)
                        .map((w) => `${shortName(t, w)} ${Math.round(w.percent)}%`)
                        .join(" · ")
                    : o.problem === "signedOut"
                      ? t("usage.signedOut")
                      : t("usage.noData")}
                </div>
              </div>
              {chosen === o.account ? (
                <span className="usage-in-use" title={t("usage.chosenHint")}>
                  <Check size={12} strokeWidth={2} />
                  {t("usage.chosen")}
                </span>
              ) : (
                <button className="btn small" title={t("usage.switchHint")} onClick={() => void choose(o.account)}>
                  {t("usage.switch")}
                </button>
              )}
            </div>
          ))}
        </div>
      )}

      <div className="usage-section usage-foot">
        {auto !== null && (
          <label className="usage-auto">
            <input
              type="checkbox"
              checked={auto}
              onChange={(e) => {
                setAuto(e.target.checked);
                api.setAutoSwitchAccount(e.target.checked).catch(() => {});
              }}
            />
            {t("account.autoSwitch")}
          </label>
        )}
        <button className="link-btn" onClick={onManage}>
          {t("usage.manage")}
        </button>
      </div>
    </div>,
    document.body,
  );
}

/** 没查到：没登录给"重新登录"；查询失败、有旧数据时说明是什么时候的。 */
function Problem({ usage, now }: { usage: AccountUsage; now: number }) {
  const { t, locale } = useI18n();
  if (usage.problem === "signedOut") {
    return (
      <div className="usage-note usage-problem">
        <span className="grow">{t("usage.signedOut")}</span>
        <button className="btn small" onClick={() => requestSetup(usage.agent, usage.account)}>
          <LogIn size={12} strokeWidth={2} />
          {t("usage.signIn")}
        </button>
      </div>
    );
  }
  return (
    <div className="usage-note usage-problem">
      {usage.checkedAt != null ? t("usage.stale", { time: ago(usage.checkedAt, locale, now) }) : t("usage.failed")}
    </div>
  );
}
