import { api, type Snapshot } from "./api";

/**
 * The new-task panel's choice of a quick task (docs/design/quick-tasks.md) before its project exists: the project is
 * made when the task is (`api.scratchProject`). Once made, its id stands for it.
 */
export const QUICK = "\u0000quick";

/** Whether `project` is a quick task's: the choice, or the project made for them. */
export function isQuick(snap: Snapshot | null, project: string | null | undefined): boolean {
  return project === QUICK || (project != null && project === snap?.scratchProject);
}

/** The project a task chosen for `project` goes to: quick tasks' made on first use. */
export async function projectFor(project: string): Promise<string> {
  return project === QUICK ? api.scratchProject() : project;
}
