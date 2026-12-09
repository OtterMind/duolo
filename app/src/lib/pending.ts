import type { BotAsk, Plan, Task } from "./api";
import { awaitingYou } from "./format";

/**
 * One thing waiting for you in Duolo Bot's panel: a plan to approve, the bot's question, a task waiting for your choice,
 * or a review waiting for your decision. Tasks count whether the bot dispatched them or you made them yourself. The rule
 * is the phones' too: `pending` in mobile/contract/behavior.json, which the tests of all three read.
 */
export type Pending =
  | { key: string; kind: "plan"; plan: Plan }
  | { key: string; kind: "ask"; ask: BotAsk }
  | { key: string; kind: "choice"; task: Task }
  | { key: string; kind: "review"; task: Task };

/** Waits for your choice: one Duolo read from the agent, or only its screen to answer from. */
const choosing = (task: Task) => !!task.waiting || task.state === "needs_you";

/**
 * What waits for you: plans to approve (oldest first), the bot's question, then tasks waiting for a choice, then reviews
 * waiting for a decision (not looked at since they changed), both in the order of `tasks` (which leaves out Duolo Bot's
 * own task).
 */
export function pendingItems(plans: Plan[], tasks: Task[], ask: BotAsk | null = null): Pending[] {
  return [
    ...plans
      .filter((plan) => plan.status === "proposed" && !plan.direct)
      .sort((a, b) => a.createdAt - b.createdAt)
      .map((plan): Pending => ({ key: `plan-${plan.id}`, kind: "plan", plan })),
    ...(ask ? [{ key: `ask-${ask.at}`, kind: "ask" as const, ask }] : []),
    ...tasks.filter(choosing).map((task): Pending => ({ key: `choice-${task.id}`, kind: "choice", task })),
    ...tasks
      .filter((task) => !choosing(task) && (task.review?.findings.some((f) => awaitingYou(f) && !f.looked) ?? false))
      .map((task): Pending => ({ key: `review-${task.id}`, kind: "review", task })),
  ];
}
