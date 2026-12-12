import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, it, vi } from "vitest";

import "../styles.css";
import type { Task } from "../lib/api";
import type { AgentOption } from "../lib/agents";
import { HandoffDialog } from "./HandoffDialog";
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

it("keeps both toolbar buttons independent before, during and after a review", async () => {
  mockIPC((cmd) => cmd === "task_toolbar" ? { hidden: [], order: [] } : [], { shouldMockEvents: true });
  const handoff = vi.fn();
  const review = vi.fn();
  root = createRoot(document.body.appendChild(document.createElement("header")));
  for (const state of [{}, { reviewingSince: 100 }, { review: { ok: true, verdict: "pass", summary: "Ready" } }]) {
    await act(async () => root.render(
      <TaskToolbar
        task={{ ...task, ...state } as Task}
        agent={task.agents[0]}
        reviewOpen={false}
        onReviewToggle={review}
        onHandoff={handoff}
        changesOpen={false}
        onChangesToggle={vi.fn()}
        shellOpen={false}
        onConfirm={vi.fn()}
        onClose={vi.fn()}
        onError={vi.fn()}
      />,
    ));
    act(() => document.querySelector<HTMLButtonElement>('[data-entry="review"] button')!.click());
    expect(review).toHaveBeenCalledTimes(1);
    expect(handoff).not.toHaveBeenCalled();
    act(() => document.querySelector<HTMLButtonElement>('[data-entry="handoff"] button')!.click());
    expect(handoff).toHaveBeenCalledTimes(1);
    expect(review).toHaveBeenCalledTimes(1);
    review.mockClear();
    handoff.mockClear();
  }
});
