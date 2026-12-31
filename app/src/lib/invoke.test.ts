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

it("doesn't record input an agent that ended refuses, but its other failures", async () => {
  const ended = { code: "agentNotRunning", message: "not running" };
  call.mockImplementation((cmd: string) => (cmd === "command_failed" ? Promise.resolve() : Promise.reject(ended)));
  await expect(invoke("write", { task: 1, agent: 0, data: "x" })).rejects.toBe(ended);
  await expect(invoke("newline", { task: 1, agent: 0 })).rejects.toBe(ended);
  await expect(invoke("host_call", { host: "h", method: "write", args: {} })).rejects.toBe(ended);
  expect(call).toHaveBeenCalledTimes(3);
  await expect(invoke("send_text", { task: 1 })).rejects.toBe(ended);
  expect(call).toHaveBeenLastCalledWith("command_failed", failed({ name: "send_text", code: "agentNotRunning", message: "not running", task: 1 }));
  // The terminal of an agent that runs failed.
  const fault = { code: "internal", message: "the terminal takes no more input" };
  call.mockImplementation((cmd: string) => (cmd === "command_failed" ? Promise.resolve() : Promise.reject(fault)));
  await expect(invoke("write", { task: 1 })).rejects.toBe(fault);
  expect(call).toHaveBeenLastCalledWith("command_failed", failed({ name: "write", code: "internal", message: fault.message, task: 1 }));
});

it("doesn't record what records", async () => {
  call.mockRejectedValue("no such command");
  await expect(invoke("log", { message: "x" })).rejects.toBe("no such command");
  expect(call).toHaveBeenCalledOnce();
});
