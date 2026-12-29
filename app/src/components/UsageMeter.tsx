import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { createPortal } from "react-dom";
import { Check, LogIn, RefreshCw } from "lucide-react";

import { useI18n } from "../i18n";
import { pollVisible } from "../lib/visibility";
import { api, type ProviderUsage, type AccountUsage, type UsageWindow } from "../lib/api";
import { pluginName } from "../lib/plugins";
import { requestSetup } from "../lib/setup";
import {
  accountName,
  ago,
  ballLabel,
  clock,
  compactSummary,
  compactSummaryText,
  day,
  duration,
  extraLabelKey,
  extraText,
  resetCaption,
  urgentWindow,
  windowName,
} from "../lib/usage";
import { useAccountUsage } from "../lib/useAccountUsage";
import { pollAccountUsage } from "../lib/usagePolling";
import { AgentIcon } from "./AgentIcon";
import { AccountPicker } from "./AccountPicker";
import type { ConfirmSpec } from "./Confirm";
import { offerToMove } from "./MoveTasks";

/** 多久问一次后端（后端按账号缓存，过几分钟才真的重新查）。 */
const POLL_MS = 60_000;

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
      if (!mounted || document.hidden) return;
      const version = ++revision;
      void api.reportedUsage().then((rows) => {
        if (mounted && version === revision) setReports(rows);
      }).catch(console.error);
    };
    const listeners = Promise.all([listen("reported-usage-changed", reload), listen("plugins-changed", reload)]);
    void listeners.then(reload).catch(console.error);
    const stopPolling = pollVisible(reload, POLL_MS, false);
    return () => {
      mounted = false;
      stopPolling();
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
 * The active task's account quota at the left of the sidebar footer (the running writer's account, or the selected one
 * when idle): a small ball per summarized window that fills up as the window is used, with its percentage beside it
 * while the footer has room. Opens [`UsagePanel`] on click. Renders nothing when no task is selected or the agent has
 * no quota source.
 */
export function UsageMeter({
  task,
  onScreen,
  taskAccount,
  running,
  onManage,
  onConfirm,
}: {
  task: number | null;
  /** The task is the one being looked at, not the last one while another page is open. */
  onScreen: boolean;
  /** The account chosen for the task (`Task.account`). */
  taskAccount: string | null;
  /** Its writer is running: a new account would only be used from its next start. */
  running: boolean;
  onManage(): void;
  onConfirm(spec: ConfirmSpec): void;
}) {
  const { t, locale } = useI18n();
  const [usage, setUsage] = useState<{ task: number; data: AccountUsage } | null>(null);
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);

  const polling = useRef<ReturnType<typeof pollAccountUsage> | null>(null);

  useEffect(() => {
    if (task === null) return;
    const current = pollAccountUsage(task, (data) => setUsage(data ? { task, data } : null));
    polling.current = current;
    const reload = () => void current.refresh();
    window.addEventListener("focus", reload);
    window.addEventListener(ACCOUNTS_CHANGED, reload);
    // Switched from a phone, or when an agent ran out.
    const switched = listen("accounts-switched", reload);
    return () => {
      current.stop();
      polling.current = null;
      window.removeEventListener("focus", reload);
      window.removeEventListener(ACCOUNTS_CHANGED, reload);
      void switched.then((stop) => stop()).catch(console.error);
    };
  }, [task]);

  useEffect(() => setOpen(false), [task, onScreen]);

  // The percentages, then the less urgent of three or more balls, give way before the phone and plugin buttons do; the
  // status shortcuts, which the launcher has too, give way first. An attribute rather than state: it is measured and
  // set before anything is painted. Watches the footer, never the meter, whose size this changes.
  const visible = task !== null && usage !== null;
  useLayoutEffect(() => {
    const meter = button.current;
    const foot = meter?.parentElement;
    if (!meter || !foot) return;
    const fit = () => {
      const icons = foot.querySelector(".foot-icons");
      // Over a pixel: the shortcuts leave a fraction of one to the buttons.
      const squeezed = () => !!icons && icons.scrollWidth > icons.clientWidth + 1;
      meter.removeAttribute("data-compact");
      const windows = meter.querySelectorAll(".usage-pct").length;
      if (!windows) return;
      for (const step of windows > 2 ? ["balls", "urgent", "urgent balls"] : ["balls"]) {
        if (!squeezed()) return;
        meter.setAttribute("data-compact", step);
      }
    };
    fit();
    const resized = new ResizeObserver(fit);
    resized.observe(foot);
    // The running count, the updates button and the percentages themselves come, go and change width.
    const changed = new MutationObserver(fit);
    changed.observe(foot, { childList: true, characterData: true, subtree: true });
    return () => {
      resized.disconnect();
      changed.disconnect();
    };
  }, [visible]);

  if (task === null || !usage) return null;
  const { data } = usage;
  // Another task was just opened: the last one's quota keeps its place, faded and not clickable, until this one's is
  // here, so the rest of the footer doesn't jump there and back.
  const stale = usage.task !== task;
  const summary = compactSummary(t, data.windows);
  const urgent = urgentWindow(summary.items.map((item) => item.window));
  const openLabel = t("usage.open", { agent: pluginName(data.agent), account: accountName(t, data) });
  const extra = !summary.items.length && data.extra ? extraText(t, data.extra, locale) : null;
  // The ball alone can't say why it is empty.
  const status =
    data.problem === "signedOut"
      ? t("usage.signedOut")
      : data.problem === "expired"
        ? t("usage.expired", { agent: pluginName(data.agent) })
        : t(data.problem ? "usage.failed" : "usage.checking");
  const detailLine =
    data.windows.length > 0
      ? compactSummaryText(t, data.windows)
      : data.extra && extra
        ? `${t(extraLabelKey(data.extra))} · ${extra}`
        : status;
  const title = detailLine ? `${openLabel}\n${detailLine}` : openLabel;

  return (
    <>
      <button
        ref={button}
        type="button"
        className={open ? "usage-meter is-open" : "usage-meter"}
        title={title}
        aria-label={title}
        aria-expanded={open}
        disabled={stale}
        onClick={() => setOpen((v) => !v)}
      >
        {summary.items.length > 0 ? (
          summary.items.map(({ window: w, span }) => (
            <span
              key={`${w.minutes}-${w.model ?? ""}`}
              className={`usage-row usage-${w.level}${urgent === w ? " is-urgent" : ""}`}
            >
              <Ball percent={w.percent} label={ballLabel(span)} />
              <span className="usage-pct">{Math.round(w.percent)}%</span>
            </span>
          ))
        ) : data.extra && extra ? (
          <span className="usage-extra ellipsis">
            {extra.length > 16 ? extraText(t, data.extra, locale, true) : extra}
          </span>
        ) : (
          <span className="usage-row usage-unknown">
            <Ball percent={0} label="–" />
          </span>
        )}
      </button>
      {open && !stale && (
        <UsagePanel
          key={JSON.stringify([task, data.agent, data.account])}
          task={task}
          onScreen={onScreen}
          taskAccount={taskAccount}
          running={running}
          onConfirm={onConfirm}
          anchor={button.current}
          usage={data}
          onRefresh={async () => { await polling.current?.refresh(true); }}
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

/** One quota window as a ball filled to `percent`. What it says is in the button's label, so it is hidden from readers. */
function Ball({ percent, label }: { percent: number; label: string }) {
  return (
    <span className="usage-ball" aria-hidden="true">
      <span className="usage-ball-fill" style={{ transform: `translateY(${100 - Math.min(100, Math.max(0, percent))}%)` }} />
      <span className={label.length > 3 ? "usage-ball-label is-long" : "usage-ball-label"}>{label}</span>
    </span>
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
  task,
  onScreen,
  taskAccount,
  running,
  onConfirm,
  anchor,
  usage,
  onRefresh,
  onManage,
  onClose,
}: {
  /** The task whose account this is: on a remote host, its accounts are that host's. */
  task: number;
  onScreen: boolean;
  taskAccount: string | null;
  running: boolean;
  onConfirm(spec: ConfirmSpec): void;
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
  const { accounts, setAccounts, rows, refresh: refreshAccounts } = useAccountUsage(usage.agent, task, console.error);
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
    observer.observe(panel.current);
    window.addEventListener("resize", update);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", update);
    };
  }, [anchor]);

  useEffect(() => {
    api.autoSwitchAccount().then(setAuto, () => {});
    return pollVisible(() => tick((n) => n + 1), POLL_MS, false);
  }, []);

  useEffect(() => {
    const close = (e: MouseEvent) => {
      const target = e.target as Node;
      // Keep the panel open while the user drags the sidebar resizer so it can smoothly track the anchor.
      if (
        !panel.current?.contains(target) &&
        !anchor?.contains(target) &&
        !(target instanceof Element && target.closest(".sidebar-resizer"))
      ) {
        onClose();
      }
    };
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("mousedown", close, true);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("mousedown", close, true);
      window.removeEventListener("keydown", key);
    };
  }, [anchor, onClose]);

  const refresh = async () => {
    setRefreshing(true);
    try {
      const list = await refreshAccounts(true);
      // A running task can still use an account that has been removed from the list.
      if (list && !list.some(row => row.account === usage.account)) await onRefresh();
    } finally {
      setRefreshing(false);
    }
  };
  const others = rows.filter(row => row.account !== usage.account);
  const choose = (id: string, name: string) =>
    api.chooseAccount(agent, id, task).then(() => {
      setAccounts((list) => list.map((a) => ({ ...a, chosen: a.id === id })));
      accountsChanged();
      offerToMove({ agent, account: id, name, task });
    }, () => {});
  const now = Date.now() / 1000;
  const chosen = accounts?.find((a) => a.chosen)?.id;
  // The task's own account: from its next start; asked whether to switch now while it runs.
  const pickForTask = (id: string | null) => {
    if (id === taskAccount) return;
    api.setTaskAccount(task, id, false).then(() => {
      if (!running) return;
      onConfirm({
        title: t("accountPick.nowTitle"),
        body: t("accountPick.nowBody"),
        action: t("accountPick.now"),
        cancel: t("accountPick.later"),
        run: () => api.setTaskAccount(task, id, true),
      });
    }, console.error);
  };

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

      {(usage.extra || !!usage.resetCredits || usage.renewsAt != null) && (
        <div className="usage-section usage-facts">
          {usage.extra && (
            <div className="usage-fact">
              <span className="grow">
                {t(
                  usage.extra.kind === "spend"
                    ? "usage.extraSpend"
                    : usage.extra.kind === "balance"
                      ? "usage.extraBalance"
                      : "usage.extraCredits",
                )}
              </span>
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
          {!!usage.resetCredits && (
            <div className="usage-fact meta">{t("usage.resetCredits", { n: usage.resetCredits })}</div>
          )}
          {usage.renewsAt != null && <div className="usage-fact meta">{t("usage.renews", { date: day(usage.renewsAt, locale) })}</div>}
        </div>
      )}

      {others.length > 0 && (
        <div className="usage-section">
          <div className="usage-section-title meta">{t("usage.otherAccounts")}</div>
          {others.map((o) => (
            <div key={o.account} className="usage-other">
              <div className="grow usage-other-main">
                <div className="usage-who-line">
                  <span className="ellipsis">{accountName(t, o)}</span>
                  {o.plan && <span className="usage-plan">{o.plan}</span>}
                </div>
                <div className="meta usage-other-windows ellipsis" title={o.windows.length > 0 ? compactSummaryText(t, o.windows) : undefined}>
                  {o.windows.length > 0
                    ? compactSummaryText(t, o.windows)
                    : o.problem === "signedOut"
                      ? t("usage.signedOut")
                      : o.problem === "expired"
                        ? t("usage.expired", { agent: pluginName(o.agent) })
                        : t("usage.noData")}
                </div>
              </div>
              {chosen === o.account ? (
                <span className="usage-in-use" title={t("usage.chosenHint")}>
                  <Check size={12} strokeWidth={2} />
                  {t("usage.chosen")}
                </span>
              ) : (
                <button className="btn small" title={t("usage.switchHint")} onClick={() => void choose(o.account, accountName(t, o))}>
                  {t("usage.switch")}
                </button>
              )}
            </div>
          ))}
        </div>
      )}

      {/* "For this task" has to mean the one on screen. */}
      {onScreen && accounts && accounts.length > 1 && (
        <div className="usage-section usage-task-account">
          <span className="meta grow">{t("accountPick.forTask")}</span>
          <AccountPicker agent={agent} task={task} value={taskAccount} onPick={pickForTask} />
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

/** Not checked: signed out offers signing in again; an expired token waits for the agent to renew it; otherwise how
 *  old the data shown is. */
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
  if (usage.problem === "expired") {
    const agent = pluginName(usage.agent);
    return (
      <div className="usage-note usage-problem">
        {usage.checkedAt != null
          ? t("usage.expiredStale", { agent, time: ago(usage.checkedAt, locale, now) })
          : t("usage.expired", { agent })}
      </div>
    );
  }
  return (
    <div className="usage-note usage-problem">
      {usage.checkedAt != null ? t("usage.stale", { time: ago(usage.checkedAt, locale, now) }) : t("usage.failed")}
    </div>
  );
}
