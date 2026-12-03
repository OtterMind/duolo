import { useState } from "react";
import { FileText, GitMerge, Link2 } from "lucide-react";

import { useT } from "../i18n";
import { api, type Plan } from "../lib/api";
import { AgentIcon } from "./AgentIcon";

interface Props {
  plan: Plan;
  /** 打开建好的任务。 */
  onOpenTask(id: number): void;
  /** 要改方案：在输入框里写好开头，让你接着说要怎么改。 */
  onRevise(plan: Plan): void;
  onError(err: unknown): void;
}

/** 调度 bot 拆出来的方案：几个任务、各自谁写谁审、接口约定和冲突预警；等你批准、改或者取消。 */
export function PlanCard({ plan, onOpenTask, onRevise, onError }: Props) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const proposed = plan.status === "proposed";
  const parallel = plan.items.filter((i) => i.task == null).length > 1;
  const act = (work: Promise<unknown>) => {
    setBusy(true);
    work.catch(onError).finally(() => setBusy(false));
  };
  return (
    <div className={`plan-card is-${plan.status}`}>
      <div className="plan-head">
        <div className="plan-title">
          <span>{t("plan.title", { title: plan.title })}</span>
          <span className="meta">
            {t("plan.count", { n: plan.items.length })}
            {parallel && ` · ${t("plan.parallel")}`}
          </span>
        </div>
        <span className={`plan-status is-${plan.status}`}>{t(STATUS[plan.status])}</span>
      </div>
      <div className="plan-items">
        {plan.items.map((item, i) => (
          <div className="plan-item" key={i}>
            <div className="plan-item-main">
              <div className="plan-item-title">
                <span className="plan-no">{i + 1}</span>
                <span className="ellipsis" title={item.prompt}>
                  {item.title}
                </span>
                {item.created != null && (
                  <button className="plan-task-link" onClick={() => onOpenTask(item.created!)}>
                    #{item.created}
                  </button>
                )}
              </div>
              <div className="plan-item-meta">
                <span className="ellipsis">
                  {item.task != null ? t("plan.continues", { id: item.task }) : item.project}
                </span>
                {item.files.length > 0 && (
                  <span className="plan-files ellipsis" title={item.files.join("\n")}>
                    <FileText size={11} strokeWidth={1.75} />
                    {item.files.join(" · ")}
                  </span>
                )}
              </div>
            </div>
            <div className="plan-agents">
              <span className="plan-agent" title={t("plan.writes", { agent: item.writer.name })}>
                <AgentIcon kind={item.writer.kind} size={12} />
                {item.writer.name}
              </span>
              {item.review ? (
                <span className="plan-agent" title={t("plan.reviews", { agent: item.reviewer.name })}>
                  <AgentIcon kind={item.reviewer.kind} size={12} />
                  {item.reviewer.name}
                </span>
              ) : (
                <span className="plan-agent dim" title={item.reviewNote ?? undefined}>
                  {t("plan.noReview")}
                </span>
              )}
            </div>
          </div>
        ))}
      </div>
      {plan.agreement && (
        <div className="plan-note">
          <Link2 size={12} strokeWidth={1.75} />
          <b>{t("plan.agreement")}</b>
          <span>{plan.agreement}</span>
        </div>
      )}
      {plan.conflicts.map((c, i) => (
        <div className="plan-note is-warn" key={i}>
          <GitMerge size={12} strokeWidth={1.75} />
          <b>{t("plan.conflict")}</b>
          <span>{c}</span>
        </div>
      ))}
      {proposed && (
        <div className="plan-actions">
          <button className="btn primary" disabled={busy} onClick={() => act(api.approvePlan(plan.id))}>
            {t("plan.approve")}
          </button>
          <button className="btn" disabled={busy} onClick={() => onRevise(plan)}>
            {t("plan.revise")}
          </button>
          <button className="btn" disabled={busy} onClick={() => act(api.discardPlan(plan.id))}>
            {t("plan.discard")}
          </button>
        </div>
      )}
    </div>
  );
}

const STATUS = {
  proposed: "plan.statusProposed",
  approved: "plan.statusApproved",
  discarded: "plan.statusDiscarded",
} as const;
