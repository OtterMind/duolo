import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, it, vi } from "vitest";

import "../styles.css";
import type { Agent, MergeCheck, Task } from "../lib/api";
import { forgetDrafts, TaskContext } from "./TaskContext";
import { TaskFooter } from "./TaskFooter";
import { MergeDialog, PrDialog } from "./PublishDialogs";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const agent = { id: 1, kind: "author", name: "Author", role: "writer", surface: "chat", status: "idle" } as unknown as Agent;
const task = {
  id: 7,
  title: "Fix login",
  prompt: "Fix login",
  base: "main",
  branch: "duolo/7-x",
  inPlace: false,
  agents: [agent],
  permission: null,
} as unknown as Task;

let root: Root;
afterEach(() => {
  forgetDrafts();
  act(() => root.unmount());
  document.body.innerHTML = "";
  clearMocks();
});

/** Renders the footer with `check` as what a merge would do; returns the messages sent to the agent. `executed`
 * is what sending one returns. */
async function render(check: MergeCheck, shown: Agent = agent, executed: { ok: boolean; error?: string } | Promise<{ ok: boolean }> = { ok: true }) {
  const onError = vi.fn();
  const sent: { type: string; text: string }[] = [];
  const merges: Record<string, unknown>[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "merge_check") return check;
    if (cmd === "task_branches") return ["dev", "main"];
    if (cmd === "merge_task") {
      merges.push(args as Record<string, unknown>);
      const into = (args as { into: string | null }).into ?? "main";
      return { base: into, commit: "abc", fastForward: true, worktree: null, pushed: "origin" };
    }
    if (cmd === "launch_settings") return { permission: "own", agentPermissions: {}, agentArgs: {}, agentEnv: {} };
    if (cmd === "execute") {
      sent.push((args as { command: { type: string; text: string } }).command);
      return executed;
    }
    return null;
  }, { shouldMockEvents: true });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  const draw = (a: Agent) =>
    act(async () => root.render(
      <TaskContext task={task}>
        <TaskFooter
          task={task}
          agent={a}
          context={false}
          bot={false}
          onHandoff={vi.fn()}
          onConfirm={vi.fn()}
          onCloseTask={vi.fn()}
          onError={onError}
        />
      </TaskContext>,
    ));
  await draw(shown);
  return { sent, merges, draw, onError };
}

const merge = () => document.querySelector<HTMLElement>(".foot-merge");

it("keeps the buttons in place, disabled with the reason, while there is nothing to merge", async () => {
  await render({ base: "main", ahead: false, uncommitted: false, conflicts: [] });
  const buttons = [...merge()!.querySelectorAll<HTMLButtonElement>(".btn")];
  expect(buttons.map((b) => b.textContent)).toEqual(["Push and open PR", "Commit and merge"]);
  expect(buttons.every((b) => b.disabled)).toBe(true);
  expect(buttons[1].closest<HTMLElement>("[title]")?.title).toBe("Nothing has changed compared to main yet.");
});

it("says why it can't merge, and still offers a pull request", async () => {
  mockIPC((cmd) => {
    if (cmd === "merge_check") throw { code: "mergeBaseMissing", params: { base: "main" } };
    return null;
  }, { shouldMockEvents: true });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(
    <TaskContext task={task}>
      <TaskFooter task={task} agent={agent} context={false} bot={false} onHandoff={vi.fn()} onConfirm={vi.fn()} onCloseTask={vi.fn()} onError={vi.fn()} />
    </TaskContext>,
  ));
  const [pr, button] = merge()!.querySelectorAll<HTMLButtonElement>(".btn");
  expect(button.disabled).toBe(true);
  expect(button.closest<HTMLElement>("[title]")?.title).toContain("isn't a local branch");
  expect(pr.disabled, "a pull request can still go to the remote's branch").toBe(false);
});

it("offers merging as before on an older remote host that can't check", async () => {
  mockIPC((cmd) => {
    if (cmd === "merge_check") throw { code: "internal", message: "unknown method merge_check" };
    return null;
  }, { shouldMockEvents: true });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(
    <TaskContext task={task}>
      <TaskFooter task={task} agent={agent} context={false} bot={false} onHandoff={vi.fn()} onConfirm={vi.fn()} onCloseTask={vi.fn()} onError={vi.fn()} />
    </TaskContext>,
  ));
  const [pr, button] = merge()!.querySelectorAll<HTMLButtonElement>(".btn");
  expect(button.disabled).toBe(false);
  expect(pr.disabled).toBe(false);
  expect(button.closest<HTMLElement>("[title]")?.title).not.toContain("unknown method");
});

it("offers a pull request and merging side by side", async () => {
  await render({ base: "main", ahead: true, uncommitted: false, conflicts: [] });
  const buttons = () => [...merge()!.querySelectorAll<HTMLButtonElement>(".btn")];
  expect(buttons().map((b) => b.textContent)).toEqual(["Push and open PR", "Commit and merge"]);
  act(() => buttons()[1].click());
  expect(document.querySelector(".dialog h2")?.textContent).toBe("Commit and merge");
  // The footer is a size container: inside it, the scrim would be laid out in the footer's box instead of the window.
  const scrim = document.querySelector<HTMLElement>(".scrim")!;
  expect(scrim.closest(".task-footer")).toBeNull();
  const box = scrim.getBoundingClientRect();
  expect([box.top, box.height]).toEqual([0, window.innerHeight]);
});

it("commits, merges into the branch picked and pushes, in one confirmation", async () => {
  const { merges } = await render({ base: "main", ahead: true, uncommitted: true, conflicts: [] });
  await act(async () => merge()!.querySelectorAll<HTMLButtonElement>(".btn")[1].click());
  const dialog = () => document.querySelector<HTMLElement>(".dialog")!;
  expect(dialog().querySelector(".pr-base")?.textContent, "the task's base, unless another is picked").toContain("main");
  expect(dialog().querySelector(".merge-steps")?.textContent).toBe(
    "Commit the changes → Push duolo/7-x → Merge into main → Push main",
  );
  await act(async () => dialog().querySelector<HTMLButtonElement>(".pr-base")!.click());
  const dev = [...document.querySelectorAll<HTMLButtonElement>(".menu-item")].find((b) => b.textContent?.includes("dev"))!;
  act(() => dev.click());
  expect(dialog().querySelector(".merge-steps")?.textContent).toContain("Merge into dev → Push dev");
  const push = dialog().querySelector<HTMLInputElement>(".merge-push input")!;
  expect(push.checked, "pushes by default").toBe(true);
  act(() => push.click());
  expect(dialog().querySelector(".merge-steps")?.textContent).toBe("Commit the changes → Merge into dev");
  act(() => push.click());
  await act(async () => dialog().querySelector<HTMLButtonElement>(".btn.primary")!.click());
  expect(merges).toEqual([expect.objectContaining({ base: "main", into: "dev", push: true, mergeCommit: false })]);
  expect(dialog().textContent).toContain("Pushed duolo/7-x and dev to origin.");
});

it("hands conflicts to the agent and says so while it works on them", async () => {
  const { sent, draw } = await render({ base: "main", ahead: true, uncommitted: true, conflicts: ["a.rs", "b.rs"] });
  expect(merge()!.querySelector(".btn")?.textContent, "a pull request can still be opened").toBe("Push and open PR");
  const button = merge()!.querySelector<HTMLButtonElement>(".is-conflict")!;
  expect(button.textContent).toContain("Conflicts · hand to Author");
  expect(button.title).toContain("a.rs, b.rs");
  act(() => button.click());
  await act(async () => button.click());
  expect(sent, "sent once, as a message that starts the agent if it stopped").toEqual([
    expect.objectContaining({ type: "send_message", task: 7 }),
  ]);
  expect(sent[0].text).toContain("Merge main into this branch and resolve the conflicts in a.rs, b.rs.");
  // Sent, the agent not at work yet: still on their way, not to be handed again.
  expect(merge()!.querySelector<HTMLButtonElement>(".is-conflict")!.disabled).toBe(true);
  await draw({ ...agent, status: "running" });
  expect(merge()!.querySelector<HTMLButtonElement>(".is-conflict")!.disabled).toBe(true);
  expect(merge()!.textContent).toContain("Author is resolving the conflicts");
  // Its turn over with the conflicts still there: they can be handed again.
  await draw({ ...agent, status: "idle" });
  expect(merge()!.querySelector<HTMLButtonElement>(".is-conflict")!.disabled).toBe(false);
});

it("follows the agent's turn on the conflicts even when it starts before the send returns", async () => {
  let answer: (r: { ok: boolean }) => void = () => {};
  const conflicts = { base: "main", ahead: true, uncommitted: false, conflicts: ["a.rs"] };
  const { draw } = await render(conflicts, agent, new Promise((resolve) => (answer = resolve)));
  const button = () => merge()!.querySelector<HTMLButtonElement>(".is-conflict")!;
  act(() => button().click());
  await draw({ ...agent, status: "running" });
  await act(async () => answer({ ok: true }));
  expect(button().disabled).toBe(true);
  await draw({ ...agent, status: "idle" });
  expect(button().disabled, "its turn is over: the conflicts can be handed again").toBe(false);
});

it("says why conflicts couldn't be handed to the agent", async () => {
  const conflicts = { base: "main", ahead: true, uncommitted: false, conflicts: ["a.rs"] };
  const { onError } = await render(conflicts, agent, { ok: false, error: "agentNotInstalled" });
  const button = merge()!.querySelector<HTMLButtonElement>(".is-conflict")!;
  await act(async () => button.click());
  expect(onError).toHaveBeenCalledWith({ code: "agentNotInstalled" });
  expect(button.disabled, "not handed: can be tried again").toBe(false);
  expect(button.textContent).toContain("Conflicts · hand to Author");
});

it("checks a task whose agent is already working when it opens", async () => {
  await render({ base: "main", ahead: true, uncommitted: false, conflicts: [] }, { ...agent, status: "running" });
  expect(merge()?.textContent).toContain("Commit and merge");
});

/** Renders the merge confirmation for `shown` with `answer` handling the backend calls. */
async function renderDialog(shown: Task, answer: (cmd: string, args: Record<string, unknown>) => unknown) {
  const calls: { cmd: string; args: Record<string, unknown> }[] = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args: args as Record<string, unknown> });
    if (cmd === "task_branches") return ["dev", "main"];
    const answered = answer(cmd, args as Record<string, unknown>);
    if (cmd === "merge_check" && answered == null) {
      return { base: "main", ahead: true, uncommitted: false, conflicts: [], hasRemote: true };
    }
    return answered;
  }, { shouldMockEvents: true });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  const draw = (t: Task) =>
    act(async () => root.render(<MergeDialog task={t} uncommitted={false} onDone={vi.fn()} onCloseTask={vi.fn()} />));
  await draw(shown);
  return { calls, draw };
}

it("merges into the base as it is now, and lets the backend check it is still the one confirmed", async () => {
  const { calls, draw } = await renderDialog(task, (cmd, args) =>
    cmd === "merge_task" ? { base: args.base, commit: "abc", fastForward: true, worktree: null, pushed: "origin" } : null,
  );
  // Another window changed the task's base: the dialog follows it rather than merging into the old one.
  await draw({ ...task, base: "dev" });
  const dialog = document.querySelector<HTMLElement>(".dialog")!;
  expect(dialog.querySelector(".pr-base")?.textContent).toContain("dev");
  await act(async () => dialog.querySelector<HTMLButtonElement>(".btn.primary")!.click());
  const merge = calls.find((c) => c.cmd === "merge_task")!;
  expect(merge.args, "the base goes as the one confirmed, not as a branch picked").toEqual(
    expect.objectContaining({ base: "dev", into: null, push: true }),
  );
});

it("offers no push in a repository without a remote, so the merge isn't stopped by it", async () => {
  const { calls } = await renderDialog(task, (cmd, args) => {
    if (cmd === "merge_check") return { base: "main", ahead: true, uncommitted: false, conflicts: [], hasRemote: false };
    return cmd === "merge_task" ? { base: args.base, commit: "abc", fastForward: true, worktree: null } : null;
  });
  const dialog = document.querySelector<HTMLElement>(".dialog")!;
  expect(dialog.querySelector("input[type=checkbox]")).toBeNull();
  await act(async () => dialog.querySelector<HTMLButtonElement>(".btn.primary")!.click());
  expect(calls.find((c) => c.cmd === "merge_task")?.args).toEqual(expect.objectContaining({ push: false }));
});

it("waits for the check before merging, and still offers pushing when the check fails", async () => {
  let answer: (fail: boolean) => void = () => {};
  await renderDialog(task, (cmd) =>
    cmd === "merge_check"
      ? new Promise((resolve, reject) => {
          answer = (fail) => (fail ? reject({ code: "mergeBaseMissing", params: { base: "main" } }) : resolve(null));
        })
      : null,
  );
  const dialog = document.querySelector<HTMLElement>(".dialog")!;
  expect(dialog.querySelector<HTMLButtonElement>(".btn.primary")!.disabled, "not yet known whether it pushes").toBe(true);
  // The task's base isn't a local branch: whether there is a remote is unknown, so pushing is offered as before.
  await act(async () => answer(true));
  expect(dialog.querySelector<HTMLButtonElement>(".btn.primary")!.disabled).toBe(false);
  expect(dialog.querySelector<HTMLInputElement>(".merge-push input")?.checked).toBe(true);
});

it("shows a merge whose push failed as merged, and pushes it again", async () => {
  let pushes = 0;
  const { calls } = await renderDialog(task, (cmd) => {
    if (cmd === "merge_task") {
      throw { code: "mergedNotPushed", params: { base: "main", remote: "origin", detail: "rejected." } };
    }
    if (cmd === "push_merge") {
      pushes += 1;
      return "origin";
    }
    return null;
  });
  const dialog = () => document.querySelector<HTMLElement>(".dialog")!;
  await act(async () => dialog().querySelector<HTMLButtonElement>(".btn.primary")!.click());
  expect(dialog().querySelector("h2")?.textContent).toContain("main");
  expect(dialog().querySelector(".changes-error")?.textContent).toContain("pushing to origin failed");
  const again = [...dialog().querySelectorAll<HTMLButtonElement>(".btn")].find((b) => b.textContent === "Push again")!;
  await act(async () => again.click());
  expect(pushes).toBe(1);
  expect(calls.find((c) => c.cmd === "push_merge")?.args).toEqual(expect.objectContaining({ task: 7, into: "main" }));
  expect(dialog().querySelector(".changes-error")).toBeNull();
  expect(dialog().textContent).toContain("Pushed duolo/7-x and main to origin.");
});

it("offers neither another branch nor pushing on a remote host that doesn't know them", async () => {
  const { calls } = await renderDialog({ ...task, host: "Ubuntu" } as Task, (cmd) => {
    if (cmd === "merge_check") throw { code: "internal", message: "unknown method merge_check" };
    if (cmd === "merge_task") return { base: "main", commit: "abc", fastForward: true, worktree: null };
    return null;
  });
  const dialog = () => document.querySelector<HTMLElement>(".dialog")!;
  expect(dialog().querySelector<HTMLButtonElement>(".pr-base")!.disabled).toBe(true);
  expect(dialog().querySelector(".merge-push")).toBeNull();
  await act(async () => dialog().querySelector<HTMLButtonElement>(".btn.primary")!.click());
  expect(calls.find((c) => c.cmd === "merge_task")?.args).toEqual(expect.objectContaining({ into: null, push: false }));
});

it("merges each repository of a multi-repo task into its own base, and pushes them", async () => {
  const checkouts = [{ name: "api" }, { name: "web" }];
  const { calls } = await renderDialog({ ...task, checkouts } as unknown as Task, (cmd, args) =>
    cmd === "merge_task" ? { base: args.base, commit: "abc", fastForward: true, worktree: null, pushed: "origin" } : null,
  );
  const dialog = () => document.querySelector<HTMLElement>(".dialog")!;
  expect(dialog().querySelector<HTMLButtonElement>(".pr-base")!.disabled, "no other branch").toBe(true);
  expect(dialog().querySelector<HTMLInputElement>(".merge-push input")!.checked).toBe(true);
  await act(async () => dialog().querySelector<HTMLButtonElement>(".btn.primary")!.click());
  expect(calls.find((c) => c.cmd === "merge_task")?.args).toEqual(expect.objectContaining({ into: null, push: true }));
});

it("says the branch was only pushed when the remote isn't on GitHub, with its server's link", async () => {
  const link = "http://10.1.160.67/g/r/-/merge_requests/new?merge_request%5Bsource_branch%5D=duolo%2F7-x";
  for (const url of [link, ""]) {
    mockIPC((cmd) => {
      if (cmd === "pr_target") return { remote: "origin", head: "duolo/7-x", branches: ["main"], base: "main", pushedOnly: "10.1.160.67" };
      if (cmd === "create_pr") return { url, existed: false, pushedOnly: "10.1.160.67" };
      return null;
    }, { shouldMockEvents: true });
    root = createRoot(document.body.appendChild(document.createElement("div")));
    await act(async () => root.render(<PrDialog task={task} uncommitted={false} onDone={vi.fn()} />));
    // Said before anything is pushed, with no title or description to write for nothing.
    const before = document.querySelector<HTMLElement>(".dialog")!;
    expect(before.textContent).toContain("only pushes the branch");
    expect(before.querySelector("textarea, input[type=checkbox]")).toBeNull();
    await act(async () => document.querySelector<HTMLButtonElement>(".dialog .btn.primary")!.click());
    const dialog = document.querySelector<HTMLElement>(".dialog")!;
    expect(dialog.textContent).toContain("Branch pushed");
    expect(dialog.textContent).toContain("Branch pushed to 10.1.160.67");
    expect(dialog.querySelector("a")?.getAttribute("href") ?? "").toBe(url);
    act(() => root.unmount());
    document.body.innerHTML = "";
  }
  // With other repositories, which may open real pull requests, the title and description are still asked for.
  root = createRoot(document.body.appendChild(document.createElement("div")));
  const several = { ...task, checkouts: [{}, {}] } as unknown as typeof task;
  await act(async () => root.render(<PrDialog task={several} uncommitted={false} onDone={vi.fn()} />));
  expect(document.querySelector(".dialog textarea")).not.toBeNull();
  act(() => root.unmount());
  document.body.innerHTML = "";
  root = createRoot(document.body.appendChild(document.createElement("div")));
});

it("publishes a GitLab draft with the repository template and keeps the issue link", async () => {
  const create = vi.fn();
  mockIPC((cmd, args) => {
    if (cmd === "pr_target") return { remote: "origin", head: task.branch, branches: ["main"], base: "main", forge: "gitlab", template: "## Summary" };
    if (cmd === "create_pr") {
      create(args);
      return { forge: "gitlab", url: "https://gitlab.com/a/b/-/merge_requests/9", existed: false };
    }
    return null;
  }, { shouldMockEvents: true });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  const issue = { number: 8, title: "Fix login", url: "https://gitlab.com/a/b/-/issues/8" };
  await act(async () => root.render(<PrDialog task={{ ...task, issue }} uncommitted={false} onDone={vi.fn()} />));
  const dialog = document.querySelector(".dialog")!;
  expect(dialog.textContent).toContain("Create merge request");
  const draft = dialog.querySelector<HTMLInputElement>("input[type=checkbox]")!;
  if (!draft.checked) act(() => draft.click());
  await act(async () => dialog.querySelector<HTMLButtonElement>(".btn.primary")!.click());
  expect(create).toHaveBeenCalledWith(expect.objectContaining({ body: "## Summary\n\nFixes " + issue.url, draft: true }));
  expect(document.querySelector(".dialog")!.textContent).toContain("Merge request created");
  localStorage.removeItem("duolo.prDraft");
});

it("names a pull or merge request only once it knows which host the remote is", async () => {
  let answer!: (target: unknown) => void;
  mockIPC((cmd) => {
    if (cmd === "pr_target") return new Promise((resolve) => (answer = resolve));
    return null;
  }, { shouldMockEvents: true });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<PrDialog task={task} uncommitted={false} onDone={vi.fn()} />));
  const heading = () => document.querySelector(".dialog h2")!.textContent!.trim();
  // Not yet known: not "pull request" for what may turn out a merge request.
  expect(heading()).toBe("");
  await act(async () => answer({ remote: "origin", head: "duolo/7-x", branches: ["main"], base: "main", forge: "gitlab" }));
  expect(heading()).toBe("Create merge request");
});
