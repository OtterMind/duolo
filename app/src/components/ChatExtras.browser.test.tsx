import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { api, type Agent, type Task, type TaskEvent, type ToolDetail } from "../lib/api";
import { isMac } from "../lib/platform";
import type { Voice } from "../lib/voice";
import { ChatView, keepItem } from "./ChatView";
import { findText } from "./ChatFind";
import { commandAt, matching } from "./ChatCommands";
import { patchLines } from "./ToolCall";
import { forgetDrafts, TaskContext } from "./TaskContext";
import "../styles.css";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
const voice = { phase: { kind: "idle" }, ready: false } as Voice;
const base = { id: 1, status: "idle", kind: "toy", name: "Test" } as Agent;
const onError = vi.fn();
const event = (seq: number, e: object) => ({ task: 7, seq, at: seq, agent: 1, ...e }) as unknown as TaskEvent;
const said = (seq: number, speaker: string, text: string) => event(seq, { type: "message", speaker, text });
const detail = (over: Partial<ToolDetail>): ToolDetail => ({ id: "c", input: "", output: "", files: [], steps: [], failed: false, ...over });

beforeEach(() => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  vi.spyOn(api, "taskActions").mockResolvedValue([]);
  vi.spyOn(api, "rewindPoints").mockResolvedValue([]);
  onError.mockClear();
});
afterEach(async () => {
  await act(async () => root.unmount());
  forgetDrafts();
  clearMocks();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

async function show(events: TaskEvent[], agent: Partial<Agent> = {}) {
  vi.spyOn(api, "taskEvents").mockResolvedValue(events);
  const shown = { ...base, ...agent } as Agent;
  const task = { id: 7, inPlace: true, agents: [shown] } as unknown as Task;
  await act(async () =>
    root.render(
      <TaskContext task={task}>
        <div style={{ height: 600, width: 800, display: "flex" }}>
          <ChatView task={task} agent={shown} voice={voice} setVoiceTarget={() => {}} onError={onError} />
        </div>
      </TaskContext>,
    ),
  );
}
const one = (selector: string) => document.querySelector<HTMLElement>(selector)!;
const button = (label: string) => one(`button[aria-label="${label}"]`);
const click = (el: Element) => act(async () => (el as HTMLElement).click());
const type = (value: string) =>
  act(async () => {
    const input = one(".chat-input textarea") as HTMLTextAreaElement;
    input.focus();
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(input, value);
    input.setSelectionRange(value.length, value.length);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
const press = (el: Element, key: string) =>
  act(async () => void el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })));

it("opens a call into what it gave back, and a turn into the files it changed", async () => {
  const details: Record<string, ToolDetail> = {
    r1: detail({ input: "cargo test", output: "2 failed", failed: true }),
    e1: detail({ files: [{ path: "a.ts", patch: "@@ -4,2 +4,2 @@\n same\n-old\n+new\n" }] }),
  };
  const ask = vi.spyOn(api, "toolDetail").mockImplementation(async (_, call) => details[call] ?? null);
  await show([
    said(1, "user", "Fix it"),
    event(2, { type: "tool", tool: "Edit", target: "a.ts", call: { id: "e1", insertions: 1, deletions: 1 } }),
    said(3, "agent", "Testing"),
    event(4, { type: "tool", tool: "Search", target: "x", call: { id: "r1", failed: true } }),
    said(5, "agent", "Done"),
  ]);
  const calls = [...document.querySelectorAll(".chat-call > .chat-tool")];
  expect(calls.length).toBe(2);
  expect(calls[1].textContent).toContain("Failed");
  await click(calls[1]);
  expect(one(".chat-call-body").textContent).toContain("2 failed");
  expect(ask).toHaveBeenCalledWith({ task: 7, agent: 1 }, "r1");
  await click(calls[1]);

  const changes = one(".chat-changes .chat-group-head");
  expect(changes.textContent).toBe("1 file changed+1−1");
  await click(changes);
  await click(one(".chat-changes .chat-call > .chat-tool"));
  const rows = [...document.querySelectorAll(".chat-changes .diff-line")].map((r) => r.textContent);
  expect(rows).toEqual(["44 same", "5-old", "5+new"]);
});

it("offers the agent's commands while the first word is one", async () => {
  const ask = vi.spyOn(api, "chatCommands").mockResolvedValue([
    { name: "/compact", description: "Make room", hint: "" },
    { name: "/review", description: "Review the change", hint: "[base]" },
  ]);
  await show([]);
  expect(ask).not.toHaveBeenCalled();
  await type("/");
  expect(document.querySelectorAll(".chat-commands button").length).toBe(2);
  await type("/re");
  expect(one(".chat-commands").textContent).toContain("Review the change");
  await press(one(".chat-input textarea"), "Enter");
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("/review ");
  expect(document.querySelector(".chat-commands")).toBeNull();
  expect(ask).toHaveBeenCalledTimes(1);

  expect([commandAt("/a b", 4), commandAt("say /a", 6), commandAt("$x", 2)]).toEqual([null, null, "$x"]);
  const names = ["/precompact", "/compact", "$compact"].map((name) => ({ name, description: "", hint: "" }));
  expect(matching(names, "/comp").map((c) => c.name)).toEqual(["/compact", "/precompact"]);
});

it("shows how full the context is and compacts it", async () => {
  vi.spyOn(api, "chatCommands").mockResolvedValue([{ name: "/compact", description: "", hint: "" }]);
  const execute = vi.spyOn(api, "execute").mockResolvedValue({ ok: true });
  await show([], { context: { tokens: 90_000, window: 200_000 } });
  await click(one(".chat-context > button"));
  expect(one(".chat-context-menu").textContent).toContain("Context 45% full (90k of 200k tokens)");
  await click(one(".chat-context-menu .btn"));
  expect(execute).toHaveBeenCalledWith({ type: "send_message", task: 7, text: "/compact" });
});

it("stops one of the things running in the background", async () => {
  const stop = vi.spyOn(api, "stopBackground").mockResolvedValue(true);
  vi.spyOn(api, "toolDetail").mockResolvedValue(detail({ steps: [{ tool: "Read", target: "b.ts" }, { tool: "", target: "Looks fine" }] }));
  const task = { call: "c", command: false, doing: "Read b.ts", tools: 1, startedAt: Date.now(), stoppable: true };
  await show([], { background: [{ ...task, id: "a", name: "Check the tests" }, { ...task, id: "b", name: "Other", stoppable: false }] });
  expect(one(".chat-background-head").textContent).toBe("2 running in the background");
  await click(one(".chat-background-row .chat-tool"));
  expect(one(".chat-steps").textContent).toBe("Readb.tsLooks fine");
  expect(document.querySelectorAll('[aria-label="Stop this one"]').length).toBe(1);
  await click(button("Stop this one"));
  expect(stop).toHaveBeenCalledWith({ task: 7, agent: 1 }, "a");
});

it("goes back to before a message, with the files when asked", async () => {
  vi.spyOn(api, "rewindPoints").mockResolvedValue([{ seq: 3, files: true }]);
  const rewind = vi.spyOn(api, "rewindChat").mockResolvedValue(null);
  await show([said(1, "user", "One"), said(2, "agent", "Yes"), said(3, "user", "Two"), said(4, "agent", "Done")]);
  expect(document.querySelectorAll('[aria-label="Go back to before this message"]').length).toBe(1);
  await click(button("Go back to before this message"));
  await click(one(".dialog .btn.danger"));
  expect(rewind).toHaveBeenCalledWith({ task: 7, agent: 1 }, 3, true);
  expect(document.querySelector(".dialog")).toBeNull();
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Two");
});

it("gives back what was typed, also when the files did not go back", async () => {
  vi.spyOn(api, "rewindPoints").mockResolvedValue([{ seq: 1, files: true }]);
  const problem = { code: "rewindFilesFailed", params: { reason: "locked" }, message: "" };
  let answer = (_: unknown) => {};
  vi.spyOn(api, "rewindChat").mockReturnValue(new Promise((resolve) => (answer = resolve)));
  const context = JSON.stringify({ duoloContext: [{ label: "a.ts", data: { path: "a.ts" } }] });
  await show([said(1, "user", `Fix this\n\nAttached context:\n${context}`), said(2, "agent", "Done")]);
  await click(button("Go back to before this message"));
  await click(one(".dialog .btn.danger"));
  await press(one(".dialog"), "Escape");
  expect(document.querySelector(".dialog")).not.toBeNull();
  await act(async () => answer(problem));
  expect((one(".chat-input textarea") as HTMLTextAreaElement).value).toBe("Fix this");
  expect(onError).toHaveBeenCalledWith(problem);
  expect(document.querySelector(".dialog")).toBeNull();
});

it("names every file a single call changed", async () => {
  const files = [{ path: "a.ts", insertions: 2 }, { path: "b.ts", insertions: 30, deletions: 1 }];
  const patch = (path: string) => ({ path, patch: `@@ -1,0 +1,1 @@\n+in ${path}\n` });
  vi.spyOn(api, "toolDetail").mockResolvedValue(detail({ files: [patch("a.ts"), patch("b.ts")] }));
  await show([
    said(1, "user", "Go"),
    event(2, { type: "tool", tool: "Edit", target: "a.ts", call: { id: "e", insertions: 32, deletions: 1, files } }),
    said(3, "agent", "Done"),
  ]);
  const changes = one(".chat-changes");
  expect(changes.textContent).toBe("2 files changed+32−1");
  await click(one(".chat-changes .chat-group-head"));
  const rows = [...changes.querySelectorAll(".chat-tool")];
  expect(rows.map((row) => row.textContent)).toEqual(["a.ts+2", "b.ts+30−1"]);
  await click(rows[1]);
  expect(one(".chat-changes .chat-call-body").textContent).toContain("in b.ts");
  expect(one(".chat-changes .chat-call-body").textContent).not.toContain("in a.ts");
});

it("leaves out what was taken back", async () => {
  await show([
    said(1, "user", "One"),
    said(2, "user", "Two"),
    event(3, { type: "tool", tool: "Edit", target: "a.ts", call: { id: "e", insertions: 1 } }),
    event(4, { type: "rewound", to: 2, saved: "0123456789abcdef" }),
    event(5, { type: "compacted" }),
  ]);
  const text = one(".chat-column").textContent;
  expect(text).toContain("One");
  expect(text).not.toContain("Two");
  expect(text).not.toContain("a.ts");
  expect(text).toContain("commit 0123456789.");
  expect(text).toContain("summed up to make room");
  const back = (seq: number, saved?: string) => event(seq, { type: "rewound", to: 1, saved }) as Parameters<typeof keepItem>[1];
  expect(keepItem([back(4), back(5, "c")], back(6)).map((i) => i.seq)).toEqual([5, 6]);
});

it("finds words in the chat, across formatting but not across messages", async () => {
  await show([said(1, "user", "Rename the parser"), said(2, "agent", "The **pars**er is renamed"), said(3, "agent", "par"), said(4, "agent", "ser")]);
  expect(findText(one(".chat-column"), "PARSER").map((r) => r.toString())).toEqual(["parser", "parser"]);
  const keys = isMac ? { metaKey: true } : { ctrlKey: true };
  await act(async () => {
    window.dispatchEvent(
      new CustomEvent("duolo:task-shortcut", { detail: new KeyboardEvent("keydown", { key: "f", code: "KeyF", cancelable: true, ...keys }) }),
    );
  });
  const input = one(".chat-find input") as HTMLInputElement;
  const search = async (word: string) => {
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, word);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => { await new Promise((done) => setTimeout(done, 200)); });
  };
  await search("parser");
  expect(one(".chat-find-count").textContent).toBe("2/2");
  await press(input, "Enter");
  expect(one(".chat-find-count").textContent).toBe("1/2");
  // Both matches have index zero, but the new one is in a different message.
  const target = findText(one(".chat-column"), "renamed")[0].startContainer.parentElement!;
  const scroll = vi.spyOn(target, "scrollIntoView");
  await search("renamed");
  expect(one(".chat-find-count").textContent).toBe("1/1");
  expect(scroll).toHaveBeenCalledTimes(1);
  await press(input, "Escape");
  expect(document.querySelector(".chat-find")).toBeNull();
});

it("keeps a thought among the tools, closed", async () => {
  await show([
    event(1, { type: "tool", tool: "Read", target: "a", call: { id: "1" } }),
    event(2, { type: "thought", text: "It must be **b**" }),
    event(3, { type: "tool", tool: "Read", target: "b", call: { id: "2" } }),
  ]);
  expect(one(".chat-group-count").textContent).toBe("2 tool calls");
  await click(one(".chat-group-head"));
  expect(one(".chat-thought-line").textContent).toBe("It must be b");
});

it("numbers the lines of a patch", () => {
  const lines = patchLines("@@ -1 +1,2 @@\n a\n+b\n@@ -9,2 +10 @@\n c\n-d\n");
  expect(lines.map((l) => [l.kind, "old" in l ? l.old : undefined, "new" in l ? l.new : undefined])).toEqual([
    ["hunk", undefined, undefined],
    ["context", 1, 1],
    ["added", undefined, 2],
    ["hunk", undefined, undefined],
    ["context", 9, 10],
    ["deleted", 10, undefined],
  ]);
});
