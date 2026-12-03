import { useState } from "react";
import { ChevronRight, Clock, FileText, GitMerge, Link2, Trash2, X } from "lucide-react";

import { useI18n, useT, type MessageKey } from "../i18n";
import { api, type Plan, type PlanAutomation, type Task } from "../lib/api";
import { describeSchedule, formatWhen } from "../lib/schedule";
import { planProgress, type PlanRow } from "../lib/plans";
import { AgentIcon } from "./AgentIcon";
import { StateIcon } from "./StatusIcon";

interface Props {
  plan: Plan;
  /** 你所有项目里的任务：批准后按它们显示进度。 */
  tasks: Task[];
  /** 打开建好的任务。 */
  onOpenTask(id: number): void;
  /** 要改方案：在输入框里写好开头，让你接着说要怎么改。 */
  onRevise(plan: Plan): void;
  /** 替你给 bot 发一句话（合并、开 PR）。 */
  onSay(text: string): void;
  onError(err: unknown): void;
}

/**
 * 调度 bot 拆出来的方案：等批准时是几个任务、各自谁写谁审、接口约定和冲突；批准后原地变成进度，
 * 每个建好的任务一行，全部做完了可以直接让 bot 合并或开 PR。新建、删除的定时任务列在任务后面。
 */
export function PlanCard({ plan, tasks, onOpenTask, onRevise, onSay, onError }: Props) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const proposed = plan.status === "proposed";
  const progress = planProgress(plan, tasks);
  const parallel = plan.items.filter((i) => i.task == null).length > 1;
  const act = (work: Promise<unknown>) => {
    setBusy(true);
    work.catch(onError).finally(() => setBusy(false));
  };
  const open = progress.rows.filter((r) => r.state !== "closed").map((r) => `#${r.task}`);
  const status: MessageKey = proposed
    ? "plan.statusProposed"
    : plan.status === "discarded"
      ? "plan.statusDiscarded"
      : progress.finished
        ? "plan.statusDone"
        : "plan.statusApproved";
  return (
    <div className={`plan-card is-${plan.status} ${progress.finished ? "is-finished" : ""}`} id={`plan-${plan.id}`}>
      <div className="plan-head">
        <div className="plan-title">
          <span className="ellipsis">{plan.title}</span>
          <span className="meta">
            {plan.status === "approved" && progress.rows.length > 0
              ? t("plan.progress", { done: progress.done, n: progress.rows.length })
              : plan.items.length > 0 && t("plan.count", { n: plan.items.length }) + (parallel ? ` · ${t("plan.parallel")}` : "")}
          </span>
        </div>
        <span className={`plan-status is-${progress.finished ? "finished" : plan.status}`}>{t(status)}</span>
        {proposed && (
          <button className="icon-btn" title={t("plan.discard")} disabled={busy} onClick={() => act(api.discardPlan(plan.id))}>
            <X size={14} strokeWidth={1.75} />
          </button>
        )}
      </div>
      {plan.status === "approved" && progress.rows.length > 0 ? (
        <div className="plan-items">
          {progress.rows.map((row) => (
            <ProgressRow key={row.task} row={row} task={tasks.find((x) => x.id === row.task)} onOpen={onOpenTask} />
          ))}
        </div>
      ) : (
        <div className="plan-items">
          {plan.items.map((item, i) => (
            <div className="plan-item" key={i}>
              <span className="plan-no">{i + 1}</span>
              <div className="plan-item-main">
                <div className="plan-item-title">
                  <span className="ellipsis" title={item.prompt}>
                    {item.title}
                  </span>
                </div>
                <div className="plan-item-meta">
                  <span className="plan-project">{item.task != null ? t("plan.continues", { id: item.task }) : item.project}</span>
                  <span className="plan-agent" title={t("plan.writes", { agent: item.writer.name })}>
                    <AgentIcon kind={item.writer.kind} size={12} />
                    {t("plan.writes", { agent: item.writer.name })}
                  </span>
                  {item.review ? (
                    <span className="plan-agent" title={t("plan.reviews", { agent: item.reviewer.name })}>
                      <AgentIcon kind={item.reviewer.kind} size={12} />
                      {t("plan.reviews", { agent: item.reviewer.name })}
                    </span>
                  ) : (
                    <span className="plan-agent" title={item.reviewNote ?? undefined}>
                      {t("plan.noReview")}
                    </span>
                  )}
                  {item.files.length > 0 && (
                    <span className="plan-files ellipsis" title={item.files.join("\n")}>
                      <FileText size={11} strokeWidth={1.75} />
                      {item.files.join(" · ")}
                    </span>
                  )}
                </div>
              </div>
            </div>
          ))}
        </div>
      )}
      {plan.automations.length > 0 && (
        <div className="plan-items">
          {plan.automations.map((a, i) => (
            <AutomationRow key={i} automation={a} />
          ))}
        </div>
      )}
      {plan.agreement && <PlanNote icon={<Link2 size={13} strokeWidth={1.75} />} title={t("plan.agreement")} text={plan.agreement} />}
      {plan.conflicts.map((c, i) => (
        <PlanNote key={i} warn icon={<GitMerge size={13} strokeWidth={1.75} />} title={t("plan.conflict")} text={c} />
      ))}
      {proposed && (
        <div className="bot-actions plan-actions">
          <button className="btn" disabled={busy} onClick={() => onRevise(plan)}>
            {t("plan.revise")}
          </button>
          <button className="btn bot-go grow" disabled={busy} onClick={() => act(api.approvePlan(plan.id))}>
            {t("plan.approve")}
          </button>
        </div>
      )}
      {progress.finished && open.length > 0 && (
        <div className="bot-actions plan-actions">
          <button className="btn" onClick={() => onSay(t("plan.askPr", { tasks: open.join(" ") }))}>
            {t("plan.openPr")}
          </button>
          <button className="btn bot-go grow" onClick={() => onSay(t("plan.askMerge", { tasks: open.join(" ") }))}>
            {t("plan.merge")}
          </button>
        </div>
      )}
    </div>
  );
}

/** 方案里的一个定时任务：新建的写清楚时间表、接下来几次的时间和在哪里做，批准前看得出时间表写得对不对。 */
function AutomationRow({ automation: a }: { automation: PlanAutomation }) {
  const { t, locale } = useI18n();
  const remove = a.remove != null;
  return (
    <div className="plan-item">
      <span className="plan-no">{remove ? <Trash2 size={13} strokeWidth={1.75} /> : <Clock size={13} strokeWidth={1.75} />}</span>
      <div className="plan-item-main">
        <div className="plan-item-title">
          <span className="ellipsis" title={a.prompt}>
            {t(remove ? "plan.automationRemove" : "plan.automationAdd")} · {a.name}
          </span>
        </div>
        <div className="plan-item-meta">
          <span className="plan-project">{a.task != null ? t("plan.continues", { id: a.task }) : (a.project ?? t("automation.noProject"))}</span>
          <span>{describeSchedule(t, locale, a.cron)}</span>
          {!remove && a.nextRuns.length > 0 && (
            <span>{t("automation.next", { when: a.nextRuns.map((s) => formatWhen(locale, s)).join(" · ") })}</span>
          )}
        </div>
      </div>
    </div>
  );
}

/** 批准后的一行：编号、标题、状态；点一下打开任务。关闭了的显示已归档。 */
function ProgressRow({ row, task, onOpen }: { row: PlanRow; task: Task | undefined; onOpen(id: number): void }) {
  const t = useT();
  const label = task ? t(`state.${task.state}` as MessageKey, { count: task.review?.issues ?? 0 }) : t("plan.closed");
  return (
    <button className="plan-row" disabled={!task} onClick={() => onOpen(row.task)}>
      <span className="plan-no">#{row.task}</span>
      <span className="grow ellipsis">{row.title}</span>
      {task && <StateIcon task={task} size={13} />}
      <span className={`plan-row-state ${row.done ? "is-done" : ""}`}>{label}</span>
    </button>
  );
}

/** 接口约定、冲突：一行带过，点开看全文。 */
function PlanNote({ icon, title, text, warn = false }: { icon: React.ReactNode; title: string; text: string; warn?: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <button className={`plan-note ${warn ? "is-warn" : ""} ${open ? "is-open" : ""}`} onClick={() => setOpen((o) => !o)}>
      {icon}
      <b>{title}</b>
      <span className={open ? "plan-note-text" : "plan-note-text ellipsis"}>{text}</span>
      <ChevronRight size={13} strokeWidth={1.75} className="plan-note-chevron" />
    </button>
  );
}
