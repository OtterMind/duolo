import { beforeEach, expect, it, vi } from "vitest";

const call = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: call }));

import { invoke } from "./invoke";

beforeEach(() => void call.mockReset());

/** What the backend is told, with nothing where the test names nothing. */
const failed = (told: object) => ({
  failed: { cause: null, message: null, task: null, agent: null, plugin: null, call: null, ...told },
});

it("records a failed command by its name and kind of error, not what it was given", async () => {
  const error = { code: "internal", cause: "io.NotFound", message: "cannot open /Users/someone/secret" };
  call.mockImplementation((cmd: string) => (cmd === "command_failed" ? Promise.resolve() : Promise.reject(error)));
  await expect(invoke("create_task", { prompt: "private" })).rejects.toBe(error);
  expect(call).toHaveBeenLastCalledWith("command_failed", failed({ name: "create_task", code: "internal", cause: "io.NotFound", message: error.message }));
  await expect(invoke("host_call", { host: "h", method: "merge", args: { task: 3 } })).rejects.toBe(error);
  expect(call).toHaveBeenLastCalledWith("command_failed", failed({ name: "merge", code: "internal", cause: "io.NotFound", message: error.message }));
});

it("tells whose agent or plugin it was", async () => {
  const error = { code: "plain", message: "no such issue" };
  call.mockImplementation((cmd: string) => (cmd === "command_failed" ? Promise.resolve() : Promise.reject(error)));
  const said = { code: "plain", message: "no such issue" };
  await expect(invoke("set_surface", { task: 4, surface: "chat" })).rejects.toBe(error);
  expect(call).toHaveBeenLastCalledWith("command_failed", failed({ ...said, name: "set_surface", task: 4 }));
  const params = { command: "review", args: ["secret"] };
  await expect(invoke("plugin_call", { plugin: "duolo.x", method: "command/run", params })).rejects.toBe(error);
  expect(call).toHaveBeenLastCalledWith("command_failed", failed({ ...said, name: "plugin_call", plugin: "duolo.x", call: "review" }));
  await expect(invoke("plugin_call", { plugin: "duolo.x", method: "url/open", params: {} })).rejects.toBe(error);
  expect(call).toHaveBeenLastCalledWith("command_failed", failed({ ...said, name: "plugin_call", plugin: "duolo.x", call: "url/open" }));
});

it("records Tauri's own refusals as Duolo's fault", async () => {
  call.mockImplementation((cmd: string) => (cmd === "command_failed" ? Promise.resolve() : Promise.reject("invalid args `task`")));
  await expect(invoke("merge_task")).rejects.toBe("invalid args `task`");
  expect(call).toHaveBeenLastCalledWith("command_failed", failed({ name: "merge_task", code: "internal", cause: "refused", message: "invalid args `task`" }));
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
