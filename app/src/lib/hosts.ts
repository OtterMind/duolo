/**
 * Remote hosts in the UI (docs/design/wsl-host.md): a WSL distro's projects and tasks next to this computer's.
 *
 * The rest of the UI keeps using plain task numbers and project ids. A remote task's number is
 * `hostIndex × 2³² + its number on the host` (local ones never get that high), and a remote project's id is
 * `host + SEP + its id`. `route` turns them back for a call to the host, so components don't need to know where a
 * task runs. Without remote hosts nothing here changes a thing: the snapshot is passed on as it came.
 */
import { useEffect, useState } from "react";
import { invoke, Channel } from "@tauri-apps/api/core";
import { emit, listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { Automation, CommandResult, Project, Snapshot, Task, TaskEvent } from "./api";

/** Remote task numbers start here. */
export const REMOTE_BASE = 2 ** 32;
/** Between a remote project's host and its id; a project id never holds it. */
export const SEP = "\u001f";

/** Where a host's connection stands (`duolo_host::hosts::Status`). */
export type HostStatus =
  | { state: "connecting" }
  | { state: "installing" }
  | { state: "connected"; os: string; arch: string; user?: string; workspace?: string }
  | { state: "failed"; error: { code: string; params: Record<string, string>; message: string } }
  | { state: "stopped" };

export interface HostInfo {
  id: string;
  name: string;
  kind?: "wsl" | "remote" | "relay" | "command";
  url?: string;
  hasToken?: boolean;
  generation?: number;
  status: HostStatus;
  driveMounts?: string[];
}

function statusRank(status: HostStatus): number {
  switch (status.state) {
    case "connecting":
      return 0;
    case "installing":
      return 1;
    case "connected":
      return 2;
    case "failed":
      return 3;
    case "stopped":
      return 4;
  }
}

/** Whether local Finder / Explorer and local OS terminal windows can open a folder on `host`. */
export function canRevealLocally(host?: string): boolean {
  return !host || host.startsWith("wsl:");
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

/** A host's snapshot in the UI's numbering. Its own dispatch bot project stays internal to that host. */
export function remap(host: string, snapshot: Snapshot): Project[] {
  return snapshot.projects
    .filter((project) => project.id !== snapshot.botProject)
    .map((project) => ({
      ...project,
      id: remoteProject(host, project.id),
      host,
      tasks: project.tasks.map(
        (task): Task => ({
          ...task,
          id: remoteTask(host, task.id),
          host,
          forkedFrom: task.forkedFrom == null ? null : remoteTask(host, task.forkedFrom),
          automation: task.automation == null ? null : remoteTask(host, task.automation),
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

const remote = new Map<
  string,
  {
    projects: Project[];
    automations: Automation[];
    automationsProject: string | null;
    running: number;
    needsInput: number;
  }
>();
const statuses = new Map<string, HostInfo>();

/** Whether `project` is the scratch folder for standalone (no-project) automations on this computer or a remote host. */
export function isAutomationsProject(snap: Snapshot, project: string | null | undefined): boolean {
  if (!project) return false;
  if (project === snap.automationsProject) return true;
  for (const host of remote.values()) {
    if (host.automationsProject === project) return true;
  }
  return false;
}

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
      automationsProject: snapshot.automationsProject ? remoteProject(host, snapshot.automationsProject) : null,
      running: snapshot.running,
      needsInput: snapshot.needsInput,
    });
  } else {
    remote.delete(host);
  }
}

/** Records a host's status (as `host-status` tells it), ignoring out-of-order stale snapshots. */
export function setHostStatus(info: HostInfo) {
  const existing = statuses.get(info.id);
  if (existing && info.generation != null && existing.generation != null) {
    if (info.generation < existing.generation) return;
    if (info.generation === existing.generation && statusRank(info.status) < statusRank(existing.status)) return;
  }
  statuses.set(info.id, {
    ...existing,
    ...info,
    driveMounts: info.driveMounts ?? existing?.driveMounts,
  });
  hostIndex(info.id);
}

export function hosts(): HostInfo[] {
  return [...statuses.values()];
}

const watchers = new Set<() => void>();
const disconnectWatchers = new Set<(host: string, removed: boolean) => void>();

function hostsChanged() {
  watchers.forEach((watch) => watch());
}

function notifyDisconnect(host: string, removed: boolean) {
  disconnectWatchers.forEach((watch) => watch(host, removed));
}

/** Subscribes to host connection drops / reconnect resets (`removed = false`) and removals (`removed = true`). */
export function onHostDisconnect(watch: (host: string, removed: boolean) => void): () => void {
  disconnectWatchers.add(watch);
  return () => void disconnectWatchers.delete(watch);
}

let initialHostsReady: Promise<void> = Promise.resolve();

/**
 * Waits briefly during app boot for any configured hosts still in `"connecting"` or `"installing"` to settle (and
 * load their initial snapshot), so remote-only desktops do not prematurely flash Onboarding or overwrite saved layouts.
 */
export async function waitForInitialHosts(timeoutMs = 1500): Promise<void> {
  await initialHostsReady;
  const pending = () =>
    [...statuses.values()].some(
      (h) =>
        h.status.state === "connecting" ||
        h.status.state === "installing" ||
        (h.status.state === "connected" && !remote.has(h.id)),
    );
  if (!pending()) return;
  await new Promise<void>((resolve) => {
    const timer = globalThis.setTimeout(() => done(), timeoutMs);
    const check = () => {
      if (!pending()) done();
    };
    const done = () => {
      globalThis.clearTimeout(timer);
      watchers.delete(check);
      resolve();
    };
    watchers.add(check);
    check();
  });
}

/** Calls `watch` whenever a host is added or its status changes; returns how to stop. */
export function watchHosts(watch: () => void): () => void {
  watchers.add(watch);
  watch();
  return () => void watchers.delete(watch);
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
  const call = () =>
    (images?.length ? invoke<void>("host_put_images", { host: on, images }) : Promise.resolve()).then(() =>
      invoke<unknown>("host_call", { host: on, method: cmd, args: out }),
    );
  // A task's messages arrive in the order sent: one whose images are still going holds back the next.
  const laneTask =
    cmd === "execute" && command?.type === "send_message"
      ? command.task
      : cmd === "send_chat_context"
        ? out.task
        : null;
  const lane = laneTask != null ? `${on}:${laneTask}` : null;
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
    if (cmd === "execute" && result && typeof (result as CommandResult).task === "number") {
      return { ...(result as CommandResult), task: remoteTask(on, (result as CommandResult).task!) };
    }
    return result;
  });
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
    hostsChanged();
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
  let markLoaded = () => {};
  initialHostsReady = new Promise<void>((resolve) => {
    markLoaded = resolve;
  });
  try {
    const offs = await Promise.all([
      listen<{ host: string; snapshot: Snapshot }>("host-snapshot", ({ payload }) => {
        hostIndex(payload.host);
        setRemote(payload.host, payload.snapshot);
        changed();
      }),
      listen<{
        host: string;
        name?: string;
        kind?: HostInfo["kind"];
        url?: string;
        hasToken?: boolean;
        generation?: number;
        status: HostStatus;
      }>("host-status", ({ payload }) => {
        const known = statuses.get(payload.host);
        const prevGeneration = known?.generation;
        const prevState = known?.status.state;
        setHostStatus({
          id: payload.host,
          name: payload.name ?? known?.name ?? payload.host,
          kind: payload.kind ?? known?.kind,
          url: payload.url ?? known?.url,
          hasToken: payload.hasToken ?? known?.hasToken,
          generation: payload.generation ?? known?.generation,
          status: payload.status,
        });
        if (
          payload.status.state !== "connected" ||
          (prevState === "connected" && payload.generation != null && payload.generation !== prevGeneration)
        ) {
          notifyDisconnect(payload.host, false);
        }
        if (payload.status.state === "connected") void fetchSnapshot(payload.host, changed);
        // A removed host's projects go; a failed one's stay, shown as unreachable, until it is back.
        if (payload.status.state === "stopped" && !known) setRemote(payload.host, null);
        changed();
        hostsChanged();
      }),
      listen<{ host: string; events: TaskEvent[] }>("host-task-events", ({ payload }) => {
        void emit("task-events", numberEvents(payload.host, payload.events));
      }),
    ]);
    for (const host of await invoke<HostInfo[]>("hosts_list").catch(() => [] as HostInfo[])) {
      setHostStatus(host);
      if (host.status.state === "connected") void fetchSnapshot(host.id, changed);
    }
    hostsChanged();
    return () => offs.forEach((off) => off());
  } finally {
    markLoaded();
  }
}

/** Reloads the configured hosts list from the backend (for example right after adding or editing a remote server). */
export async function refreshHosts(): Promise<void> {
  for (const host of await invoke<HostInfo[]>("hosts_list").catch(() => [] as HostInfo[])) {
    const wasConnected = statuses.get(host.id)?.status.state === "connected";
    setHostStatus(host);
    if (!wasConnected && statuses.get(host.id)?.status.state === "connected") {
      void fetchSnapshot(host.id, remerge);
    }
  }
  hostsChanged();
  remerge();
}

/** A host was taken off the list: its projects go from the sidebar. */
export function forgetHost(host: string) {
  statuses.delete(host);
  setRemote(host, null);
  notifyDisconnect(host, true);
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
  initialHostsReady = Promise.resolve();
}
