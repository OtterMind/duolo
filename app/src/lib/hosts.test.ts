import { beforeEach, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: class {} }));
vi.mock("@tauri-apps/api/event", () => ({ emit: vi.fn(), listen: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import type { Automation, Snapshot, Task } from "./api";
import {
  REMOTE_BASE,
  hostIndex,
  merge,
  projectOn,
  remapAutomations,
  remoteProject,
  remoteTask,
  fromUnc,
  resetHosts,
  route,
  sameHost,
  setHostStatus,
  setRemote,
  taskOn,
  folderOnHost,
  onWindowsDrive,
  syncHost,
  canRevealLocally,
  hostStatus,
} from "./hosts";

function task(id: number, extra: Partial<Task> = {}): Task {
  return { id, forkedFrom: null, automation: 3, plan: 4, ...extra } as Task;
}

function snapshot(projects: { id: string; tasks: Task[] }[], running = 0): Snapshot {
  return {
    projects: projects.map((p) => ({ name: p.id, root: "/r", setup: null, ...p })),
    projectsByRecent: false,
    automations: [],
    automationsProject: null,
    bot: null,
    dispatch: false,
    botProject: null,
    plans: [],
    botAsk: null,
    running,
    needsInput: 0,
  };
}

beforeEach(() => {
  resetHosts();
  vi.mocked(invoke).mockReset();
});

it("leaves everything as it is without remote hosts", () => {
  const local = snapshot([{ id: "shop", tasks: [task(1)] }]);
  expect(merge(local)).toBe(local);
  expect(route("rename_task", { task: 1, title: "x" })).toBeNull();
  expect(route("execute", { command: { type: "create_task", project: "shop", prompt: "p" } })).toBeNull();
  expect(invoke).not.toHaveBeenCalled();
});

it("numbers a host's tasks out of reach of this computer's and back", () => {
  const id = remoteTask("wsl:Ubuntu", 7);
  expect(id).toBeGreaterThanOrEqual(REMOTE_BASE);
  expect(Number.isSafeInteger(id)).toBe(true);
  expect(taskOn(id)).toEqual({ host: "wsl:Ubuntu", id: 7 });
  expect(taskOn(7)).toBeNull();
  // The same host gets the same number every time, so numbers kept across restarts (open panes) still match.
  expect(hostIndex("wsl:Ubuntu")).toBe(hostIndex("wsl:Ubuntu"));
  expect(hostIndex("wsl:Ubuntu")).not.toBe(hostIndex("wsl:Debian"));
  expect(projectOn(remoteProject("wsl:Ubuntu", "shop"))).toEqual({ host: "wsl:Ubuntu", id: "shop" });
  // The same numbers as the desktop's Rust code gives phones (`duolo_host::hosts`), non-ASCII ids included.
  expect(["wsl:Ubuntu", "wsl:Debian", "wsl:Übuntu-测试", "dev"].map(hostIndex)).toEqual([171727, 349037, 1003667, 628669]);
  expect(remoteTask("wsl:Ubuntu", 7)).toBe(737561848840199);
  expect(projectOn("shop")).toBeNull();
});

it("shows a host's projects after this computer's, its tasks renumbered", () => {
  const local = snapshot([{ id: "shop", tasks: [task(1)] }], 1);
  setRemote("wsl:Ubuntu", snapshot([{ id: "shop", tasks: [task(1), task(2, { forkedFrom: 1 })] }], 2));
  setHostStatus({ id: "wsl:Ubuntu", name: "Ubuntu", status: { state: "connected", os: "linux", arch: "x86_64" } });
  const merged = merge(local);
  expect(merged.projects.map((p) => [p.id, p.host])).toEqual([
    ["shop", undefined],
    [remoteProject("wsl:Ubuntu", "shop"), "wsl:Ubuntu"],
  ]);
  const [first, forked] = merged.projects[1].tasks;
  expect(first.id).toBe(remoteTask("wsl:Ubuntu", 1));
  expect(forked.forkedFrom).toBe(first.id);
  // The host's automations are renumbered into its host namespace; plans remain internal to the host.
  expect([first.automation, first.plan]).toEqual([remoteTask("wsl:Ubuntu", 3), null]);
  expect(first.host).toBe("wsl:Ubuntu");
  expect(merged.running).toBe(3);
  // This computer's snapshot isn't changed.
  expect(local.projects).toHaveLength(1);
  setRemote("wsl:Ubuntu", null);
  expect(merge(local)).toBe(local);
});

it("sends a remote task's calls to its host with its own numbers", async () => {
  vi.mocked(invoke).mockResolvedValue(undefined);
  const id = remoteTask("wsl:Ubuntu", 5);
  await route("rename_task", { task: id, title: "x" });
  expect(invoke).toHaveBeenCalledWith("host_call", {
    host: "wsl:Ubuntu",
    method: "rename_task",
    args: { task: 5, title: "x" },
  });
  // Local tasks stay local even once a host is known.
  expect(route("rename_task", { task: 5, title: "x" })).toBeNull();
});

it("sends a new task in a remote project to its host and numbers the result", async () => {
  vi.mocked(invoke).mockResolvedValue({ ok: true, task: 9 });
  const project = remoteProject("wsl:Ubuntu", "shop");
  hostIndex("wsl:Ubuntu");
  const result = await route("execute", { command: { type: "create_task", project, prompt: "fix it" } });
  expect(invoke).toHaveBeenCalledWith("host_call", {
    host: "wsl:Ubuntu",
    method: "execute",
    args: { command: { type: "create_task", project: "shop", prompt: "fix it" } },
  });
  expect(result).toEqual({ ok: true, task: remoteTask("wsl:Ubuntu", 9) });
  vi.mocked(invoke).mockResolvedValue(11);
  expect(await route("import_session", { project, repo: null, kind: "writer-a", session: "abc" })).toBe(
    remoteTask("wsl:Ubuntu", 11),
  );
  expect(await route("fork_task", { task: remoteTask("wsl:Ubuntu", 9), kind: "writer-a", request: "" })).toBe(
    remoteTask("wsl:Ubuntu", 11),
  );
});

it("numbers a remote task's earlier events the desktop's way, as the ones pushed later", async () => {
  hostIndex("wsl:Ubuntu");
  const id = remoteTask("wsl:Ubuntu", 1);
  vi.mocked(invoke).mockReset().mockResolvedValue([{ seq: 4, task: 1, type: "message", role: "user", text: "hi" }]);
  const events = (await route("task_events", { task: id, after: 0 })) as { task: number; seq: number }[];
  expect(vi.mocked(invoke)).toHaveBeenCalledWith("host_call", { host: "wsl:Ubuntu", method: "task_events", args: { task: 1, after: 0 } });
  expect(events).toEqual([expect.objectContaining({ seq: 4, task: id })]);
});

it("creates a task with images on its host: the images first, the task numbered the desktop's way", async () => {
  vi.mocked(invoke).mockReset().mockResolvedValue(4);
  hostIndex("wsl:Ubuntu");
  const images = [{ id: "0123456789abcdef", mime: "image/png" }];
  const created = await route("create_task", { project: remoteProject("wsl:Ubuntu", "shop"), prompt: "", images });
  expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).toEqual(["host_put_images", "host_call"]);
  expect(vi.mocked(invoke).mock.calls[1][1]).toMatchObject({ method: "create_task", args: { project: "shop", images } });
  expect(created).toBe(remoteTask("wsl:Ubuntu", 4));
});

it("keeps a remote task's messages in order while the first one's images go", async () => {
  hostIndex("wsl:Ubuntu");
  const task = remoteTask("wsl:Ubuntu", 5);
  let release = () => {};
  const order: string[] = [];
  vi.mocked(invoke).mockReset().mockImplementation(async (cmd, args) => {
    if (cmd === "host_put_images") await new Promise<void>((done) => (release = done));
    const sent = (args as { args?: { command?: { text?: string } } }).args?.command?.text;
    if (cmd === "host_call" && sent) order.push(sent);
    return { ok: true };
  });
  const image = { id: "0123456789abcdef", mime: "image/png" };
  const first = route("execute", { command: { type: "send_message", task, text: "first", images: [image] } });
  const second = route("execute", { command: { type: "send_message", task, text: "second" } });
  await new Promise((done) => setTimeout(done, 10));
  expect(order).toEqual([]);
  release();
  await Promise.all([first, second]);
  expect(order).toEqual(["first", "second"]);
});

it("reads Windows paths into a distro as the desktop's Rust code does", () => {
  expect(fromUnc("\\\\wsl.localhost\\Ubuntu\\home\\me\\shop")).toEqual({ distro: "Ubuntu", linux: "/home/me/shop" });
  expect(fromUnc("\\\\WSL$\\Debian")).toEqual({ distro: "Debian", linux: "/" });
  expect(fromUnc("//wsl.localhost/Ubuntu-24.04/srv/my shop/")).toEqual({ distro: "Ubuntu-24.04", linux: "/srv/my shop" });
  expect(fromUnc("\\\\server\\share")).toBeNull();
  expect(fromUnc("C:\\Users\\me")).toBeNull();
});

it("uses the target distro's mount point for Windows folders", async () => {
  const path = "D:\\my projects\\shop";
  vi.mocked(invoke).mockResolvedValue("/qa drives/d/my projects/shop");
  expect(await folderOnHost("wsl:Ubuntu", path)).toBe("/qa drives/d/my projects/shop");
  expect(invoke).toHaveBeenCalledWith("host_call", { host: "wsl:Ubuntu", method: "wsl_mounted_folder", args: { path } });
  vi.mocked(invoke).mockClear();
  expect(await folderOnHost("wsl:Ubuntu", "//wsl.localhost/ubuntu/home/me")).toBe("/home/me");
  expect(await folderOnHost("wsl:Ubuntu", "/home/me")).toBe("/home/me");
  expect(invoke).not.toHaveBeenCalled();
  expect(onWindowsDrive("/qa drives/d/my projects", ["/qa drives/d"])).toBe(true);
  expect(onWindowsDrive("/qa drives/data", ["/qa drives/d"])).toBe(false);
});

it("doesn't count a host's agents as running once it went away", () => {
  const local = snapshot([], 1);
  setRemote("wsl:Ubuntu", snapshot([{ id: "shop", tasks: [task(1)] }], 2));
  const failed = { code: "hostDisconnected", params: { host: "Ubuntu" }, message: "" };
  setHostStatus({ id: "wsl:Ubuntu", name: "Ubuntu", status: { state: "failed", error: failed } });
  const merged = merge(local);
  // Its projects stay, shown as unreachable; its agents aren't counted.
  expect(merged.projects).toHaveLength(1);
  expect(merged.running).toBe(1);
});

it("shows a host's automations and sends what is done with them there", async () => {
  const a = { id: 2, name: "Nightly", project: "shop", task: 4, runs: [{ task: 7 }, { task: null }] } as unknown as Automation;
  const [mapped] = remapAutomations("wsl:Ubuntu", [a]);
  expect(mapped.id).toBe(remoteTask("wsl:Ubuntu", 2));
  expect(mapped.project).toBe(remoteProject("wsl:Ubuntu", "shop"));
  expect([mapped.task, mapped.runs[0].task, mapped.runs[1].task]).toEqual([remoteTask("wsl:Ubuntu", 4), remoteTask("wsl:Ubuntu", 7), null]);

  vi.mocked(invoke).mockResolvedValue([9]);
  expect(await route("run_automation", { id: mapped.id })).toEqual([remoteTask("wsl:Ubuntu", 9)]);
  expect(invoke).toHaveBeenLastCalledWith("host_call", { host: "wsl:Ubuntu", method: "run_automation", args: { id: 2 } });
  vi.mocked(invoke).mockResolvedValue(3);
  const input = { name: "x", project: remoteProject("wsl:Ubuntu", "shop"), task: null, prompt: "p" };
  expect(await route("save_automation", { id: null, input })).toBe(remoteTask("wsl:Ubuntu", 3));
  expect(invoke).toHaveBeenLastCalledWith("host_call", {
    host: "wsl:Ubuntu",
    method: "save_automation",
    args: { id: null, input: { ...input, project: "shop" } },
  });
  // This computer's automations stay here; ids that aren't automations' aren't read as ones.
  expect(route("run_automation", { id: 2 })).toBeNull();
});

it("moves a project only among its own host's", async () => {
  vi.mocked(invoke).mockResolvedValue(undefined);
  hostIndex("wsl:Ubuntu");
  const [a, b] = [remoteProject("wsl:Ubuntu", "a"), remoteProject("wsl:Ubuntu", "b")];
  await route("move_project", { project: a, before: b });
  expect(invoke).toHaveBeenLastCalledWith("host_call", { host: "wsl:Ubuntu", method: "move_project", args: { project: "a", before: "b" } });
  await route("move_project", { project: a, before: "shop" });
  expect(invoke).toHaveBeenLastCalledWith("host_call", { host: "wsl:Ubuntu", method: "move_project", args: { project: "a", before: null } });
  expect(sameHost("shop", a)).toBe(false);
  expect(sameHost(a, b)).toBe(true);
});

it("refreshes a remote host snapshot on demand", async () => {
  const local = snapshot([{ id: "local", tasks: [] }]);
  setHostStatus({ id: "wsl:Ubuntu", name: "Ubuntu", status: { state: "connected", os: "linux", arch: "x86_64" } });
  vi.mocked(invoke).mockResolvedValue(snapshot([{ id: "shop", tasks: [task(42)] }]));
  await syncHost("wsl:Ubuntu");
  expect(invoke).toHaveBeenCalledWith("host_call", { host: "wsl:Ubuntu", method: "snapshot", args: null });
  const merged = merge(local);
  expect(merged.projects[1].tasks[0].id).toBe(remoteTask("wsl:Ubuntu", 42));
});

it("routes remote server projects and disables local reveal on network servers", async () => {
  expect(canRevealLocally(undefined)).toBe(true);
  expect(canRevealLocally("wsl:Ubuntu")).toBe(true);
  expect(canRevealLocally("server:prod")).toBe(false);

  setHostStatus({
    id: "server:prod",
    name: "Prod Server",
    kind: "remote",
    url: "ws://10.0.0.5:7500",
    status: { state: "connected", os: "linux", arch: "x86_64", user: "userA", workspace: "/data/userA" },
  });
  setRemote("server:prod", snapshot([{ id: "api", tasks: [task(1)] }], 1));
  const merged = merge(snapshot([]));
  expect(merged.projects[0].id).toBe(remoteProject("server:prod", "api"));
  expect(merged.projects[0].host).toBe("server:prod");
  expect(merged.running).toBe(1);

  // Out-of-order stale snapshots (same generation with an earlier connecting state, or older generation) never
  // overwrite a newer connected status.
  setHostStatus({
    id: "server:prod",
    name: "Prod Server",
    kind: "remote",
    url: "ws://10.0.0.5:7500",
    hasToken: true,
    generation: 2,
    status: { state: "connected", os: "linux", arch: "x86_64", user: "userA" },
  });
  setHostStatus({
    id: "server:prod",
    name: "Prod Server",
    kind: "remote",
    url: "ws://10.0.0.5:7500",
    hasToken: true,
    generation: 2,
    status: { state: "connecting" },
  });
  setHostStatus({
    id: "server:prod",
    name: "Prod Server",
    kind: "remote",
    url: "ws://10.0.0.5:7500",
    hasToken: true,
    generation: 1,
    status: { state: "stopped" },
  });
  expect(hostStatus("server:prod")?.state).toBe("connected");

  // A remote host's own internal dispatch bot project stays hidden from the desktop's merged project list, while
  // task.automation links are remapped into the desktop's host namespace.
  const remoteSnap = snapshot(
    [
      { id: "duolo-bot", tasks: [task(99)] },
      { id: "api", tasks: [{ ...task(1), automation: 3 }] },
    ],
    1,
  );
  remoteSnap.botProject = "duolo-bot";
  setRemote("server:prod", remoteSnap);
  const filtered = merge(snapshot([]));
  expect(filtered.projects.map((p) => p.id)).toEqual([remoteProject("server:prod", "api")]);
  expect(filtered.projects[0].tasks[0].automation).toBe(remoteTask("server:prod", 3));
});

it("routes relay-paired server projects and disables local reveal", async () => {
  expect(canRevealLocally("server:relay-box")).toBe(false);
  setHostStatus({
    id: "server:relay-box",
    name: "Relay Box",
    kind: "relay",
    url: "https://relay.example.com",
    status: { state: "connected", os: "linux", arch: "x86_64", user: "userB", workspace: "/data/userB" },
  });
  setRemote("server:relay-box", snapshot([{ id: "web", tasks: [task(2)] }], 1));
  const merged = merge(snapshot([]));
  expect(merged.projects[0].id).toBe(remoteProject("server:relay-box", "web"));
  expect(merged.projects[0].host).toBe("server:relay-box");
  expect(merged.running).toBe(1);
});
