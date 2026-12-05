import type { Plan, Task } from "./api";
import { awaitingYou } from "./format";

/**
 * One thing waiting for you in Duolo Bot's panel: a plan to approve, a task the bot dispatched that waits for your
 * choice, or a review of such a task waiting for your decision. See docs/mobile-bot.md ("待你确认").
 */
export type Pending =
  | { key: string; kind: "plan"; plan: Plan }
  | { key: string; kind: "choice"; task: Task }
  | { key: string; kind: "review"; task: Task };

/** The tasks the bot dispatched: created by a plan, or listed as created in one. */
export function dispatchedTasks(plans: Plan[], tasks: Task[]): Task[] {
  const created = new Set(plans.flatMap((p) => p.items.map((i) => i.created)));
  return tasks.filter((t) => t.plan != null || created.has(t.id));
}

/** What waits for you, oldest first: plans to approve, then tasks waiting for a choice, then reviews waiting for a decision. */
export function pendingItems(plans: Plan[], tasks: Task[]): Pending[] {
  const mine = dispatchedTasks(plans, tasks);
  return [
    ...plans
      .filter((plan) => plan.status === "proposed" && !plan.direct)
      .sort((a, b) => a.createdAt - b.createdAt)
      .map((plan): Pending => ({ key: `plan-${plan.id}`, kind: "plan", plan })),
    ...mine.filter((task) => task.waiting).map((task): Pending => ({ key: `choice-${task.id}`, kind: "choice", task })),
    ...mine
      .filter((task) => !task.waiting && (task.review?.findings.some(awaitingYou) ?? false))
      .map((task): Pending => ({ key: `review-${task.id}`, kind: "review", task })),
  ];
}
