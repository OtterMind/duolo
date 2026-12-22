import type { Task } from "./api";
import { folderName } from "./format";

export interface WorktreeCheckoutInfo {
  name: string;
  base: string;
  branch: string;
  path: string;
  primary: boolean;
}

export type WorktreeDetails =
  | { kind: "inPlace"; path: string }
  | { kind: "single"; repo: string; base: string; branch: string; path: string }
  | { kind: "multi"; root: string; checkouts: WorktreeCheckoutInfo[] };

/** Joins a worktree root directory and a checkout folder name using the root's path separator. */
export function joinWorktreePath(root: string, child: string): string {
  const sep = root.includes("\\") && !root.includes("/") ? "\\" : "/";
  const cleanRoot = root.replace(/[\\/]+$/, "");
  const cleanChild = child.replace(/^[\\/]+/, "");
  if (!cleanRoot) return cleanChild;
  if (!cleanChild) return cleanRoot;
  return `${cleanRoot}${sep}${cleanChild}`;
}

/** Builds structured worktree details for the topbar popover across in-place, single-repo, and multi-repo tasks. */
export function buildWorktreeDetails(
  task: Pick<Task, "inPlace" | "worktree" | "repo" | "base" | "branch" | "checkouts">,
  projectName?: string,
): WorktreeDetails {
  if (task.inPlace) {
    return { kind: "inPlace", path: task.worktree };
  }
  if (task.checkouts && task.checkouts.length > 1) {
    return {
      kind: "multi",
      root: task.worktree,
      checkouts: task.checkouts.map((c, index) => ({
        name: c.name,
        base: c.base,
        branch: c.branch,
        path: joinWorktreePath(task.worktree, c.name),
        primary: index === 0,
      })),
    };
  }
  return {
    kind: "single",
    repo: task.repo || projectName || folderName(task.worktree),
    base: task.base,
    branch: task.branch,
    path: task.worktree,
  };
}
