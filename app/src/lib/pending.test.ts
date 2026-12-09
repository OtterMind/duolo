import { describe, expect, it } from "vitest";

import behavior from "../../../mobile/contract/behavior.json";
import type { BotAsk, Plan, Task } from "./api";
import { pendingItems } from "./pending";

// The same cases the phones test (mobile/contract/behavior.json, `pending`).
const contract = behavior.pending as { cases: { name: string; plans: CasePlan[]; tasks: CaseTask[]; ask?: BotAsk; out: string[] }[] };

interface CasePlan {
  id: number;
  status: Plan["status"];
  createdAt: number;
  direct?: boolean;
  items: { created: number | null }[];
}
interface CaseTask {
  id: number;
  prompt?: boolean;
  /** Waits with only its screen to answer from. */
  screen?: boolean;
  findings?: { open: boolean; fixed: boolean; looked?: boolean }[];
}

const plan = (p: CasePlan) =>
  ({ ...p, title: `Plan ${p.id}`, direct: p.direct ?? false, automations: [], actions: [], agreement: null, conflicts: [], decidedAt: null }) as unknown as Plan;
const task = (t: CaseTask) =>
  ({
    id: t.id,
    title: `Task ${t.id}`,
    plan: null,
    state: t.prompt || t.screen ? "needs_you" : "written",
    waiting: t.prompt ? { seq: 1, question: "Keep it?", detail: "", options: ["Yes", "No"] } : null,
    review: t.findings
      ? { findings: t.findings.map((f) => ({ open: f.open, reply: { fixed: f.fixed, note: "" }, looked: f.looked ?? false })) }
      : null,
  }) as unknown as Task;

describe("pendingItems", () => {
  for (const c of contract.cases) {
    it(c.name, () => {
      expect(pendingItems(c.plans.map(plan), c.tasks.map(task), c.ask ?? null).map((p) => p.key)).toEqual(c.out);
    });
  }
});
