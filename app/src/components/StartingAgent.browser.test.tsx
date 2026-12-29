import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import "../styles.css";
import { api, type Agent, type Task, type TaskEvent } from "../lib/api";
import * as terminals from "../lib/terminals";
import { AgentTerminal } from "./AgentTerminal";

const agent = { id: 0, kind: "toy", name: "Toy", role: "writer", status: "idle", session: 7, surface: "terminal" } as Agent;
const task = { id: 91, agents: [agent], worktree: "/work" } as Task;
const said = (seq: number, speaker: "user" | "agent", text: string) =>
  ({ type: "message", task: 91, seq, at: seq, agent: 0, speaker, text }) as TaskEvent;

let root: Root;
let host: HTMLDivElement;
let print: (bytes: Uint8Array) => void;

beforeEach(() => {
  mockIPC(() => null, { shouldMockEvents: true });
  vi.spyOn(api, "taskEvents").mockResolvedValue([said(1, "user", "Fix the tax"), said(2, "agent", "Fixed in tax.ts")]);
  vi.spyOn(api, "attach").mockImplementation(async (_ref, _session, onOutput) => void (print = onOutput as typeof print));
  host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "display:flex;width:800px;height:500px";
  root = createRoot(host);
});

afterEach(async () => {
  root.unmount();
  // The conversation stops listening a moment later, through the mocks.
  await new Promise((resolve) => setTimeout(resolve, 50));
  terminals.disposeTask(91);
  host.remove();
  vi.restoreAllMocks();
  clearMocks();
});

const overlay = () => host.querySelector(".agent-starting");
const output = (text: string) => print(new TextEncoder().encode(text));

it("shows the recorded conversation until the agent draws", async () => {
  const pending = vi.spyOn(api, "firstStartPending").mockResolvedValue(false);
  root.render(<AgentTerminal task={task} agent={agent} onError={vi.fn()} />);
  await vi.waitFor(() => expect(api.attach).toHaveBeenCalled());
  expect(overlay(), "not for a moment only").toBeNull();
  // What a terminal is asked first shows nothing.
  output("\x1b[?2031h\x1b]11;?\x07\x1b[?25l\x1b[2J");
  await vi.waitFor(() => expect(overlay()?.textContent).toContain("Fixed in tax.ts"), { timeout: 4000 });
  expect(overlay()!.textContent).toContain("Fix the tax");
  expect(overlay()!.querySelector("[role=status]")!.textContent).toBe("Starting Toy…");
  expect(pending, "only once it is slow").not.toHaveBeenCalled();
  output("\x1b[5;3HAsk anything");
  await vi.waitFor(() => expect(overlay()).toBeNull());
  // Cleared for its next frame: it has started all the same.
  output("\x1b[2J");
  await new Promise((resolve) => setTimeout(resolve, 1500));
  expect(overlay()).toBeNull();
}, 10_000);

it("reads the agent's own records when Duolo's lack what was said in the terminal", async () => {
  vi.spyOn(api, "unrecordedTurns").mockResolvedValue([{ user: true, text: "And the rounding?" }, { user: false, text: "Rounded too" }]);
  root.render(<AgentTerminal task={task} agent={agent} onError={vi.fn()} />);
  await vi.waitFor(() => expect(overlay()?.textContent).toContain("Rounded too"), { timeout: 4000 });
  expect(overlay()!.textContent).toContain("And the rounding?");
  expect(overlay()!.textContent, "one or the other").not.toContain("Fixed in tax.ts");
}, 10_000);

it("shows only that agent's part of the task", async () => {
  const other = { ...said(3, "agent", "Looks good to me"), agent: 1 } as TaskEvent;
  vi.spyOn(api, "taskEvents").mockResolvedValue([said(1, "user", "Fix the tax"), said(2, "agent", "Fixed in tax.ts"), other]);
  root.render(<AgentTerminal task={task} agent={agent} onError={vi.fn()} />);
  await vi.waitFor(() => expect(overlay()?.textContent).toContain("Fixed in tax.ts"), { timeout: 4000 });
  expect(overlay()!.textContent).not.toContain("Looks good to me");
}, 10_000);

it("says that a slow agent is downloading, and lets the user see the terminal", async () => {
  vi.spyOn(api, "firstStartPending").mockResolvedValue(true);
  const now = Date.now();
  root.render(<AgentTerminal task={task} agent={agent} onError={vi.fn()} />);
  await vi.waitFor(() => expect(api.attach).toHaveBeenCalled());
  vi.spyOn(Date, "now").mockImplementation(() => now + 65_000);
  const reason = () => overlay()?.querySelector(".agent-starting-status p")?.textContent;
  await vi.waitFor(() => expect(reason()).toContain("downloading"), { timeout: 4000 });
  expect(overlay()!.querySelector("time")!.textContent).toMatch(/^1:0\d$/);
  overlay()!.querySelector<HTMLElement>(".agent-starting-status button")!.click();
  await vi.waitFor(() => expect(overlay()).toBeNull());
}, 10_000);

it("leaves a shell alone", async () => {
  root.render(<AgentTerminal task={task} agent={{ ...agent, kind: "shell", role: "shell" }} onError={vi.fn()} />);
  await vi.waitFor(() => expect(api.attach).toHaveBeenCalled());
  await new Promise((resolve) => setTimeout(resolve, 1500));
  expect(overlay()).toBeNull();
}, 10_000);
