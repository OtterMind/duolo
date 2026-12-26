import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { afterEach, expect, it, vi } from "vitest";

import "../styles.css";
import { App } from "../App";
import type { Snapshot, Task } from "../lib/api";
import { remoteTask, resetHosts, type HostInfo, type HostStatus } from "../lib/hosts";
import { loadLayout, saveLayout } from "../lib/layout";
import { isMac } from "../lib/platform";
import { markAccessSeen } from "../lib/systemAccess";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;

afterEach(async () => {
  if (root) {
    const current = root;
    root = null;
    await act(async () => current.unmount());
  }
  document.body.innerHTML = "";
  document.documentElement.classList.remove("mac", "pc");
  localStorage.clear();
  clearMocks();
  resetHosts();
});

function makeTask(id: number, title: string, status: "idle" | "needs_input" = "idle"): Task {
  return {
    id,
    title,
    prompt: title,
    untitled: false,
    branch: `feat/task-${id}`,
    base: "main",
    worktree: `/tmp/wt-${id}`,
    createdAt: 100 + id,
    agents: [
      {
        id: 0,
        kind: "writer",
        name: "Writer",
        role: "writer",
        status,
        session: null,
        surface: "terminal",
        chat: false,
        draft: null,
        setup: false,
        setupPending: false,
        earlyExit: null,
        error: null,
      },
    ],
    reviewer: { name: "Reader", kind: "reader" },
    repo: "",
    canSelfReview: false,
    reviewingSince: null,
    reviewingBase: null,
    reviewProgress: [],
    reviewPreview: [],
    review: null,
    earlierReviews: [],
    state: status === "needs_input" ? "needs_you" : "written",
    resumable: [],
    forkedFrom: null,
    automation: null,
    issue: null,
    permission: "own",
    inPlace: true,
    grants: {},
    diff: null,
    plan: null,
    last: "",
    waiting: null,
    freshSession: null,
    accountNote: null,
    account: null,
    modelNote: null,
  };
}

function mockApp(tasks: Task[], servers: HostInfo[] = [], theirs: Task[] = []) {
  mockWindows("main");
  markAccessSeen("intro");
  const snap: Snapshot = {
    projects: [{ id: "shop", name: "shop", root: "/shop", setup: null, tasks }],
    running: 0,
    needsInput: tasks.filter((t) => t.state === "needs_you").length,
    projectsByRecent: false,
    automations: [],
    automationsProject: null,
    bot: null,
    botProject: null,
    dispatch: false,
    plans: [],
    botAsk: null,
  };
  mockIPC(
    (cmd) => {
      if (cmd === "snapshot") return snap;
      if (cmd === "take_open_request") return null;
      if (cmd === "next_desktop_prompt") return null;
      if (cmd === "hosts_list") return servers;
      if (cmd === "host_call") {
        return { ...snap, projects: [{ id: "far", name: "far", root: "/far", setup: null, tasks: theirs }] };
      }
      if (cmd === "plugins") return { plugins: [] };
      if (cmd === "account_plugins") return { tokens: false, usage: false };
      if (cmd === "agent_defaults") return { writer: "writer", reviewer: "reader", permission: "own", surface: "terminal" };
      if (cmd === "task_toolbar") return { hidden: [], order: [] };
      if (cmd === "bot_home") return { patrols: [], recent: [] };
      if (cmd === "system_locale") return "en";
      if (cmd === "settings" || cmd === "launch_settings") {
        return { permission: "own", agentPermissions: {}, agentArgs: {}, agentEnv: {} };
      }
      if (cmd === "environment") return [{ kind: "agent", id: "writer", name: "Writer", ok: true, detail: "" }];
      return [];
    },
    { shouldMockEvents: true },
  );
}

function shortcutEvent(code: string) {
  return new KeyboardEvent("keydown", {
    key: code.replace("Key", "").toLowerCase(),
    code,
    metaKey: isMac,
    ctrlKey: !isMac,
    shiftKey: !isMac,
    bubbles: true,
    cancelable: true,
  });
}

it("toggles the sidebar via button and Cmd/Ctrl+Shift+B, persists state, and auto-expands on search", async () => {
  mockApp([makeTask(1, "First task", "needs_input")]);
  const host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 1200px; height: 700px;";
  root = createRoot(host);
  await act(async () => root!.render(<App />));
  await vi.waitFor(() => expect(document.querySelector(".sidebar")).not.toBeNull());

  const sidebar = () => document.querySelector<HTMLElement>(".sidebar")!;
  const collapseBtn = () => document.querySelector<HTMLButtonElement>(".sidebar .sidebar-collapse")!;
  const expandBtn = () => document.querySelector<HTMLButtonElement>(".sidebar-toggle");

  expect(getComputedStyle(sidebar()).display).not.toBe("none");
  expect(collapseBtn().getAttribute("aria-expanded")).toBe("true");
  expect(expandBtn()).toBeNull();

  // Collapse via the button inside the sidebar header.
  await act(async () => collapseBtn().click());
  expect(getComputedStyle(sidebar()).display).toBe("none");
  expect(expandBtn()?.getAttribute("aria-expanded")).toBe("false");
  expect(expandBtn()?.querySelector(".sidebar-toggle-dot")).not.toBeNull();
  expect(localStorage.getItem("duolo.sidebarCollapsed")).toBe("1");

  // Re-expand via keyboard shortcut.
  await act(async () => {
    window.dispatchEvent(shortcutEvent("KeyB"));
  });
  expect(getComputedStyle(sidebar()).display).not.toBe("none");
  expect(expandBtn()).toBeNull();
  expect(localStorage.getItem("duolo.sidebarCollapsed")).toBe("0");

  // Collapse again via shortcut, then press ⌘K: sidebar should re-open and focus search.
  await act(async () => {
    window.dispatchEvent(shortcutEvent("KeyB"));
  });
  expect(getComputedStyle(sidebar()).display).toBe("none");

  await act(async () => {
    window.dispatchEvent(shortcutEvent("KeyK"));
  });
  expect(getComputedStyle(sidebar()).display).not.toBe("none");
  await vi.waitFor(() => expect(document.activeElement).toBe(document.querySelector(".search-box input")));
});

it("clears macOS traffic lights when collapsed and only pads the top-left pane in split view", async () => {
  document.documentElement.classList.add("mac");
  localStorage.setItem("duolo.sidebarCollapsed", "1");
  localStorage.setItem("duolo.layout", JSON.stringify({ task: 1, grid: [1, 2], ratio: 0.5, sizes: null }));
  mockApp([makeTask(1, "Left task"), makeTask(2, "Right task")]);

  const host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 1200px; height: 700px;";
  root = createRoot(host);
  await act(async () => root!.render(<App />));
  await vi.waitFor(() => expect(document.querySelectorAll(".pane .topbar")).toHaveLength(2));

  const toggle = document.querySelector<HTMLButtonElement>(".sidebar-toggle")!;
  const [leftTopbar, rightTopbar] = [...document.querySelectorAll<HTMLElement>(".pane .topbar")];

  // Traffic lights end at x = 66px; toggle sits at 78px and top-left topbar clears both.
  expect(parseFloat(getComputedStyle(toggle).left)).toBe(78);
  expect(parseFloat(getComputedStyle(leftTopbar).paddingLeft)).toBe(112);
  // The right split pane keeps normal topbar padding.
  expect(parseFloat(getComputedStyle(rightTopbar).paddingLeft)).toBe(18);

  // Expanding restores normal padding on the top-left topbar as well.
  await act(async () => toggle.click());
  expect(parseFloat(getComputedStyle(leftTopbar).paddingLeft)).toBe(18);
});

it("opens this computer's latest task when the server of the last one can't be reached, or lost it", async () => {
  const connected: HostStatus = { state: "connected", os: "linux", arch: "x86_64" };
  const error = { code: "sshUnreachable", params: { host: "box", detail: "" }, message: "" };
  const start = async (status: HostStatus, theirs: Task[]) => {
    const last = remoteTask("ssh:box", 7);
    saveLayout({ task: last, grid: [], ratio: 0.5, sizes: null });
    mockApp([makeTask(1, "Older"), makeTask(2, "Latest")], [{ id: "ssh:box", name: "box", status: { state: "connecting" } }], theirs);
    const host = document.body.appendChild(document.createElement("div"));
    host.style.cssText = "width: 1200px; height: 700px;";
    root = createRoot(host);
    await act(async () => root!.render(<App />));
    await vi.waitFor(() => expect(document.querySelector(".sidebar")).not.toBeNull());
    // Still connecting: nothing is opened over it.
    await act(async () => new Promise((done) => setTimeout(done, 100)));
    expect(loadLayout().task).toBe(last);
    expect(document.querySelector('[data-part="terminal"]')).toBeNull();
    expect(document.querySelector(".side-host")?.textContent).toBe("boxConnecting…");
    await act(async () => emit("host-status", { host: "ssh:box", status }));
    await act(async () => new Promise((done) => setTimeout(done, 100)));
    const opened = loadLayout().task;
    const shown = document.querySelector('[data-part="terminal"]') !== null;
    // A server that can't be reached is told of, not left out; once connected its projects stand there instead.
    expect(document.querySelectorAll(".side-host.is-failed")).toHaveLength(status.state === "failed" ? 1 : 0);
    expect(document.querySelectorAll(".side-host")).toHaveLength(status.state === "failed" ? 1 : 0);
    await act(async () => root!.unmount());
    root = null;
    document.body.innerHTML = "";
    resetHosts();
    return { opened, shown, last };
  };
  const back = await start(connected, [makeTask(7, "Far")]);
  expect(back).toEqual({ opened: back.last, shown: true, last: back.last });
  expect(await start({ state: "failed", error }, [])).toMatchObject({ opened: 2, shown: true });
  expect(await start(connected, [makeTask(8, "Another")])).toMatchObject({ shown: true });
});
