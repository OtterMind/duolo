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
  reviews: true,
  install: "",
  tooOld: null,
  app: "",
  signedIn: true,
  canInstall: false,
  canUpdate: false,
  canSignIn: false,
});

/** More agents than fit in the panel's 600px next to the bar's other controls. */
const many = Array.from({ length: 24 }, (_, i) => agent(`agent-${i}`));

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

/** The new-task bar as the panel lays it out: the picker, the surface toggle, then attach, voice and send. */
function renderBar(selected: string) {
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  const bar = (picked: string) => (
    <div className="new-task">
      <div className="new-task-bar">
        <AgentPicker agents={many} selected={picked} menuOpen={false} onMenu={() => {}} onPick={() => {}} />
        <div className="segmented">
          <button className="icon-btn">T</button>
          <button className="icon-btn">C</button>
        </div>
        <span className="grow" />
        <button className="icon-btn">A</button>
        <button className="icon-btn">M</button>
        <button className="send-btn">S</button>
      </div>
    </div>
  );
  act(() => root!.render(bar(selected)));
  return (picked: string) => act(() => root!.render(bar(picked)));
}

describe("AgentPicker", () => {
  it("scrolls instead of pushing the send button out of the panel", () => {
    renderBar("agent-0");
    const panel = document.querySelector<HTMLElement>(".new-task")!.getBoundingClientRect();
    const send = document.querySelector<HTMLElement>(".send-btn")!.getBoundingClientRect();
    expect(send.right, "the send button is inside the panel").toBeLessThanOrEqual(panel.right);
    expect(send.width, "the send button keeps its size").toBeGreaterThan(20);
    const strip = document.querySelector<HTMLElement>(".agent-pills")!;
    expect(strip.scrollWidth, "the agents overflow the row").toBeGreaterThan(strip.clientWidth);
    expect(strip.classList.contains("cut-end"), "the cut-off end fades").toBe(true);
    expect(strip.classList.contains("cut-start")).toBe(false);
  });

  it("keeps the chosen agent in view", () => {
    const pick = renderBar("agent-0");
    pick("agent-23");
    const strip = document.querySelector<HTMLElement>(".agent-pills")!;
    const pill = strip.querySelector<HTMLElement>(".agent-pill.is-on")!;
    const s = strip.getBoundingClientRect();
    const p = pill.getBoundingClientRect();
    expect(p.left).toBeGreaterThanOrEqual(s.left - 0.5);
    expect(p.right).toBeLessThanOrEqual(s.right + 0.5);
    expect(strip.classList.contains("cut-start"), "the start is now cut").toBe(true);
  });
});
