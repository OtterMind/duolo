/**
 * Remote hosts in the UI (docs/design/wsl-host.md, docs/design/ssh-host.md): a WSL distro's or a server's projects and
 * tasks next to this computer's.
 *
 * The rest of the UI keeps using plain task numbers and project ids. A remote task's number is
 * `hostIndex × 2³² + its number on the host` (local ones never get that high), and a remote project's id is
 * `host + SEP + its id`. `route` turns them back for a call to the host, so components don't need to know where a
 * task runs. Without remote hosts nothing here changes a thing: the snapshot is passed on as it came.
 */
import { useEffect, useState } from "react";
import { Channel } from "@tauri-apps/api/core";
import { emit, listen, type UnlistenFn } from "@tauri-apps/api/event";
import { invoke } from "./invoke";
import type { Automation, CommandResult, Project, SessionHistory, Snapshot, SshMode, Task, TaskEvent } from "./api";

/** Remote task numbers start here. */
export const REMOTE_BASE = 2 ** 32;
/** Between a remote project's host and its id; a project id never holds it. */
export const SEP = "\u001f";

/** Where a host's connection stands (`duolo_host::hosts::Status`). */
export type HostStatus =
  | { state: "connecting" }
  | { state: "installing" }
  | { state: "connected"; os: string; arch: string }
  | { state: "failed"; error: { code: string; params: Record<string, string>; message: string } }
  | { state: "stopped" };

export interface HostInfo {
  id: string;
  name: string;
  status: HostStatus;
  /** How the user wants a server reached (`ssh:` hosts). */
  mode?: SshMode;
  driveMounts?: string[];
}

const byIndex = new Map<number, string>();

/** 1 to 2²⁰, the same for a host every time (FNV-1a of its id), so numbers kept across restarts still match. */
export function hostIndex(host: string): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < host.length; i++) {
    hash ^= host.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  const index = (hash & 0xfffff) + 1;
  byIndex.set(index, host);
  return index;
}

export function remoteTask(host: string, id: number): number {
  return hostIndex(host) * REMOTE_BASE + id;
}

/** The host and its own number for a remote task; null for a local one. */
export function taskOn(task: number): { host: string; id: number } | null {
  if (task < REMOTE_BASE) return null;
  const host = byIndex.get(Math.floor(task / REMOTE_BASE));
  return host ? { host, id: task % REMOTE_BASE } : null;
}

export function remoteProject(host: string, id: string): string {
  return host + SEP + id;
}

export function projectOn(project: string): { host: string; id: string } | null {
  const at = project.indexOf(SEP);
  return at < 0 ? null : { host: project.slice(0, at), id: project.slice(at + 1) };
}

/** A host's snapshot in the UI's numbering. Automations and plans stay on their host for now (step 5). */
export function remap(host: string, snapshot: Snapshot): Project[] {
  return snapshot.projects.map((project) => ({
    ...project,
    id: remoteProject(host, project.id),
    host,
    tasks: project.tasks.map(
      (task): Task => ({
        ...task,
        id: remoteTask(host, task.id),
        host,
        forkedFrom: task.forkedFrom == null ? null : remoteTask(host, task.forkedFrom),
        automation: null,
        plan: null,
      }),
    ),
  }));
}

/** A host's automations in the UI's numbering: their numbers, projects, tasks and the tasks their runs made. */
export function remapAutomations(host: string, automations: Automation[]): Automation[] {
  const task = (id: number | null) => (id == null ? null : remoteTask(host, id));
  return automations.map((a) => ({
    ...a,
    id: remoteTask(host, a.id),
    host,
    project: remoteProject(host, a.project),
    task: task(a.task),
    runs: a.runs.map((r) => ({ ...r, task: task(r.task) })),
  }));
}

/** Whether two project ids are on the same host (or both on this computer). */
export function sameHost(a: string, b: string): boolean {
  return projectOn(a)?.host === projectOn(b)?.host;
}

const remote = new Map<string, { projects: Project[]; automations: Automation[]; running: number; needsInput: number }>();
const statuses = new Map<string, HostInfo>();

/** This computer's snapshot with every connected host's projects after its own. The same object without hosts. */
export function merge(local: Snapshot): Snapshot {
  if (remote.size === 0) return local;
  const merged = { ...local, projects: [...local.projects], automations: [...local.automations] };
  for (const [id, host] of remote) {
    merged.projects.push(...host.projects);
    merged.automations.push(...host.automations);
    // A host that went away still shows its projects (its badge says why), but its agents aren't running.
    if (statuses.get(id)?.status.state !== "connected") continue;
    merged.running += host.running;
    merged.needsInput += host.needsInput;
  }
  return merged;
}

export function setRemote(host: string, snapshot: Snapshot | null) {
  if (snapshot) {
    remote.set(host, {
      projects: remap(host, snapshot),
      automations: remapAutomations(host, snapshot.automations),
      running: snapshot.running,
      needsInput: snapshot.needsInput,
    });
  } else {
    remote.delete(host);
  }
}

/** Records a host's status (as `host-status` tells it). */
export function setHostStatus(info: HostInfo) {
  statuses.set(info.id, info);
  hostIndex(info.id);
}

export function hosts(): HostInfo[] {
  return [...statuses.values()];
}

const watchers = new Set<() => void>();

function hostsChanged() {
  watchers.forEach((watch) => watch());
}

/** Calls `watch` whenever a host is added or its status changes; returns how to stop. */
export function watchHosts(watch: () => void): () => void {
  watchers.add(watch);
  watch();
  return () => void watchers.delete(watch);
}

/** The remote hosts as the backend has them, for startup, before their first status arrives. Makes their task numbers known. */
export async function knownHosts(): Promise<HostInfo[]> {
  const list = await invoke<HostInfo[]>("hosts_list").catch(() => [] as HostInfo[]);
  list.forEach((host) => hostIndex(host.id));
  return list;
}

/** The remote hosts and their statuses, kept up to date. */
export function useHosts(): HostInfo[] {
  const [list, setList] = useState(hosts);
  useEffect(() => {
    const watch = () => setList(hosts());
    watchers.add(watch);
    watch();
    return () => void watchers.delete(watch);
  }, []);
  return list;
}

/** A remote host's status (`undefined` for this computer or one not heard of). */
export function hostStatus(host: string | undefined): HostStatus | undefined {
  return host ? statuses.get(host)?.status : undefined;
}

const connected = new Set<(host: string) => void>();

/** Calls `then` each time a host is connected: what was watched on it before has to be asked for again. */
export function onHostConnected(then: (host: string) => void): () => void {
  connected.add(then);
  return () => void connected.delete(then);
}

/** Waits until `host` is connected, or fails with its reason. */
export function whenConnected(host: string, timeoutMs = 180_000): Promise<void> {
  return new Promise((resolve, reject) => {
    const started = Date.now();
    const check = () => {
      const status = statuses.get(host)?.status;
      if (status?.state === "connected") return done(resolve);
      if (status?.state === "failed") return done(() => reject(status.error));
      if (Date.now() - started > timeoutMs) return done(() => reject(new Error(`${host}: not connected`)));
    };
    const done = (then: () => void) => {
      watchers.delete(check);
      then();
    };
    watchers.add(check);
    check();
  });
}

/** Runs a host command on `host` directly (one with no task or project to route by). */
export function hostCall<T>(host: string, method: string, args: Record<string, unknown> = {}): Promise<T> {
  hostIndex(host);
  return invoke<T>("host_call", { host, method, args });
}

const RESULT_TASK = new Set(["fork_task", "save_automation", "create_task", "import_session"]);
/** The last message sent to each remote task (`host:task`): the next goes once it has, images and all. */
const messageLanes = new Map<string, Promise<unknown>>();
/**
 * What goes into the terminals of a task on a server, and what starts another session there: one at a time, so what is
 * typed while the connection is away waits and goes on where it stopped. `in_order.rs` keeps the order of the rest.
 */
const IN_ORDER = new Set([
  "write", "newline", "flush_queued", "clear_queued", "insert_context", "send_chat_context", "send_text",
  "send_dictated", "restart_agent", "resume_earlier_session", "chat_new_session", "chat_sign_in", "set_task_account",
  "follow_chosen_account",
  "send_waiting_now", "move_waiting", "new_bot_conversation", "set_bot_agent", "set_surface", "set_task_permission",
  "set_task_model", "open_model_menu",
]);
interface Waiting {
  cmd: string;
  args: Record<string, unknown>;
  run(args: Record<string, unknown>): Promise<unknown>;
  settle: { resolve(result: unknown): void; reject(error: unknown): void }[];
}
/** What waits per task on a server (`host:task`) while a call for it is on its way. */
const inOrder = new Map<string, Waiting[]>();

/** Runs a call after those before it of the same lane. Key presses that waited go together. */
function afterTheRest(lane: string, cmd: string, args: Record<string, unknown>, run: Waiting["run"]): Promise<unknown> {
  return new Promise((resolve, reject) => {
    const waiting = inOrder.get(lane);
    const last = waiting?.[waiting.length - 1];
    const same = last?.cmd === cmd && last.args.agent === args.agent && last.args.scroll === args.scroll;
    if (cmd === "write" && last && same) {
      last.args = { ...last.args, data: `${last.args.data}${args.data}` };
      last.settle.push({ resolve, reject });
      return;
    }
    const call: Waiting = { cmd, args, run, settle: [{ resolve, reject }] };
    if (waiting) return void waiting.push(call);
    inOrder.set(lane, [call]);
    void runLane(lane);
  });
}

async function runLane(lane: string) {
  const waiting = inOrder.get(lane)!;
  for (let call = waiting.shift(); call; call = waiting.shift()) {
    try {
      const result = await call.run(call.args);
      call.settle.forEach((s) => s.resolve(result));
    } catch (error) {
      call.settle.forEach((s) => s.reject(error));
      if (call.cmd !== "write" && call.cmd !== "newline") continue;
      // Keys that didn't arrive: the ones typed after them would mean something else without them. Another agent's
      // still go: the one that ended refuses what the mouse and the focus do on its last screen.
      const { agent } = call.args;
      const other = waiting.findIndex((c) => c.cmd !== "write" && c.cmd !== "newline");
      const typed = waiting.splice(0, other < 0 ? waiting.length : other);
      const lost = typed.filter((c) => c.args.agent === agent);
      waiting.unshift(...typed.filter((c) => c.args.agent !== agent));
      lost.forEach((c) => c.settle.forEach((s) => s.reject(error)));
    }
  }
  inOrder.delete(lane);
}

/** Commands whose `id` is an automation's. */
const AUTOMATION = new Set(["save_automation", "remove_automation", "set_automation_enabled", "run_automation"]);

/**
 * A call for a remote task or project goes to its host, with the host's own numbers; null when it is for this
 * computer. Looks at `task` and `project` and the same inside `command` (`execute`).
 */
export function route(cmd: string, args?: Record<string, unknown>): Promise<unknown> | null {
  if (!args || byIndex.size === 0) return null;
  let host: string | undefined;
  const local = (value: Record<string, unknown>) => {
    const out = { ...value };
    if (typeof out.task === "number") {
      const on = taskOn(out.task);
      if (on) [host, out.task] = [on.host, on.id];
    }
    if (typeof out.project === "string") {
      const on = projectOn(out.project);
      if (on) [host, out.project] = [on.host, on.id];
    }
    return out;
  };
  const out = local(args);
  if (out.command && typeof out.command === "object") out.command = local(out.command as Record<string, unknown>);
  // An automation's `input` names its project and task.
  if (out.input && typeof out.input === "object") out.input = local(out.input as Record<string, unknown>);
  if (AUTOMATION.has(cmd) && typeof out.id === "number") {
    const on = taskOn(out.id);
    if (on) [host, out.id] = [on.host, on.id];
  }
  if (!host) return null;
  // Dragging a project before another: only one of the same host means anything there.
  if (typeof out.before === "string") {
    const on = projectOn(out.before);
    out.before = on && on.host === host ? on.id : null;
  }
  const on = host;
  // Images are kept on this computer: the host gets its own copies first, for its agent to read.
  const command = out.command as Record<string, unknown> | undefined;
  const images = (command?.images ?? out.images) as unknown[] | null | undefined;
  const send = (args: Record<string, unknown>) =>
    (images?.length ? invoke<void>("host_put_images", { host: on, images }) : Promise.resolve()).then(() =>
      invoke<unknown>("host_call", { host: on, method: cmd, args }),
    );
  const call = () => (on.startsWith("ssh:") && IN_ORDER.has(cmd) ? afterTheRest(`${on}:${out.task}`, cmd, out, send) : send(out));
  // A task's messages arrive in the order sent: one whose images are still going holds back the next.
  const lane = cmd === "execute" && command?.type === "send_message" ? `${on}:${command.task}` : null;
  let done: Promise<unknown>;
  if (lane) {
    done = (messageLanes.get(lane) ?? Promise.resolve()).catch(() => {}).then(call);
    messageLanes.set(lane, done);
    void done.catch(() => {}).then(() => messageLanes.get(lane) === done && messageLanes.delete(lane));
  } else {
    done = call();
  }
  return done.then((result) => {
    if (RESULT_TASK.has(cmd) && typeof result === "number") return remoteTask(on, result);
    if (cmd === "run_automation" && Array.isArray(result)) return result.map((task: number) => remoteTask(on, task));
    // A task's earlier events, as the ones pushed later: numbered the desktop's way, or the task's view drops them.
    if (cmd === "task_events" && Array.isArray(result)) return numberEvents(on, result as TaskEvent[]);
    if (cmd === "session_history") return historyOn(on, result as SessionHistory);
    if (cmd === "execute" && result && typeof (result as CommandResult).task === "number") {
      return { ...(result as CommandResult), task: remoteTask(on, (result as CommandResult).task!) };
    }
    return result;
  });
}

/** A host's session history with the desktop's project and task numbers, each session naming the host. */
export function historyOn(host: string, history: SessionHistory): SessionHistory {
  const sessions = history.sessions.map((row) => ({
    ...row,
    host,
    project: row.project == null ? null : remoteProject(host, row.project),
    task: row.task == null ? null : remoteTask(host, row.task),
  }));
  return { ...history, sessions };
}

/** A host's task events in the desktop's numbering. */
function numberEvents(host: string, events: TaskEvent[]): TaskEvent[] {
  return events.map((event) => ({ ...event, task: remoteTask(host, event.task) }));
}

/** `attach` for a remote task: its terminal comes through the host's connection. */
export function attachRemote(task: number, agent: number, session: number, channel: Channel<ArrayBuffer | number[]>) {
  const on = taskOn(task);
  if (!on) return null;
  return invoke<void>("host_attach", { host: on.host, task: on.id, agent, session, onData: channel });
}

/** Takes the host's snapshot now: for what the UI just did there and is about to show, such as a task it created. */
export async function syncHost(host: string) {
  setRemote(host, await invoke<Snapshot>("host_call", { host, method: "snapshot", args: null }));
}

async function fetchSnapshot(host: string, changed: () => void) {
  const info = statuses.get(host);
  if (info && host.startsWith("wsl:")) {
    void hostCall<string[]>(host, "wsl_drive_mounts").then((driveMounts) => {
      if (statuses.get(host) === info) {
        info.driveMounts = driveMounts;
        hostsChanged();
      }
    }).catch(() => {});
  }
  try {
    await syncHost(host);
    changed();
  } catch (err) {
    console.error(`${host}: snapshot`, err);
  }
}

/**
 * Follows the hosts: their snapshots (`changed` is then called to merge again), statuses and task events, which
 * reach the rest of the UI as this computer's `task-events` in the UI's numbering.
 */
/** Merges again: set by `followHosts`. */
let remerge = () => {};

export async function followHosts(changed: () => void): Promise<UnlistenFn> {
  remerge = changed;
  // Told by an event while the list below is on its way: that is newer than what the list says.
  const heard = new Set<string>();
  const offs = await Promise.all([
    listen<{ host: string; snapshot: Snapshot }>("host-snapshot", ({ payload }) => {
      hostIndex(payload.host);
      setRemote(payload.host, payload.snapshot);
      changed();
    }),
    listen<{ host: string; status: HostStatus }>("host-status", ({ payload }) => {
      heard.add(payload.host);
      const known = statuses.get(payload.host);
      const name = known?.name ?? payload.host.replace(/^(wsl|ssh):/, "");
      setHostStatus({ id: payload.host, name, mode: known?.mode, status: payload.status });
      if (payload.status.state === "connected") {
        void fetchSnapshot(payload.host, changed);
        connected.forEach((then) => then(payload.host));
      }
      // A removed host's projects go; a failed one's stay, shown as unreachable, until it is back.
      if (payload.status.state === "stopped" && !known) setRemote(payload.host, null);
      changed();
      hostsChanged();
    }),
    listen<{ host: string; events: TaskEvent[] }>("host-task-events", ({ payload }) => {
      void emit("task-events", numberEvents(payload.host, payload.events));
    }),
  ]);
  heard.clear();
  for (const host of await invoke<HostInfo[]>("hosts_list").catch(() => [] as HostInfo[])) {
    const known = heard.has(host.id) ? statuses.get(host.id) : undefined;
    if (known) {
      // The same object: its drive mounts may still be on their way (`fetchSnapshot`).
      Object.assign(known, { name: host.name, mode: host.mode });
      continue;
    }
    setHostStatus(host);
    if (host.status.state === "connected") void fetchSnapshot(host.id, changed);
  }
  hostsChanged();
  return () => offs.forEach((off) => off());
}

/** Whether a remote task may still show up: its host is being connected, or was and its tasks are on their way. */
export function mayAppear(task: number): boolean {
  const host = taskOn(task)?.host;
  const state = host && statuses.get(host)?.status.state;
  // Not heard of yet is on its way too: `followHosts` is asking.
  return !!host && state !== "failed" && state !== "stopped" && !(state === "connected" && remote.has(host));
}

/** The user chose how a server is reached. */
export function setHostMode(host: string, mode: SshMode) {
  const known = statuses.get(host);
  if (known) setHostStatus({ ...known, mode });
  hostsChanged();
}

/** A host was taken off the list: its projects go from the sidebar. */
export function forgetHost(host: string) {
  statuses.delete(host);
  setRemote(host, null);
  hostsChanged();
  remerge();
}

/**
 * A Windows path inside a WSL distro (`\\wsl.localhost\Ubuntu\home\me`, `\\wsl$\…`; either slash) as the distro and
 * its Linux path, the same as `duolo_host::wsl::from_unc`; null for any other path.
 */
export function fromUnc(path: string): { distro: string; linux: string } | null {
  const match = /^[\\/]{2}(wsl\.localhost|wsl\$)[\\/]([^\\/]+)([\\/].*)?$/i.exec(path);
  if (!match) return null;
  const inner = (match[3] ?? "").replace(/\\/g, "/").replace(/\/+$/, "");
  return { distro: match[2], linux: inner || "/" };
}

/** Resolve Windows folders on the target distro, where its mounted drives are known. */
export async function folderOnHost(host: string, path: string): Promise<string> {
  const unc = fromUnc(path);
  if (unc && host.toLowerCase() === `wsl:${unc.distro.toLowerCase()}`) return unc.linux;
  if (host.startsWith("wsl:") && /^[a-z]:[\\/]/i.test(path)) {
    return hostCall<string>(host, "wsl_mounted_folder", { path });
  }
  return path;
}

/** A mount root is a directory boundary, including when the drive is mounted directly on /. */
export function onWindowsDrive(path: string, roots: string[] | undefined): boolean {
  return roots?.some((root) => root === "/" || path === root || path.startsWith(root + "/")) ?? false;
}

/** Forgets every host, for tests. */
export function resetHosts() {
  byIndex.clear();
  remote.clear();
  statuses.clear();
  inOrder.clear();
}
