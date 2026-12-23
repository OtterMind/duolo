import { act, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type Agent, type AgentModels, type Task } from "../lib/api";
import type { ConfirmSpec } from "./Confirm";
import { TaskContext, useTaskContext } from "./TaskContext";
import { TaskFooter } from "./TaskFooter";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const writer = { id: 2, kind: "demo", name: "Demo", role: "writer", surface: "chat", status: "running", chat: true } as Agent;
const controls = { account: "active", live: true, supportsEffort: true, supportsSpeed: true, effort: "high" };
const task = { id: 9, agents: [writer], branch: "demo", account: "next", modelControls: controls, permission: null, inPlace: false } as Task;
const catalog: AgentModels = {
  account: "active", terminal: true, canList: true, stale: false, checkedAt: 1,
  models: [
    { id: "one", name: "Model One", default: true, fastTier: "priority", efforts: ["low", "medium", "high", "xhigh", "max", "ultra", "persistent"], defaultEffort: "medium" },
    { id: "two", name: "Model Two", efforts: ["low", "xhigh"] },
    { id: "fast", name: "Fast" },
  ],
};

let root: Root;
afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
  clearMocks();
  vi.restoreAllMocks();
});

function Attachments() {
  const { publish, attach } = useTaskContext();
  useEffect(() => {
    publish("build", { title: "Build", activity: "Compiling" });
    publish("review", { title: "Review", activity: "Review required" });
    attach({ label: "example.txt", data: { file: 1 } });
  }, [publish, attach]);
  return null;
}

async function render(current: Task = task, agent: Agent = writer, found = catalog, withContext = false) {
  mockIPC((cmd) => {
    if (cmd === "launch_settings") return { permission: "own", agentPermissions: {}, agentArgs: {}, agentEnv: {} };
    if (cmd === "merge_check") return { base: "main", conflicts: [] };
    return null;
  }, { shouldMockEvents: true });
  const list = vi.spyOn(api, "agentModels").mockResolvedValue(found);
  const save = vi.spyOn(api, "setTaskModel").mockResolvedValue();
  const confirm = vi.fn<(spec: ConfirmSpec) => void>();
  const error = vi.fn();
  root = createRoot(document.body.appendChild(document.createElement("div")));
  const draw = (shown: Task) => act(async () => root.render(
    <TaskContext task={shown}>
      <div className="task-main" style={{ height: 480, width: 900 }}>
        <div className="grow" />
        {withContext && <Attachments />}
        <TaskFooter
          task={shown}
          agent={agent}
          context
          bot={false}
          onHandoff={vi.fn()}
          onConfirm={confirm}
          onCloseTask={vi.fn()}
          onError={error}
        />
      </div>
    </TaskContext>,
  ));
  await draw(current);
  return { list, save, confirm, error, draw };
}

const one = (selector: string) => document.querySelector<HTMLElement>(selector)!;
const click = (selector: string) => act(async () => one(selector).click());
const item = (i: number) => click(`.task-models .menu-item:nth-child(${i})`);
const terminal = { ...writer, surface: "terminal" as const };

const slider = () => document.querySelector<HTMLInputElement>(".effort-panel input[type=range]")!;
const press = (key: string) => act(() => {
  document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
});
const preview = (index: number) => act(async () => {
  const input = slider();
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, String(index));
  input.dispatchEvent(new Event("input", { bubbles: true }));
});
const commit = () => act(async () => {
  slider().dispatchEvent(new Event("change", { bubbles: true }));
});
async function openModels() {
  await click(".foot-model");
  await click(".effort-model");
}

it("previews every tier and commits a drag once without pinning the default model or interrupting chat", async () => {
  const { list, save, confirm } = await render();
  expect(list).toHaveBeenCalledWith("demo", "active", "never", 9);
  expect(document.querySelectorAll(".task-models > button")).toHaveLength(1);
  expect(one(".foot-model .model-name").textContent).toBe("Model One");
  expect(one(".foot-model .effort-name").textContent).toBe("High");
  await click(".foot-model");
  expect(one(".effort-model").textContent).toContain("Model One");
  expect(one(".effort-value").textContent).toBe("High");
  expect([slider().min, slider().max, slider().value]).toEqual(["0", "5", "2"]);
  expect(one(".effort-persistent").getAttribute("aria-label")).toBe("Persistent");
  for (const [index, name] of ["Low", "Medium", "High", "Extra high", "Max", "Ultra"].entries()) {
    await preview(index);
    expect(one(".effort-value").textContent).toBe(name);
  }
  expect(save).not.toHaveBeenCalled();
  await commit();
  expect(save).toHaveBeenCalledTimes(1);
  expect(save).toHaveBeenCalledWith(9, 2, null, "ultra", null, false);
  expect(confirm).not.toHaveBeenCalled();
  expect(list).toHaveBeenCalledTimes(1);
  expect(one(".foot-model").getAttribute("aria-expanded")).toBe("true");
  slider().focus();
  press("Escape");
  expect(document.querySelector(".effort-panel")).toBeNull();
  expect(document.activeElement).toBe(one(".foot-model"));
});

it.each([
  [".effort-reset", null],
  [".effort-persistent", "persistent"],
] as const)("applies the %s shortcut to the current model", async (selector, level) => {
  const { save } = await render({ ...task, model: "one" });
  await click(".foot-model");
  await click(selector);
  expect(save).toHaveBeenCalledTimes(1);
  expect(save).toHaveBeenCalledWith(9, 2, "one", level, null, false);
});

it("toggles Fast independently of the slider and persistent work, then restores both defaults", async () => {
  const { save } = await render({ ...task, model: "one" });
  await click(".foot-model");
  expect(one(".effort-fast").getAttribute("aria-pressed")).toBe("false");
  await click(".effort-fast");
  expect(save).toHaveBeenLastCalledWith(9, 2, "one", "high", true, false);
  expect(slider().value).toBe("2");
  expect(one(".foot-model .model-fast")).toBeTruthy();
  await preview(4);
  await commit();
  expect(save).toHaveBeenLastCalledWith(9, 2, "one", "max", true, false);
  await click(".effort-persistent");
  expect(save).toHaveBeenLastCalledWith(9, 2, "one", "persistent", true, false);
  await click(".effort-fast");
  expect(save).toHaveBeenLastCalledWith(9, 2, "one", "persistent", false, false);
  await click(".effort-persistent");
  expect(save).toHaveBeenLastCalledWith(9, 2, "one", "max", false, false);
  await click(".effort-reset");
  expect(save).toHaveBeenLastCalledWith(9, 2, "one", null, null, false);
  expect(one(".effort-value").textContent).toBe("Medium");
  expect(one(".effort-fast").getAttribute("aria-pressed")).toBe("false");
});

it("can explicitly turn off a default Fast tier and reset without pinning a model or effort", async () => {
  const { save } = await render({ ...task, modelControls: { ...controls, effort: null } }, writer, {
    ...catalog, models: [{ ...catalog.models[0], defaultFast: true }],
  });
  await click(".foot-model");
  expect(one(".effort-fast").getAttribute("aria-pressed")).toBe("true");
  await click(".effort-fast");
  expect(save).toHaveBeenLastCalledWith(9, 2, null, null, false, false);
  await click(".effort-reset");
  expect(save).toHaveBeenLastCalledWith(9, 2, null, null, null, false);
  expect(one(".effort-fast").getAttribute("aria-pressed")).toBe("true");
});

it("restores the previous effort after reopening and changing the speed in persistent mode", async () => {
  const { save, draw } = await render();
  await click(".foot-model");
  await click(".effort-persistent");
  await click(".foot-model");
  await draw({ ...task, modelControls: { ...controls, effort: "persistent" } });
  await click(".foot-model");
  await click(".effort-fast");
  await click(".effort-persistent");
  expect(save).toHaveBeenLastCalledWith(9, 2, null, "high", true, false);
});

it("asks before applying a speed-only change in a running terminal", async () => {
  const { save, confirm } = await render({ ...task, modelControls: { ...controls, live: false } }, terminal);
  await click(".foot-model");
  await click(".effort-fast");
  expect(confirm).toHaveBeenCalledTimes(1);
  expect(save).not.toHaveBeenCalled();
  await confirm.mock.calls[0][0].run();
  expect(save).toHaveBeenCalledWith(9, 2, null, "high", true, true);
});

it("honors a terminal speed override while keeping reasoning available", async () => {
  await render(task, terminal, { ...catalog, speedOverridden: true });
  await click(".foot-model");
  expect(one(".effort-fast")).toBeNull();
  expect(slider().value).toBe("2");
});

it("accepts Fast without effort options and drops it on a model without speed tiers", async () => {
  const { save } = await render({ ...task, modelControls: { ...controls, effort: null } }, writer, {
    ...catalog, models: [{ ...catalog.models[0], efforts: [] }, catalog.models[1]],
  });
  await click(".foot-model");
  expect(slider()).toBeNull();
  await click(".effort-fast");
  expect(save).toHaveBeenLastCalledWith(9, 2, null, null, true, false);
  await click(".effort-model");
  await item(3);
  expect(save).toHaveBeenLastCalledWith(9, 2, "two", null, null, false);
});

it("returns from model search without saving and toggles persistent reasoning independently", async () => {
  const { save } = await render();
  await openModels();
  await click(".task-models .model-title button");
  expect(save).not.toHaveBeenCalled();
  expect(one(".effort-value").textContent).toBe("High");
  await click(".effort-persistent");
  expect(one(".effort-persistent").getAttribute("aria-pressed")).toBe("true");
  expect(one(".effort-value").textContent).toBe("Persistent");
  await click(".effort-persistent");
  expect(save).toHaveBeenLastCalledWith(9, 2, null, "high", null, false);
  expect(one(".effort-value").textContent).toBe("High");
  expect(one(".effort-persistent").getAttribute("aria-pressed")).toBe("false");
});

it("leaves the saved choice visible if changing the speed fails", async () => {
  const { save, error } = await render();
  const failure = new Error("Unavailable");
  save.mockRejectedValueOnce(failure);
  await click(".foot-model");
  await click(".effort-fast");
  expect(error).toHaveBeenCalledWith(failure);
  expect(one(".foot-model .effort-name").textContent).toBe("High");
  expect(one(".foot-model").matches(":disabled")).toBe(false);
});

it("uses the active session's defaults without pinning its model", async () => {
  const { save } = await render({ ...task, modelControls: {
    ...controls, effort: null, defaultModel: "two", defaultEffort: "xhigh",
  } });
  expect(one(".foot-model .model-name").textContent).toBe("Model Two");
  expect(one(".foot-model .effort-name").textContent).toBe("Extra high");
  await click(".foot-model");
  expect([slider().max, slider().value]).toEqual(["1", "1"]);
  expect(one(".effort-fast")).toBeNull();
  expect(document.querySelector(".effort-persistent")).toBeNull();
  await preview(0);
  await commit();
  expect(save).toHaveBeenCalledWith(9, 2, null, "low", null, false);
});

it("shows the fallback and allows clearing a refused model", async () => {
  const { save } = await render({ ...task, model: "missing", modelNote: { agent: "demo", seq: 5, model: "missing" } });
  expect(one(".foot-model .model-name").textContent).toBe("Model One");
  expect(one(".foot-model .effort-name").textContent).toBe("Medium");
  await openModels();
  await item(1);
  expect(save).toHaveBeenCalledWith(9, 2, null, null, null, false);
});

it("reads a session-only catalog again when the menu is opened", async () => {
  const { list } = await render(task, writer, { ...catalog, canList: false, models: [] });
  list.mockResolvedValue({ ...catalog, canList: false });
  await click(".foot-model");
  expect(list).toHaveBeenCalledTimes(2);
  expect(one(".task-models .menu-list").textContent).toContain("Model Two");
});

it("refreshes stale metadata once for both the model list and effort panel", async () => {
  const { list } = await render(task, writer, { ...catalog, stale: true });
  await openModels();
  expect(list.mock.calls).toEqual([["demo", "active", "never", 9], ["demo", "active", "stale", 9]]);
});

it("keeps chat open on the new model's levels and saves a follow-up edit in order", async () => {
  const { save, confirm } = await render();
  let finishSwitch!: () => void;
  save.mockImplementationOnce(() => new Promise<void>((resolve) => { finishSwitch = resolve; }));
  await openModels();
  await item(3);
  expect(save).toHaveBeenCalledWith(9, 2, "two", null, null, false);
  expect(one(".foot-model .model-name").textContent).toBe("Model Two");
  expect(one(".effort-model").textContent).toContain("Model Two");
  expect(slider().max).toBe("1");
  await preview(1);
  await commit();
  expect(save).toHaveBeenCalledTimes(1);
  await act(async () => finishSwitch());
  expect(save).toHaveBeenLastCalledWith(9, 2, "two", "xhigh", null, false);
  expect(one(".effort-value").textContent).toBe("Extra high");
  await click(".effort-model");
  await item(4);
  expect(one(".task-models .menu-item[aria-pressed=true]").textContent).toContain("Fast");
  expect(slider()).toBeNull();
  expect(confirm).not.toHaveBeenCalled();
});

it("opens the catalog directly for models without advertised effort levels", async () => {
  const { save } = await render({ ...task, model: "fast", modelControls: { ...controls, effort: null } });
  expect(document.querySelector(".foot-model .effort-name")).toBeNull();
  await click(".foot-model");
  expect(document.querySelector(".effort-panel")).toBeNull();
  await item(1);
  expect(save).toHaveBeenCalledWith(9, 2, null, null, null, false);
});

it.each(["xhigh", null])("selects a model and %s effort with one restart confirmation in a terminal", async (effort) => {
  const { save, confirm } = await render({ ...task, modelControls: { ...controls, live: false } }, terminal);
  await openModels();
  await item(3);
  expect(one(".effort-model").textContent).toContain("Model Two");
  expect(slider().max).toBe("1");
  expect(document.querySelector(".effort-persistent")).toBeNull();
  if (effort) await preview(1);
  expect(confirm).not.toHaveBeenCalled();
  if (effort) await commit();
  else await click(".effort-reset");
  expect(save).not.toHaveBeenCalled();
  expect(confirm).toHaveBeenCalledTimes(1);
  await confirm.mock.calls[0][0].run();
  expect(save).toHaveBeenCalledWith(9, 2, "two", effort, null, true);
});

it("can confirm a terminal model change without touching the slider", async () => {
  const { save, confirm } = await render({ ...task, modelControls: { ...controls, live: false } }, terminal);
  await openModels();
  await item(3);
  await click(".effort-done");
  expect(confirm).toHaveBeenCalledTimes(1);
  expect(save).not.toHaveBeenCalled();
  await confirm.mock.calls[0][0].run();
  expect(save).toHaveBeenCalledWith(9, 2, "two", null, null, true);
});

it("keeps both panels inside a split pane and supports keyboard navigation and dismissal", async () => {
  const { save } = await render({ ...task, modelControls: { ...controls, live: false } }, terminal);
  for (const width of [900, 650, 480, 360, 240]) {
    one(".task-main").style.width = width + "px";
    const footer = one(".task-footer");
    const rect = footer.getBoundingClientRect();
    expect(rect.height).toBe(34);
    expect(footer.scrollWidth, String(width)).toBe(footer.clientWidth);
    expect(one(".ctx-trigger").getBoundingClientRect().right, String(width))
      .toBeLessThanOrEqual(one(".foot-merge").getBoundingClientRect().left);
    expect(one(".foot-model").getBoundingClientRect().width).toBeGreaterThan(20);
    for (const selector of [".foot-model", ".effort-model"]) {
      await click(selector);
      const box = one(".task-models .menu").getBoundingClientRect();
      expect(box.bottom).toBeLessThanOrEqual(rect.top);
      expect(box.left).toBeGreaterThanOrEqual(rect.left);
      expect(box.right).toBeLessThanOrEqual(rect.right);
      expect(document.elementFromPoint(box.left + 20, box.top + 20)?.closest(".task-models .menu")).toBeTruthy();
    }
    press("ArrowDown");
    expect(document.activeElement?.classList.contains("menu-item")).toBe(true);
    press("Escape");
    expect(document.querySelector(".task-models .menu")).toBeNull();
    expect(document.activeElement).toBe(one(".foot-model"));
  }
  expect(save).not.toHaveBeenCalled();
});

it("keeps the selector and attached references reachable beside activity in a narrow pane", async () => {
  await render(task, terminal, catalog, true);
  one(".task-main").style.width = "240px";
  const main = one(".task-footer-main");
  const activity = one(".task-activity").getBoundingClientRect();
  expect(main.getBoundingClientRect().right).toBeLessThanOrEqual(activity.left);
  for (const selector of [".ctx-insert", ".foot-model"]) {
    const button = one(selector);
    button.scrollIntoView({ inline: "nearest" });
    const box = button.getBoundingClientRect();
    expect(box.right).toBeLessThanOrEqual(activity.left);
    expect(button.contains(document.elementFromPoint(box.left + 10, box.top + 10))).toBe(true);
  }
  await click(".foot-model");
  const menu = one(".task-models .menu").getBoundingClientRect();
  expect(document.elementFromPoint(menu.left + 20, menu.top + 20)?.closest(".task-models .menu")).toBeTruthy();
});

it("honors user launch overrides and hides unsupported or older hosts' controls", async () => {
  const { draw } = await render(task, terminal, { ...catalog, modelOverridden: true });
  expect(one(".foot-model").matches(":disabled")).toBe(true);
  expect(document.querySelector(".foot-model .effort-name")).toBeNull();
  await draw({ ...task, modelControls: undefined });
  expect(document.querySelector(".task-models")).toBeNull();
});
