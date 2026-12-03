import { useState } from "react";
import { ArrowRight, Check, GitBranchPlus, ListChecks, RefreshCw, X } from "lucide-react";

import { useT } from "../i18n";
import { api, type Plan, type Task } from "../lib/api";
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

/** 第一次和 bot 说话之前：它是谁、能做什么，和几句点一下就能说的话。 */
export function BotWelcome({ onSend, onPrefill }: { onSend(text: string): void; onPrefill(text: string): void }) {
  const t = useT();
  const can = [
    { icon: <GitBranchPlus size={16} strokeWidth={2} />, title: t("bot.canSplit"), body: t("bot.canSplitBody") },
    { icon: <RefreshCw size={16} strokeWidth={2} />, title: t("bot.canFollow"), body: t("bot.canFollowBody") },
    { icon: <Check size={16} strokeWidth={2.2} />, title: t("bot.canAsk"), body: t("bot.canAskBody") },
  ];
  const tries = [
    { text: t("bot.trySplit"), go: () => onPrefill(t("bot.trySplitPrefix")) },
    { text: t("bot.tryStatus"), go: () => onSend(t("bot.tryStatus")) },
    { text: t("bot.tryArchive"), go: () => onSend(t("bot.tryArchive")) },
  ];
  return (
    <div className="bot-welcome">
      <DuoloMark size={52} />
      <h2>{t("bot.welcomeTitle")}</h2>
      <p>{t("bot.welcomeBody")}</p>
      <div className="bot-can">
        {can.map((c) => (
          <div className="bot-can-row" key={c.title}>
            <span className="bot-can-icon">{c.icon}</span>
            <div>
              <div className="bot-can-title">{c.title}</div>
              <div className="bot-can-body">{c.body}</div>
            </div>
          </div>
        ))}
      </div>
      <div className="bot-try">
        <span className="bot-try-label">{t("bot.tryTitle")}</span>
        {tries.map((x) => (
          <button className="bot-try-btn" key={x.text} onClick={x.go}>
            <span className="grow">{x.text}</span>
            <ArrowRight size={14} strokeWidth={2} />
          </button>
        ))}
      </div>
    </div>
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
                            : t("plan.progress", { done: progress.done, n: progress.rows.length })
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
