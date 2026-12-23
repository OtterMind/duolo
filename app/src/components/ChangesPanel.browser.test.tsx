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

it("opens one GitLab MR, sends only selected feedback and confirms a merge against the displayed head", async () => {
  const pr = { ...prs[0].pr!, forge: "gitlab" as const, url: "http://localhost:8929/a/b/-/merge_requests/12", head: "abcdef1234", base: "main" };
  vi.mocked(api.taskPullRequests).mockResolvedValue([{ ...prs[0], name: "", pr }]);
  const action = vi.spyOn(api, "hostedReview").mockResolvedValue({
    people: [], files: null, below: [], above: [], retargeted: [], watching: null, reviewers: ["alice"], autoMerge: false, body: "Example", merged: null, log: null, errors: [],
    threads: [{ id: "abc", resolved: false, resolvable: true, outdated: false, path: "form.ts", line: 12, notes: [{ author: "alice", body: "Check validation" }] }],
    checks: [{ name: "test", group: "unit", state: "failure", job: "8", run: "5", url: "" }],
  });
  const single = { ...task, checkouts: undefined };
  await act(async () => root.render(<ChangesPanel task={single} stamp="" width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={vi.fn()} />));
  act(() => chip("1/1").click());
  await act(async () => host.querySelector<HTMLButtonElement>(".pr-row button")!.click());
  expect(action).toHaveBeenCalledWith(3, "", pr, { kind: "details" });
  const dialog = document.querySelector<HTMLElement>(".dialog")!;
  const click = async (text: string) => {
    const button = [...dialog.querySelectorAll("button")].find((b) => b.textContent?.startsWith(text))!;
    await act(async () => button.click());
  };
  expect(dialog.textContent).toContain("!12");
  expect(dialog.textContent).toContain("Check validation");
  await click("Ask agent to fix CI");
  expect(action).toHaveBeenLastCalledWith(3, "", pr, { kind: "fix", ci: true, threads: [], conflicts: false });
  act(() => dialog.querySelector<HTMLInputElement>("details .check-row input")!.click());
  await click("Send feedback to agent");
  expect(action).toHaveBeenLastCalledWith(3, "", pr, { kind: "fix", ci: false, threads: ["abc"], conflicts: false });
  await click("Merge →");
  expect(action).toHaveBeenCalledTimes(3);
  await click("Merge !12");
  expect(action).toHaveBeenLastCalledWith(3, "", pr, { kind: "merge", how: "merge", auto: false });
});

it("watches a review in the background, and sends its failed checks to the agent only when asked", async () => {
  const pr = { ...prs[0].pr!, forge: "github" as const, head: "abcd012345", base: "main" };
  vi.mocked(api.taskPullRequests).mockResolvedValue([{ ...prs[0], pr }]);
  const result = {
    people: [], files: null, below: [], above: [], retargeted: [], watching: null as boolean | null, reviewers: [], autoMerge: false, body: "", merged: null, log: null, errors: [], threads: [], checks: [],
  };
  const action = vi.spyOn(api, "hostedReview").mockResolvedValue(result);
  await act(async () => root.render(<ChangesPanel task={task} stamp="" width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={vi.fn()} />));
  act(() => chip("1/1").click());
  await act(async () => host.querySelector<HTMLButtonElement>(".pr-row button")!.click());
  const toggles = () => [...document.querySelectorAll<HTMLInputElement>(".hosted-body .check-row input")]
    .filter((i) => /background|agent/.test(i.parentElement!.textContent ?? ""));
  // Not watched: only the watch toggle; sending failed checks needs a watch.
  expect(toggles().length).toBe(1);
  action.mockResolvedValue({ ...result, watching: false });
  await act(async () => toggles()[0].click());
  expect(action).toHaveBeenCalledWith(3, "api", pr, { kind: "watch", on: true, fixCi: false });
  expect(toggles().length).toBe(2);
  await act(async () => toggles()[1].click());
  expect(action).toHaveBeenCalledWith(3, "api", pr, { kind: "watch", on: true, fixCi: true });
  // Nothing is sent from the panel itself: the background watch does it, once per commit.
  expect(action.mock.calls.some((c) => c[3].kind === "fix")).toBe(false);
});

it("keeps an open review on the commit shown, and takes a newer push only when asked", async () => {
  const pr = { ...prs[0].pr!, forge: "gitlab" as const, url: "http://localhost:8930/a/b/-/merge_requests/4", head: "aaaa1111", base: "main" };
  vi.mocked(api.taskPullRequests).mockResolvedValue([{ ...prs[0], name: "", pr }]);
  const action = vi.spyOn(api, "hostedReview").mockResolvedValue({
    people: [], files: null, below: [], above: [], retargeted: [], watching: null, reviewers: [], autoMerge: false, body: "", merged: null, log: null, errors: [], threads: [], checks: [],
  });
  const single = { ...task, checkouts: undefined };
  await act(async () => root.render(<ChangesPanel task={single} stamp="" width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={vi.fn()} />));
  act(() => chip("1/1").click());
  await act(async () => host.querySelector<HTMLButtonElement>(".pr-row button")!.click());
  const dialog = () => document.querySelector<HTMLElement>(".dialog")!;
  expect(dialog().textContent).not.toContain("New commits");
  // A push: the dialog's own refresh looks at the branch again.
  const pushed = { ...pr, head: "bbbb2222" };
  vi.mocked(api.taskPullRequests).mockResolvedValue([{ ...prs[0], name: "", pr: pushed }]);
  // The host turns down the revision shown: the notice says why, not a second error.
  action.mockRejectedValueOnce({ code: "refreshPr" });
  await act(async () => dialog().querySelector<HTMLButtonElement>(`.hosted-row button[title="Refresh"]`)!.click());
  expect(dialog().textContent).toContain("New commits were pushed: it is now at bbbb2222 → main");
  expect(action).toHaveBeenLastCalledWith(3, "", pr, { kind: "details" });
  expect(dialog().querySelector('[role="alert"]')).toBeNull();
  const load = [...dialog().querySelectorAll("button")].find((b) => b.textContent === "Load new commits")!;
  await act(async () => load.click());
  expect(action).toHaveBeenLastCalledWith(3, "", pushed, { kind: "details" });
  expect(dialog().textContent).not.toContain("New commits");
});

it("shows no review chip for a repository with nowhere to open one", async () => {
  const single = { ...task, checkouts: undefined };
  const render = () => root.render(<ChangesPanel task={single} stamp="" width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={vi.fn()} />);
  vi.mocked(api.taskPullRequests).mockResolvedValue([{ name: "", branch: "x", pr: null, error: "This repository has no remote.", unhosted: true }]);
  await act(async () => render());
  expect(chip("PR")).toBeUndefined();
  // A host that failed to answer is still said.
  act(() => root.unmount());
  root = createRoot(host);
  vi.mocked(api.taskPullRequests).mockResolvedValue([{ name: "", branch: "x", pr: null, error: "gh failed", unhosted: false }]);
  await act(async () => render());
  expect(chip("PR").querySelector(".warn")).not.toBeNull();
});
