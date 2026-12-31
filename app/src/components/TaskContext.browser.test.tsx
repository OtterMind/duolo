import { emit } from "@tauri-apps/api/event";
import { act, useEffect, useMemo, useState } from "react";
import { EditorView } from "@codemirror/view";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { View } from "../App";
import { api, type Agent, type Project, type Task, type TaskAction, type TaskEvent } from "../lib/api";
import { loadBundledPlugins } from "../lib/bundledPlugins";
import { onSetupRequest, type SetupRequest } from "../lib/setup";
import { followHosts, remoteTask, resetHosts } from "../lib/hosts";
import { loadPlugins } from "../lib/plugins";
import { isMac } from "../lib/platform";
import { onTaskPanel, toggleTaskPanel } from "../lib/taskPanels";
import type { Voice } from "../lib/voice";
import { ChatView } from "./ChatView";
import { loadPluginWindows } from "./PluginGuard";
import { PluginPage, usePluginPage } from "./PluginPage";
import { PluginTaskPanel } from "./PluginTaskPanel";
import { TaskFooter } from "./TaskFooter";
import { forgetDrafts, TaskContext, useTaskContext, mentionAt, UserMessage, withReferences } from "./TaskContext";
import type { PageAsk } from "../ui";
import "../styles.css";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root;
let pending: Record<string, unknown> | null;
let configured: boolean;
let listFailed: boolean;
let connectionId: string;
let duplicates: boolean;
let path: string;
const grant = vi.fn();
const schema = vi.fn();
let records: Record<string, unknown>[];
const snapshot = vi.fn();
const resolve = vi.fn();
const agent = { id: 1, status: "idle", kind: "toy", name: "Test" } as Agent;
const task = { id: 7, inPlace: true, agents: [agent] } as unknown as Task;
const voice = { phase: { kind: "idle" }, ready: false } as Voice;
const result = {
  columns: ["day", "devices"],
  rows: [
    ["Monday", "29"],
    ["Tuesday", "17"],
  ],
  affected: null,
  truncated: false,
  elapsedMs: 3,
};
const onError = vi.fn();
const ask = vi.fn(async (_: PageAsk) => true);
/** What an agent read, as the plugin lists it. */
const read = (id: string, time = 1, more: Record<string, unknown> = {}) => ({
  connection: "c", available: true, rows: 2, elapsedMs: 3,
  record: { id, task: 7, time, success: true, sql: "SELECT day, devices FROM report", action: "query", complete: true, parameterized: false, ...more },
});

beforeAll(loadPluginWindows);
beforeEach(async () => {
  pending = null;
  configured = true;
  listFailed = false;
  connectionId = "c";
  duplicates = false;
  path = "/sensitive";
  grant.mockClear();
  schema.mockReset().mockImplementation(({ table }) => ({
    rows: table ? [["day", "TEXT", "0", "1"], ["devices", "INTEGER", "0", "0"]] : [["main", "device"]],
  }));
  records = [];
  ask.mockClear();
  snapshot.mockClear();
  resolve.mockClear();
  mockIPC(() => undefined, { shouldMockEvents: true });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  vi.spyOn(api, "taskActions").mockResolvedValue([
    {
      id: "panel",
      plugin: "sample",
      title: "Databases",
      panel: { native: "database", title: "Databases", blocks: [] },
    } as unknown as TaskAction,
  ]);
  vi.spyOn(api, "taskEvents").mockResolvedValue([]);
  vi.spyOn(api, "plugins").mockResolvedValue({
    plugins: [], widgets: [], entries: [], natives: [], views: [{ view: "database", plugin: "sample" }],
  } as unknown as Awaited<ReturnType<typeof api.plugins>>);
  await loadBundledPlugins();
  vi.spyOn(api, "pluginCall").mockImplementation(async (_, method, params) => {
    if (method === "storage/get") return { value: null };
    const { command, args } = params as { command: string; args: string[] };
    const arg = JSON.parse(args[0]);
    if ((command === "list" || command === "library") && listFailed) throw new Error("Unavailable");
    const connections = !configured
      ? []
      : duplicates
        ? ["staging", "prod"].map((host) => ({ id: host, name: "Shop", target: { kind: "postgres", host, port: 5432, database: "shop", user: "reader", tls: true } }))
        : [{ id: connectionId, name: "Shop", target: { kind: "sqlite", path } }];
    if (command === "list") return connections.map((c) => [c, null]);
    if (command === "library") return connections.map((c) => ({ ...c, projects: ["shop"], defaults: { shop: null } }));
    if (command === "drivers") return ["sqlite", "postgres"].map((kind) => ({ kind, name: kind, defaultPort: null, quote: ['"', '"'], extensions: [], schemes: [kind], client: null }));
    if (command === "history") return records.map((r) => r.record);
    if (command === "grants" || command === "detect") return [];
    if (command === "activity" && arg.record) {
      snapshot(arg);
      return result;
    }
    if (command === "activity") return { records, pending };
    if (command === "resolve") {
      resolve(arg);
      pending = null;
      records = [read(arg.request)];
      return result;
    }
    if (command === "grant") {
      grant(arg);
      pending = null;
      return;
    }
    if (command === "run" && arg.operation.action === "schema") return schema(arg.operation);
    if (command === "run") return result;
    throw new Error(command);
  });
});

afterEach(async () => {
  // What is open in a page outlives it.
  for (let tab; (tab = document.querySelector<HTMLElement>(".plugin-page .sp-tab-close")); ) await act(async () => tab!.click());
  await act(async () => root.unmount());
  forgetDrafts();
  clearMocks();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

/** The task's footer as a local terminal agent's, with no branch to merge (merging has tests of its own). */
function Footer({ task: on, agent: shown }: { task: Task; agent: Agent }) {
  return (
    <TaskFooter
      task={{ ...on, inPlace: true }}
      agent={shown}
      context
      bot={false}
      onHandoff={() => {}}
      onConfirm={() => {}}
      onCloseTask={() => {}}
      onError={onError}
    />
  );
}

const projects = [{ id: "shop", name: "Shop app", root: "/shop", tasks: [task, { ...task, id: 8, title: "Other" }] }] as unknown as Project[];
/** The page as the app shows it, once rendered. */
let page: ReturnType<typeof usePluginPage>;

/** A task with the plugin's page beside it or over it, put together as in App. */
function Desk({ chat, shown, status, on }: { chat: boolean; shown: Agent; status: Agent["status"]; on: Task }) {
  const [current, setCurrent] = useState(on);
  useEffect(() => setCurrent(on), [on]);
  const view = useMemo<View>(() => ({ kind: "task", task: current.id }), [current.id]);
  page = usePluginPage(view, current.id);
  const open = page.open;
  return (
    <div className={`main-split${page.shown ? " has-page" : ""}`} style={{ height: 680, width: 1080 }}>
      {!page.shown?.full && (
        <div className="main-view">
          <TaskContext key={current.id} task={current}>
            <div className="task-body">
              <div className="task-main">
                {chat ? (
                  <ChatView task={current} agent={shown} voice={voice} setVoiceTarget={() => {}} onError={onError} />
                ) : (
                  <>
                    <div className="terminal-wrap" />
                    <Footer task={current} agent={{ ...agent, status, session: 8, surface: "terminal" }} />
                  </>
                )}
              </div>
              <PluginTaskPanel project="shop" task={current.id} enabled onNative={(name, keep) => open(name, "shop", current.id, keep)} />
            </div>
          </TaskContext>
        </div>
      )}
      {page.shown && (
        <PluginPage page={page} projects={projects} current={{ task: current, project: "shop" }} onOpenTask={(id) => setCurrent(projects[0].tasks.find((x) => x.id === id)!)} onAsk={ask} />
      )}
    </div>
  );
}
async function render(chat: boolean, status: Agent["status"] = "idle", shown: Agent = agent, on: Task = task) {
  await act(async () => root.render(<Desk chat={chat} shown={shown} status={status} on={on} />));
}
const settle = (ms = 30) => act(async () => new Promise((done) => setTimeout(done, ms)));
/** Opens the page beside the task, as its button does. */
const openPage = async () => {
  await act(async () => toggleTaskPanel(7, "panel"));
  await settle();
};
/** Shows the tables: beside a task the page is narrow, and they come over the work until something is opened. */
const tables = async () => {
  if (!document.querySelector(".db-tree")) await press("Show or hide tables");
  await settle();
};
const button = (label: string, within = ".plugin-page") =>
  [...document.querySelectorAll<HTMLButtonElement>(`${within} button`)].find((b) => (b.getAttribute("aria-label") ?? b.textContent) === label)!;
const press = (label: string, within?: string) => act(async () => button(label, within).click());
/** Puts the statement in the editor of the query in view. */
const write = async (sql: string) => {
  await vi.waitFor(() => expect(document.querySelector(".db-doc:not([hidden]) .cm-editor")).not.toBeNull(), 5000);
  await act(async () => {
    const editor = EditorView.findFromDOM(one(".db-doc:not([hidden]) .cm-editor"))!;
    editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: sql } });
  });
};
const written = () => EditorView.findFromDOM(one(".db-doc:not([hidden]) .cm-editor"))!.state.doc.toString();
const showReport = async (chosen = 1) => {
  await render(true);
  await openPage();
  await press("New query");
  await write("SELECT day, devices FROM report");
  await click(".db-runbar .primary");
  await row(chosen);
};
/** Picks a row of the grid in view (the first is 0). */
const row = (i: number) =>
  act(async () => {
    one(`.db-doc:not([hidden]) tr[data-row="${i}"] td:nth-child(2)`).dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
  });
const one = (selector: string) => document.querySelector<HTMLElement>(selector)!;
const click = async (selector: string) => act(async () => one(selector).click());
const type = async (value: string, selector = ".chat-input textarea") =>
  act(async () => {
    const input = one(selector);
    const proto = input instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });

describe("chat timeline", () => {
  const event = (seq: number) => ({ task: task.id, seq, at: seq, agent: agent.id });
  const tool = (seq: number, target: string, name = "Bash"): Extract<TaskEvent, { type: "tool" }> => ({
    ...event(seq), type: "tool", tool: name, target,
  });
  const message = (seq: number, text: string, speaker: "agent" | "user" = "agent"): TaskEvent => ({
    ...event(seq), type: "message", text, speaker,
  });
  const groups = () => Array.from(document.querySelectorAll<HTMLButtonElement>(".chat-tools > button"));
  const targets = () => Array.from(document.querySelectorAll(".chat-tool .chat-tool-target"), (el) => el.textContent);

  const remoteId = () => remoteTask("box", task.id);
  const reconnect = () => act(async () => emit("host-status", { host: "box", status: { state: "connected" } }));
  const said = (seq: number, text: string) => ({ ...message(seq, text), task: remoteId() });
  const shown = () => Array.from(document.querySelectorAll(".chat-said .chat-agent"), (el) => el.textContent);

  async function onServer() {
    mockIPC((cmd) => cmd === "hosts_list" ? [] : undefined, { shouldMockEvents: true });
    const stop = await followHosts(() => {});
    await render(true, "idle", agent, { ...task, id: remoteId() });
    return () => {
      stop();
      resetHosts();
    };
  }

  it("keeps an earlier message after a newer local status in the same batch", async () => {
    const read = vi.mocked(api.taskEvents).mockResolvedValueOnce([said(1, "First")]);
    const stop = await onServer();
    try {
      const status: TaskEvent = { ...event(3), task: remoteId(), type: "status", status: "idle" };
      const earlier = said(2, "From another process");
      await act(async () => emit("task-events", [status, earlier, earlier]));
      expect(shown()).toEqual(["First", "From another process"]);
      await reconnect();
      expect(read).toHaveBeenLastCalledWith(remoteId(), 3);
    } finally {
      stop();
    }
  });

  it("keeps a gap open when history ends before the first buffered message", async () => {
    let finish = () => {};
    const read = vi.mocked(api.taskEvents).mockReturnValueOnce(new Promise((resolve) => {
      finish = () => resolve([said(1, "First")]);
    }));
    const stop = await onServer();
    try {
      await act(async () => emit("task-events", [said(3, "Third")]));
      await act(async () => finish());
      expect(shown()).toEqual(["First", "Third"]);
      let reads = 0;
      const status: TaskEvent = { ...event(4), task: remoteId(), type: "status", status: "idle", get seq() { reads++; return 4; } };
      await act(async () => emit("task-events", [status, said(5, "Fifth")]));
      reads = 0;
      await act(async () => emit("task-events", [said(2, "Second")]));
      expect(reads, "later status events do not accumulate behind a missing message").toBe(0);
      expect(shown()).toEqual(["First", "Second", "Third", "Fifth"]);
      expect(read).toHaveBeenCalledTimes(1);
      await act(async () => emit("task-events", [said(7, "Seventh")]));
      expect(read).toHaveBeenLastCalledWith(remoteId(), 5);
    } finally {
      stop();
    }
  });

  it("skips another history read for a status received while loading", async () => {
    let finish = () => {};
    const read = vi.mocked(api.taskEvents).mockReturnValueOnce(new Promise((resolve) => {
      finish = () => resolve([said(1, "First")]);
    }));
    const stop = await onServer();
    try {
      const status: TaskEvent = { ...event(2), task: remoteId(), type: "status", status: "idle" };
      await act(async () => emit("task-events", [status]));
      await act(async () => finish());
      await act(async () => emit("task-events", [said(3, "Third")]));
      expect(read).toHaveBeenCalledTimes(1);
      expect(shown()).toEqual(["First", "Third"]);
    } finally {
      stop();
    }
  });

  it.each(["succeeds", "fails"])("checks a live gap once when a message arrives a batch late and the read %s", async (outcome) => {
    let finish = () => {};
    const second = said(2, "Second");
    const third = said(3, "Third");
    const read = vi.mocked(api.taskEvents).mockResolvedValueOnce([said(1, "First")])
      .mockReturnValueOnce(new Promise((resolve, reject) => {
        finish = () => outcome === "succeeds" ? resolve([second]) : reject(new Error("offline"));
      }));
    const stop = await onServer();
    try {
      await act(async () => emit("task-events", [third, third]));
      expect(read).toHaveBeenLastCalledWith(remoteId(), 1);
      expect(shown()).toEqual(["First", "Third"]);
      await act(async () => emit("task-events", [second, third]));
      expect(shown()).toEqual(["First", "Second", "Third"]);
      await act(async () => finish());
      expect(shown()).toEqual(["First", "Second", "Third"]);
      await act(async () => emit("task-events", [third, said(4, "Fourth")]));
      expect(shown()).toEqual(["First", "Second", "Third", "Fourth"]);
      expect(read).toHaveBeenCalledTimes(2);
      await reconnect();
      expect(read).toHaveBeenLastCalledWith(remoteId(), outcome === "succeeds" ? 4 : 1);
      expect(shown()).toEqual(["First", "Second", "Third", "Fourth"]);
    } finally {
      stop();
    }
  });

  it("orders late messages across batches during a failed read and its retry", async () => {
    let fail = () => {};
    const read = vi.mocked(api.taskEvents).mockReturnValueOnce(new Promise((_, reject) => {
      fail = () => reject(new Error("offline"));
    })).mockResolvedValueOnce([said(1, "First")]);
    const stop = await onServer();
    try {
      const second = said(2, "Second");
      const third = said(3, "Third");
      const fourth = said(4, "Fourth");
      await act(async () => emit("task-events", [fourth]));
      await act(async () => emit("task-events", [third, fourth]));
      await act(async () => fail());
      expect(shown()).toEqual(["Third", "Fourth"]);
      await act(async () => emit("task-events", [second, third]));
      expect(shown()).toEqual(["Second", "Third", "Fourth"]);
      await reconnect();
      expect(read).toHaveBeenLastCalledWith(remoteId(), 0);
      expect(shown()).toEqual(["First", "Second", "Third", "Fourth"]);
    } finally {
      stop();
    }
  });

  it("keeps live messages through a failed history request and fills the gap on reconnect", async () => {
    let fail = () => {};
    const events = [said(1, "Earlier"), said(2, "During load"), said(3, "After load")];
    const read = vi.mocked(api.taskEvents).mockReturnValueOnce(new Promise((_, reject) => {
      fail = () => reject(new Error("offline"));
    })).mockImplementation(async (_, after) => events.filter((e) => e.seq > after));
    const stop = await onServer();
    try {
      await act(async () => emit("task-events", [events[1], events[1]]));
      await act(async () => fail());
      await act(async () => emit("task-events", [events[2]]));
      expect(shown()).toEqual(["During load", "After load"]);
      await reconnect();
      expect(shown()).toEqual(["Earlier", "During load", "After load"]);
      await reconnect();
      expect(read).toHaveBeenLastCalledWith(remoteId(), 3);
      expect(shown()).toEqual(["Earlier", "During load", "After load"]);
    } finally {
      stop();
    }
  });

  it("retries a gap from the last confirmed event through consecutive failures", async () => {
    const first = said(1, "First");
    const missed = said(2, "Missed");
    let statusReads = 0;
    const status: TaskEvent = { ...event(3), task: remoteId(), type: "status", status: "idle", get seq() { statusReads++; return 3; } };
    const live = said(4, "Live");
    const read = vi.mocked(api.taskEvents)
      .mockResolvedValueOnce([first])
      .mockRejectedValueOnce(new Error("offline"))
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce([missed, live]);
    const stop = await onServer();
    try {
      await reconnect();
      await act(async () => emit("task-events", [status, live, live]));
      statusReads = 0;
      await reconnect();
      expect(statusReads, "no replay of non-chat events after a failed read").toBe(0);
      await act(async () => emit("task-events", [message(5, "Other task"), said(5, "Latest")]));
      expect(shown()).toEqual(["First", "Live", "Latest"]);
      await reconnect();
      expect(read).toHaveBeenLastCalledWith(remoteId(), 1);
      expect(shown()).toEqual(["First", "Missed", "Live", "Latest"]);
      await reconnect();
      expect(read).toHaveBeenLastCalledWith(remoteId(), 5);
    } finally {
      stop();
    }
  });

  it("keeps buffering through a stale failure until the new history request finishes", async () => {
    let fail = () => {};
    let finish = () => {};
    vi.mocked(api.taskEvents)
      .mockReturnValueOnce(new Promise((_, reject) => { fail = () => reject(new Error("offline")); }))
      .mockReturnValueOnce(new Promise((resolve) => { finish = () => resolve([said(1, "Earlier")]); }));
    const stop = await onServer();
    try {
      await reconnect();
      await act(async () => fail());
      await act(async () => emit("task-events", [said(2, "Live")]));
      await act(async () => finish());
      expect(shown()).toEqual(["Earlier", "Live"]);
    } finally {
      stop();
    }
  });

  it("recovers an overlapping successful reply when a reconnect has failed", async () => {
    let finish = () => {};
    vi.mocked(api.taskEvents)
      .mockReturnValueOnce(new Promise((resolve) => { finish = () => resolve([said(1, "Earlier")]); }))
      .mockRejectedValueOnce(new Error("offline"));
    const stop = await onServer();
    try {
      await act(async () => emit("task-events", [said(2, "Live")]));
      await reconnect();
      expect(shown()).toEqual(["Live"]);
      await act(async () => finish());
      expect(shown()).toEqual(["Earlier", "Live"]);
    } finally {
      stop();
    }
  });

  it("leaves the conversation alone while typing", async () => {
    // Drawing an entry reads its words: a long chat drawn again on every key makes typing lag.
    let reads = 0;
    const counted = <K extends string>(event: TaskEvent, key: K, value: string) =>
      Object.defineProperty(event, key, { enumerable: true, get: () => (reads++, value) });
    vi.spyOn(api, "rewindPoints").mockResolvedValue([{ seq: 1, files: true }]);
    vi.spyOn(api, "taskEvents").mockResolvedValue([
      counted(message(1, "", "user"), "text", "Check it"),
      counted(message(2, ""), "text", "It **works**"),
      counted(tool(3, ""), "target", "ls"),
      counted(tool(4, ""), "target", "pwd"),
    ]);
    await render(true);
    await click(".chat-tools > button");
    expect(one(".chat-agent strong").textContent).toBe("works");
    expect(targets()).toEqual(["ls", "pwd"]);
    expect(document.querySelectorAll('[aria-label="Go back to before this message"]').length).toBe(1);
    expect(reads).toBeGreaterThan(0);
    reads = 0;
    await type("N");
    await type("Next");
    expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Next");
    expect(reads).toBe(0);
  });
  const toggle = (button: HTMLElement) => act(async () => button.click());
  const frame = () => new Promise<number>(requestAnimationFrame);

  async function renderTimeline(events: TaskEvent[], overrides: Partial<Agent> = {}) {
    // `shell` counts as a command because an agent declares it; `Bash` always does.
    vi.spyOn(api, "agentPlugins").mockResolvedValue([
      { id: "toy", name: "Toy", commandTools: ["shell"] } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
    ]);
    await loadPlugins();
    vi.mocked(api.taskEvents).mockResolvedValue(events);
    await render(true, overrides.status, { ...agent, ...overrides });
  }

  it("folds command runs independently and keeps an open run in order as more tools arrive", async () => {
    await renderTimeline([
      message(1, "Checking"), tool(2, "pwd"), tool(3, "ls", "shell"), message(4, "Testing"), tool(5, "pnpm test"),
    ], { status: "running", draft: { text: "", thinking: false, tool: "Bash", target: "pnpm build" } });
    expect(groups().map((el) => el.textContent)).toEqual(["2 commands", "1 command"]);
    expect(targets()).toEqual([]);
    expect(document.querySelector(".chat-working")?.textContent).toContain("pnpm build");
    const [first, second] = groups();
    await toggle(second);
    await act(async () => emit("task-events", [tool(6, "src/main.ts", "Read")]));
    expect(second.textContent).toBe("2 tool calls");
    expect(second.getAttribute("aria-expanded")).toBe("true");
    expect(targets()).toEqual(["pnpm test", "src/main.ts"]);
    await toggle(first);
    expect(targets()).toEqual(["pwd", "ls", "pnpm test", "src/main.ts"]);
    await toggle(second);
    expect(second.getAttribute("aria-expanded")).toBe("false");
    expect(targets()).toEqual(["pwd", "ls"]);
  });

  it("keeps prompts, messages and agent changes separate from tools, including earlier bot notices", async () => {
    const prompt = (seq: number, detail: string): TaskEvent => ({
      ...event(seq), type: "prompt", question: "Bash", detail, options: ["Allow"],
    });
    await renderTimeline([
      { ...event(1), type: "notice", text: "Review ready" },
      tool(2, "pwd"), tool(3, "ls"), message(4, "Reviewed"),
      message(5, "Next", "user"), tool(6, "README.md", "Read"),
      { ...event(7), type: "conversation_started" },
      tool(8, "Makefile", "Edit"), { ...event(9), type: "conversation_started" },
      tool(10, "first"), prompt(11, "Check"), tool(12, "second"),
      { ...tool(13, "third"), agent: 2 }, prompt(14, "Confirm this"),
    ], { status: "needs_input" });
    expect(groups()).toHaveLength(3);
    expect(document.querySelector(".chat-ask")?.textContent).toContain("Confirm this");
    expect(targets()).toEqual(["Check"]);
    await click(".chat-earlier");
    expect(targets()).toEqual(["README.md", "Makefile", "Check"]);
    await click(".chat-notices > button");
    expect(groups()[0].textContent).toBe("2 commands");
    expect(document.querySelector(".chat-notices .chat-agent")?.textContent).toBe("Reviewed");
    await toggle(groups()[0]);
    expect(targets()).toEqual(["pwd", "ls", "README.md", "Makefile", "Check"]);
  });

  it("wraps long commands in a narrow pane and keeps the start of a tall group in view", async () => {
    const command = "cat " + "a".repeat(145);
    await renderTimeline([message(1, "Inspecting"), ...Array.from({ length: 24 }, (_, i) => tool(i + 2, command)), message(26, "Done")]);
    Object.assign(one(".task-body").style, { width: "340px", height: "420px" });
    const scroll = one(".chat-scroll");
    const [button] = groups();
    await toggle(button);
    await frame();
    await frame();
    const first = one(".chat-tool-target");
    expect(first.scrollWidth).toBeLessThanOrEqual(first.clientWidth);
    expect(first.clientHeight).toBeGreaterThan(18);
    expect(scroll.scrollWidth).toBeLessThanOrEqual(scroll.clientWidth);
    expect(button.getBoundingClientRect().top).toBeGreaterThanOrEqual(scroll.getBoundingClientRect().top - 1);
    expect(first.getBoundingClientRect().bottom).toBeLessThan(scroll.getBoundingClientRect().bottom);
  });
});

it("offers the agent's ways to sign in when its chat was refused for that", async () => {
  const signIn = vi.spyOn(api, "chatSignIn").mockResolvedValue();
  const requests: SetupRequest[] = [];
  const stop = onSetupRequest((r) => requests.push(r));
  const refused = {
    ...agent,
    status: "failed",
    error: "Authentication required",
    logins: [
      { id: "pi_terminal_login", name: "Launch pi in the terminal", description: "Configure keys", terminal: true },
      { id: "oauth", name: "Log in with Google", description: "", terminal: false },
    ],
  } as Agent;
  try {
    await render(true, "failed", refused);
    const button = (name: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".chat-error-actions button")].find((b) => b.textContent === name)!;
    expect(button("Sign in: Launch pi in the terminal").title).toBe("Configure keys");
    await act(async () => button("Sign in: Launch pi in the terminal").click());
    expect(requests).toEqual([{ agent: "toy", step: "chatLogin", chat: { task: task.id, method: "pi_terminal_login" } }]);
    await act(async () => button("Sign in: Log in with Google").click());
    expect(signIn).toHaveBeenCalledWith(task.id, "oauth");
  } finally {
    stop();
  }
});

it("offers a new conversation, not starting again, once the earlier one can't be picked up", async () => {
  const fresh = vi.spyOn(api, "chatNewSession").mockResolvedValue();
  const start = vi.spyOn(api, "startAgent").mockResolvedValue();
  await render(true, "failed", { ...agent, status: "failed", error: "Can't pick it up", sessionLost: true } as Agent);
  const buttons = [...document.querySelectorAll<HTMLButtonElement>(".chat-ended button")];
  expect(buttons.map((b) => b.textContent)).toEqual(["New conversation"]);
  await act(async () => buttons[0].click());
  expect(fresh).toHaveBeenCalledWith(task.id);
  expect(start).not.toHaveBeenCalled();
});

it("says the agent was removed and offers handing the task on, not trying again", async () => {
  vi.spyOn(api, "startAgent").mockRejectedValue({ code: "unknownAgent", params: { kind: "toy" }, message: "" });
  const handoff = vi.fn();
  const gone = { ...agent, status: "not_started" } as Agent;
  await act(async () =>
    root.render(
      <TaskContext task={task}>
        <ChatView task={task} agent={gone} voice={voice} setVoiceTarget={() => {}} onHandoff={handoff} onError={onError} />
      </TaskContext>,
    ),
  );
  expect(one(".chat-ended").textContent).toContain("Test was removed from Duolo");
  const buttons = [...document.querySelectorAll<HTMLButtonElement>(".chat-ended button")];
  expect(buttons.map((b) => b.textContent)).toEqual(["Hand off…"]);
  await act(async () => buttons[0].click());
  expect(handoff).toHaveBeenCalled();
});

it("leaves signing in in a terminal to the computer a remote task runs on", async () => {
  const signIn = vi.spyOn(api, "chatSignIn").mockResolvedValue();
  const requests: SetupRequest[] = [];
  const stop = onSetupRequest((r) => requests.push(r));
  const remote = { ...task, id: remoteTask("box", task.id) } as Task;
  const refused = {
    ...agent,
    status: "failed",
    error: "Authentication required",
    logins: [
      { id: "pi_terminal_login", name: "Launch pi in the terminal", description: "", terminal: true },
      { id: "oauth", name: "Log in with Google", description: "", terminal: false },
    ],
  } as Agent;
  try {
    await render(true, "failed", refused, remote);
    const names = [...document.querySelectorAll(".chat-error-actions button")].map((b) => b.textContent);
    expect(names).toEqual(["Sign in: Log in with Google", "Signed in, start again"]);
    const buttons = document.querySelectorAll<HTMLButtonElement>(".chat-error-actions button");
    await act(async () => buttons[buttons.length - 1].click());
    expect(requests).toEqual([]);
    expect(signIn).toHaveBeenCalledWith(remote.id, "pi_terminal_login");
  } finally {
    stop();
  }
});

it("recognizes a mention at the caret without consuming an email address", () => {
  expect(mentionAt("ask @abc now", 8)).toEqual({ start: 4, caret: 8, term: "abc" });
  expect(mentionAt("a@example.com", 13)).toBeNull();
});

it("inserts only references into the native prompt and preserves the separate chat draft", async () => {
  const insert = vi.spyOn(api, "insertContext").mockResolvedValue();
  const send = vi.spyOn(api, "sendText").mockResolvedValue();
  await render(true);
  await type("Inspect @");
  await click(".ctx-menu button:last-child");
  await click(".ctx-menu button:last-child");
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 15));
  });
  await click(".ctx-menu button:last-child");
  expect(one(".ctx-chips").textContent).toContain("device");
  await render(false);
  expect(document.querySelector(".chat-input, .task-footer textarea")).toBeNull();
  await click(".ctx-preview-toggle");
  expect(one(".ctx-preview").textContent).not.toContain("sensitive");
  expect(one(".ctx-preview").textContent).not.toContain("Inspect");
  expect(insert).not.toHaveBeenCalled();
  await click(".ctx-insert");
  expect(insert).toHaveBeenCalledWith({ task: 7, agent: 1 }, 8, [expect.objectContaining({ alias: "db:Shop.device" })]);
  expect(send).not.toHaveBeenCalled();
  expect(document.querySelector(".ctx-chips")).toBeNull();
  await render(true);
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Inspect ");
});

it("keeps each task's unsent chat text when another task is opened and back", async () => {
  const reopen = async (on: Task) => {
    await act(async () => root.unmount());
    root = createRoot(document.body.appendChild(document.createElement("div")));
    await render(true, "idle", agent, on);
  };
  const input = () => (one(".chat-input textarea") as HTMLTextAreaElement).value;
  const other = { ...task, id: 8 } as Task;
  await render(true);
  await type("Half-written thought");
  // Another task: the page goes away, and that task's input starts empty.
  await reopen(other);
  expect(input()).toBe("");
  await type("Other task's words");
  // Back to each: what was typed there is still there.
  await reopen(task);
  expect(input()).toBe("Half-written thought");
  await reopen(other);
  expect(input()).toBe("Other task's words");
  // Cleared input stays cleared.
  await type("");
  await reopen(task);
  await reopen(other);
  expect(input()).toBe("");
});

it("runs a query and attaches just the selected row to chat, restoring on failure", async () => {
  const send = vi.spyOn(api, "execute").mockRejectedValueOnce(new Error("offline"));
  await showReport();
  await press("Chart");
  expect(one(".db-plot").getBoundingClientRect().width).toBeGreaterThan(220);
  await press("Table");
  await press("Add 1 row to message");
  expect(send).not.toHaveBeenCalled();
  await click(".chat-input .ctx-chip-label");
  expect(one(".ctx-preview tbody").textContent).toContain("Tuesday");
  expect(one(".ctx-preview").textContent).not.toContain("Monday");
  await type("Explain");
  await click(".chat-send");
  expect(send).toHaveBeenCalledWith(
    expect.objectContaining({ type: "send_message", task: 7, text: expect.stringContaining("Tuesday") }),
  );
  expect(JSON.stringify(send.mock.calls)).not.toContain("Monday");
  expect(one(".ctx-chips").textContent).toContain("Shop");
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Explain");
});

it("finds connections and filters a nested table list without including the search term", async () => {
  await render(true);
  await type("Check @sho");
  expect(one(".ctx-menu").textContent).toContain("Shop");
  await click(".ctx-menu button:last-child");
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Check @");
  await type("Check @dev");
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 220));
  });
  expect(schema).toHaveBeenCalledWith(expect.objectContaining({ search: "dev" }));
  await click(".ctx-menu .is-on");
  expect(one(".ctx-chips").textContent).toContain("device");
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Check ");
});

it("keeps the chat text flush left and previews selected context inside the composer without removing it", async () => {
  await render(true);
  const input = one(".chat-input textarea") as HTMLTextAreaElement;
  const rect = (selector: string) => one(selector).getBoundingClientRect();
  expect(rect(".chat-input textarea").left - rect(".chat-input").left).toBeLessThan(18);
  // The attach button sits under the text, at the left of the tools row.
  expect(rect(".chat-attach").top).toBeGreaterThan(rect(".chat-input textarea").bottom);
  expect(rect(".chat-attach").left).toBeLessThan(rect(".chat-input textarea").right);
  const emptyHeight = rect(".chat-input").height;
  await type("Inspect ");
  await click(".chat-attach");
  expect(one(".ctx-menu").textContent).toContain("Add images");
  expect(one(".ctx-menu").textContent).toContain("Databases");
  await click(".ctx-menu button:last-child");
  await click(".ctx-menu button:last-child");
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 15));
  });
  await click(".ctx-menu button:last-child");
  expect(input.value).toBe("Inspect ");
  expect(one(".chat-input .ctx-chip-label").textContent).toContain("device");
  for (const width of [760, 320, 240]) {
    one(".task-body").style.width = width + "px";
    const label = rect(".ctx-chip-label .ellipsis");
    expect(label.width).toBeGreaterThan(35);
    const name = one(".ctx-chip-label .ellipsis");
    expect(name.scrollHeight).toBeLessThanOrEqual(name.clientHeight + 1);
    expect(label.top).toBeGreaterThan(rect(".chat-input").top);
    expect(label.bottom).toBeLessThan(rect(".chat-input textarea").top);
    expect(one(".chat-input").scrollWidth).toBe(one(".chat-input").clientWidth);
  }
  await click(".ctx-chip-label");
  expect(one(".ctx-preview").textContent).toContain('"table": "device"');
  expect(one(".ctx-preview").textContent).not.toContain("sensitive");
  expect(document.activeElement).toBe(input);
  await act(async () => {
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(document.querySelector(".ctx-preview")).toBeNull();
  expect(one(".ctx-chip").textContent).toContain("device");
  await click(".ctx-remove");
  expect(document.querySelector(".ctx-chips, .ctx-preview")).toBeNull();
  expect(rect(".chat-input").height).toBe(emptyHeight);
  expect(input.value).toBe("Inspect ");
});

it("offers images from the add button without taking space in the typed mention picker", async () => {
  await render(true);
  const dialog = vi.fn();
  mockIPC(
    (cmd) => {
      if (cmd === "plugin:dialog|open") dialog();
      return null;
    },
    { shouldMockEvents: true },
  );
  await type("Inspect @");
  expect(one(".ctx-menu").textContent).not.toContain("Add images");
  await type("Inspect ");
  await click(".chat-attach");
  await click(".ctx-menu button:first-of-type");
  expect(dialog).toHaveBeenCalledOnce();
  expect(document.querySelector(".ctx-menu")).toBeNull();
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Inspect ");
});

it("scrolls new references into view in a narrow chat without hiding the remove button", async () => {
  await act(async () =>
    root.render(
      <TaskContext task={task}>
        <div className="task-body" style={{ height: 460, width: 240 }}>
          <div className="task-main">
            <ActivityFixture />
            <ChatView task={task} agent={agent} voice={voice} setVoiceTarget={() => {}} onError={onError} />
          </div>
        </div>
      </TaskContext>,
    ),
  );
  const list = one(".ctx-ref-list");
  const last = one(".ctx-chip:last-child .ctx-remove").getBoundingClientRect();
  expect(list.scrollTop).toBeGreaterThan(0);
  expect(last.bottom).toBeLessThanOrEqual(list.getBoundingClientRect().bottom);
  expect(last.right).toBeLessThanOrEqual(list.getBoundingClientRect().right);
  await click(".ctx-chip:last-child .ctx-chip-label");
  expect(one(".ctx-preview").textContent).toContain('"file": 4');
});

it("shows search only on demand and restores the selection if insertion is refused", async () => {
  const insert = vi.spyOn(api, "insertContext").mockRejectedValueOnce(new Error("blocked"));
  await render(false);
  expect(document.querySelector(".task-footer input, .task-footer textarea")).toBeNull();
  await click(".ctx-trigger");
  expect(document.activeElement).toBe(one(".ctx-search input"));
  await type("shop", ".ctx-search input");
  expect(one(".ctx-menu").getBoundingClientRect().top).toBeGreaterThan(0);
  expect(one(".ctx-menu").getBoundingClientRect().bottom).toBeLessThanOrEqual(
    one(".task-footer").getBoundingClientRect().top + 2,
  );
  await click(".ctx-menu .is-on");
  expect(one(".ctx-chips").textContent).toContain("Shop");
  expect(document.querySelector(".task-footer input")).toBeNull();
  expect(insert).not.toHaveBeenCalled();
  await click(".ctx-insert");
  expect(insert).toHaveBeenCalledTimes(1);
  expect(one(".ctx-chips").textContent).toContain("Shop");
  expect(onError).toHaveBeenCalled();
});

it("leaves native @ alone and supports keyboard selection without inserting while blocked", async () => {
  const insert = vi.spyOn(api, "insertContext").mockResolvedValue();
  await render(false);
  const shortcut = async (code: string) =>
    act(async () => {
      const e = new KeyboardEvent("keydown", { code, shiftKey: true, metaKey: isMac, ctrlKey: !isMac, cancelable: true });
      window.dispatchEvent(new CustomEvent("duolo:task-shortcut", { detail: e }));
    });
  await shortcut("Digit2");
  expect(document.querySelector(".ctx-menu")).toBeNull();
  await shortcut("KeyU");
  await type("shop", ".ctx-search input");
  await act(async () => {
    one(".ctx-search input").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  });
  expect(one(".ctx-chips").textContent).toContain("Shop");
  expect(insert).not.toHaveBeenCalled();
  await render(false, "needs_input");
  expect((one(".ctx-insert") as HTMLButtonElement).disabled).toBe(true);
  await click(".ctx-insert");
  expect(insert).not.toHaveBeenCalled();
});

it("shows the exact query and target before approving a one-time read", async () => {
  pending = {
    id: "request",
    reason: "Read report",
    connection: null,
    operation: { action: "query", sql: "SELECT ?1", paramsText: "[29]" },
  };
  await render(true);
  await click(".ctx-activity.is-pending");
  await settle();
  // In the chat, and not a second time on the page beside it.
  expect(document.querySelectorAll(".chat-column > .db-approval")).toHaveLength(1);
  expect(document.querySelectorAll(".db-approval")).toHaveLength(1);
  expect(one(".db-approval").textContent).toContain("SELECT ?1");
  expect(one(".db-approval").textContent).toContain("[29]");
  expect(one(".db-approval").textContent).toContain("/sensitive");
  expect(resolve).not.toHaveBeenCalled();
  await click(".db-approval .btn");
  await settle();
  expect(resolve).toHaveBeenCalledWith({
    project: "shop",
    task: 7,
    id: "c",
    target: { kind: "sqlite", path: "/sensitive" },
    request: "request",
    decision: "once",
  });
  expect(document.querySelector(".db-approval")).toBeNull();
  // The page tells it is there, and opens it when asked to.
  expect(document.querySelector(".db-res")).toBeNull();
  await click(".db-latest");
  await settle();
  await press("Table");
  expect(one(".db-analysis .db-res").textContent).toContain("Tuesday");
});

it("folds user-approved context as literal text without double encoding", async () => {
  const text = withReferences("Inspect", [{ label: "file", data: { file: "<test>" } }], "Context");
  expect(text).toContain('"data":{"file":"<test>"}');
  await act(async () => root.render(<UserMessage text={text} />));
  expect(one("summary").textContent).toBe("@file");
  expect(one("details pre").textContent).toContain("<test>");
  expect(document.querySelector("test")).toBeNull();
});

it("keeps the composer generic when no plugin resources are configured", async () => {
  configured = false;
  await render(true);
  await type("@");
  expect(one(".ctx-menu").textContent).not.toContain("Databases");
  expect(one(".ctx-menu").textContent).not.toContain("Shop");
  expect(document.querySelector(".ctx-activity")).toBeNull();
  expect(vi.mocked(api.pluginCall).mock.calls).toHaveLength(1);
});

it("collects what the agent read on one page, without re-running SQL", async () => {
  records = [read("second", 2, { title: "Devices by day" }), read("first", 1), { ...read("tables", 1), record: { ...read("tables").record, action: "schema" } }];
  await render(true);
  expect(one(".ctx-activity").textContent).toContain("Shop");
  await click(".ctx-activity");
  await settle(80);
  expect(snapshot).toHaveBeenCalledWith({ project: "shop", task: 7, record: "first" });
  expect(document.querySelectorAll(".db-tabbar [role=tab]")).toHaveLength(1);
  const blocks = [...document.querySelectorAll(".db-analysis .db-res")];
  expect(blocks.map((b) => b.querySelector("strong")!.textContent)).toEqual(["SELECT day, devices FROM report", "Devices by day"]);
  expect(blocks[0].querySelector(".db-bars")!.textContent).toContain("Tuesday17");
  const statements = vi.mocked(api.pluginCall).mock.calls.filter(([, , params]) => {
    const { command, args } = params as { command?: string; args: string[] };
    return command === "run" && JSON.parse(args[0]).operation.action !== "schema";
  });
  expect(statements).toEqual([]);
});

function ActivityFixture() {
  const { publish, attach } = useTaskContext();
  const [opened, setOpened] = useState("");
  useEffect(() => onTaskPanel(7, setOpened), []);
  useEffect(() => {
    publish("build", { title: "Build", activity: "Compiling" });
    publish("review", { title: "Review", activity: "Approval required", attention: true });
    publish("logs", { title: "Logs", activity: "Output ".repeat(20) });
    for (let i = 0; i < 5; i++) attach({ label: "long-file-name".repeat(5) + i, data: { file: i } });
  }, [publish, attach]);
  return <output>{opened}</output>;
}

it("aligns the task footer with the sidebar, including below a shell in a narrow pane", async () => {
  await act(async () =>
    root.render(
      <TaskContext task={task}>
        <div style={{ display: "flex", height: 520 }}>
          <aside className="sidebar">
            <div style={{ flex: 1 }} />
            <footer className="sidebar-foot">
              <button className="icon-btn" />
            </footer>
          </aside>
          <div className="task-main" style={{ flex: "none", width: 820 }}>
            <div className="task-top" style={{ flex: 1 }}>
              <ActivityFixture />
            </div>
            <div className="shell-panel" style={{ flex: 1 }} />
            <Footer task={task} agent={{ ...agent, session: 8 }} />
          </div>
        </div>
      </TaskContext>,
    ),
  );
  const rect = (selector: string) => one(selector).getBoundingClientRect();
  const sidebar = rect(".sidebar-foot");
  for (const width of [820, 400, 240]) {
    one(".task-main").style.width = width + "px";
    const footer = rect(".task-footer");
    expect(footer.height).toBe(34);
    expect(footer.top).toBe(sidebar.top);
    expect(footer.bottom).toBe(sidebar.bottom);
    expect(rect(".shell-panel").bottom).toBe(footer.top);
    expect(one(".task-footer").scrollWidth).toBe(one(".task-footer").clientWidth);
    for (const selector of [".ctx-trigger", ".ctx-insert", ".ctx-activity", ".activity-more", ".ctx-preview-toggle"]) {
      expect(rect(selector).height).toBe(26);
      expect(rect(selector).top, selector + " at " + width).toBe(rect(".sidebar-foot button").top);
      expect(rect(selector).right).toBeLessThanOrEqual(footer.right);
      expect(rect(selector).width).toBeGreaterThan(20);
    }
  }
  expect(one(".ctx-activity.is-pending").textContent).toContain("Review");
  expect(one(".activity-more").textContent).toBe("+2");
  await click(".ctx-trigger");
  expect(one(".ctx-menu").textContent).not.toMatch(/Review|Build|Logs/);
  await click(".ctx-trigger");
  await click(".activity-more");
  expect(one(".activity-list").textContent).toContain("Logs");
  expect(rect(".activity-list").right).toBeLessThanOrEqual(rect(".task-footer").right);
  expect(rect(".activity-list").bottom).toBeLessThanOrEqual(sidebar.top);
  await act(async () => {
    one(".activity-more").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(document.querySelector(".activity-list")).toBeNull();
  expect(document.activeElement).toBe(one(".activity-more"));
  await click(".activity-more");
  await click(".activity-list button");
  expect(one("output").textContent).toBe("build");
  expect(document.querySelector(".activity-list")).toBeNull();
});

const reload = async () => {
  await act(async () => void window.dispatchEvent(new Event("duolo:connections-changed")));
  await settle();
};

it("captures the contents of a result picked via @ with an active selection", async () => {
  const send = vi.spyOn(api, "execute").mockResolvedValue({ ok: true } as Awaited<ReturnType<typeof api.execute>>);
  await showReport();
  expect(one(".is-picked").textContent).toContain("Tuesday");
  await type("Explain @");
  await click(".ctx-menu button:last-child");
  await act(async () => [...document.querySelectorAll<HTMLButtonElement>(".ctx-menu button")].find((b) => b.textContent!.includes("1 of 1"))!.click());
  await click(".chat-send");
  const payload = JSON.stringify(send.mock.calls);
  expect(payload).toContain("Tuesday");
  expect(payload).not.toContain("Monday");
});
it("keeps the rows picked in a query while a table is looked at", async () => {
  await showReport();
  await tables();
  await click(".db-item.is-table button");
  await settle();
  await click(".db-tabbar [role=tab]");
  expect(one(".db-doc:not([hidden]) .is-picked").textContent).toContain("Tuesday");
  await press("Add 1 row to message", ".db-doc:not([hidden])");
  await click(".ctx-chip-label");
  expect(one(".ctx-preview").textContent).not.toContain("Monday");
});
it("checks an approval parameter received over JSON", async () => {
  pending = JSON.parse(
    '{"id":"r","connection":"c","operation":{"action":"execute","sql":"INSERT INTO t VALUES (?1)","paramsText":"[9007199254740993]"}}',
  );
  await render(true);
  await click(".ctx-activity");
  await settle();
  const sql = one(".db-approval pre").textContent;
  expect(sql).toContain("9007199254740993");
});
it.each(["new", "c"])("retires old samples and keeps draft text after changing target (id %s)", async (newId) => {
  await showReport();
  await press("Add 1 row to message");
  await type("Compare ");
  path = "/another";
  connectionId = newId;
  await reload();
  expect(document.querySelector(".db-grid,.ctx-chip-label")).toBeNull();
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Compare ");
  expect(one(".ctx-bar [role=alert]")).toBeTruthy();
  // What the picker offers was read from the new target: the old rows are not among it.
  await type("Compare @");
  await click(".ctx-menu button:last-child");
  expect(one(".ctx-menu").textContent).toContain("Shop");
  expect(one(".ctx-menu").textContent).not.toContain("1 of 1");
});

it("links an unbound request to an explicit permission change", async () => {
  pending = { id: "r", reason: "example", connection: null, operation: null };
  await render(true);
  await click(".ctx-activity");
  await settle();
  await click(".plugin-page .db-pill");
  await act(async () => document.querySelectorAll<HTMLButtonElement>(".db-level")[1].click());
  await settle();
  expect(grant).toHaveBeenCalledWith({ project: "shop", task: 7, id: "c", access: "read", request: "r" });
  expect(document.querySelector(".db-approval")).toBeNull();
});

it("allows loading additional tables from both the panel and the reference picker", async () => {
  schema.mockImplementation(({ offset }: { offset: number }) => ({ rows: [["main", offset ? "last_table" : "first_table"]], truncated: !offset }));
  await render(true);
  await openPage();
  const tick = () =>
    act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });
  await tick();
  await tables();
  await click(".db-more");
  await tick();
  expect(one(".db-list").textContent).toContain("last_table");
  await type("Explain @sho");
  await click(".ctx-menu button:last-child");
  await tick();
  expect(one(".ctx-menu").textContent).toContain("More");
  await click(".ctx-menu button:last-child");
  expect(one(".ctx-menu").textContent).toContain("first_table");
  await click(".ctx-menu button:last-child");
  expect(one(".ctx-chip-label").textContent).toContain("last_table");
});

it("sends large local references through session storage and restores them on failure", async () => {
  const send = vi.spyOn(api, "sendChatContext").mockRejectedValue(new Error("expired"));
  const inline = vi.spyOn(api, "execute");
  await render(true);
  await openPage();
  await press("New query");
  await write("SELECT " + "a".repeat(2000));
  await click(".db-runbar .primary");
  await press("Add 2 rows to message");
  await type("Explain");
  await click(".chat-send");
  expect(send).toHaveBeenCalledWith({ task: 7, agent: 1 }, "Explain", [expect.objectContaining({ kind: "result" })], []);
  expect(inline).not.toHaveBeenCalled();
  expect(one(".ctx-chip-label").textContent).toContain("Shop");
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Explain");
});

it("keeps the rows chosen in each result of one connection apart", async () => {
  records = [read("second", 2), read("first", 1)];
  await render(true);
  await click(".ctx-activity");
  await settle(80);
  const block = (i: number) => document.querySelectorAll<HTMLElement>(".db-analysis .db-res")[i];
  const within = (i: number, label: string) => act(async () => [...block(i).querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === label)!.click());
  await within(0, "All rows");
  await within(1, "All rows");
  await act(async () => block(0).querySelector('tr[data-row="1"] td:nth-child(2)')!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 })));
  expect(block(0).querySelector(".is-picked")!.textContent).toContain("Tuesday");
  expect(block(1).querySelector(".is-picked")).toBeNull();
  await within(0, "Chart");
  expect(block(0).querySelector(".db-stats")!.textContent).toContain("Avg 17");
});

it("refreshes only the matching plugin and task, coalescing activity without opening a connection", async () => {
  await render(false);
  const activityCalls = () =>
    vi.mocked(api.pluginCall).mock.calls.filter(([, , p]) => (p as { command?: string }).command === "activity").length;
  const before = activityCalls();
  pending = { id: "review", reason: "Read report", connection: null, operation: null };
  await act(async () => {
    await emit("plugin-task-activity", [8, "sample"]);
    await emit("plugin-task-activity", [7, "other"]);
    await new Promise((resolve) => setTimeout(resolve, 110));
  });
  expect(activityCalls()).toBe(before);
  await act(async () => {
    await emit("plugin-task-activity", [7, "sample"]);
    await emit("plugin-task-activity", [7, "sample"]);
    await new Promise((resolve) => setTimeout(resolve, 110));
  });
  expect(activityCalls()).toBe(before + 1);
  expect(one(".ctx-activity.is-pending")).toBeTruthy();
  expect(schema).not.toHaveBeenCalled();
});

it("keeps SQL, selection and references across a failed list refresh, then allows retry", async () => {
  const send = vi.spyOn(api, "execute");
  await showReport();
  await press("Add 1 row to message");
  await write("SELECT unsaved");
  listFailed = true;
  await reload();
  expect(one(".ctx-activity").textContent).toContain("Try again");
  expect(one(".db-strip").textContent).toContain("Unavailable");
  expect(one(".ctx-chip-label").textContent).toContain("Shop");
  await type("Explain");
  await click(".chat-send");
  expect(send).not.toHaveBeenCalled();
  listFailed = false;
  await click(".db-strip button");
  await settle();
  expect(document.querySelector(".db-strip")).toBeNull();
  expect(written()).toBe("SELECT unsaved");
  expect(one(".is-picked").textContent).toContain("Tuesday");
  expect(one(".ctx-chip-label").textContent).toContain("Shop");
});

it("shows the active target before granting access to a duplicate name without attaching its address", async () => {
  duplicates = true;
  await render(true);
  await openPage();
  expect(one(".db-address").title).toBe("reader@staging:5432/shop");
  await tables();
  await click(".db-switch");
  await act(async () => document.querySelectorAll<HTMLButtonElement>(".db-tree .menu-list button")[1].click());
  await settle();
  expect(one(".db-address").title).toBe("reader@prod:5432/shop");
  await click(".plugin-page .db-pill");
  expect(grant).not.toHaveBeenCalled();
  await act(async () => document.querySelectorAll<HTMLButtonElement>(".db-level")[3].click());
  expect(grant).toHaveBeenCalledWith(expect.objectContaining({ id: "prod", access: "write" }));
  await settle();
  await press("Ask the agent", ".db-item.is-table");
  await click(".ctx-chip-label");
  expect(one(".ctx-preview").textContent).toContain('"prod"');
  expect(one(".ctx-preview").textContent).not.toContain("reader@");
  expect(one(".ctx-preview").textContent).not.toContain("5432");
});

it("shows results in the chat where they came up, as a line while the page beside has them", async () => {
  records = [read("later", 9), read("mid", 3, { title: "Devices by day" })];
  const said = (seq: number, at: number, text: string) => ({ task: 7, seq, at, agent: 1, type: "message", speaker: seq === 1 ? "user" : "agent", text }) as TaskEvent;
  vi.mocked(api.taskEvents).mockResolvedValue([said(1, 1000, "How many?"), said(2, 5000, "46 of them.")]);
  await render(true);
  await settle();
  const order = () => [...one(".chat-column").children].map((el) => el.getAttribute("data-db-card") ?? el.textContent);
  expect(order()).toEqual([expect.stringContaining("How many?"), "mid", expect.stringContaining("46 of them."), "later"]);
  expect(document.querySelectorAll(".chat-column > .db-res")).toHaveLength(2);
  await press("Show in the database page", '[data-db-card="mid"]');
  await settle(80);
  expect(document.querySelectorAll(".chat-column > .db-line")).toHaveLength(2);
  expect(one('.db-analysis [data-db-block="mid"]').className).toContain("is-hot");
});

it("folds the page to a strip that counts new results and brings it back as it was", async () => {
  await render(true);
  await openPage();
  await press("New query");
  await write("SELECT 1");
  await act(async () => page.fold(true));
  await settle();
  expect(one(".plugin-page").getBoundingClientRect().width).toBe(44);
  records = [read("one")];
  await act(async () => {
    await emit("plugin-task-activity", [7, "sample"]);
  });
  await settle(130);
  expect(page.shown?.folded).toBe(true);
  expect(one(".db-rail-tab b").textContent).toBe("1");
  // With the page folded the chat shows the result itself.
  await click(".db-rail-tab.is-on");
  await settle();
  expect(page.shown?.folded).toBe(false);
  expect(written()).toBe("SELECT 1");
  await act(async () => { page.grab(); page.drag(0.5); });
  expect(page.shown?.folded).toBe(true);
  await act(async () => page.open("database", "shop", 7));
  expect(page.shown?.folded, "its button brings it back").toBe(false);
  await act(async () => page.open("database", "shop", 7));
  expect(page.shown).toBeNull();
});

it("takes a result out of the analysis for good, and has nothing to go to for a write", async () => {
  records = [read("write", 3, { action: "execute", sql: "UPDATE t SET a = 1" }), read("stays", 2), read("goes", 1)];
  vi.mocked(api.taskEvents).mockResolvedValue([{ task: 7, seq: 1, at: 500, agent: 1, type: "message", speaker: "user", text: "Go" } as TaskEvent]);
  await render(true);
  await click(".ctx-activity");
  await settle(80);
  const shown = () => [...document.querySelectorAll(".db-analysis [data-db-block]")].map((b) => b.getAttribute("data-db-block")).filter((id) => id === "goes" || id === "stays");
  expect(shown()).toEqual(["goes", "stays"]);
  await press("Take out of the analysis", '[data-db-block="goes"]');
  await settle(80);
  expect(shown()).toEqual(["stays"]);
  expect(one('[data-db-card="write"]').tagName).toBe("SPAN");
  // Pointed at in the chat it is wanted again.
  await click('[data-db-card="goes"]');
  await settle(80);
  expect(shown()).toEqual(["goes", "stays"]);
});

describe("references from the page", () => {
  const chips = () => [...document.querySelectorAll(".ctx-chip-label")].map((c) => c.textContent);

  it("puts a table in the message of the task beside it, once", async () => {
    const send = vi.spyOn(api, "execute").mockResolvedValue({ ok: true } as Awaited<ReturnType<typeof api.execute>>);
    await render(true);
    await openPage();
    await tables();
    await press("Ask the agent", ".db-item.is-table");
    await press("Ask the agent", ".db-item.is-table");
    expect(chips()).toHaveLength(1);
    expect(chips()[0]).toContain("device");
    expect(document.activeElement).toBe(one(".chat-input textarea"));
    await type("Describe it");
    await click(".chat-send");
    expect(send).toHaveBeenCalledOnce();
    const { text } = send.mock.calls[0][0] as { text: string };
    const { duoloContext } = JSON.parse(text.slice(text.lastIndexOf("\n") + 1));
    expect(duoloContext).toEqual([expect.objectContaining({ kind: "table", alias: "db:Shop.device", data: { connection: "c", dialect: "sqlite", schema: "main", table: "device" } })]);
    expect(chips()).toEqual([]);
  });

  it("puts rows of a table in the message without the columns hidden", async () => {
    await render(true);
    await openPage();
    await tables();
  await click(".db-item.is-table button");
    await settle();
    await row(0);
    await press("Columns");
    await act(async () => [...document.querySelectorAll<HTMLElement>(".db-tools .menu-item")].find((x) => x.textContent!.startsWith("devices"))!.querySelector("input")!.click());
    await press("Add 1 row to message");
    await click(".ctx-chip-label");
    // Without the time it was read at, which can have a 29 of its own.
    const preview = one(".ctx-preview").textContent!.replace(/\d+:\d+:\d+/, "");
    expect(preview).toContain("Monday");
    expect(preview).not.toMatch(/Tuesday|devices|29/);
  });

  it("asks from the page when it covers the area, going on with the task it covers", async () => {
    await render(true);
    await openPage();
    await press("Use the full width");
    await settle();
    expect(document.querySelector(".chat-input")).toBeNull();
    await press("Ask the agent", ".db-item.is-table");
    await settle();
    const input = one(".db-ask-line textarea");
    expect(document.activeElement).toBe(input);
    expect([...document.querySelectorAll(".db-ask-more .db-chip")].map((c) => c.textContent)).toEqual(["ShopRead only", expect.stringContaining("device"), "Continue #7"]);
    await type("Describe it", ".db-ask-line textarea");
    ask.mockResolvedValueOnce(false);
    await press("Send");
    expect((input as HTMLTextAreaElement).value, "kept when it wasn't sent").toBe("Describe it");
    expect(page.shown?.full).toBe(true);
    await press("Send");
    await settle();
    const sent = ask.mock.calls[1][0];
    expect(sent).toMatchObject({ text: "Describe it", to: { task: 7 }, refs: [{ kind: "table", data: { connection: "c", table: "device" } }] });
    expect(page.shown?.full).toBe(false);
    await press("Use the full width");
    await settle();
    expect((one(".db-ask-line textarea") as HTMLTextAreaElement).value, "sent, so not there to send again").toBe("");
    // Nothing is allowed until it is sent, and then what the question showed.
    expect(grant).not.toHaveBeenCalled();
    await sent.prepare!("shop", 7);
    expect(grant).toHaveBeenCalledWith({ project: "shop", task: 7, id: "c", access: "read" });
  });

  it("hands the statement that failed to the agent with what the database said", async () => {
    await render(true);
    await openPage();
    await press("New query");
    await write("SELECT * FROM missing");
    vi.mocked(api.pluginCall).mockImplementationOnce(async () => {
      throw new Error("no such table: missing");
    });
    await click(".db-runbar .primary");
    await press("Ask the agent to fix it");
    await click(".ctx-chip-label");
    expect(one(".ctx-preview").textContent).toContain("SELECT * FROM missing");
    expect(one(".ctx-preview").textContent).toContain("no such table: missing");
  });

  it("offers what the user's own query returned in the mention picker", async () => {
    await showReport(0);
    await type("Explain @");
    await click(".ctx-menu button:last-child");
    expect(one(".ctx-menu").textContent).toContain("1 of 1");
  });

  it("goes on with the same page when another task is opened beside it", async () => {
    await showReport();
    await press("Add 1 row to message");
    await render(true, "idle", agent, { ...task, id: 8 } as Task);
    await settle();
    // The draft's references are the other task's; the query stays open.
    expect(chips()).toEqual([]);
    expect(written()).toBe("SELECT day, devices FROM report");
    await press("Add 1 row to message");
    expect(chips()).toHaveLength(1);
  });
});
