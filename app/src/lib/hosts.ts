/**
 * Remote hosts in the UI (docs/design/wsl-host.md): a WSL distro's projects and tasks next to this computer's.
 *
 * The rest of the UI keeps using plain task numbers and project ids. A remote task's number is
 * `hostIndex × 2³² + its number on the host` (local ones never get that high), and a remote project's id is
 * `host + SEP + its id`. `route` turns them back for a call to the host, so components don't need to know where a
 * task runs. Without remote hosts nothing here changes a thing: the snapshot is passed on as it came.
 */
import { invoke, Channel } from "@tauri-apps/api/core";
import { emit, listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { CommandResult, Project, Snapshot, Task, TaskEvent } from "./api";

/** Remote task numbers start here. */
export const REMOTE_BASE = 2 ** 32;
/** Between a remote project's host and its id; a project id never holds it. */
export const SEP = "\u001f";

/** Where a host's connection stands (`duolo_host::hosts::Status`). */
export type HostStatus =
  | { state: "connecting" }
  | { state: "connected"; os: string; arch: string }
  | { state: "failed"; error: { code: string; params: Record<string, string>; message: string } }
  | { state: "stopped" };

export interface HostInfo {
  id: string;
  name: string;
  status: HostStatus;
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

const remote = new Map<string, { projects: Project[]; running: number; needsInput: number }>();
const statuses = new Map<string, HostInfo>();

/** This computer's snapshot with every connected host's projects after its own. The same object without hosts. */
export function merge(local: Snapshot): Snapshot {
  if (remote.size === 0) return local;
  const merged = { ...local, projects: [...local.projects] };
  for (const host of remote.values()) {
    merged.projects.push(...host.projects);
    merged.running += host.running;
    merged.needsInput += host.needsInput;
  }
  return merged;
}

export function setRemote(host: string, snapshot: Snapshot | null) {
  if (snapshot) {
    remote.set(host, { projects: remap(host, snapshot), running: snapshot.running, needsInput: snapshot.needsInput });
  } else {
    remote.delete(host);
  }
}

export function hosts(): HostInfo[] {
  return [...statuses.values()];
}

const RESULT_TASK = new Set(["fork_task"]);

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
  if (!host) return null;
  const on = host;
  return invoke<unknown>("host_call", { host: on, method: cmd, args: out }).then((result) => {
    if (RESULT_TASK.has(cmd) && typeof result === "number") return remoteTask(on, result);
    if (cmd === "execute" && result && typeof (result as CommandResult).task === "number") {
      return { ...(result as CommandResult), task: remoteTask(on, (result as CommandResult).task!) };
    }
    return result;
  });
}

/** `attach` for a remote task: its terminal comes through the host's connection. */
export function attachRemote(task: number, agent: number, session: number, channel: Channel<ArrayBuffer | number[]>) {
  const on = taskOn(task);
  if (!on) return null;
  return invoke<void>("host_attach", { host: on.host, task: on.id, agent, session, onData: channel });
}

async function fetchSnapshot(host: string, changed: () => void) {
  try {
    setRemote(host, await invoke<Snapshot>("host_call", { host, method: "snapshot", args: null }));
    changed();
  } catch (err) {
    console.error(`${host}: snapshot`, err);
  }
}

/**
 * Follows the hosts: their snapshots (`changed` is then called to merge again), statuses and task events, which
 * reach the rest of the UI as this computer's `task-events` in the UI's numbering.
 */
export async function followHosts(changed: () => void): Promise<UnlistenFn> {
  const offs = await Promise.all([
    listen<{ host: string; snapshot: Snapshot }>("host-snapshot", ({ payload }) => {
      hostIndex(payload.host);
      setRemote(payload.host, payload.snapshot);
      changed();
    }),
    listen<{ host: string; status: HostStatus }>("host-status", ({ payload }) => {
      const known = statuses.get(payload.host);
      statuses.set(payload.host, { id: payload.host, name: known?.name ?? payload.host, status: payload.status });
      hostIndex(payload.host);
      if (payload.status.state === "connected") void fetchSnapshot(payload.host, changed);
      // A removed host's projects go; a failed one's stay, shown as unreachable, until it is back.
      if (payload.status.state === "stopped" && !known) setRemote(payload.host, null);
      changed();
    }),
    listen<{ host: string; events: TaskEvent[] }>("host-task-events", ({ payload }) => {
      const events = payload.events.map((event) => ({ ...event, task: remoteTask(payload.host, event.task) }));
      void emit("task-events", events);
    }),
  ]);
  for (const host of await invoke<HostInfo[]>("hosts_list").catch(() => [] as HostInfo[])) {
    statuses.set(host.id, host);
    hostIndex(host.id);
    if (host.status.state === "connected") void fetchSnapshot(host.id, changed);
  }
  return () => offs.forEach((off) => off());
}

/** Forgets every host, for tests. */
export function resetHosts() {
  byIndex.clear();
  remote.clear();
  statuses.clear();
}
