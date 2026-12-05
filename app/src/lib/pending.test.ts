import { describe, expect, it } from "vitest";

import type { Plan, Task } from "./api";
import { pendingItems } from "./pending";

const plan = (id: number, status: Plan["status"], extra: Partial<Plan> = {}): Plan =>
  ({ id, title: `Plan ${id}`, createdAt: id, items: [], automations: [], actions: [], direct: false, agreement: null, conflicts: [], status, decidedAt: null, ...extra }) as Plan;

const task = (id: number, extra: Partial<Task> = {}): Task => ({ id, title: `Task ${id}`, plan: null, waiting: null, review: null, ...extra }) as Task;

describe("pendingItems", () => {
  it("lists plans to approve oldest first, then the bot's tasks that wait for you", () => {
    const plans = [plan(2, "proposed"), plan(1, "proposed"), plan(3, "approved"), plan(4, "approved", { direct: true })];
    const waiting = { seq: 1, question: "Keep it?", detail: "", options: ["Yes", "No"] };
    const tasks = [task(10, { plan: 3, waiting }), task(11, { waiting }), task(12, { plan: 3 })];
    expect(pendingItems(plans, tasks).map((p) => p.key)).toEqual(["plan-1", "plan-2", "choice-10"]);
  });

  it("counts a task created by a plan item even without its plan number", () => {
    const created = plan(5, "approved", { items: [{ created: 20 } as Plan["items"][number]] });
    const waiting = { seq: 1, question: "Go on?", detail: "", options: ["Yes"] };
    expect(pendingItems([created], [task(20, { waiting })]).map((p) => p.key)).toEqual(["choice-20"]);
  });
});
