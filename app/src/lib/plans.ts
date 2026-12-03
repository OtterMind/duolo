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
  done: number;
  /** 批准了，建好的任务都做完了。 */
  finished: boolean;
  /** 需求记录里放在哪一组。 */
  group: "active" | "done";
}

/**
 * 方案的进度，规则和手机端一样（mobile/contract/behavior.json 的 plans）：审阅通过算做完，
 * 不用审阅的写完也算，关闭了的算归档；取消了的和全部做完的在「已完成」。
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
  const done = rows.filter((r) => r.done).length;
  const finished = plan.status === "approved" && rows.length > 0 && done === rows.length;
  return { rows, done, finished, group: plan.status === "discarded" || finished ? "done" : "active" };
}
