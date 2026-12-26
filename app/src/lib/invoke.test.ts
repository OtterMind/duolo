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

it("doesn't record what records", async () => {
  call.mockRejectedValue("no such command");
  await expect(invoke("log", { message: "x" })).rejects.toBe("no such command");
  expect(call).toHaveBeenCalledOnce();
});
