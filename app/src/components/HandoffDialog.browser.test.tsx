import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, it, vi } from "vitest";

import "../styles.css";
import type { Task } from "../lib/api";
import type { AgentOption } from "../lib/agents";
import { HandoffDialog } from "./HandoffDialog";
import { forgetDrafts, TaskContext } from "./TaskContext";
import { TaskFooter } from "./TaskFooter";
import { TaskToolbar } from "./TaskToolbar";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const task = {
  id: 7,
  agents: [{ id: 1, kind: "author", name: "Author", role: "writer", surface: "chat" }],
  reviewer: { kind: "reader", name: "Reader" },
  resumable: [],
  reviewingSince: null,
  review: null,
} as unknown as Task;

let root: Root;
afterEach(() => {
  forgetDrafts();
  act(() => root.unmount());
  document.body.innerHTML = "";
  clearMocks();
});

it.each([false, true])("hands off independently of the reviewer (in place %s)", async (inPlace) => {
  const agents = ["author", "next", "reader"].map((id) => ({ id, name: id, installed: true, reviews: id === "reader" })) as AgentOption[];
  const run = vi.fn().mockResolvedValue(undefined);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  act(() => root.render(
    <HandoffDialog task={{ ...task, inPlace }} agents={agents} onRun={run} onDone={vi.fn()} onError={vi.fn()} />,
  ));
  const choices = document.querySelectorAll<HTMLButtonElement>(".handoff-choice");
  expect(choices.length).toBe(inPlace ? 0 : 2);
  expect(document.body.textContent).not.toContain("Review");
  if (!inPlace) act(() => choices[1].click());
  await act(async () => document.querySelector<HTMLButtonElement>(".dialog-actions .primary")!.click());
  expect(run).toHaveBeenCalledWith({ kind: "relay", agent: "next", request: "" });
});

it("keeps review in the toolbar and handing off in the footer, independent before, during and after a review", async () => {
  mockIPC((cmd) => {
    if (cmd === "task_toolbar") return { hidden: [], order: [] };
    if (cmd === "merge_check") return { base: "main", ahead: false, uncommitted: false, conflicts: [] };
    if (cmd === "launch_settings") return { permission: "own", agentPermissions: {}, agentArgs: {}, agentEnv: {} };
    return [];
  }, { shouldMockEvents: true });
  const handoff = vi.fn();
  const review = vi.fn();
  root = createRoot(document.body.appendChild(document.createElement("div")));
  for (const state of [{}, { reviewingSince: 100 }, { review: { ok: true, verdict: "pass", summary: "Ready" } }]) {
    const shown = { ...task, ...state } as Task;
    await act(async () => root.render(
      <TaskContext task={shown}>
        <header>
          <TaskToolbar
            task={shown}
            agent={task.agents[0]}
            reviewOpen={false}
            onReviewToggle={review}
            changesOpen={false}
            onChangesToggle={vi.fn()}
            shellOpen={false}
            onClose={vi.fn()}
            onError={vi.fn()}
          />
        </header>
        <TaskFooter
          task={shown}
          agent={task.agents[0]}
          context={false}
          bot={false}
          onHandoff={handoff}
          onConfirm={vi.fn()}
          onCloseTask={vi.fn()}
          onError={vi.fn()}
        />
      </TaskContext>,
    ));
    expect(document.querySelector('[data-entry="handoff"]'), "no longer in the toolbar").toBeNull();
    act(() => document.querySelector<HTMLButtonElement>('[data-entry="review"] button')!.click());
    expect(review).toHaveBeenCalledTimes(1);
    expect(handoff).not.toHaveBeenCalled();
    act(() => document.querySelector<HTMLButtonElement>(".task-footer .foot-agent")!.click());
    expect(handoff).toHaveBeenCalledTimes(1);
    expect(review).toHaveBeenCalledTimes(1);
    review.mockClear();
    handoff.mockClear();
  }
});
