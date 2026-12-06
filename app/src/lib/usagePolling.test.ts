import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { api, type AccountUsage } from "./api";
import { remoteTask } from "./hosts";
import { pollAccountUsage, pollAgentUsage } from "./usagePolling";

vi.mock("./api", () => ({ api: { accountUsage: vi.fn(), agentUsage: vi.fn() } }));
const read = vi.mocked(api.accountUsage);
const pending: AccountUsage = {
  agent: "sample", account: "", source: "default", email: "", plan: null, renewsAt: null,
  windows: [], extra: null, resetCredits: null, checkedAt: null, problem: null,
};
const ready = { ...pending, checkedAt: 100, windows: [{ minutes: 300, model: null, percent: 25, level: "normal" as const, resetsAt: null, runsOutAt: null }] };

beforeEach(() => { vi.useFakeTimers(); vi.resetAllMocks(); });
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

it("a focus read during manual refresh waits for the fresh result", async () => {
  let finish!: (usage: AccountUsage) => void;
  read.mockResolvedValueOnce(ready).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const update = vi.fn();
  const poll = pollAccountUsage(5, update);
  await vi.advanceTimersByTimeAsync(0);
  const manual = poll.refresh(true);
  const focus = poll.refresh();
  const newer = { ...ready, checkedAt: 200 };
  finish(newer);
  await Promise.all([manual, focus]);
  expect(read).toHaveBeenCalledTimes(2);
  expect(update.mock.calls).toEqual([[ready], [newer]]);
  poll.stop();
});

it("refreshing an account list updates the sidebar and other open list on its host", async () => {
  const remote = remoteTask("preview-host", 5);
  const newer = { ...ready, checkedAt: 200 };
  let current = ready;
  read.mockImplementation(async task => task === remote ? ready : current);
  const lists = vi.mocked(api.agentUsage);
  lists.mockImplementation(async (_agent, force) => {
    if (force) current = newer;
    return [current];
  });
  const sidebar = vi.fn(), settings = vi.fn(), panel = vi.fn(), otherHost = vi.fn();
  const polls = [
    pollAccountUsage(5, sidebar), pollAccountUsage(remote, otherHost),
    pollAgentUsage("sample", undefined, settings, vi.fn()),
  ];
  const details = pollAgentUsage("sample", 5, panel, vi.fn());
  await vi.advanceTimersByTimeAsync(0);
  await details.refresh(true);
  expect(lists.mock.calls.filter(([, force]) => force)).toEqual([["sample", true, 5]]);
  expect(sidebar).toHaveBeenLastCalledWith(newer);
  expect(settings).toHaveBeenLastCalledWith([newer]);
  expect(panel).toHaveBeenLastCalledWith([newer]);
  expect(otherHost.mock.calls).toEqual([[ready]]);
  for (const poll of [...polls, details]) poll.stop();
});

it("an open settings list automatically reads the cache again", async () => {
  const newer = { ...ready, checkedAt: 200 };
  vi.mocked(api.agentUsage).mockResolvedValueOnce([ready]).mockResolvedValueOnce([newer]);
  const update = vi.fn();
  const poll = pollAgentUsage("sample", undefined, update, vi.fn());
  await vi.advanceTimersByTimeAsync(60_000);
  expect(update.mock.calls).toEqual([[[ready]], [[newer]]]);
  expect(api.agentUsage).toHaveBeenLastCalledWith("sample", false, undefined);
  poll.stop();
});

it("a warm automatic refresh reaches views whose next timer is still a minute away", async () => {
  const newer = { ...ready, checkedAt: 200 };
  let current = ready;
  read.mockImplementation(async () => current);
  vi.mocked(api.agentUsage).mockImplementation(async () => [current]);
  const sidebar = vi.fn();
  const meter = pollAccountUsage(1, sidebar);
  await vi.advanceTimersByTimeAsync(0);
  current = newer;
  const settings = pollAgentUsage("sample", undefined, vi.fn(), vi.fn());
  await vi.advanceTimersByTimeAsync(0);
  expect(sidebar.mock.calls).toEqual([[ready], [newer]]);
  expect(read).toHaveBeenCalledTimes(2);
  expect(api.agentUsage).toHaveBeenCalledTimes(1);
  meter.stop();
  settings.stop();
});
