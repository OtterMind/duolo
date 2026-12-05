import type { Plan, Task, TaskState } from "./api";

/** 方案里一个建好的任务：关闭了的是 `closed`。 */
export interface PlanRow {
  task: number;
  title: string;
  state: TaskState | "closed";
  done: boolean;
}

export interface PlanProgress {
  rows: PlanRow[];
  /** Finished task rows and actions with an outcome. */
  done: number;
  /** Task rows plus actions that weren't skipped. */
  total: number;
  /** 批准了，建好的任务都做完了。 */
  finished: boolean;
  /** 需求记录里放在哪一组。 */
  group: "active" | "done";
}

/**
 * 方案的进度，规则和手机端一样（mobile/contract/behavior.json 的 plans）：审阅通过算做完，
  * Tasks that need no review count once written, closed ones count as archived; actions count once they have an outcome (done, failed), skipped ones don't count;
  * cancelled plans and fully done ones go under "Done".
 */
export function planProgress(plan: Plan, tasks: Task[]): PlanProgress {
  const rows: PlanRow[] = [];
  for (const item of plan.items) {
    if (item.created == null) continue;
    const task = tasks.find((t) => t.id === item.created);
    const state = task?.state ?? "closed";
    const done =
      state === "closed" || state === "passed" || state === "reviewed" || (!item.review && (state === "written" || state === "ended"));
    rows.push({ task: item.created, title: item.title, state, done });
  }
  const actions = (plan.actions ?? []).filter((a) => a.status !== "skipped");
  const done = rows.filter((r) => r.done).length + actions.filter((a) => a.status != null).length;
  const total = rows.length + actions.length;
  const finished = plan.status === "approved" && total > 0 && done === total;
  return { rows, done, total, finished, group: plan.status === "discarded" || finished ? "done" : "active" };
}
