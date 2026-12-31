import { beforeEach, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: class {} }));
vi.mock("@tauri-apps/api/event", () => ({ emit: vi.fn(), listen: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { api, type Automation, type Snapshot, type Task } from "./api";
import { REMOTE_BASE, hostIndex, merge, projectOn, remapAutomations, remoteProject, remoteTask, fromUnc, resetHosts, route, sameHost, setHostStatus, setRemote, taskOn, folderOnHost, onWindowsDrive, syncHost, knownHosts, followHosts, hosts } from "./hosts";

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
  // The host's automations and plans aren't shown yet; its numbers mustn't point at this computer's.
  expect([first.automation, first.plan]).toEqual([null, null]);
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

it("gives a remote project's session history the desktop's project and task numbers", async () => {
  hostIndex("wsl:Ubuntu");
  const session = { id: "s1", title: "Fix", updated: 1, kind: "writer-a", project: "shop", repo: null };
  vi.mocked(invoke).mockResolvedValue({
    agents: [["writer-a", "Writer"]],
    sessions: [{ ...session, task: 4 }, { ...session, id: "s2", task: null }],
    failed: [],
  });
  const project = remoteProject("wsl:Ubuntu", "shop");
  const history = (await route("session_history", { project })) as { sessions: unknown[] };
  expect(invoke).toHaveBeenCalledWith("host_call", { host: "wsl:Ubuntu", method: "session_history", args: { project: "shop" } });
  expect(history.sessions).toEqual([
    { ...session, project, task: remoteTask("wsl:Ubuntu", 4), host: "wsl:Ubuntu" },
    { ...session, id: "s2", project, task: null, host: "wsl:Ubuntu" },
  ]);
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

it("knows the numbers of remote tasks at startup, before any host is connected", async () => {
  const saved = remoteTask("ssh:me@box", 7);
  resetHosts();
  expect(taskOn(saved)).toBeNull();
  vi.mocked(invoke).mockResolvedValueOnce([{ id: "ssh:me@box", name: "me@box", status: { state: "connecting" } }]);
  expect((await knownHosts()).map((h) => h.id)).toEqual(["ssh:me@box"]);
  expect(taskOn(saved)).toEqual({ host: "ssh:me@box", id: 7 });
});

it("keeps a status heard while the list of hosts was on its way", async () => {
  const handlers = new Map<string, (event: { payload: unknown }) => void>();
  vi.mocked(listen).mockImplementation(async (name, handler) => {
    handlers.set(name, handler as (event: { payload: unknown }) => void);
    return () => {};
  });
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd !== "hosts_list") return snapshot([]);
    // Connected after the backend made its list and before the list got here.
    handlers.get("host-status")!({ payload: { host: "ssh:box", status: { state: "connected", os: "linux", arch: "x86_64" } } });
    return [{ id: "ssh:box", name: "box", mode: "system", status: { state: "connecting" } }];
  });
  await followHosts(() => {});
  expect(hosts()).toMatchObject([{ id: "ssh:box", name: "box", mode: "system", status: { state: "connected" } }]);
});

it("sends what is typed for a remote task in order, one call at a time, and drops the rest when one fails", async () => {
  hostIndex("ssh:box");
  const task = remoteTask("ssh:box", 5);
  const calls: { method: string; args: { data?: string }; end: (error?: unknown) => void }[] = [];
  vi.mocked(invoke).mockReset().mockImplementation((cmd, args) => new Promise((resolve, reject) => {
    // The failure's record (invoke.ts) isn't a call to the host.
    if (cmd === "command_failed") return resolve(null);
    const { method, args: own } = args as { method: string; args: { data?: string } };
    calls.push({ method, args: own, end: (error) => (error ? reject(error) : resolve(null)) });
  }));
  const settled = () => new Promise((done) => setTimeout(done, 5));
  const type = (data: string) => route("write", { task, agent: 0, data })!;
  const typed = [..."rm -r build"].map(type);
  const line = route("newline", { task, agent: 0 })!;
  const other = route("write", { task, agent: 1, data: "x" })!;
  await settled();
  expect(calls.map((c) => c.args.data)).toEqual(["r"]);
  calls[0].end();
  await settled();
  // What waited goes together, but for another agent's.
  expect(calls.slice(1).map((c) => c.args.data)).toEqual(["m -r build"]);
  calls[1].end();
  await settled();
  expect(calls[2].method).toBe("newline");
  calls[2].end();
  await settled();
  calls[3].end();
  await Promise.all([...typed, line, other]);

  const lost = [type("a"), type("b"), route("newline", { task, agent: 0 })!].map((p) => p.then(() => "ok", () => "lost"));
  await settled();
  calls[4].end({ code: "sshDisconnected" });
  expect(await Promise.all(lost)).toEqual(["lost", "lost", "lost"]);
  expect(calls).toHaveLength(5);
  void type("c");
  await settled();
  expect(calls[5].args.data).toBe("c");

  calls[5].end();
  await settled();

  // An agent that ended refuses what the mouse does on its last screen: what is typed into another one still goes.
  const refused = [type("d"), type("e")].map((p) => p.then(() => "ok", () => "lost"));
  const elsewhere = route("write", { task, agent: 1, data: "ls" })!;
  await settled();
  calls[6].end({ code: "agentNotRunning" });
  expect(await Promise.all(refused)).toEqual(["lost", "lost"]);
  await settled();
  expect(calls[7].args).toMatchObject({ agent: 1, data: "ls" });
  calls[7].end();
  await elsewhere;
  expect(calls).toHaveLength(8);
});

it("asks for a server's file with the task's number there", async () => {
  vi.mocked(invoke).mockResolvedValue({});
  const host = "ssh:dev@server";
  await api.viewDocument("a.rs", { worktree: "/work", host }, { terminal: { task: remoteTask(host, 7), agent: 2 } });
  expect(invoke).toHaveBeenLastCalledWith("view_document", expect.objectContaining({ host, task: 7, agent: 2 }));
  await api.viewDocument("a.rs", { worktree: "/work", host: undefined }, { terminal: { task: 7, agent: 2 } });
  expect(invoke).toHaveBeenLastCalledWith("view_document", expect.objectContaining({ task: 7, agent: 2 }));
});
