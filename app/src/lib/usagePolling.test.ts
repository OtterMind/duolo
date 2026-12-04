import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { api, type AccountUsage } from "./api";
import { pollAccountUsage } from "./usagePolling";

vi.mock("./api", () => ({ api: { accountUsage: vi.fn() } }));
const read = vi.mocked(api.accountUsage);
const pending: AccountUsage = {
  agent: "sample", account: "", source: "default", email: "", plan: null, renewsAt: null,
  windows: [], extra: null, resetCredits: null, checkedAt: null, problem: null,
};
const ready = { ...pending, checkedAt: 100, windows: [{ minutes: 300, model: null, percent: 25, level: "normal" as const, resetsAt: null, runsOutAt: null }] };

beforeEach(() => { vi.useFakeTimers(); read.mockReset(); });
afterEach(() => { vi.useRealTimers(); });

it("automatically replaces a cold-cache placeholder and then returns to normal polling", async () => {
  read.mockResolvedValueOnce(pending).mockResolvedValue(ready);
  const update = vi.fn();
  const poll = pollAccountUsage(1, update);
  await vi.advanceTimersByTimeAsync(0);
  expect(update).toHaveBeenLastCalledWith(pending);
  await vi.advanceTimersByTimeAsync(500);
  expect(update).toHaveBeenLastCalledWith(ready);
  await vi.advanceTimersByTimeAsync(59_999);
  expect(read).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(1);
  expect(read).toHaveBeenCalledTimes(3);
  poll.stop();
});

it.each([null, { ...pending, problem: "signedOut" as const }])("does not rapidly poll an unsupported or signed-out account", async result => {
  read.mockResolvedValue(result);
  const update = vi.fn();
  const poll = pollAccountUsage(1, update);
  await vi.advanceTimersByTimeAsync(59_999);
  expect(update.mock.calls).toEqual([[result]]);
  poll.stop();
});

it("discards an older response when the account is refreshed", async () => {
  let reply!: (usage: AccountUsage) => void;
  read.mockImplementationOnce(() => new Promise(resolve => { reply = resolve; })).mockResolvedValue(ready);
  const update = vi.fn();
  const poll = pollAccountUsage(5, update);
  await poll.refresh(true);
  expect(read).toHaveBeenLastCalledWith(5, true);
  reply(pending);
  await vi.advanceTimersByTimeAsync(500);
  expect(update.mock.calls).toEqual([[ready]]);
  poll.stop();
});

it("recovers from an IPC error on the next scheduled read", async () => {
  read.mockRejectedValueOnce(new Error("disconnected")).mockResolvedValueOnce(ready);
  const update = vi.fn();
  const poll = pollAccountUsage(2, update);
  await vi.advanceTimersByTimeAsync(59_999);
  expect(update.mock.calls).toEqual([[null]]);
  await vi.advanceTimersByTimeAsync(1);
  expect(update.mock.calls).toEqual([[null], [ready]]);
  poll.stop();
});

it("ignores a pending response after the task closes", async () => {
  let reply!: (usage: AccountUsage) => void;
  read.mockImplementationOnce(() => new Promise(resolve => { reply = resolve; }));
  const update = vi.fn();
  const poll = pollAccountUsage(3, update);
  poll.stop();
  reply(pending);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(update).not.toHaveBeenCalled();
  expect(read).toHaveBeenCalledTimes(1);
});
