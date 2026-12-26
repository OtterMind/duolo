import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { api, type AgentRef, type Snapshot, type Status } from "./api";
import { useLaterInput } from "./useLaterInput";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const ref = { task: 2, agent: 0 };
const errors: unknown[] = [];
const onError = (err: unknown) => void errors.push(err);
let root: Root;
let send: (ref: AgentRef, text: string) => Promise<void>;

function Host({ snap }: { snap: Snapshot }) {
  send = useLaterInput(snap, onError);
  return null;
}
const show = (status: Status | null) =>
  act(async () => {
    const tasks = status ? [{ id: 2, agents: [{ id: 0, status }] }] : [];
    root.render(<Host snap={{ projects: [{ id: "p", tasks }] } as unknown as Snapshot} />);
  });

beforeEach(() => {
  vi.useFakeTimers();
  errors.length = 0;
  vi.spyOn(api, "sendText").mockResolvedValue(undefined);
  root = createRoot(document.createElement("div"));
});
afterEach(() => {
  act(() => root.unmount());
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("gives a waiting agent the text at once", async () => {
  await show("idle");
  await act(async () => send(ref, "@note "));
  expect(api.sendText).toHaveBeenCalledWith(ref, "@note ", false);
});

it("waits for an agent that is starting or asks something, and gives it the text once", async () => {
  await show("not_started");
  await act(async () => send(ref, "@note "));
  await show("running");
  await show("needs_input");
  expect(api.sendText).not.toHaveBeenCalled();
  await show("idle");
  await show("idle");
  expect(vi.mocked(api.sendText).mock.calls).toEqual([[ref, "@note ", false]]);
  await act(async () => vi.advanceTimersByTime(200_000));
  expect(errors).toEqual([]);
});

it("says so when the agent never gets ready, and forgets a closed task's", async () => {
  await show("not_started");
  await act(async () => send(ref, "@note "));
  await act(async () => vi.advanceTimersByTime(130_000));
  expect(errors).toEqual([{ code: "agentNotRunning" }]);
  await show("idle");
  await act(async () => send(ref, "x"));
  vi.mocked(api.sendText).mockClear();
  await show("not_started");
  await act(async () => send(ref, "y"));
  await show(null);
  await show("idle");
  expect(api.sendText).not.toHaveBeenCalled();
});
