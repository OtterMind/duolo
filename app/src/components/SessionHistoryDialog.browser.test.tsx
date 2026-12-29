import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { afterEach, expect, it, vi } from "vitest";

import "../styles.css";
import { App } from "../App";
import { SessionHistoryDialog, VIEW_KEY } from "./SessionHistoryDialog";
import { resetHosts } from "../lib/hosts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const project = { id: "shop", root: "/shop", name: "Shop", tasks: [], setup: null };
let root: Root;
afterEach(async () => {
  act(() => root.unmount());
  await new Promise((r) => setTimeout(r, 0));
  document.body.innerHTML = "";
  resetHosts();
  clearMocks();
});

const other = { id: "docs", root: "/docs", name: "Docs", tasks: [], setup: null };
const row = (id: string, extra: Record<string, unknown> = {}) => ({
  id, title: id, updated: 1700000000, created: 1690000000, empty: false, log: null, kind: "writer", folder: "/shop",
  project: "shop", inside: "", repo: null, task: null, ...extra,
});

async function render(from: string | null = "shop") {
  const onImported = vi.fn().mockResolvedValue(undefined);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(
    <SessionHistoryDialog project={from} projects={[project, other]} onClose={vi.fn()} onImported={onImported} />,
  ));
  await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
  return onImported;
}

const type = (input: HTMLInputElement, text: string) => act(() => {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
  input.dispatchEvent(new Event("input", { bubbles: true }));
});
const rows = () => [...document.querySelectorAll<HTMLElement>(".history-row")];
/** Clicks like a mouse does. A made-up press moves no focus: done here as a real one does on what can't take it. */
const pick = (el: HTMLElement) => act(() => {
  if (el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }))) {
    (document.activeElement as HTMLElement | null)?.blur();
  }
  el.click();
});
/** A key pressed wherever the focus is. */
const press = (key: string) =>
  (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
const button = (text: string) =>
  [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text || b.title === text)!;

afterEach(() => localStorage.removeItem(VIEW_KEY));

it("reads each agent on its own, searches past the first page and resumes in the session's folder", async () => {
  const imported = vi.fn();
  const asked: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "history_agents") return [["writer", "Writer"], ["reader", "Reader"], ["broken", "Broken"]];
    if (cmd === "session_history") {
      asked.push(args);
      const { kind } = args as { kind: string };
      if (kind === "broken") throw new Error("unreadable");
      if (kind === "reader") return { sessions: [row("read-1", { kind: "reader", title: "Read invoices" })], more: false };
      return {
        sessions: Array.from({ length: 80 }, (_, i) =>
          row("session-" + i, { title: "Fix checkout " + i, folder: "/shop/api", inside: "api", repo: "/shop/api" })),
        more: false,
      };
    }
    if (cmd === "import_session") {
      imported(args);
      return 23;
    }
  });
  const onImported = await render();
  expect(asked).toEqual(["writer", "reader", "broken"].map((kind) => ({ project: "shop", kind, all: false })));
  expect(rows()).toHaveLength(50);
  expect(document.body.textContent).toContain("Couldn’t read sessions from Broken.");
  expect(rows().find((r) => r.textContent?.includes("Fix checkout"))!.textContent).toContain("api");
  type(document.querySelector<HTMLInputElement>("input[type=search]")!, "SESSION-78");
  expect(rows()).toHaveLength(1);
  const resume = document.querySelector<HTMLButtonElement>(".primary")!;
  expect(resume.disabled).toBe(true);
  act(() => rows()[0].click());
  expect(document.querySelector(".history-note")!.textContent).toContain("/shop/api");
  await act(async () => resume.click());
  expect(imported).toHaveBeenCalledWith({ project: "shop", folder: "/shop/api", kind: "writer", session: "session-78" });
  expect(onImported).toHaveBeenCalledWith(23);
});

it("lists every folder, adds a project for a session outside them and opens the task already resuming one", async () => {
  const imported = vi.fn();
  mockIPC((cmd, args) => {
    if (cmd === "history_agents") return [["writer", "Writer"]];
    if (cmd === "session_history") {
      expect(args).toEqual({ project: null, kind: "writer", all: false });
      return {
        sessions: [
          row("done", { project: "docs", folder: "/docs", task: 7, title: "Write guide" }),
          row("loose", { project: null, folder: "/work/scratch", title: "Try a script", updated: 1600000000 }),
          row("blank", { empty: true, updated: 1500000000 }),
        ],
        more: false,
      };
    }
    if (cmd === "import_session") {
      imported(args);
      return 31;
    }
  });
  const onImported = await render(null);
  expect(rows()).toHaveLength(2);
  expect(rows()[0].textContent).toContain("Docs");
  expect(rows()[0].textContent).toContain("Imported");
  expect(rows()[1].textContent).toContain("New project");
  pick(rows()[0]);
  expect(document.querySelector<HTMLButtonElement>(".primary")!.textContent).toBe("Open task");
  // The keyboard stays in the dialog after a click: Enter resumes the selected one, as clicking does.
  await act(async () => press("Enter"));
  expect(onImported).toHaveBeenCalledWith(7);

  // Opened again: the dialog waits to be closed once it resumed one.
  act(() => root.unmount());
  const again = await render(null);
  act(() => rows()[1].click());
  expect(document.querySelector(".history-note")!.textContent).toContain("/work/scratch");
  const add = document.querySelector<HTMLButtonElement>(".primary")!;
  expect(add.textContent).toBe("Add project and resume");
  await act(async () => add.click());
  expect(imported).toHaveBeenCalledWith({ project: null, folder: "/work/scratch", kind: "writer", session: "loose" });
  expect(again).toHaveBeenCalledWith(31);
});

it("keeps view options: empty sessions, agents, sort and groups", async () => {
  mockIPC((cmd, args) => {
    if (cmd === "history_agents") return [["writer", "Writer"], ["reader", "Reader"]];
    if (cmd === "session_history") {
      const { kind } = args as { kind: string };
      return {
        sessions: [
          row("w-1", { kind, title: "Newer", updated: 1700000500, created: 1600000000 }),
          row("w-2", { kind, title: "Older", updated: 1700000000, created: 1650000000, folder: "/shop/web", inside: "web" }),
          row("w-3", { kind, title: "Blank", empty: true }),
        ],
        more: false,
      };
    }
  });
  await render();
  const titles = () => rows().map((r) => r.querySelector(".ellipsis")!.textContent);
  // Both agents answered with the same rows, kept apart by agent.
  expect(titles()).toEqual(["Newer", "Newer", "Older", "Older"]);
  await act(async () => button("View options").click());
  const box = (label: string) =>
    [...document.querySelectorAll<HTMLLabelElement>(".history-view-row")].find((l) => l.textContent?.includes(label))!
      .querySelector<HTMLInputElement | HTMLSelectElement>("input, select")!;
  await act(async () => (box("Reader") as HTMLInputElement).click());
  expect(titles()).toEqual(["Newer", "Older"]);
  await act(async () => (box("Hide empty") as HTMLInputElement).click());
  expect(titles()).toEqual(["Newer", "Older", "Blank"]);
  const sort = box("Sort by") as HTMLSelectElement;
  await act(async () => {
    sort.value = "created";
    sort.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(titles()).toEqual(["Blank", "Older", "Newer"]);
  const group = box("Group by") as HTMLSelectElement;
  await act(async () => {
    group.value = "folder";
    group.dispatchEvent(new Event("change", { bubbles: true }));
  });
  // A group stays where its newest session is; the project folder itself is named by its path.
  expect([...document.querySelectorAll(".history-group")].map((h) => h.textContent)).toEqual(["/shop", "web"]);
  expect(titles()).toEqual(["Blank", "Newer", "Older"]);
  expect(JSON.parse(localStorage.getItem(VIEW_KEY)!)).toEqual({ hidden: ["reader"], sort: "created", group: "folder", hideEmpty: false });
  await act(async () => button("Reset view").click());
  expect(JSON.parse(localStorage.getItem(VIEW_KEY)!)).toEqual({ hidden: [], sort: "updated", group: "none", hideEmpty: true });
});

it("loads every session when asked, copies the resume command and shows a session's latest turns", async () => {
  const asked: unknown[] = [];
  let commandsAsked = 0;
  const copied = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined);
  mockIPC((cmd, args) => {
    if (cmd === "history_agents") return [["writer", "Writer"]];
    if (cmd === "session_history") {
      asked.push(args);
      return { sessions: [row("s-1", { title: "Fix login", log: "/logs/s-1.jsonl" })], more: !(args as { all: boolean }).all };
    }
    if (cmd === "resume_command") {
      commandsAsked += 1;
      return "cd /shop && writer --resume s-1";
    }
    if (cmd === "session_preview") return [{ user: true, text: "Fix login" }, { user: false, text: "Done." }];
  });
  await render();
  await act(async () => button("Load all sessions").click());
  expect(asked.map((a) => (a as { all: boolean }).all)).toEqual([false, true]);
  expect(document.body.textContent).not.toContain("Load all sessions");

  // The command is fetched when the session is picked, so copying writes it in the click itself.
  await act(async () => rows()[0].click());
  expect(commandsAsked).toBe(1);
  expect(document.querySelector<HTMLButtonElement>(".dialog-actions [aria-label='Copy resume command']")!.disabled).toBe(false);
  act(() => document.querySelector<HTMLButtonElement>(".dialog-actions [aria-label='Copy resume command']")!.click());
  expect(copied).toHaveBeenCalledWith("cd /shop && writer --resume s-1");
  await act(async () => {});
  copied.mockClear();
  await act(async () => button("Session actions").click());
  const item = [...document.querySelectorAll<HTMLButtonElement>(".context-menu button")];
  expect(item.map((b) => b.textContent)).toEqual(expect.arrayContaining(["Copy resume command", "Copy session ID", "Copy log path"]));
  act(() => item.find((b) => b.textContent === "Copy resume command")!.click());
  expect(copied).toHaveBeenCalledWith("cd /shop && writer --resume s-1");
  expect(commandsAsked).toBe(1);
  await act(async () => {});

  await act(async () => button("Details").click());
  await vi.waitFor(() => expect(document.querySelectorAll(".history-turn")).toHaveLength(2));
  expect(document.querySelector(".history-details")!.textContent).toContain("/logs/s-1.jsonl");
  expect(document.querySelector(".history-turn.is-user")!.textContent).toContain("Fix login");
  copied.mockRestore();
});

it("doesn't put a worktree kept elsewhere inside the project's folder", async () => {
  mockIPC((cmd) => {
    if (cmd === "history_agents") return [["writer", "Writer"]];
    if (cmd !== "session_history") return;
    return { sessions: [row("tax", { title: "Fix tax", folder: "/trees/tax", inside: "/trees/tax" })], more: false };
  });
  await render(null);
  expect(rows()[0].textContent).toContain("Shop · /trees/tax");
});

it("ignores the answer for a scope left before it came", async () => {
  let finish!: (result: unknown) => void;
  mockIPC((cmd, args) => {
    if (cmd === "history_agents") return [["writer", "Writer"]];
    if (cmd !== "session_history") return;
    if ((args as { project: string | null }).project === "shop") return new Promise((resolve) => { finish = resolve; });
    return { sessions: [row("all-1", { title: "Read invoices" })], more: false };
  });
  await render();
  await act(async () => button("All folders").click());
  await act(async () => finish({ sessions: [row("stale", { title: "Stale" })], more: false }));
  expect(document.body.textContent).toContain("Read invoices");
  expect(document.body.textContent).not.toContain("Stale");
});

it("waits for a delayed remote host-snapshot before opening an imported task", async () => {
  mockWindows("main");
  const baseSnapshot = (tasks: unknown[]) => ({
    projects: [{ id: "shop", root: "/shop", name: "Shop", tasks, setup: null }],
    projectsByRecent: false,
    automations: [],
    automationsProject: null,
    bot: null,
    dispatch: false,
    botProject: null,
    plans: [],
    botAsk: null,
    running: 0,
    needsInput: 0,
  });
  const importedTask = {
    id: 23,
    title: "Imported remote fix",
    prompt: "",
    untitled: false,
    branch: "",
    base: "",
    worktree: "/shop",
    createdAt: 1700000000,
    agents: [
      {
        id: 0,
        kind: "writer",
        name: "Writer",
        role: "writer",
        status: "exited",
        statusSince: 0,
        session: null,
        sessionId: "s-remote",
        surface: "terminal",
        canChat: false,
        canTerminal: true,
        launched: true,
        account: "",
      },
    ],
    reviewer: { name: "Reader", kind: "reader" },
    repo: "",
    canSelfReview: false,
    reviewingSince: null,
    reviewingBase: null,
    reviewProgress: null,
    reviewPreview: [],
    state: "ended",
    resumable: [],
    forkedFrom: null,
    automation: null,
    issue: null,
    permission: "own",
    inPlace: true,
    plan: null,
    diff: null,
    last: "",
    waiting: "",
  };
  let remoteSnapCalls = 0;
  mockIPC((cmd, args) => {
    if (cmd === "snapshot") return { ...baseSnapshot([]), projects: [] };
    if (cmd === "hosts_list") {
      return [{ id: "wsl:Ubuntu", name: "Ubuntu", status: { state: "connected", os: "linux", arch: "x86_64" } }];
    }
    if (cmd === "host_call") {
      const { method } = args as { host: string; method: string };
      if (method === "snapshot") {
        remoteSnapCalls += 1;
        return baseSnapshot([]);
      }
      if (method === "wsl_drive_mounts") return [];
      if (method === "history_agents") return [["writer", "Writer"]];
      if (method === "session_history") {
        return { sessions: [row("s-remote", { title: "Imported remote fix" })], more: false };
      }
      if (method === "import_session") return 23;
      if (method === "task_events") return [];
      if (method === "start_agent") return 1;
      if (method === "task_actions") return [];
      return null;
    }
    if (cmd === "plugins") return { plugins: [] };
    if (cmd === "account_plugins") return { tokens: false, usage: false };
    if (cmd === "agent_defaults") return { writer: "writer", reviewer: "reader", permission: "own", surface: "terminal" };
    if (cmd === "task_toolbar") return { hidden: [], order: [] };
    if (cmd === "bot_home") return { patrols: [], recent: [] };
    if (cmd === "system_locale") return "en";
    if (cmd === "settings" || cmd === "launch_settings") return { permission: "own", agentPermissions: {}, agentArgs: {}, agentEnv: {} };
    return [];
  }, { shouldMockEvents: true });

  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<App />));
  await vi.waitFor(() => expect(document.querySelector("[data-project-head]")).not.toBeNull());
  // Open project menu -> Import past session.
  const more = document.querySelector<HTMLButtonElement>("[data-project-head] .project-grid")!;
  await act(async () => more.click());
  const item = [...document.querySelectorAll<HTMLButtonElement>(".context-menu button")].find((b) =>
    b.textContent?.includes("Import"),
  )!;
  await act(async () => item.click());
  await vi.waitFor(() => expect(document.querySelector(".history-row")).not.toBeNull());
  await act(async () => document.querySelector<HTMLElement>(".history-row")!.click());
  const callsBefore = remoteSnapCalls;
  await act(async () => document.querySelector<HTMLButtonElement>(".session-history .primary")!.click());

  expect(remoteSnapCalls).toBeGreaterThan(callsBefore);
  expect(document.querySelector(".session-history")).toBeNull();
  // Task wasn't in the snapshot yet; delivering host-snapshot later opens it.
  expect(document.querySelector(".topbar-title")).toBeNull();
  await act(async () => {
    await emit("host-snapshot", { host: "wsl:Ubuntu", snapshot: baseSnapshot([importedTask]) });
  });
  await vi.waitFor(() => expect(document.querySelector(".topbar-title")?.textContent).toBe("Imported remote fix"));
});

it("keeps the keyboard after a click, shows only real dates and tells a linked project folder's path apart", async () => {
  mockIPC((cmd) => {
    if (cmd === "history_agents") return [["writer", "Writer"]];
    if (cmd === "session_history") {
      return {
        sessions: [
          // Recorded by its real path (/private/shop/api) while the project is /shop: the backend says where in it.
          row("linked", { title: "Linked", folder: "/private/shop/api", inside: "api" }),
          row("far", { title: "Far future", updated: 1e13, created: 0 }),
          row("old-host", { title: "Older host", updated: 1600000000, folder: "/shop/x", inside: undefined }),
        ],
        more: false,
      };
    }
  });
  const onImported = await render();
  const detail = (title: string) => rows().find((r) => r.textContent?.includes(title))!;
  expect(detail("Linked").querySelector("small")!.textContent).toBe("Writer · api · linked");
  // Without the path inside the project (an older remote host), the whole folder.
  expect(detail("Older host").querySelector("small")!.textContent).toContain("/shop/x");
  // A time no date can be made of, or none, shows no date instead of breaking the dialog.
  expect(detail("Far future").querySelector("time")).toBeNull();
  expect(detail("Linked").querySelector("time")).not.toBeNull();

  pick(detail("Linked"));
  expect(document.activeElement).toBe(document.querySelector("input[type=search]"));
  await act(async () => press("ArrowDown"));
  expect(detail("Older host").getAttribute("aria-selected")).toBe("true");

  // Enter on a box in the view options changes the option; it doesn't resume the selected session.
  await act(async () => button("View options").click());
  const box = document.querySelector<HTMLInputElement>(".history-view input[type=checkbox]")!;
  act(() => box.focus());
  await act(async () => press("Enter"));
  expect(onImported).not.toHaveBeenCalled();
  // A click on a session closes them, and the keyboard stays in the dialog (in the search box, as after any
  // click on a session).
  act(() => { detail("Linked").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); });
  pick(detail("Linked"));
  expect(document.querySelector(".history-view")).toBeNull();
  expect(document.activeElement).toBe(document.querySelector("input[type=search]"));
  // Their own button closes them too, giving it the focus (WebKit doesn't focus a clicked button).
  const focusInside = () => act(() => document.querySelector<HTMLInputElement>(".history-view input[type=checkbox]")!.focus());
  await act(async () => button("View options").click());
  focusInside();
  await act(async () => button("View options").click());
  expect(document.querySelector(".history-view")).toBeNull();
  expect(document.activeElement).toBe(button("View options"));
  // So does Escape from inside them; the next keys are the dialog's.
  await act(async () => button("View options").click());
  focusInside();
  await act(async () => press("Escape"));
  expect(document.querySelector(".history-view")).toBeNull();
  expect(document.activeElement).toBe(button("View options"));
  await act(async () => press("ArrowDown"));
  expect(rows().some((r) => r.getAttribute("aria-selected") === "true")).toBe(true);
});
