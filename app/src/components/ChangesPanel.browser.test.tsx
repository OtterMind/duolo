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

const file = (path: string) => ({ path, oldPath: null, kind: "modified" as const, insertions: 1, deletions: 0, binary: false });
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

it("keeps a draft on the same review when CI finishes and resets files when accepting a new base", async () => {
  const pr = { ...prs[0].pr!, head: "aaaa1111", base: "main", checks: "pending" as const };
  vi.mocked(api.taskPullRequests).mockResolvedValue([{ ...prs[0], pr }]);
  const diff = { binary: false, tooLarge: false, truncated: false, hunks: [{ oldStart: 0, newStart: 1, section: "", lines: [
    { kind: "added" as const, old: null, new: 1, text: "const id = 1;" },
  ] }] };
  const action = vi.spyOn(api, "hostedReview").mockImplementation(async (_task, _repo, _pr, what) => ({
    people: [], below: [], above: [], retargeted: [], watching: null, reviewers: [], autoMerge: false, body: "", merged: null,
    log: null, errors: [], threads: [], checks: [],
    files: what.kind === "files" ? { files: [{ file: file("form.ts"), diff, viewed: false }], more: false } : null,
  }));
  await act(async () => root.render(<ChangesPanel task={task} stamp="" width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={vi.fn()} />));
  act(() => chip("1/1").click());
  await act(async () => host.querySelector<HTMLButtonElement>(".pr-row button")!.click());
  const dialog = () => document.querySelector<HTMLElement>(".dialog")!;
  const files = [...dialog().querySelectorAll("details")].find((d) => d.querySelector("summary")!.textContent === "Files changed")!;
  await act(async () => {
    const toggled = new Promise<void>((resolve) => files.addEventListener("toggle", () => resolve(), { once: true }));
    files.querySelector("summary")!.click();
    await toggled;
  });
  act(() => files.querySelector<HTMLButtonElement>(".changes-file")!.click());
  act(() => files.querySelector<HTMLElement>(".diff-num.is-new")!.click());
  const field = () => dialog().querySelector<HTMLTextAreaElement>(".diff-compose textarea");
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field(), "Use a stable id");
    field()!.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const poll = () => act(async () => void document.dispatchEvent(new Event("visibilitychange")));
  const passed = { ...pr, checks: "success" as const };
  vi.mocked(api.taskPullRequests).mockResolvedValue([{ ...prs[0], pr: passed }]);
  await poll();
  expect(action).toHaveBeenLastCalledWith(task.id, "api", passed, { kind: "details" });
  expect(field()?.value).toBe("Use a stable id");

  const retargeted = { ...passed, base: "develop" };
  vi.mocked(api.taskPullRequests).mockResolvedValue([{ ...prs[0], pr: retargeted }]);
  await poll();
  expect(field()?.value).toBe("Use a stable id");
  await act(async () => [...dialog().querySelectorAll("button")].find((b) => b.textContent === "Load new commits")!.click());
  expect(action).toHaveBeenLastCalledWith(task.id, "api", retargeted, { kind: "details" });
  expect(dialog().querySelector(".changes-file")).toBeNull();
});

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

it("keeps the new branch list when an earlier opening of the base picker finishes late", async () => {
  let finish!: (names: string[]) => void;
  vi.mocked(api.taskBranches)
    .mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }))
    .mockResolvedValue(["main", "release"]);
  await act(async () => root.render(<ChangesPanel task={task} stamp="" width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={vi.fn()} />));
  const toggle = () => act(async () => chip("main").click());
  const names = () => [...host.querySelectorAll(".changes-base .menu-item")].map((item) => item.textContent);
  await toggle();
  await toggle();
  await toggle();
  expect(names()).toEqual(["main", "release"]);
  await act(async () => finish(["main", "removed"]));
  expect(names()).toEqual(["main", "release"]);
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

it("keeps an unsaved line comment across a diff error and retry for the same file", async () => {
  vi.mocked(api.fileDiff).mockResolvedValue({
    binary: false, tooLarge: false, truncated: false,
    hunks: [{ section: "", oldStart: 0, newStart: 1, lines: [{ kind: "added", old: null, new: 1, text: "CREATE TABLE items;" }] }],
  });
  const draw = (stamp: string) => act(async () => root.render(
    <ChangesPanel task={task} stamp={stamp} width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={vi.fn()} />,
  ));
  await draw("first");
  act(() => host.querySelector<HTMLElement>(".diff-num.is-new")!.click());
  const editor = () => host.querySelector<HTMLTextAreaElement>(".diff-compose textarea")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(editor(), "unsaved");
    editor().dispatchEvent(new Event("input", { bubbles: true }));
  });
  vi.mocked(api.taskChanges).mockResolvedValueOnce({ ...changes });
  vi.mocked(api.fileDiff).mockRejectedValueOnce("could not refresh the diff");
  await draw("reload");
  expect(host.querySelector(".changes-diff [role=alert]")?.textContent).toContain("could not refresh the diff");
  await draw("retry");
  expect(editor().value).toBe("unsaved");
  expect(host.querySelector(".changes-diff [role=alert]")).toBeNull();
});

it("ignores late diff errors and replaces loading with the selected file's error", async () => {
  let reject!: (err: unknown) => void;
  const onError = vi.fn();
  vi.mocked(api.fileDiff).mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
  await act(async () => root.render(<ChangesPanel task={task} stamp="" width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={onError} />));
  const pick = (i: number) => act(async () => host.querySelectorAll<HTMLButtonElement>(".changes-file")[i].click());
  await pick(1);
  await act(async () => reject("obsolete diff"));
  expect(onError).not.toHaveBeenCalled();
  expect(host.textContent).not.toContain("obsolete diff");
  vi.mocked(api.fileDiff).mockRejectedValueOnce("current diff failed");
  await pick(2);
  expect(host.querySelector(".changes-diff [role=alert]")?.textContent).toContain("current diff failed");
  expect(host.querySelector(".changes-diff")?.textContent).not.toContain("Loading");
  await pick(0);
  expect(host.querySelector(".changes-diff [role=alert]")).toBeNull();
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

it("surfaces a failed changes refresh and waits for a current list before publishing", async () => {
  await act(async () => root.render(<ChangesPanel task={task} stamp="" width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={vi.fn()} />));
  const buttons = () => [...host.querySelectorAll<HTMLButtonElement>(".changes-foot .btn")].map((b) => b.disabled);
  const refresh = () => host.querySelector<HTMLButtonElement>('.review-head button[title="Refresh"]')!;
  expect(buttons()).toEqual([false, false]);
  let reject!: (reason: unknown) => void;
  vi.mocked(api.taskChanges).mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
  await act(async () => refresh().click());
  expect.soft(buttons()).toEqual([true, true]);
  await act(async () => reject("refresh failed"));
  expect(host.querySelector("[role=alert]")?.textContent).toContain("refresh failed");
  expect(listed()).toHaveLength(3);
  expect(buttons()).toEqual([true, true]);
  await act(async () => refresh().click());
  expect(host.querySelector("[role=alert]")).toBeNull();
  expect(buttons()).toEqual([false, false]);
});

it.each(["PR", "merge", "merge commit"])("waits for a current list even when a %s dialog was already open", async (action) => {
  vi.spyOn(api, "mergeCheck").mockResolvedValue({ base: "main", ahead: true, uncommitted: true, conflicts: [] });
  vi.spyOn(api, "prTarget").mockResolvedValue({ remote: "origin", head: task.branch, branches: ["main"], base: "main" });
  const draw = (stamp: string) => act(async () => root.render(
    <ChangesPanel task={{ ...task, prompt: "Add a field" }} stamp={stamp} width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={vi.fn()} />,
  ));
  await draw("initial");
  await act(async () => host.querySelectorAll<HTMLButtonElement>(".changes-foot .btn")[action === "PR" ? 0 : 1].click());
  const confirm = () => document.querySelector<HTMLButtonElement>(".changes-dialog .dialog-actions .primary")!;
  const draft = () => document.querySelector<HTMLInputElement>(".changes-dialog .changes-field input")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(draft(), "My draft");
    draft().dispatchEvent(new Event("input", { bubbles: true }));
  });
  if (action === "merge commit") {
    vi.spyOn(api, "mergeTask").mockRejectedValueOnce({ code: "mergeNotFastForward" });
    await act(async () => confirm().click());
    expect(document.querySelector(".changes-dialog .changes-field")).toBeNull();
  }
  expect(confirm().disabled).toBe(false);
  let reject!: (reason: unknown) => void;
  vi.mocked(api.taskChanges).mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
  await draw("changed");
  expect.soft(confirm().disabled).toBe(true);
  await act(async () => reject("reload failed"));
  expect.soft(confirm().disabled).toBe(true);
  expect(document.querySelector(".changes-dialog")?.textContent).toContain("reload failed");
  await act(async () => document.querySelector<HTMLButtonElement>('.changes-dialog [role="alert"] button')!.click());
  expect(confirm().disabled).toBe(false);
  if (action !== "merge commit") expect(draft().value).toBe("My draft");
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

const draftKey = "duolo.lineCommentDrafts";
const renderPanel = (id: number, onError = vi.fn()) => act(async () => root.render(
  <ChangesPanel key={id} task={{ ...task, id }} stamp="" width="600px" onClose={vi.fn()} onCloseTask={vi.fn()} onSent={vi.fn()} onError={onError} />,
));
const submit = () => host.querySelector<HTMLButtonElement>(".changes-foot .primary")!;
const bodies = () => [...host.querySelectorAll(".diff-comment-body")].map((el) => el.textContent);
const add = (body: string) => {
  act(() => host.querySelector<HTMLElement>(".diff-num.is-new")!.click());
  const field = host.querySelector<HTMLTextAreaElement>(".diff-compose textarea")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field, body);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  act(() => host.querySelector<HTMLButtonElement>(".diff-compose .primary")!.click());
};

function delaySend() {
  vi.mocked(api.fileDiff).mockResolvedValue({
    binary: false, tooLarge: false, truncated: false,
    hunks: [{ section: "", oldStart: 0, newStart: 1, lines: [{ kind: "added", old: null, new: 1, text: "CREATE TABLE items;" }] }],
  });
  let finish!: () => void;
  const sent = vi.spyOn(api, "sendComments").mockResolvedValue(undefined)
    .mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
  return { finish, sent };
}

afterEach(() => localStorage.removeItem(draftKey));

it("only removes the sent comments, even if the panel reopened and the same text was added again", async () => {
  const { finish, sent } = delaySend();
  await renderPanel(301);
  add("Check this");
  act(() => submit().click());
  await act(async () => root.render(null));
  await renderPanel(301);
  add("Check this");
  expect(bodies()).toEqual(["Check this", "Check this"]);
  expect(sent.mock.calls[0][1]).toHaveLength(1);
  await act(async () => finish());
  expect(bodies()).toEqual(["Check this"]);
  expect(JSON.parse(localStorage.getItem(draftKey)!)["301"]).toHaveLength(1);
  await act(async () => submit().click());
  expect(sent.mock.calls[1][1]).toHaveLength(1);
  expect(bodies()).toEqual([]);
});

it("blocks repeat sends for that task only, and lets a failed batch be retried", async () => {
  const { finish, sent } = delaySend();
  await renderPanel(302);
  add("First");
  act(() => submit().click());
  act(() => submit().click());
  expect(sent).toHaveBeenCalledTimes(1);
  const onError = vi.fn();
  await renderPanel(303, onError);
  add("Second");
  sent.mockRejectedValueOnce(new Error("Offline"));
  await act(async () => submit().click());
  expect(onError).toHaveBeenCalledOnce();
  await renderPanel(302);
  expect(submit().disabled).toBe(true);
  await act(async () => finish());
  expect(bodies()).toEqual([]);
  await renderPanel(303);
  expect(bodies()).toEqual(["Second"]);
  await act(async () => submit().click());
  expect(sent.mock.calls.map(([id]) => id)).toEqual([302, 303, 303]);
  expect(bodies()).toEqual([]);
});
