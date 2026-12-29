import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type AccountUsage, type Check } from "../lib/api";
import { loadPlugins } from "../lib/plugins";
import { onSetupRequest } from "../lib/setup";
import { AccountSettings } from "./AccountSettings";


(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root;

afterEach(async () => {
  await act(async () => root.unmount());
  document.body.innerHTML = "";
  clearMocks();
  vi.restoreAllMocks();
});

it.each([
  [null, "signedOut", null, 1, false],
  [null, null, null, 1, false],
  [null, null, 20, 1, false],
  [null, null, 100, 0, false],
  [false, null, 20, 0, true],
  [true, "signedOut", null, 1, false],
  [true, null, 100, 0, false],
] as const)("login %s, usage error %s, usage %s%%", async (signedIn, problem, percent, available, signIn) => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  // Loaded as the app does: a module mock is unreliable in browser mode once many files share the run.
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "toy", name: "Toy", accounts: true } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  vi.spyOn(api, "autoSwitchAccount").mockResolvedValue(false);
  vi.spyOn(api, "freshSessionOnSwitch").mockResolvedValue(false);
  vi.spyOn(api, "agentAccounts").mockResolvedValue([{ id: "", source: "default", email: "", signedIn, chosen: true }]);
  const row: AccountUsage = {
    agent: "toy", account: "", source: "default", email: "", plan: null, renewsAt: null,
    windows: percent === null ? [] : [{ minutes: 300, model: null, percent, resetsAt: null, level: "normal", runsOutAt: null }],
    extra: null, resetCredits: null, checkedAt: percent === null ? null : 1, problem,
  };
  vi.spyOn(api, "agentUsage").mockResolvedValue([row]);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<AccountSettings onError={vi.fn()} />));
  expect(document.querySelector(".account-head .meta")?.textContent).toBe(`Accounts: 1 · available: ${available}`);
  expect(document.querySelector(".account-row.is-chosen")).not.toBeNull();
  expect(!!document.querySelector(".account-signed-out button")).toBe(signIn);
});

it("lists the installed agents with one sign-in, with their usage and a way to sign in", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  const plugin = (id: string, more: object) =>
    ({ id, name: id.toUpperCase(), accounts: false, hasAccount: true, ...more }) as Awaited<ReturnType<typeof api.agentPlugins>>[number];
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    plugin("reads", {}),
    plugin("inside", { loginCommand: "/login" }),
    plugin("out", {}),
    plugin("absent", {}),
    plugin("missing", { accounts: true, loginCommand: "/auth" }),
    plugin("plain", { hasAccount: false }),
  ]);
  await loadPlugins();
  vi.spyOn(api, "autoSwitchAccount").mockResolvedValue(true);
  vi.spyOn(api, "freshSessionOnSwitch").mockResolvedValue(false);
  vi.spyOn(api, "agentAccounts").mockImplementation(async (agent) => [
    { id: "", source: "default", email: "", signedIn: agent === "out" ? false : null, chosen: true },
  ]);
  const row = (agent: string, more: object): AccountUsage => ({
    agent, account: "", source: "default", email: "", plan: null, renewsAt: null, windows: [], extra: null,
    resetCredits: null, checkedAt: null, problem: null, ...more,
  });
  vi.spyOn(api, "agentUsage").mockImplementation(async (agent) =>
    agent === "reads"
      ? [row(agent, {
          email: "a@example.com", plan: "Pro", checkedAt: 1,
          windows: [{ minutes: 300, model: null, percent: 27, resetsAt: null, level: "normal", runsOutAt: null }],
        })]
      : agent === "inside" ? [row(agent, { problem: "signedOut" })] : [],
  );
  const check = (id: string, ok: boolean, canSignIn: boolean) =>
    ({ kind: "agent", agent: id, name: id, ok, minimum: "", signedIn: null, canSignIn }) as Check;
  const env = [check("reads", true, true), check("inside", true, false), check("out", true, true), check("absent", false, true), check("plain", true, false)];
  const requested = vi.fn();
  const stop = onSetupRequest(requested);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<AccountSettings env={env} onError={vi.fn()} />));

  expect(vi.mocked(api.agentAccounts).mock.calls.map(([id]) => id)).not.toContain("missing");
  expect(document.body.textContent).not.toContain("MISSING");
  const of = (id: string) => document.querySelector<HTMLElement>(`.account-other[data-agent=${id}]`);
  expect([...document.querySelectorAll<HTMLElement>(".account-other")].map((e) => e.dataset.agent)).toEqual(["reads", "inside", "out"]);
  expect(of("reads")!.textContent).toContain("a@example.com · Pro");
  expect(of("reads")!.querySelector(".usage-pct")?.textContent).toBe("27%");
  expect(of("reads")!.querySelector(".btn")?.textContent).toBe("Sign in again");
  // No sign-in check: "signed out" from its usage source isn't said of the agent.
  expect(of("inside")!.textContent).toContain("No usage to show for this sign-in");
  expect(of("inside")!.querySelector(".btn")?.textContent).toBe("Sign in");
  expect(of("out")!.querySelector(".is-signed-out")).not.toBeNull();
  // Switching accounts is only for agents with several.
  expect(document.querySelector(".switch")).toBeNull();
  await act(async () => of("inside")!.querySelector<HTMLElement>(".btn")!.click());
  expect(requested).toHaveBeenCalledWith({ agent: "inside", account: "" });
  stop();
});

it("shows all four Antigravity quota columns with ellipsized headers and safe horizontal scrolling", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "pool-windows", name: "Antigravity", accounts: true } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  vi.spyOn(api, "autoSwitchAccount").mockResolvedValue(true);
  vi.spyOn(api, "freshSessionOnSwitch").mockResolvedValue(false);
  vi.spyOn(api, "agentAccounts").mockResolvedValue([
    { id: "", source: "default", email: "alice.developer@example.com", signedIn: true, chosen: true },
  ]);
  const row: AccountUsage = {
    agent: "pool-windows",
    account: "",
    source: "default",
    email: "alice.developer@example.com",
    plan: "Pro",
    renewsAt: null,
    windows: [
      { minutes: 300, model: "Gemini", percent: 27, resetsAt: null, level: "normal", runsOutAt: null },
      { minutes: 300, model: "Claude & GPT", percent: 54, resetsAt: null, level: "normal", runsOutAt: null },
      { minutes: 10080, model: "Gemini", percent: 12, resetsAt: null, level: "normal", runsOutAt: null },
      { minutes: 10080, model: "Claude & GPT", percent: 81, resetsAt: null, level: "warning", runsOutAt: null },
    ],
    extra: null,
    resetCredits: null,
    checkedAt: 1,
    problem: null,
  };
  vi.spyOn(api, "agentUsage").mockResolvedValue([row]);

  const container = document.body.appendChild(document.createElement("div"));
  container.style.width = "588px";
  root = createRoot(container);
  await act(async () => root.render(<AccountSettings onError={vi.fn()} />));

  const headers = [...document.querySelectorAll<HTMLElement>(".account-columns .account-col-window")];
  expect(headers).toHaveLength(4);
  expect(headers.map((h) => h.title)).toEqual([
    "Claude & GPT · 5 hours",
    "Gemini · 5 hours",
    "Claude & GPT · Weekly",
    "Gemini · Weekly",
  ]);
  for (const h of headers) {
    expect(h.scrollHeight).toBeLessThanOrEqual(h.clientHeight + 1);
  }
  const cells = document.querySelectorAll(".account-row.is-chosen .account-cell");
  expect(cells).toHaveLength(4);

  const card = document.querySelector<HTMLElement>(".settings-card.account-table")!;
  expect(card.getBoundingClientRect().width).toBeLessThanOrEqual(588.5);
  expect(card.scrollWidth).toBeGreaterThan(card.clientWidth);
  const nameCell = document.querySelector<HTMLElement>(".account-row.is-chosen .account-name-cell")!;
  expect(nameCell.getBoundingClientRect().width).toBeGreaterThanOrEqual(175);
});

it("lists the accounts of each installed agent that can have several, named by the agent or its provider", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  const plugin = (id: string, more: object) =>
    ({ id, name: id.toUpperCase(), accounts: true, hasAccount: true, ...more }) as Awaited<ReturnType<typeof api.agentPlugins>>[number];
  vi.spyOn(api, "agentPlugins").mockResolvedValue([plugin("several", {}), plugin("old", {}), plugin("absent", {})]);
  await loadPlugins();
  vi.spyOn(api, "autoSwitchAccount").mockResolvedValue(true);
  vi.spyOn(api, "freshSessionOnSwitch").mockResolvedValue(false);
  vi.spyOn(api, "agentAccounts").mockResolvedValue([
    { id: "", source: "default", email: "a@example.com", signedIn: true, chosen: true },
    { id: "/accounts/2", source: "duolo", email: "", signedIn: true, chosen: false },
  ]);
  vi.spyOn(api, "agentUsage").mockImplementation(async (agent) => [
    { agent, account: "/accounts/2", source: "duolo", email: "b@example.com", plan: null, renewsAt: null, extra: null,
      windows: [{ minutes: 300, model: null, percent: 40, resetsAt: null, level: "normal", runsOutAt: null }],
      resetCredits: null, checkedAt: 1, problem: null },
  ]);
  const chosen = vi.spyOn(api, "chooseAccount").mockResolvedValue(undefined);
  const check = (id: string, ok: boolean, canSignIn: boolean) =>
    ({ kind: "agent", agent: id, name: id, ok, minimum: "", signedIn: null, canSignIn }) as Check;
  const env = [check("several", true, true), check("old", true, false), check("absent", false, true)];
  const requested = vi.fn();
  const stop = onSetupRequest(requested);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<AccountSettings env={env} onError={vi.fn()} />));

  const [several, old, ...rest] = [...document.querySelectorAll<HTMLElement>(".account-section")];
  expect([several, old].map((s) => s.querySelector("h3")?.textContent)).toEqual(["SEVERAL", "OLD"]);
  expect(rest).toHaveLength(0);
  expect([...several.querySelectorAll(".account-name")].map((n) => n.textContent)).toEqual(["a@example.com", "b@example.com"]);
  expect(several.querySelector(".usage-pct")?.textContent).toBe("40%");
  await act(async () => several.querySelectorAll<HTMLElement>(".account-pick")[1].click());
  expect(chosen).toHaveBeenCalledWith("several", "/accounts/2");
  await act(async () => several.querySelector<HTMLElement>(".account-head .btn")!.click());
  expect(requested).toHaveBeenCalledWith({ agent: "several", account: "new" });
  // Installed, but too old to sign in with a command: no button that can't work.
  expect(old.querySelector(".account-head .btn")).toBeNull();
  stop();
});

it("renames, orders and pauses an account", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  const plugin = { id: "several", name: "SEVERAL", accounts: true, hasAccount: true } as Awaited<ReturnType<typeof api.agentPlugins>>[number];
  vi.spyOn(api, "agentPlugins").mockResolvedValue([plugin]);
  await loadPlugins();
  vi.spyOn(api, "autoSwitchAccount").mockResolvedValue(true);
  vi.spyOn(api, "freshSessionOnSwitch").mockResolvedValue(false);
  const account = (id: string, email: string, number: number) =>
    ({ id, source: id ? "duolo" : "default", email, signedIn: true, chosen: !id, name: "", paused: false, number });
  // Not in the order they were added: the one nobody is known to be signed in to keeps its number.
  vi.spyOn(api, "agentAccounts").mockResolvedValue([account("/2", "", 2), account("", "a@example.com", 0), account("/1", "b@example.com", 1)]);
  vi.spyOn(api, "agentUsage").mockResolvedValue([]);
  const renamed = vi.spyOn(api, "renameAccount").mockResolvedValue(undefined);
  const paused = vi.spyOn(api, "pauseAccount").mockResolvedValue(undefined);
  const ordered = vi.spyOn(api, "orderAccounts").mockResolvedValue(undefined);
  const env = [{ kind: "agent", agent: "several", name: "several", ok: true, minimum: "", signedIn: null, canSignIn: true } as Check];
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<AccountSettings env={env} onError={vi.fn()} />));
  const names = () => [...document.querySelectorAll(".account-name")].map((n) => n.textContent);
  expect(names()).toEqual(["Account 2", "a@example.com", "b@example.com"]);

  const pick = async (row: number, label: string) => {
    await act(async () => document.querySelectorAll<HTMLElement>(".account-row > .icon-btn")[row].click());
    const item = [...document.querySelectorAll<HTMLElement>("button")].find((b) => b.textContent === label);
    await act(async () => item!.click());
  };
  await pick(2, "Rename");
  const input = document.querySelector<HTMLInputElement>(".rename-input")!;
  expect(input.placeholder).toBe("b@example.com");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Work");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
  expect(renamed).toHaveBeenCalledWith("several", "/1", "Work");
  expect(names()).toEqual(["Account 2", "a@example.com", "Work"]);
  expect(document.querySelectorAll(".account-meta")[2].textContent).toContain("b@example.com");

  await pick(2, "Move up");
  expect(ordered).toHaveBeenCalledWith("several", ["/2", "/1", ""]);
  expect(names()).toEqual(["Account 2", "Work", "a@example.com"]);
  await pick(1, "Leave out of automatic switching");
  expect(paused).toHaveBeenCalledWith("several", "/1", true);
  expect(document.querySelector(".is-paused")?.textContent).toBe("Paused");
});

it("makes another account the default, removes this computer's sign-in and brings it back", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  const plugin = { id: "several", name: "Several", accounts: true, hasAccount: true, resetCommand: "/limit-reset" } as Awaited<ReturnType<typeof api.agentPlugins>>[number];
  vi.spyOn(api, "agentPlugins").mockResolvedValue([plugin]);
  await loadPlugins();
  vi.spyOn(api, "autoSwitchAccount").mockResolvedValue(true);
  vi.spyOn(api, "freshSessionOnSwitch").mockResolvedValue(false);
  let list = ["", "/1"];
  let chosen = "";
  vi.spyOn(api, "agentAccounts").mockImplementation(async () => list.map((id) => (
    { id, source: id ? "duolo" : "default", email: id ? "b@example.com" : "", signedIn: true, chosen: id === chosen })));
  vi.spyOn(api, "removedAccounts").mockImplementation(async () => 2 - list.length);
  const removed = vi.spyOn(api, "removeAccount").mockImplementation(async (_, id) => void (list = list.filter((x) => x !== id)));
  vi.spyOn(api, "restoreAccounts").mockImplementation(async () => void (list = ["", "/1"]));
  vi.spyOn(api, "chooseAccount").mockImplementation(async (_, id) => void (chosen = id));
  vi.spyOn(api, "agentUsage").mockResolvedValue([
    { agent: "several", account: "", source: "default", email: "", plan: null, renewsAt: null, extra: null,
      windows: [{ minutes: 300, model: null, percent: 100, resetsAt: null, level: "critical", runsOutAt: null }],
      resetCredits: null, checkedAt: 1, problem: null },
  ]);
  const env = [{ kind: "agent", agent: "several", name: "several", ok: true, minimum: "", signedIn: null, canSignIn: true } as Check];
  const requested = vi.fn();
  const stop = onSetupRequest(requested);
  const refreshEnv = vi.fn();
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<AccountSettings env={env} onRefreshEnv={refreshEnv} onError={vi.fn()} />));
  const names = () => [...document.querySelectorAll(".account-name")].map((n) => n.textContent);
  const button = (label: string) => [...document.querySelectorAll<HTMLElement>("button")].find((b) => b.textContent === label);
  const menu = (row: number) => act(async () => document.querySelectorAll<HTMLElement>(".account-row > .icon-btn")[row].click());
  const click = (label: string) => act(async () => button(label)!.click());
  expect(names()).toEqual(["This computer's sign-in", "b@example.com"]);
  // Used up: a reset is offered though the provider doesn't say how many there are, and is used in the agent itself.
  await click("Use a limit reset…");
  expect(requested).toHaveBeenCalledWith({ agent: "several", account: "", step: "limitReset" });

  await menu(0);
  expect(button("Remove account")).toBeUndefined();
  await act(async () => document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  await menu(1);
  await click("Make default");
  expect(refreshEnv).toHaveBeenCalled();
  expect(document.querySelector(".account-row.is-chosen .account-tag")?.textContent).toBe("Default");
  await menu(0);
  await click("Remove account");
  expect(removed).toHaveBeenCalledWith("several", "");
  expect(names()).toEqual(["b@example.com"]);
  await click("Bring back removed (1)");
  expect(names()).toEqual(["This computer's sign-in", "b@example.com"]);
  expect(button("Bring back removed (1)")).toBeUndefined();
  stop();
});

it("saves what an account's usage is read with, never showing what is saved", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  const usageKeys = [{ name: "TOY_KEY", kind: "apiKey" }, { name: "TOY_COOKIE", kind: "cookie" }, { name: "TOY_REGION", kind: "region" }];
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "toy", name: "Toy", accounts: false, hasAccount: true, usageKeys } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  vi.spyOn(api, "autoSwitchAccount").mockResolvedValue(true);
  vi.spyOn(api, "freshSessionOnSwitch").mockResolvedValue(false);
  vi.spyOn(api, "agentAccounts").mockResolvedValue([
    { id: "", source: "default", email: "", signedIn: null, chosen: true, usageKeys: ["TOY_COOKIE"] },
  ]);
  const usage = vi.spyOn(api, "agentUsage").mockResolvedValue([]);
  const save = vi.spyOn(api, "setUsageKeys").mockResolvedValue();
  const env = [{ kind: "agent", agent: "toy", name: "Toy", ok: true, installed: true }] as unknown as Check[];
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<AccountSettings env={env} onError={vi.fn()} />));
  await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="Usage credentials"]')!.click());
  const [key, cookie] = document.querySelectorAll<HTMLInputElement>(".usage-key input");
  expect([key.type, key.placeholder, cookie.type, cookie.placeholder]).toEqual(["password", "", "password", "Saved"]);
  const submit = document.querySelector<HTMLButtonElement>('.usage-keys [type="submit"]')!;
  expect(submit.disabled).toBe(true);
  const type = (el: HTMLInputElement | HTMLSelectElement, value: string) => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value")!.set!.call(el, value);
    el.dispatchEvent(new Event(el instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
  };
  await act(async () => type(key, "sk-1"));
  await act(async () => type(document.querySelector<HTMLSelectElement>(".usage-key select")!, "china"));
  await act(async () => [...document.querySelectorAll<HTMLButtonElement>(".usage-key button")].find((b) => b.textContent === "Remove")!.click());
  usage.mockClear();
  await act(async () => submit.click());
  expect(save).toHaveBeenCalledWith("toy", "", { TOY_KEY: "sk-1", TOY_REGION: "china", TOY_COOKIE: null });
  expect(usage).toHaveBeenCalledWith("toy", true, undefined);
  expect(document.querySelector(".usage-keys")).toBeNull();
});

it("puts the accounts in another order by dragging, or with the arrow keys", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "toy", name: "Toy", accounts: true } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  vi.spyOn(api, "autoSwitchAccount").mockResolvedValue(true);
  vi.spyOn(api, "freshSessionOnSwitch").mockResolvedValue(false);
  vi.spyOn(api, "agentAccounts").mockResolvedValue(
    ["", "/b", "/c"].map((id, i) => ({ id, source: i ? "duolo" : "default", email: `${i}@example.com`, signedIn: true, chosen: i === 0 })),
  );
  vi.spyOn(api, "agentUsage").mockResolvedValue([]);
  const order = vi.spyOn(api, "orderAccounts").mockResolvedValue();
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<AccountSettings onError={vi.fn()} />));
  const grips = () => [...document.querySelectorAll<HTMLButtonElement>(".account-grip")];
  const rows = () => [...document.querySelectorAll<HTMLElement>(".account-row")].filter((r) => r.querySelector(".account-grip"));
  const last = rows()[2].getBoundingClientRect();
  const point = (type: string, y: number) => new PointerEvent(type, { bubbles: true, button: 0, pointerId: 1, clientY: y });
  const grip = grips()[0];
  // A made-up pointer can't be captured.
  grip.setPointerCapture = () => {};
  await act(async () => void grip.dispatchEvent(point("pointerdown", 0)));
  await act(async () => void grip.dispatchEvent(point("pointermove", last.top + 1)));
  expect(rows()[2].classList.contains("is-before")).toBe(true);
  await act(async () => void grip.dispatchEvent(point("pointerup", last.top + 1)));
  expect(order).toHaveBeenLastCalledWith("toy", ["/b", "", "/c"]);
  await act(async () => void grips()[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })));
  expect(order).toHaveBeenLastCalledWith("toy", ["", "/b", "/c"]);
  order.mockClear();
  await act(async () => void grips()[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true })));
  expect(order).not.toHaveBeenCalled();
});
