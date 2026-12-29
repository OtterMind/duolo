import { beforeEach, expect, it, vi } from "vitest";

const call = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: call }));

import { invoke } from "./invoke";

beforeEach(() => void call.mockReset());

it("records a failed command by its name and kind of error only", async () => {
  const error = { code: "internal", cause: "io.NotFound", message: "cannot open /Users/someone/secret" };
  call.mockImplementation((cmd: string) => (cmd === "command_failed" ? Promise.resolve() : Promise.reject(error)));
  await expect(invoke("create_task", { prompt: "private" })).rejects.toBe(error);
  expect(call).toHaveBeenLastCalledWith("command_failed", { name: "create_task", code: "internal", cause: "io.NotFound" });
  await expect(invoke("host_call", { host: "h", method: "merge", args: {} })).rejects.toBe(error);
  expect(call).toHaveBeenLastCalledWith("command_failed", { name: "merge", code: "internal", cause: "io.NotFound" });
});

it("records Tauri's own refusals as Duolo's fault", async () => {
  call.mockImplementation((cmd: string) => (cmd === "command_failed" ? Promise.resolve() : Promise.reject("invalid args `task`")));
  await expect(invoke("merge_task")).rejects.toBe("invalid args `task`");
  expect(call).toHaveBeenLastCalledWith("command_failed", { name: "merge_task", code: "internal", cause: "refused" });
});

it("doesn't record that a host isn't connected", async () => {
  const error = { code: "hostNotConnected", message: "no connection" };
  call.mockRejectedValue(error);
  await expect(invoke("host_call", { host: "h", method: "diff_stat", args: {} })).rejects.toBe(error);
  expect(call).toHaveBeenCalledOnce();
});

it("doesn't record what records", async () => {
  call.mockRejectedValue("no such command");
  await expect(invoke("log", { message: "x" })).rejects.toBe("no such command");
  expect(call).toHaveBeenCalledOnce();
});
