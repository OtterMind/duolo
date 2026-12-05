import type { BotAsk, Plan, Task } from "./api";
import { awaitingYou } from "./format";

/**
 * One thing waiting for you in Duolo Bot's panel: a plan to approve, a task the bot dispatched that waits for your
 * choice, or a review of such a task waiting for your decision. The rule is the phones' too: `pending` in
 * mobile/contract/behavior.json, which the tests of all three read.
 */
export type Pending =
  | { key: string; kind: "plan"; plan: Plan }
  | { key: string; kind: "ask"; ask: BotAsk }
  | { key: string; kind: "choice"; task: Task }
  | { key: string; kind: "review"; task: Task };

/** The tasks the bot dispatched: one a plan item created. */
export function dispatchedTasks(plans: Plan[], tasks: Task[]): Task[] {
  const created = new Set(plans.flatMap((p) => p.items.map((i) => i.created)));
  return tasks.filter((t) => created.has(t.id));
}

/**
 * What waits for you: plans to approve (oldest first), the bot's question, then tasks waiting for a choice, then reviews
 * waiting for a decision.
 */
export function pendingItems(plans: Plan[], tasks: Task[], ask: BotAsk | null = null): Pending[] {
  const mine = dispatchedTasks(plans, tasks);
  return [
    ...plans
      .filter((plan) => plan.status === "proposed" && !plan.direct)
      .sort((a, b) => a.createdAt - b.createdAt)
      .map((plan): Pending => ({ key: `plan-${plan.id}`, kind: "plan", plan })),
    ...(ask ? [{ key: `ask-${ask.at}`, kind: "ask" as const, ask }] : []),
    ...mine.filter((task) => task.waiting).map((task): Pending => ({ key: `choice-${task.id}`, kind: "choice", task })),
    ...mine
      .filter((task) => !task.waiting && (task.review?.findings.some(awaitingYou) ?? false))
      .map((task): Pending => ({ key: `review-${task.id}`, kind: "review", task })),
  ];
}
