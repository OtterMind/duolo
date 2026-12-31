import { useEffect, useRef, useState } from "react";
import { Check, ChevronRight, Clock, FileText, FolderGit2, GitMerge, Link2, Minus, ShieldAlert, Trash2, X, Zap } from "lucide-react";

import { useI18n, useT, type MessageKey } from "../i18n";
import { api, RISK_TEXT, type Plan, type PlanAction, type PlanAutomation, type Task } from "../lib/api";
import { describeSchedule, formatWhen } from "../lib/schedule";
import { activity, planProgress, type PlanRow } from "../lib/plans";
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
  /** Inside a card of the bot's panel that already shows the title: no header, discarding moves to the buttons. */
  embedded?: boolean;
  onError(err: unknown): void;
}

/**
 * 调度 bot 拆出来的方案：等批准时是几个任务、各自谁写谁审、接口约定和冲突；批准后原地变成进度，
  * One row per created task; once all are done the bot can merge them or open a PR. New or removed automations and generic
  * actions (clean, archive…) follow the tasks. With more than one item each can be unticked and only ticked ones are approved. Actions the bot ran itself (`direct`) only list what was done.
 */
/** Approve this plan (its id in `detail`) as ticked: ⌘↩ in the bot's panel. */
export const APPROVE_PLAN = "duolo:approve-plan";

export function PlanCard({ plan, tasks, onOpenTask, onRevise, onSay, embedded = false, onError }: Props) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  // Unticked items. Numbered from 1: tasks, then automations, then actions, as in the backend.
  const [unticked, setUnticked] = useState<Set<number>>(new Set());
  // ⌘↩ from the bot's panel approves the open one, ticked as shown here.
  const approveNow = useRef<(() => void) | null>(null);
  useEffect(() => {
    const onApprove = (e: Event) => {
      if ((e as CustomEvent<number>).detail === plan.id) approveNow.current?.();
    };
    window.addEventListener(APPROVE_PLAN, onApprove);
    return () => window.removeEventListener(APPROVE_PLAN, onApprove);
  }, [plan.id]);
  if (plan.direct) return <DirectCard plan={plan} onOpenTask={onOpenTask} />;
  const proposed = plan.status === "proposed";
  const progress = planProgress(plan, tasks);
  const parallel = plan.items.filter((i) => i.task == null).length > 1;
  const act = (work: Promise<unknown>) => {
    setBusy(true);
    work.catch(onError).finally(() => setBusy(false));
  };
  const count = plan.items.length + plan.automations.length + plan.actions.length;
  const chosen = count - unticked.size;
  const tick = (n: number) =>
    setUnticked((old) => {
      const next = new Set(old);
      if (!next.delete(n)) next.add(n);
      return next;
    });
  // Items can only be unticked when there is more than one.
  const box = (n: number) =>
    proposed &&
    count > 1 && (
      <input type="checkbox" className="plan-tick" checked={!unticked.has(n)} title={t("plan.tick")} aria-label={t("plan.tick")} onChange={() => tick(n)} />
    );
  const approve = () =>
    act(api.approvePlan(plan.id, unticked.size === 0 ? undefined : numbers(count).filter((n) => !unticked.has(n))));
  const open = progress.rows.filter((r) => r.state !== "closed").map((r) => `#${r.task}`);
  approveNow.current = proposed && embedded && !busy && chosen > 0 ? approve : null;
  const status: MessageKey = proposed
    ? "plan.statusProposed"
    : plan.status === "discarded"
      ? "plan.statusDiscarded"
      : progress.finished
        ? "plan.statusDone"
        : plan.auto
          ? "plan.auto"
          : "plan.statusApproved";
  return (
    <div className={`plan-card is-${plan.status} ${progress.finished ? "is-finished" : ""} ${embedded ? "is-embedded" : ""}`} id={`plan-${plan.id}`}>
      {!embedded && <div className="plan-head">
        <div className="plan-title">
          <span className="ellipsis">{plan.title}</span>
          <span className="meta">
            {plan.status === "approved" && progress.total > 0
              ? t("plan.progress", { done: progress.done, n: progress.total })
              : plan.items.length > 0
                ? t("plan.count", { n: plan.items.length }) + (parallel ? ` · ${t("plan.parallel")}` : "")
                : plan.actions.length > 0 && t("plan.actionCount", { n: plan.actions.length })}
          </span>
        </div>
        <span className={`plan-status is-${progress.finished ? "finished" : plan.status}`}>{t(status)}</span>
        {proposed && (
          <button className="icon-btn" title={t("plan.discard")} disabled={busy} onClick={() => act(api.discardPlan(plan.id))}>
            <X size={14} strokeWidth={1.75} />
          </button>
        )}
      </div>}
      {plan.status === "approved" && progress.rows.length > 0 ? (
        <div className="plan-items">
          {progress.rows.map((row) => (
            <ProgressRow key={row.task} row={row} task={tasks.find((x) => x.id === row.task)} onOpen={onOpenTask} />
          ))}
        </div>
      ) : (
        <div className="plan-items">
          {plan.items.map((item, i) => (
            <div className={`plan-item ${item.skipped || unticked.has(i + 1) ? "is-skipped" : ""}`} key={i}>
              {box(i + 1)}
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
                  {item.repos && item.repos.length > 1 && (
                    <span className="plan-files ellipsis" title={t("plan.repos", { repos: item.repos.join(", ") })}>
                      <FolderGit2 size={11} strokeWidth={1.75} />
                      {item.repos.join(" + ")}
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
          {plan.automations.map((a, i) => {
            const n = plan.items.length + i + 1;
            return <AutomationRow key={i} automation={a} tick={box(n)} skipped={a.skipped || unticked.has(n)} />;
          })}
        </div>
      )}
      {plan.actions.length > 0 && (
        <div className="plan-items">
          {plan.actions.map((a, i) => {
            const n = plan.items.length + plan.automations.length + i + 1;
            return <ActionRow key={i} action={a} tick={box(n)} skipped={unticked.has(n)} onOpenTask={onOpenTask} />;
          })}
        </div>
      )}
      {plan.agreement && <PlanNote icon={<Link2 size={13} strokeWidth={1.75} />} title={t("plan.agreement")} text={plan.agreement} />}
      {plan.conflicts.map((c, i) => (
        <PlanNote key={i} warn icon={<GitMerge size={13} strokeWidth={1.75} />} title={t("plan.conflict")} text={c} />
      ))}
      {proposed && (
        <div className="bot-actions plan-actions">
          {embedded && (
            <button className="link-btn is-danger" disabled={busy} onClick={() => act(api.discardPlan(plan.id))}>
              {t("plan.discardPlan")}
            </button>
          )}
          <button className="btn" disabled={busy} onClick={() => onRevise(plan)}>
            {t("plan.revise")}
          </button>
          <button className="btn bot-go grow" disabled={busy || chosen === 0} onClick={approve}>
            {chosen < count ? t("plan.approveSome", { n: chosen }) : t("plan.approve")}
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

/** 1 to `n`. */
function numbers(n: number): number[] {
  return Array.from({ length: n }, (_, i) => i + 1);
}

/** 方案里的一个定时任务：新建的写清楚时间表、接下来几次的时间和在哪里做，批准前看得出时间表写得对不对。 */
function AutomationRow({ automation: a, tick, skipped }: { automation: PlanAutomation; tick: React.ReactNode; skipped: boolean }) {
  const { t, locale } = useI18n();
  const remove = a.remove != null;
  return (
    <div className={`plan-item ${skipped ? "is-skipped" : ""}`}>
      {tick}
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

/**
  * One action in a plan: the title and detail the backend wrote, the bot's reason; risk levels that need approval (hard, external) are marked.
  * Afterwards shows the outcome: a tick when done, the reason when it failed, skipped when unticked.
 */
function ActionRow({
  action: a,
  tick,
  skipped = false,
  onOpenTask,
}: {
  action: PlanAction;
  tick?: React.ReactNode;
  skipped?: boolean;
  onOpenTask(id: number): void;
}) {
  const t = useT();
  const [expanded, setExpanded] = useState(false);
  const risky = a.risk === "hard" || a.risk === "external";
  const hasPreview = Boolean(a.detail || a.reason);
  const mark =
    a.status === "done" ? (
      <Check size={13} strokeWidth={2.2} className="plan-action-done" />
    ) : a.status === "failed" ? (
      <X size={13} strokeWidth={2.2} className="plan-action-failed" />
    ) : a.status === "skipped" ? (
      <Minus size={13} strokeWidth={2} />
    ) : (
      <Zap size={13} strokeWidth={1.75} />
    );
  return (
    <div className={`plan-item ${skipped || a.status === "skipped" ? "is-skipped" : ""}`}>
      {tick}
      <span className="plan-no">{mark}</span>
      <div className="plan-item-main">
        <div className="plan-item-title">
          <span className={expanded ? undefined : "ellipsis"} title={a.title}>
            {a.title}
          </span>
          {a.task != null && (
            <button className="plan-task-link" onClick={() => onOpenTask(a.task!)}>
              #{a.task}
            </button>
          )}
        </div>
        <div className="plan-item-meta">
          {a.risk && (
            <span className={`plan-risk ${risky ? "is-risky" : ""}`} title={t("plan.riskHint")}>
              {risky && <ShieldAlert size={11} strokeWidth={1.75} />}
              {t(RISK_TEXT[a.risk].name)}
            </span>
          )}
          {!expanded && a.detail && <span className="ellipsis">{a.detail}</span>}
          {!expanded && a.reason && <span className="plan-reason ellipsis">{a.reason}</span>}
          {a.status === "skipped" && <span>{t("plan.skipped")}</span>}
          {hasPreview && (
            <button
              type="button"
              className="plan-detail-toggle"
              aria-expanded={expanded}
              onClick={() => setExpanded((prev) => !prev)}
            >
              {t(expanded ? "plan.hideDetails" : "plan.showDetails")}
            </button>
          )}
        </div>
        {expanded && hasPreview && (
          <div className="plan-action-preview">
            <div className="plan-action-preview-title">{a.title}</div>
            {a.detail && <div className="plan-action-preview-detail">{a.detail}</div>}
            {a.reason && <div className="plan-action-preview-reason">{a.reason}</div>}
          </div>
        )}
        {a.note && a.status !== "skipped" && <div className={`plan-action-note ${a.status === "failed" ? "is-failed" : ""}`}>{a.note}</div>}
      </div>
    </div>
  );
}

/** What the bot did on its own under the settings: a small card listing it. */
function DirectCard({ plan, onOpenTask }: { plan: Plan; onOpenTask(id: number): void }) {
  const t = useT();
  return (
    <div className="plan-card is-direct" id={`plan-${plan.id}`}>
      <div className="plan-head">
        <div className="plan-title">
          <span className="meta">{t("plan.direct")}</span>
        </div>
      </div>
      <div className="plan-items">
        {plan.actions.map((a, i) => (
          <ActionRow key={i} action={a} onOpenTask={onOpenTask} />
        ))}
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
      <span className="grow plan-row-main">
        <span className="ellipsis">{row.title}</span>
        {/* What it is doing now; finished ones don't need it. */}
        {task && !row.done && activity(task) && <span className="plan-row-activity ellipsis">{activity(task)}</span>}
      </span>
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
