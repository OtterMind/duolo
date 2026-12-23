import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type AgentModels, type Surface } from "../lib/api";
import { ModelMenu, type ModelChoice } from "./ModelMenu";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const models = (over: Partial<AgentModels> = {}): AgentModels => ({
  account: "",
  models: [
    { id: "opus", name: "Opus 5.5", description: "", default: true },
    { id: "haiku", name: "Haiku 5.5", description: "Fastest", default: false },
  ],
  terminal: true,
  checkedAt: 1,
  canList: true,
  stale: false,
  ...over,
});

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  clearMocks();
  vi.restoreAllMocks();
});

async function render(found: AgentModels | ((refresh: string) => AgentModels), surface: Surface, value: ModelChoice | null) {
  mockIPC(() => undefined, { shouldMockEvents: true });
  const asked: string[] = [];
  vi.spyOn(api, "agentModels").mockImplementation(async (_agent, _account, refresh) => {
    asked.push(refresh);
    return typeof found === "function" ? found(refresh) : found;
  });
  const picks: (ModelChoice | null)[] = [];
  const draw = (surface: Surface, value: ModelChoice | null) =>
    root!.render(
      <ModelMenu agent="toy" account={null} surface={surface} listed value={value} onPick={(m) => picks.push(m)} />,
    );
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => draw(surface, value));
  return { picks, asked, redraw: (s: Surface, v: ModelChoice | null) => act(async () => draw(s, v)) };
}

const chip = () => document.querySelector<HTMLButtonElement>(".model-picker .chip")!;
const items = () => [...document.querySelectorAll<HTMLButtonElement>(".model-picker .menu-item")];

describe("ModelMenu", () => {
  it("uses the project host's default model and only its advertised controls", async () => {
    const remote = vi.fn();
    mockIPC((cmd, args) => {
      if (cmd !== "host_call") return;
      remote(args);
      return models({ terminal: false, chatEffort: true, models: [
        { id: "test", default: true, efforts: ["one", "two"], defaultEffort: "one" },
      ] });
    }, { shouldMockEvents: true });
    const pick = vi.fn();
    root = createRoot(document.body.appendChild(document.createElement("div")));
    await act(async () => root!.render(
      <ModelMenu agent="remote" account={null} host="wsl:Test" surface="chat" listed value={null} onPick={pick} />,
    ));
    expect(remote).toHaveBeenCalledWith({
      host: "wsl:Test", method: "agent_models", args: { agent: "remote", account: null, refresh: "never" },
    });
    act(() => chip().click());
    expect(document.querySelector(".effort-fast, .effort-persistent")).toBeNull();
    const slider = document.querySelector<HTMLInputElement>(".effort-track input")!;
    expect(slider.max).toBe("1");
    act(() => {
      slider.value = "1";
      slider.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(pick).toHaveBeenCalledWith({ id: "", typed: false, effort: "two", fast: null });
  });

  it("drops chat-only tuning exactly once when switching to a terminal", async () => {
    const value = { id: "opus", typed: false, effort: "deep", fast: true };
    const { picks, redraw } = await render(models({
      terminal: false, chatEffort: true, models: [{ id: "opus", efforts: ["deep"], fastTier: "fast" }],
    }), "chat", value);
    await redraw("terminal", value);
    expect(picks).toEqual([null]);
  });

  it("starts on Default and picks one of the agent's models", async () => {
    const { picks } = await render(models(), "terminal", null);
    expect(chip().textContent).toContain("Default");
    act(() => chip().click());
    // Default names the one the agent would use.
    expect(items().map((i) => i.textContent)).toEqual([
      expect.stringContaining("Opus 5.5"),
      expect.stringContaining("Opus 5.5"),
      expect.stringContaining("Haiku 5.5"),
    ]);
    act(() => items()[2].click());
    expect(picks).toEqual([{ id: "haiku", typed: false }]);
    expect(chip().getAttribute("aria-expanded")).toBe("true");
  });

  it("looks a stale list up again in the background", async () => {
    const { asked } = await render(
      (refresh) => (refresh === "never" ? models({ models: [], stale: true }) : models()),
      "terminal",
      null,
    );
    expect(asked).toEqual(["never", "stale"]);
    act(() => chip().click());
    expect(items()).toHaveLength(3);
  });

  it("takes a model typed in", async () => {
    const { picks } = await render(models({ models: [], canList: false }), "terminal", null);
    act(() => chip().click());
    const input = document.querySelector<HTMLInputElement>(".model-picker input")!;
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    act(() => {
      set.call(input, "gpt-7");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(items()[0].textContent).toContain("gpt-7");
    act(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    expect(picks).toEqual([{ id: "gpt-7", typed: true }]);
    // No list to refresh: no refresh button.
    expect(document.querySelector(".model-title .icon-btn")).toBeNull();
  });

  it("accepts a hidden id by hand without offering it in the menu", async () => {
    const { picks } = await render(models({ models: [{ id: "main" }, { id: "old", hidden: true }] }), "chat", null);
    act(() => chip().click());
    expect(items()).toHaveLength(2);
    expect(items().map((i) => i.textContent).join(" ")).not.toContain("old");
    const input = document.querySelector<HTMLInputElement>(".model-picker input")!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "old");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    act(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    expect(picks).toEqual([{ id: "old", typed: true }]);
  });

  it("searches models listed by id alone", async () => {
    // As the backend sends them: no name, description or default when there are none.
    await render(models({ models: [{ id: "kilo/a" }, { id: "kilo/b" }] }), "terminal", null);
    act(() => chip().click());
    const input = document.querySelector<HTMLInputElement>(".model-picker input")!;
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    act(() => {
      set.call(input, "/b");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(items().map((i) => i.textContent)).toContainEqual(expect.stringContaining("kilo/b"));
    expect(items().map((i) => i.textContent)).not.toContainEqual(expect.stringContaining("kilo/a"));
  });

  it("keeps a selection missing from a partial catalog", async () => {
    const { picks } = await render(models(), "terminal", { id: "custom", typed: false });
    expect(chip().textContent).toContain("custom");
    expect(picks).toEqual([]);
  });

  it("goes back to Default when the mode doesn't offer the model picked", async () => {
    const chatOnly = models({ terminal: false });
    const { picks, redraw } = await render(chatOnly, "chat", { id: "haiku", typed: false });
    expect(chip().textContent).toContain("Haiku 5.5");
    expect(picks).toEqual([]);
    await redraw("terminal", { id: "haiku", typed: false });
    expect(picks).toEqual([null]);
    // One typed in stays: the user knows it.
    await redraw("terminal", { id: "my-model", typed: true });
    expect(picks).toEqual([null]);
  });
});
