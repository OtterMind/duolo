import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import "../styles.css";
import type { AgentOption } from "../lib/agents";
import { AgentPicker } from "./NewTaskPanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const agent = (id: string): AgentOption => ({
  id,
  name: `Agent ${id}`,
  installed: true,
  command: id,
  reviews: true,
  install: "",
  tooOld: null,
  app: "",
  appOpens: false,
  signedIn: true,
  canInstall: false,
  canUpdate: false,
  canSignIn: false,
});

/** More agents than fit in the panel's 600px next to the bar's other controls; every third isn't installed. */
const many = Array.from({ length: 24 }, (_, i) => ({ ...agent(`agent-${i}`), installed: i % 3 !== 1 }));

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

/** The new-task bar as the panel lays it out: the picker, the surface toggle, then attach, voice and send. */
function renderBar(selected: string, menuOpen = false) {
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  const picks: string[] = [];
  act(() =>
    root!.render(
      <div className="new-task">
        <div className="new-task-bar">
          <AgentPicker agents={many} selected={selected} menuOpen={menuOpen} onMenu={() => {}} onPick={(id) => picks.push(id)} />
          <div className="segmented">
            <button className="icon-btn">T</button>
            <button className="icon-btn">C</button>
          </div>
          <span className="grow" />
          <button className="icon-btn">A</button>
          <button className="icon-btn">M</button>
          <button className="send-btn">S</button>
        </div>
      </div>,
    ),
  );
  return picks;
}

describe("AgentPicker", () => {
  it("is one dropdown that keeps the send button inside the panel", () => {
    renderBar("agent-0");
    const panel = document.querySelector<HTMLElement>(".new-task")!.getBoundingClientRect();
    const send = document.querySelector<HTMLElement>(".send-btn")!.getBoundingClientRect();
    expect(send.right, "the send button is inside the panel").toBeLessThanOrEqual(panel.right);
    expect(send.width, "the send button keeps its size").toBeGreaterThan(20);
    const picker = document.querySelector<HTMLElement>(".agent-picker")!;
    expect(picker.querySelectorAll("button")).toHaveLength(1);
    expect(picker.textContent).toContain("Agent agent-0");
  });

  it("lists installed agents first, then the rest, then the terminal", () => {
    const picks = renderBar("agent-5", true);
    const installed = many.filter((a) => a.installed).length;
    // Many not installed: folded behind one row until asked for.
    const folded = [...document.querySelectorAll<HTMLElement>(".agent-picker .menu-item")];
    expect(folded).toHaveLength(installed + 2);
    act(() => folded[installed].click());
    const items = [...document.querySelectorAll<HTMLElement>(".agent-picker .menu-item")];
    expect(items).toHaveLength(many.length + 1);
    expect(items.slice(0, installed).every((i) => !i.classList.contains("is-disabled"))).toBe(true);
    expect(items.slice(installed, many.length).every((i) => i.classList.contains("is-disabled"))).toBe(true);
    act(() => items[items.length - 1].click());
    act(() => items[1].click());
    expect(picks).toEqual(["shell", "agent-2"]);
  });
});
