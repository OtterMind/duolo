import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

import { api, type Agent, type WaitingMessage } from "../lib/api";
import { returnToInput, useReturned } from "./TaskContext";
import { WaitingMessages } from "./WaitingMessages";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | undefined;
let host: HTMLElement;

afterEach(() => {
  act(() => root?.unmount());
  host.remove();
  vi.restoreAllMocks();
});

const message = (over: Partial<WaitingMessage> = {}): WaitingMessage => ({
  id: 7,
  text: "Also lint",
  images: [],
  removable: true,
  movable: true,
  held: false,
  ...over,
});

function render(waiting: WaitingMessage[], status = "running") {
  const onEdit = vi.fn();
  const agent = { id: 1, name: "Claude Code", status, waiting } as unknown as Agent;
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  act(() => root!.render(<WaitingMessages task={3} agent={agent} onEdit={onEdit} onError={() => {}} />));
  return onEdit;
}

const button = (label: string) => host.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
const click = (label: string) => act(async () => button(label)!.click());

it("shows what the agent has not read, and sends it now", async () => {
  const send = vi.spyOn(api, "sendWaitingNow").mockResolvedValue();
  render([message()]);
  expect(host.textContent).toContain("Also lint");
  expect(host.textContent).toContain("Claude Code hasn't read this yet");
  await click("Stop Claude Code and send this now");
  expect(send).toHaveBeenCalledWith({ task: 3, agent: 1 }, 7);
});

it("puts a message back in the input only when the agent had not read it", async () => {
  const withdraw = vi.spyOn(api, "withdrawWaiting").mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  const onEdit = render([message({ held: true })], "idle");
  expect(host.textContent).toContain("On hold since you stopped Claude Code");
  expect(button("Send")).not.toBeNull();
  await click("Edit");
  expect(onEdit).not.toHaveBeenCalled();
  await click("Edit");
  expect(withdraw).toHaveBeenCalledTimes(2);
  expect(onEdit).toHaveBeenCalledWith(message({ held: true }));
});

it("offers to take back only what can be", () => {
  render([message({ removable: false })]);
  expect(button("Edit")).toBeNull();
  expect(button("Don't send")).toBeNull();
});

it("says that sending now ends the turn while the agent asks something", () => {
  render([message()], "needs_input");
  expect(button("Stop Claude Code and send this now")).not.toBeNull();
});

it("keeps a message taken back after its chat was closed for when it opens again", () => {
  const taken: string[] = [];
  const Composer = () => {
    useReturned(3, (m) => taken.push(m.text));
    return null;
  };
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  returnToInput(3, { text: "First", images: [] });
  returnToInput(4, { text: "Another task's", images: [] });
  act(() => root!.render(<Composer />));
  expect(taken).toEqual(["First"]);
  returnToInput(3, { text: "Second", images: [] });
  expect(taken).toEqual(["First", "Second"]);
});

it("offers another order only for what the agent was not handed", async () => {
  const move = vi.spyOn(api, "moveWaiting").mockResolvedValue(true);
  render([message({ id: 1, movable: false }), message({ id: 2 })]);
  expect(host.querySelector(".chat-waiting-grip")).toBeNull();
  render([message({ id: 1, movable: false }), message({ id: 2 }), message({ id: 3 })]);
  const grips = [...host.querySelectorAll<HTMLButtonElement>(".chat-waiting-grip")];
  expect(grips.length).toBe(2);
  const press = (grip: HTMLElement, key: string) =>
    act(async () => void grip.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })));
  await press(grips[0], "ArrowUp");
  expect(move).not.toHaveBeenCalled();
  await press(grips[1], "ArrowUp");
  expect(move).toHaveBeenLastCalledWith({ task: 3, agent: 1 }, 3, 2);
});

it("puts what waits in another order, with the keyboard or by dragging", async () => {
  const move = vi.spyOn(api, "moveWaiting").mockResolvedValue(true);
  render([message({ id: 1, text: "A" }), message({ id: 2, text: "B" }), message({ id: 3, text: "C" })]);
  const grips = [...host.querySelectorAll<HTMLButtonElement>(".chat-waiting-grip")];
  const press = (grip: HTMLElement, key: string) =>
    act(async () => void grip.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })));
  await press(grips[0], "ArrowUp");
  expect(move).not.toHaveBeenCalled();
  await press(grips[0], "ArrowDown");
  expect(move).toHaveBeenLastCalledWith({ task: 3, agent: 1 }, 1, 3);
  await press(grips[1], "ArrowDown");
  expect(move).toHaveBeenLastCalledWith({ task: 3, agent: 1 }, 2, null);

  grips[2].setPointerCapture = () => {};
  const point = (kind: string, clientY: number) =>
    act(async () => void grips[2].dispatchEvent(new PointerEvent(kind, { clientY, button: 0, pointerId: 1, bubbles: true })));
  const top = host.querySelector(".chat-waiting")!.getBoundingClientRect().top;
  await point("pointerdown", grips[2].getBoundingClientRect().top);
  await point("pointermove", top + 1);
  expect(host.querySelector(".chat-waiting.is-before")!.textContent).toContain("A");
  await point("pointerup", top + 1);
  expect(move).toHaveBeenLastCalledWith({ task: 3, agent: 1 }, 3, 1);
});
