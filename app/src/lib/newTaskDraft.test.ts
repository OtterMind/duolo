import { expect, it } from "vitest";
import type { Project, Task } from "./api";
import { openTaskPanel, reusableTask, selectAddedProject } from "./newTaskDraft";
import { QUICK } from "./quick";

it("only reuses a blank task if neither side has launch overrides", () => {
  const blank = {
    untitled: true, repo: "repo", permission: null, account: null,
    agents: [{ role: "writer", kind: "demo", surface: "chat" }],
  } as Task;
  const project = { root: "/work", tasks: [blank] } as Project;
  const opts = { repo: "/work/repo", writer: "demo", surface: "chat" } as const;
  expect(reusableTask(project, "", opts)).toBe(blank);
  const tuned = { ...blank, modelControls: { live: false, account: null, supportsEffort: true, effort: "high" } };
  expect(reusableTask({ ...project, tasks: [tuned] }, "", opts)).toBeUndefined();
  expect(reusableTask(project, "", { ...opts, surface: "terminal" })).toBeUndefined();
  for (const override of [{ model: "custom" }, { account: "" }, { account: "second" }, { permission: "full" }] as const) {
    expect(reusableTask(project, "", { ...opts, ...override })).toBeUndefined();
    const pinned = { ...blank, ...override };
    expect(reusableTask({ ...project, tasks: [pinned] }, "", opts)).toBeUndefined();
    expect(reusableTask({ ...project, tasks: [pinned, blank] }, "", opts)).toBe(blank);
  }
});

it("reuses a blank task only when it was made the way the worktree switch makes one now", () => {
  const blank = {
    untitled: true, repo: "repo", permission: null, account: null, inPlace: false,
    agents: [{ role: "writer", kind: "demo", surface: "chat" }],
  } as Task;
  const inPlace = { ...blank, inPlace: true } as Task;
  const project = { root: "/work", tasks: [blank] } as Project;
  const opts = { repo: "/work/repo", writer: "demo", surface: "chat" } as const;
  expect(reusableTask(project, "", opts, true)).toBe(blank);
  expect(reusableTask(project, "", opts, false)).toBeUndefined();
  expect(reusableTask(project, "", opts, null)).toBe(blank);
  expect(reusableTask({ ...project, tasks: [inPlace] }, "", opts, true)).toBeUndefined();
  expect(reusableTask({ ...project, tasks: [inPlace] }, "", opts, false)).toBe(inPlace);
  // Without a repository chosen (no git in the project), the switch decides nothing.
  expect(reusableTask({ ...project, tasks: [inPlace] }, "", {}, true)).toBe(inPlace);
});

it("selects the new project without remounting or redirecting a later draft", () => {
  const original = { project: "a", root: "/work/a", visible: true, key: 1 };
  const next: Project = { id: "b", name: "b", root: "/work/b", tasks: [], setup: null };
  expect(selectAddedProject(original, 1, next)).toEqual({ ...original, project: "b", root: "/work/b" });
  const later = { ...original, key: 2 };
  const hidden = { ...original, visible: false };
  expect(selectAddedProject(later, 1, next)).toBe(later);
  expect(selectAddedProject(hidden, 1, next)).toBe(hidden);
  expect(selectAddedProject(null, 1, next)).toBeNull();
});

it("preserves the draft on a project switch but not after the original folder was replaced", () => {
  const a: Project = { id: "a", name: "a", root: "/work/a", tasks: [], setup: null };
  const b: Project = { id: "b", name: "b", root: "/work/b", tasks: [], setup: null };
  const hidden = { project: a.id, root: a.root, visible: false, key: 1 };
  expect(openTaskPanel(hidden, [a, b], undefined, b.id, 2)).toEqual({ ...hidden, visible: true });
  expect(openTaskPanel(hidden, [a, b], b.id, null, 2)).toEqual({ project: b.id, root: b.root, visible: true, key: 1 });
  expect(openTaskPanel(hidden, [{ ...a, root: "/other/a" }], a.id, null, 2)?.key).toBe(2);
});

it("opens a quick task without projects, or when asked for one", () => {
  expect(openTaskPanel(null, [], undefined, null, 3)).toEqual({ project: QUICK, root: "", visible: true, key: 3 });
  const quick = { project: QUICK, root: "", visible: false, key: 3 };
  expect(openTaskPanel(quick, [], undefined, null, 4)).toEqual({ ...quick, visible: true });
  const a = { id: "a", root: "/a" } as Project;
  expect(openTaskPanel(null, [a], QUICK, a.id, 5)).toEqual({ project: QUICK, root: "", visible: true, key: 5 });
});
