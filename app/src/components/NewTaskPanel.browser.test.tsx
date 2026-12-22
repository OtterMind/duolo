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
  appOpens: false,
  signedIn: true,
  canInstall: false,
  canUpdate: false,
  canSignIn: false,
});

/** More agents than fit in the toolbar. Every third one isn't installed. */
const many = Array.from({ length: 24 }, (_, i) => ({ ...agent(`agent-${i}`), installed: i % 3 !== 1 }));

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

function renderPicker(selected: string, menuOpen = false) {
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  const picks: string[] = [];
  act(() =>
    root!.render(
      <AgentPicker agents={many} selected={selected} menuOpen={menuOpen} onMenu={() => {}} onPick={(id) => picks.push(id)} />,
    ),
  );
  return picks;
}

describe("AgentPicker", () => {
  it("shows only the selected agent until the menu opens", () => {
    renderPicker("agent-0");
    const picker = document.querySelector<HTMLElement>(".agent-picker")!;
    expect(picker.querySelectorAll("button")).toHaveLength(1);
    expect(picker.textContent).toContain("Agent agent-0");
  });

  it("lists installed agents first, then the rest, then the terminal", () => {
    const picks = renderPicker("agent-5", true);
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
