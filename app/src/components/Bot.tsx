import { useCallback, useEffect, useState } from "react";
import { AlarmClock, ArrowRight, Check, Eye, House, ListChecks, RefreshCw, Sparkles, X } from "lucide-react";

import { useI18n, useT } from "../i18n";
import { api, type BotHome as BotHomeData, type BotHomeEntry, type Plan, type Task } from "../lib/api";
import { requestBotHome } from "../lib/botHome";
import { pluginIcon } from "../lib/pluginIcons";
import { formatWhen } from "../lib/schedule";
import { awaitingYou } from "../lib/format";
import { planProgress } from "../lib/plans";
import { Popover } from "./AgentMenu";
import { DuoloMark } from "./DuoloMark";
import { RunningIcon } from "./StatusIcon";

/** Duolo Bot 的对话页要用的：它的方案、你所有项目里的任务（不含 bot 自己）、项目个数、打开任务。 */
export interface BotContext {
  plans: Plan[];
  tasks: Task[];
  projects: number;
  onOpenTask(id: number): void;
}

/** 等你拍板的事：等批准的方案、在等你的任务、审阅里它说不改等你决定的。 */
export function decideCount(plans: Plan[], tasks: Task[]): number {
  return (
    plans.filter((p) => p.status === "proposed").length +
    tasks.filter((task) => task.state === "needs_you" || (task.review?.findings.some(awaitingYou) ?? false)).length
  );
}

/** 对话页顶部的第二行：等你拍板的、在跑的；都没有时是管着几个项目。 */
export function useBotStatus(bot: BotContext): string {
  const t = useT();
  const decide = decideCount(bot.plans, bot.tasks);
  const running = bot.tasks.filter((task) => task.state === "writing" || task.state === "reviewing").length;
  const parts = [decide > 0 && t("bot.metaDecide", { n: decide }), running > 0 && t("bot.metaRunning", { n: running })];
  const shown = parts.filter((p): p is string => !!p);
  return shown.length > 0 ? shown.join(" · ") : t("bot.projects", { n: bot.projects });
}

/**
  * Duolo Bot's home: what needs you now, whether to turn on patrols, shortcuts, capabilities by group, daily patrols.
  * Shown while the chat is still empty; later reached from the button at the top of the chat or ⌘K. The backend supplies
  * the content (`api.botHome`) so plugins can add to it later; opening it costs no tokens, picking an entry only fills the input (or sends it to the bot).
 */
export function BotHome({
  bot,
  onSend,
  onPrefill,
  onClose,
  onError,
}: {
  bot: BotContext;
  onSend(text: string): void;
  onPrefill(text: string): void;
  /** Back to the chat when it already has messages. */
  onClose?: () => void;
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  const [home, setHome] = useState<BotHomeData | null>(null);
  const [checking, setChecking] = useState(false);
  const [checked, setChecked] = useState<string | null>(null);
  const reload = useCallback(() => void api.botHome().then(setHome, onError), [onError]);
  useEffect(reload, [reload]);
  if (!home) return null;

  const entries = home.groups.flatMap((g) => g.entries);
  const use = (entry: BotHomeEntry) => (entry.send ? onSend(entry.say) : onPrefill(entry.say));
  const decide = decideCount(bot.plans, bot.tasks);
  const found = home.patrols.filter((p) => p.enabled && p.items > 0);
  const answer = (on: boolean) => void api.answerPatrols(on).then(reload, onError);
  const toggle = (id: string, on: boolean) => void api.setPatrolEnabled(id, on).then(reload, onError);
  const check = () => {
    setChecking(true);
    setChecked(null);
    api
      .runPatrol()
      .then((told) => setChecked(told > 0 ? t("home.patrolTold", { n: told }) : t("home.patrolNothingNew")))
      .then(reload)
      .catch(onError)
      .finally(() => setChecking(false));
  };

  return (
    <div className="bot-home">
      <div className="bot-home-head">
        <DuoloMark size={44} />
        <div className="grow">
          <h2>{t("bot.welcomeTitle")}</h2>
          <p>{t("bot.welcomeBody")}</p>
        </div>
        {onClose && (
          <button className="btn small" onClick={onClose}>
            {t("home.backToChat")}
          </button>
        )}
      </div>

      <div className="bot-home-now">
        {decide === 0 && found.length === 0 ? (
          <div className="bot-home-now-row is-fine">
            <Check size={14} strokeWidth={2.2} />
            <span className="grow">{t("home.allClear")}</span>
          </div>
        ) : (
          <>
            {decide > 0 && (
              <div className="bot-home-now-row">
                <span className="bot-wait-dot">!</span>
                <span className="grow">{t("bot.metaDecide", { n: decide })}</span>
              </div>
            )}
            {found.map((p) => (
              <div className="bot-home-now-row" key={p.id}>
                <Sparkles size={14} strokeWidth={1.75} />
                <span className="grow ellipsis">
                  {p.title} · {p.summary}
                </span>
                <button className="btn small bot-go" onClick={() => onSend(t("home.handlePatrol", { patrol: p.title }))}>
                  {t("home.handle")}
                </button>
              </div>
            ))}
          </>
        )}
      </div>

      {home.askPatrols && (
        <div className="bot-home-ask">
          <Eye size={16} strokeWidth={1.75} />
          <div className="grow">
            <div className="bot-can-title">{t("home.askTitle")}</div>
            <div className="bot-can-body">{t("home.askBody")}</div>
          </div>
          <button className="btn small" onClick={() => answer(false)}>
            {t("home.askNo")}
          </button>
          <button className="btn small bot-go" onClick={() => answer(true)}>
            {t("home.askYes")}
          </button>
        </div>
      )}

      <div className="bot-home-section">{t("home.quick")}</div>
      <div className="bot-home-quick">
        {home.quick
          .map((id) => entries.find((e) => e.id === id))
          .filter((e): e is BotHomeEntry => !!e)
          .map((entry) => {
            const Icon = pluginIcon(entry.icon);
            return (
              <button className="chip bot-home-chip" key={entry.id} title={entry.body} onClick={() => use(entry)}>
                <Icon size={13} strokeWidth={1.75} />
                {entry.title}
              </button>
            );
          })}
      </div>

      <div className="bot-home-section">{t("home.can")}</div>
      <div className="bot-home-groups">
        {home.groups.map((group) => (
          <div className="bot-home-group" key={group.id}>
            <div className="bot-home-group-title">{group.title}</div>
            {group.entries.map((entry) => {
              const Icon = pluginIcon(entry.icon);
              return (
                <button className="bot-home-entry" key={entry.id} onClick={() => use(entry)}>
                  <span className="bot-can-icon">
                    <Icon size={15} strokeWidth={1.75} />
                  </span>
                  <span className="grow">
                    <span className="bot-can-title">{entry.title}</span>
                    <span className="bot-can-body">{entry.body}</span>
                  </span>
                  <ArrowRight size={13} strokeWidth={2} className="dim" />
                </button>
              );
            })}
          </div>
        ))}
      </div>

      {home.wakes.length > 0 && (
        <>
          <div className="bot-home-section">{t("home.wakes")}</div>
          <div className="bot-home-patrols">
            {home.wakes.map((w) => (
              <div className="bot-home-wake" key={w.id}>
                <AlarmClock size={14} strokeWidth={1.75} className="dim" />
                <span className="grow">
                  <span className="bot-can-title">{w.message}</span>
                  <span className="bot-can-body">{w.when}</span>
                </span>
                <button
                  className="icon-btn"
                  title={t("home.wakeCancel")}
                  aria-label={t("home.wakeCancel")}
                  onClick={() => void api.cancelWake(w.id).then(reload, onError)}
                >
                  <X size={13} strokeWidth={2} />
                </button>
              </div>
            ))}
          </div>
        </>
      )}

      <div className="bot-home-section">{t("home.patrols")}</div>
      <div className="bot-home-patrols">
        {home.patrols.map((p) => (
          <label className="bot-home-patrol" key={p.id}>
            <span className="grow">
              <span className="bot-can-title">{p.title}</span>
              <span className="bot-can-body">{p.enabled && p.summary ? p.summary : p.body}</span>
            </span>
            <input type="checkbox" className="switch" checked={p.enabled} onChange={(e) => toggle(p.id, e.target.checked)} />
          </label>
        ))}
        <div className="bot-home-patrol-foot">
          <span className="grow dim">
            {checked ??
              (home.patrolledAt != null ? t("home.patrolAt", { when: formatWhen(locale, home.patrolledAt) }) : t("home.patrolNever"))}
          </span>
          <button className="btn small" disabled={checking || !home.patrols.some((p) => p.enabled)} onClick={check}>
            <RefreshCw size={12} strokeWidth={1.75} className={checking ? "spin" : undefined} />
            {checking ? t("home.patrolChecking") : t("home.patrolNow")}
          </button>
        </div>
      </div>
    </div>
  );
}

/** The button at the top of the chat that goes back to the home. */
export function BotHomeButton({ compact }: { compact?: boolean }) {
  const t = useT();
  return (
    <button className="btn small" title={t("home.title")} onClick={requestBotHome}>
      <House size={13} strokeWidth={1.75} />
      {!compact && t("home.short")}
    </button>
  );
}

/** 方案派出去的任务在等你选：问题、说明和选项直接放在对话里，点了就回答。 */
export function BotWaiting({ bot, onError }: { bot: BotContext; onError(err: unknown): void }) {
  const t = useT();
  const dispatched = new Set(bot.plans.flatMap((p) => p.items.map((i) => i.created)));
  const waiting = bot.tasks.filter((task) => task.waiting && (task.plan != null || dispatched.has(task.id)));
  const answer = (task: Task, option: number) =>
    void api
      .execute({ type: "answer", task: task.id, option, prompt: task.waiting!.seq })
      .then((r) => !r.ok && onError({ code: r.error ?? "internal" }), onError);
  return (
    <>
      {waiting.map((task) => (
        <div className="bot-wait" key={task.id}>
          <div className="bot-wait-head">
            <span className="bot-wait-dot">!</span>
            <span className="grow ellipsis">{t("bot.waiting", { id: task.id })}</span>
            <button className="plan-task-link" onClick={() => bot.onOpenTask(task.id)}>
              {t("bot.openTask")}
            </button>
          </div>
          {task.waiting!.question && <div className="bot-wait-question">{task.waiting!.question}</div>}
          {task.waiting!.detail && <code className="bot-wait-detail">{task.waiting!.detail}</code>}
          <div className="bot-actions">
            {task.waiting!.options.map((option, i) => (
              <button key={i} className={`btn ${i === 0 ? "bot-go" : ""}`} onClick={() => answer(task, i)}>
                {option}
              </button>
            ))}
          </div>
        </div>
      ))}
    </>
  );
}

/** 顶部的「需求记录」：每份方案一行，分进行中、已完成；点一条滚到对话里那张卡。 */
export function BotHistory({ bot, onJump }: { bot: BotContext; onJump(plan: number): void }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const rows = [...bot.plans].reverse().map((plan) => ({ plan, progress: planProgress(plan, bot.tasks) }));
  const groups = [
    { key: "active", label: t("bot.historyActive"), rows: rows.filter((r) => r.progress.group === "active") },
    { key: "done", label: t("bot.historyDone"), rows: rows.filter((r) => r.progress.group === "done") },
  ].filter((g) => g.rows.length > 0);
  return (
    <span className="dropdown-anchor bot-history-anchor">
      <button className={`btn small ${open ? "is-open" : ""}`} title={t("bot.history")} onClick={() => setOpen((o) => !o)}>
        <ListChecks size={13} strokeWidth={1.75} />
        {t("bot.history")}
      </button>
      {open && (
        <Popover onClose={() => setOpen(false)}>
          <div className="bot-history">
            <div className="bot-history-head">
              <span className="grow">{t("bot.history")}</span>
              <span className="dim">{t("bot.historyHint")}</span>
            </div>
            {groups.length === 0 && <div className="bot-history-empty">{t("bot.historyEmpty")}</div>}
            {groups.map((g) => (
              <div key={g.key}>
                <div className="bot-history-group">
                  {g.label} · {g.rows.length}
                </div>
                {g.rows.map(({ plan, progress }) => (
                  <button
                    key={plan.id}
                    className="menu-item bot-history-row"
                    onClick={() => {
                      setOpen(false);
                      onJump(plan.id);
                    }}
                  >
                    <PlanMark plan={plan} finished={progress.finished} />
                    <span className="bot-history-text">
                      <span className="ellipsis">{plan.title}</span>
                      <span className="dim ellipsis">
                        {plan.status === "approved"
                          ? progress.finished
                            ? t("plan.statusDone")
                            : t("plan.progress", { done: progress.done, n: progress.total })
                          : t(plan.status === "proposed" ? "plan.statusProposed" : "plan.statusDiscarded")}
                      </span>
                    </span>
                  </button>
                ))}
              </div>
            ))}
          </div>
        </Popover>
      )}
    </span>
  );
}

/** 需求记录每行前面的状态：等批准是绿点，进行中转圈，做完打勾，取消是叉。 */
function PlanMark({ plan, finished }: { plan: Plan; finished: boolean }) {
  const t = useT();
  if (plan.status === "proposed") return <span className="plan-mark is-proposed" />;
  if (plan.status === "discarded")
    return (
      <span className="plan-mark is-discarded">
        <X size={10} strokeWidth={3} />
      </span>
    );
  if (finished)
    return (
      <span className="plan-mark is-done">
        <Check size={10} strokeWidth={3.2} />
      </span>
    );
  return <RunningIcon label={t("plan.statusApproved")} size={14} />;
}
