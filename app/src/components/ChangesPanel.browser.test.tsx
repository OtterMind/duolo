import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type Changes, type RepoPr, type Task } from "../lib/api";
import { ChangesPanel } from "./ChangesPanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// A task changing two repositories, as the desktop shows one.
const task = {
  id: 3,
  title: "Add a field",
  branch: "duolo/3-add-a-field",
  base: "main",
  agents: [],
  checkouts: [
    { name: "api", branch: "duolo/3-add-a-field", base: "main" },
    { name: "web", branch: "duolo/3-add-a-field", base: "develop" },
  ],
} as unknown as Task;

const file = (path: string) => ({ path, oldPath: null, kind: "modified", insertions: 1, deletions: 0, binary: false });
const changes = {
  from: "multi:{}",
  to: "multi:{}",
  files: [file("api/schema.sql"), file("web/form.ts"), file("web/list.ts")],
  more: 0,
  uncommitted: true,
  commits: 0,
} as unknown as Changes;

const prs: RepoPr[] = [
  {
    name: "api",
    branch: "duolo/3-add-a-field",
    pr: { number: 12, url: "https://github.com/o/api/pull/12", title: "Add a field", state: "open", draft: false, checks: "failure" },
    error: null,
  },
  { name: "web", branch: "duolo/3-add-a-field", pr: null, error: null },
];

let root: Root;
let host: HTMLElement;
beforeEach(() => {
  vi.spyOn(api, "taskChanges").mockResolvedValue(changes);
  vi.spyOn(api, "fileDiff").mockResolvedValue({ hunks: [] } as never);
  vi.spyOn(api, "taskBranches").mockResolvedValue(["main"]);
  vi.spyOn(api, "taskPullRequests").mockResolvedValue(prs);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

const chip = (text: string) => [...host.querySelectorAll<HTMLButtonElement>(".chip")].find((c) => c.textContent?.includes(text))!;
const listed = () => [...host.querySelectorAll(".changes-files li")].map((li) => li.textContent);

it("shows one repository's files and rolls its pull requests up", async () => {
  await act(async () =>
    root.render(<ChangesPanel task={task} stamp="" width="600px" onClose={() => {}} onCloseTask={() => {}} onSent={() => {}} onError={() => {}} />),
  );
  expect(listed()).toHaveLength(3);
  // One of two repositories has a pull request, and its checks failed.
  expect(chip("1/2").querySelector(".checks-fail")).not.toBeNull();
  expect(api.taskPullRequests).toHaveBeenCalledTimes(1);

  act(() => chip("All repositories").click());
  const web = [...host.querySelectorAll<HTMLButtonElement>(".menu-item")].find((b) => b.textContent?.startsWith("web"))!;
  expect(web.textContent).toContain("2");
  act(() => web.click());
  expect(listed().every((t) => t?.includes("web/") || t?.includes("form.ts") || t?.includes("list.ts"))).toBe(true);
  expect(listed()).toHaveLength(2);

  act(() => chip("1/2").click());
  expect(host.textContent).toContain("#12");
  expect(host.textContent).toContain("No PR");
});

it("picks a file of the repository shown when the one shown goes", async () => {
  const render = (stamp: string) =>
    root.render(<ChangesPanel task={task} stamp={stamp} width="600px" onClose={() => {}} onCloseTask={() => {}} onSent={() => {}} onError={() => {}} />);
  await act(async () => render(""));
  act(() => chip("All repositories").click());
  const web = [...host.querySelectorAll<HTMLButtonElement>(".menu-item")].find((b) => b.textContent?.startsWith("web"))!;
  await act(async () => web.click());
  const diffed = () => vi.mocked(api.fileDiff).mock.lastCall?.[3];
  expect(diffed()).toBe("web/form.ts");
  // web/form.ts is undone: the next file of web, not api's.
  vi.mocked(api.taskChanges).mockResolvedValue({ ...changes, files: [file("api/schema.sql"), file("web/list.ts")] } as Changes);
  await act(async () => render("later"));
  expect(diffed()).toBe("web/list.ts");
});
