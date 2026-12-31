import type { BotAsk, LanExchangeView, LanPairRequestView, LanSnapshot, Plan, Task } from "./api";
import { awaitingYou } from "./format";
import { lanPendingExchanges } from "./lan";

/**
 * One thing waiting for you in Duolo Bot's panel: a plan to approve, the bot's question, a task waiting for your choice,
 * a review waiting for your decision, or an actionable LAN peer request/exchange. Tasks count whether the bot dispatched
 * them or you made them yourself. The core rule is shared with phones (`pending` in mobile/contract/behavior.json).
 */
export type Pending =
  | { key: string; kind: "plan"; plan: Plan }
  | { key: string; kind: "ask"; ask: BotAsk }
  | { key: string; kind: "choice"; task: Task }
  | { key: string; kind: "review"; task: Task }
  | { key: string; kind: "lanPair"; request: LanPairRequestView }
  | { key: string; kind: "lanExchange"; exchange: LanExchangeView };

/** Waits for your choice: one Duolo read from the agent, or only its screen to answer from. */
const choosing = (task: Task) => !!task.waiting || task.state === "needs_you";

/**
 * What waits for you: plans to approve (oldest first), the bot's question, then tasks waiting for a choice, then reviews
 * waiting for a decision (not looked at since they changed), then incoming LAN pair requests and peer asks needing
 * review (oldest first). Calling with 3 arguments remains 100% compatible with `mobile/contract/behavior.json`.
 */
export function pendingItems(
  plans: Plan[],
  tasks: Task[],
  ask: BotAsk | null = null,
  lan: LanSnapshot | null = null,
): Pending[] {
  const pairRequests: Pending[] = lan
    ? [...lan.incomingPairRequests]
        .sort((a, b) => a.createdAt - b.createdAt)
        .map((request): Pending => ({ key: `lan-pair-${request.requestId}`, kind: "lanPair", request }))
    : [];
  const lanExchanges: Pending[] = lan
    ? lanPendingExchanges(lan).map((exchange): Pending => ({
        key: `lan-exchange-${exchange.exchangeId}`,
        kind: "lanExchange",
        exchange,
      }))
    : [];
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
    ...pairRequests,
    ...lanExchanges,
  ];
}
