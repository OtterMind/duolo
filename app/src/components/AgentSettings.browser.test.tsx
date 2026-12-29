import { act } from "react";
import { createRoot } from "react-dom/client";
import { page, userEvent } from "@vitest/browser/context";
import { beforeEach, expect, it, vi } from "vitest";

// No Tauri in the browser: later releases from the background check never arrive here.
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/event")>()),
  listen: async () => () => {},
}));

const chooseFile = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: chooseFile }));

import "../styles.css";
import { api, type AgentPlugin, type Check, type LaunchSettings } from "../lib/api";
import { setHostStatus } from "../lib/hosts";
import { loadPlugins } from "../lib/plugins";
import { onSetupRequest, type SetupRequest } from "../lib/setup";
import { AgentSettings } from "./AgentSettings";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const settings: LaunchSettings = { permission: "full", agentPermissions: {}, agentArgs: {}, agentEnv: {} };

const mine: AgentPlugin = {
  id: "my-agent",
  name: "My Agent",
  icon: null,
  color: null,
  reviews: false,
  chat: false,
  reviewsReadOnly: false,
  accounts: false,
  permissions: ["full"],
  chatPermissions: [],
  custom: true,
  chatOnly: false,
  botByMessage: false,
  models: false,
};

// The background check's newest releases and its switch, which the page reads when it opens.
beforeEach(() => {
  vi.spyOn(api, "checkAgentUpdates").mockResolvedValue(true);
  vi.spyOn(api, "agentUpdates").mockResolvedValue({ enabled: true, latest: {}, dismissed: {}, unreachable: {} });
});

const click = (element: Element) => act(async () => (element as HTMLButtonElement).click());

it("adds an agent of the user's own, lists it, and removes it on a second click", async () => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  vi.spyOn(api, "launchSettings").mockResolvedValue(settings);
  const plugins = vi.spyOn(api, "agentPlugins").mockResolvedValue([]);
  const add = vi.spyOn(api, "addAgent").mockImplementation(async () => {
    plugins.mockResolvedValue([mine]);
    return mine.id;
  });
  const remove = vi.spyOn(api, "removeAgent").mockImplementation(async () => {
    plugins.mockResolvedValue([]);
  });
  try {
    await act(async () => root.render(<AgentSettings env={null} onRefreshEnv={() => {}} onError={(err) => { throw err; }} />));
    await act(async () => page.getByRole("button", { name: "Add agent" }).element().dispatchEvent(new MouseEvent("click", { bubbles: true })));
    const confirm = page.getByRole("button", { name: "Add", exact: true });
    expect((confirm.element() as HTMLButtonElement).disabled).toBe(true);
    await userEvent.fill(page.getByPlaceholder("My Agent"), "My Agent");
    await userEvent.fill(page.getByPlaceholder("my-agent --tui"), "my-agent --tui");
    await userEvent.fill(page.getByPlaceholder("--yolo"), "--yolo");
    await act(async () => (confirm.element() as HTMLButtonElement).click());
    expect(add).toHaveBeenCalledWith({
      name: "My Agent",
      command: "my-agent --tui",
      prompt: "paste",
      promptFlag: "",
      fullAccess: "--yolo",
      acp: "",
    }, undefined);
    // Listed and opened, with a way to remove it that asks once more.
    expect(div.textContent).toContain("My Agent");
    const removeButton = page.getByRole("button", { name: "Remove" });
    await act(async () => (removeButton.element() as HTMLButtonElement).click());
    expect(remove).not.toHaveBeenCalled();
    await act(async () => (page.getByRole("button", { name: "Click again to remove" }).element() as HTMLButtonElement).click());
    expect(remove).toHaveBeenCalledWith("my-agent", undefined);
    expect(div.textContent).not.toContain("My Agent");
  } finally {
    act(() => root.unmount());
    div.remove();
    vi.restoreAllMocks();
  }
});

it("adds an agent that only speaks ACP, with no terminal options to fill in", async () => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  vi.spyOn(api, "launchSettings").mockResolvedValue(settings);
  vi.spyOn(api, "agentPlugins").mockResolvedValue([]);
  const add = vi.spyOn(api, "addAgent").mockResolvedValue("junie");
  try {
    await act(async () => root.render(<AgentSettings env={null} onRefreshEnv={() => {}} onError={(err) => { throw err; }} />));
    await click(page.getByRole("button", { name: "Add agent" }).element());
    await userEvent.fill(page.getByPlaceholder("My Agent"), "Junie");
    // With no terminal command, how the first message is given there doesn't matter.
    expect(div.textContent).not.toContain("First message");
    await userEvent.fill(page.getByPlaceholder("my-agent acp"), "junie --acp=true");
    await click(page.getByRole("button", { name: "Add", exact: true }).element());
    expect(add).toHaveBeenCalledWith(expect.objectContaining({ name: "Junie", command: "", acp: "junie --acp=true" }), undefined);
  } finally {
    act(() => root.unmount());
    div.remove();
    vi.restoreAllMocks();
  }
});

it("lists the ACP Registry, adds one of its agents, and can add it again once removed", async () => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  vi.spyOn(api, "launchSettings").mockResolvedValue(settings);
  const toy = { ...mine, id: "toy", name: "Toy", chat: true, chatOnly: true };
  const junie = { ...toy, id: "junie", name: "Junie" };
  const plugins = vi.spyOn(api, "agentPlugins").mockResolvedValue([toy]);
  await loadPlugins();
  const listing = { version: "1.0", description: "", website: null, license: null, icon: null };
  vi.spyOn(api, "acpRegistry").mockResolvedValue([
    { ...listing, id: "toy-acp", name: "Toy", via: "npx", added: "toy" },
    { ...listing, id: "junie", name: "Junie", via: "binary", added: null },
    { ...listing, id: "far", name: "Far Away", via: null, added: null },
  ]);
  const add = vi.spyOn(api, "addAcpAgent").mockImplementation(async () => {
    plugins.mockResolvedValue([toy, junie]);
    return "junie";
  });
  vi.spyOn(api, "removeAgent").mockImplementation(async () => {
    plugins.mockResolvedValue([toy]);
  });
  try {
    await act(async () => root.render(<AgentSettings env={null} onRefreshEnv={() => {}} onError={(err) => { throw err; }} />));
    await click(page.getByRole("button", { name: "Browse the ACP Registry" }).element());
    expect(div.textContent).toContain("Already available");
    expect(div.textContent).toContain("Not available for this system");
    // Only Junie can be added: Toy is here already, Far Away has nothing for this system.
    const buttons = page.getByRole("button", { name: "Add", exact: true }).elements();
    expect(buttons).toHaveLength(1);
    await click(buttons[0]);
    expect(add).toHaveBeenCalledWith("junie", undefined);
    expect(page.getByRole("button", { name: "Add", exact: true }).elements()).toHaveLength(0);
    // Removed (it was opened once added): it can be added again from the list still shown.
    await click(page.getByRole("button", { name: "Remove" }).element());
    await click(page.getByRole("button", { name: "Click again to remove" }).element());
    expect(page.getByRole("button", { name: "Add", exact: true }).elements()).toHaveLength(1);
  } finally {
    act(() => root.unmount());
    div.remove();
    vi.restoreAllMocks();
  }
});

it("offers no terminal arguments for an agent that runs only in chat", async () => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  vi.spyOn(api, "launchSettings").mockResolvedValue(settings);
  vi.spyOn(api, "agentPlugins").mockResolvedValue([{ ...mine, chat: true, chatOnly: true }]);
  try {
    await loadPlugins();
    await act(async () => root.render(<AgentSettings env={null} onRefreshEnv={() => {}} onError={(err) => { throw err; }} />));
    await click([...div.querySelectorAll(".settings-fold-head")].find((b) => b.textContent?.includes("My Agent"))!);
    expect(div.textContent).toContain("Environment variables");
    expect(div.textContent).not.toContain("Extra arguments");
    expect(div.textContent).toContain("It runs only in chat");
  } finally {
    act(() => root.unmount());
    div.remove();
    vi.restoreAllMocks();
  }
});

it("adds and removes agents on a connected remote host, which has agents of its own", async () => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  vi.spyOn(api, "launchSettings").mockResolvedValue(settings);
  const onHost = { ...mine, id: "far-agent", name: "Far Agent" };
  const plugins = vi.spyOn(api, "agentPlugins").mockImplementation(async (host) => (host ? [] : [mine]));
  vi.spyOn(api, "agentChecks").mockResolvedValue([]);
  const add = vi.spyOn(api, "addAgent").mockImplementation(async () => {
    plugins.mockImplementation(async (host) => (host ? [onHost] : [mine]));
    return onHost.id;
  });
  const remove = vi.spyOn(api, "removeAgent").mockImplementation(async () => {
    plugins.mockImplementation(async (host) => (host ? [] : [mine]));
  });
  try {
    await loadPlugins();
    setHostStatus({ id: "wsl:Ubuntu", name: "Ubuntu", status: { state: "connected", os: "linux", arch: "x86_64" } });
    await act(async () => root.render(<AgentSettings env={null} onRefreshEnv={() => {}} onError={(err) => { throw err; }} />));
    const where = page.getByRole("combobox", { name: "Add agents on" });
    await act(async () => userEvent.selectOptions(where.element(), "wsl:Ubuntu"));
    await click(page.getByRole("button", { name: "Add agent" }).element());
    await userEvent.fill(page.getByPlaceholder("My Agent"), "Far Agent");
    await userEvent.fill(page.getByPlaceholder("my-agent --tui"), "far --tui");
    await click(page.getByRole("button", { name: "Add", exact: true }).element());
    expect(add).toHaveBeenCalledWith(expect.objectContaining({ name: "Far Agent" }), "wsl:Ubuntu");
    // Listed under the host, apart from this computer's agents, and removed there.
    expect(div.textContent).toContain("Added on Ubuntu");
    await click(page.getByRole("button", { name: "Remove" }).element());
    await click(page.getByRole("button", { name: "Click again to remove" }).element());
    expect(remove).toHaveBeenCalledWith("far-agent", "wsl:Ubuntu");
    expect(div.textContent).not.toContain("Far Agent");
  } finally {
    setHostStatus({ id: "wsl:Ubuntu", name: "Ubuntu", status: { state: "stopped" } });
    act(() => root.unmount());
    div.remove();
    vi.restoreAllMocks();
  }
});

it("says which agents are installed and offers to install, update or sign in, folding those not installed", async () => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  vi.spyOn(api, "launchSettings").mockResolvedValue(settings);
  const builtin = (id: string, name: string): AgentPlugin => ({ ...mine, id, name, custom: false });
  const missing = ["m1", "m2", "m3", "m4", "m5"];
  // Not installed ones first in the plugins' order: the page puts installed ones first.
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    ...missing.map((id) => builtin(id, `Missing ${id}`)),
    builtin("app", "From App"),
    builtin("old", "Old One"),
    builtin("lost", "Lost One"),
    builtin("out", "Signed Out"),
    builtin("ready", "Ready One"),
    builtin("half", "Chat Half"),
  ]);
  const check = (id: string, name: string, over: Partial<Check>): Check => ({
    kind: "agent",
    agent: id,
    install: `npm install -g ${id}`,
    name,
    ok: true,
    command: id,
    version: "1.0.0",
    minimum: "",
    app: "",
    signedIn: true,
    canInstall: true,
    canUpdate: false,
    canSignIn: true,
    updatable: false,
    ...over,
  });
  const env = [
    check("ready", "Ready One", { updatable: true }),
    check("out", "Signed Out", { signedIn: false }),
    check("half", "Chat Half", { signedIn: null, command: "half-tui", part: "half" }),
    check("old", "Old One", { ok: false, version: "0.1.0", minimum: "0.2.0", canUpdate: true }),
    check("lost", "Lost One", { ok: false, version: "", signedIn: null, broken: true }),
    check("app", "From App", { ok: false, version: "", signedIn: null, app: "From App Desktop" }),
    ...missing.map((id) => check(id, `Missing ${id}`, { ok: false, version: "", signedIn: null })),
  ];
  // Newer releases of Ready One (Duolo can run its update) and of Missing m1 (not installed, so nothing to update).
  vi.spyOn(api, "agentUpdates").mockResolvedValue({ enabled: true, latest: { ready: "1.2.0", m1: "9.0.0" }, dismissed: {}, unreachable: {} });
  const setCheck = vi.spyOn(api, "setCheckAgentUpdates").mockResolvedValue();
  const requests: SetupRequest[] = [];
  const stop = onSetupRequest((r) => requests.push(r));
  try {
    await loadPlugins();
    await act(async () => root.render(<AgentSettings env={env} onRefreshEnv={() => {}} onError={(err) => { throw err; }} />));
    const names = () => [...div.querySelectorAll(".settings-fold-head")].map((e) => e.textContent ?? "");
    // Installed first, then too old and the one whose desktop app is installed; the rest folded behind one row.
    // Among installed ones the plugins' order stays.
    expect(names()[0]).toContain("Signed Out");
    expect(names()[0]).toContain("Not signed in");
    expect(names()[0]).toContain("1.0.0");
    expect(names()[1]).toContain("Ready One");
    expect(names()[1]).toContain("1.0.0 · 1.2.0 available");
    expect(names().some((n) => n.includes("Old One") && n.includes("0.1.0, too old (needs 0.2.0 or later)"))).toBe(true);
    // Its chat program alone is installed: it can be used, and its terminal interface installed.
    expect(names().some((n) => n.includes("Chat Half") && n.includes("Chat only: the terminal needs half-tui"))).toBe(true);
    await click(page.getByRole("button", { name: "Install half-tui" }).element());
    expect(requests.pop()).toEqual({ agent: "half", step: "install" });
    expect(names().some((n) => n.includes("From App") && n.includes("You have From App Desktop, but not its command line"))).toBe(true);
    expect(names().some((n) => n.includes("Lost One") && n.includes("lost is installed but can't be run"))).toBe(true);
    expect(div.textContent).not.toContain("Missing m1");
    expect(div.textContent).toContain("5 more not installed");
    // Not signed in comes before its update (it has none here anyway); one too old is updated in the setup window,
    // one merely behind runs its own update.
    expect(page.getByRole("button", { name: "Sign in to Signed Out" }).elements()).toHaveLength(1);
    await click(page.getByRole("button", { name: "Update Old One" }).element());
    expect(requests).toEqual([{ agent: "old" }]);
    await click(page.getByRole("button", { name: "Update Ready One" }).element());
    expect(requests[1]).toEqual({ agent: "ready", step: "update" });

    await click(page.getByRole("button", { name: "5 more not installed" }).element());
    expect(div.textContent).toContain("Missing m1");
    // From App, the one that can't run, the five not installed and Chat Half's terminal interface.
    expect(page.getByRole("button", { name: /^Install / }).elements()).toHaveLength(8);
    await click(page.getByRole("button", { name: "Install Missing m5" }).element());
    expect(requests[requests.length - 1]).toEqual({ agent: "m5" });
    // Opened, one not installed shows its install command to copy.
    await click([...div.querySelectorAll(".settings-fold-head")].find((e) => e.textContent?.includes("Missing m2"))!);
    expect(div.querySelector(".settings-install")?.textContent).toBe("npm install -g m2");
    expect(page.getByRole("button", { name: "Copy install command: npm install -g m2" }).elements()).toHaveLength(1);
    // With the check turned off, newer releases are no longer offered.
    await click(page.getByRole("checkbox", { name: /Check for agent updates/ }).element());
    expect(setCheck).toHaveBeenCalledWith(false);
    expect(page.getByRole("button", { name: "Update Ready One" }).elements()).toHaveLength(0);
  } finally {
    stop();
    act(() => root.unmount());
    div.remove();
    vi.restoreAllMocks();
  }
});

it("shows versions as they are now, and doesn't offer a release an update couldn't reach", async () => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.spyOn(api, "launchSettings").mockResolvedValue(settings);
  vi.spyOn(api, "agentPlugins").mockResolvedValue([mine, { ...mine, id: "half", name: "Half" }]);
  const updates = { enabled: true, latest: { "my-agent": "1.2.0" }, dismissed: { "my-agent": "1.2.0" }, unreachable: {} };
  vi.spyOn(api, "agentUpdates").mockResolvedValue(updates);
  const check: Check = {
    kind: "agent", agent: "my-agent", name: "My Agent", ok: true, command: "my-agent", version: "1.0.0", minimum: "", app: "",
    install: "", signedIn: true, canInstall: true, canUpdate: false, canSignIn: false, updatable: true,
  };
  const half: Check = { ...check, agent: "half", name: "Half", ok: false, command: "half-tui", version: "", part: "half" };
  const refresh = vi.fn();
  const show = (version: string) =>
    act(async () => root.render(
      <AgentSettings env={[{ ...check, version }, half]} onRefreshEnv={refresh} onError={(err) => { throw err; }} />,
    ));
  const offered = () => page.getByRole("button", { name: "Update My Agent" }).elements().length;
  const focus = () => act(async () => void window.dispatchEvent(new Event("focus")));
  try {
    await loadPlugins();
    await show("1.0.0");
    // Opening the page checks what is installed now; a release the user only skipped is still offered here.
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(offered()).toBe(1);
    expect(div.textContent).toContain("You have half, but not half-tui");
    // Back from a terminal where it was updated: checked again, not on every focus.
    await focus();
    expect(refresh).toHaveBeenCalledTimes(1);
    vi.setSystemTime(Date.now() + 20_000);
    await focus();
    expect(refresh).toHaveBeenCalledTimes(2);
    await show("1.2.0");
    expect(offered()).toBe(0);
    // An update ended short of that release: updating again would change nothing.
    vi.spyOn(api, "agentUpdates").mockResolvedValue({ ...updates, unreachable: { "my-agent": "1.2.0" } });
    await act(async () => root.render(null));
    await show("1.0.0");
    expect(div.textContent).toContain("1.0.0");
    expect(offered()).toBe(0);
    await act(async () => root.render(null));
    vi.setSystemTime(Date.now() + 20_000);
    refresh.mockClear();
    await focus();
    expect(refresh, "nothing runs once closed").not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    div.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  }
});

it("takes the program the user chooses for an agent not found, says when it is another one, and forgets it", async () => {
  const div = document.body.appendChild(document.createElement("div"));
  const root = createRoot(div);
  vi.spyOn(api, "launchSettings").mockResolvedValue(settings);
  vi.spyOn(api, "agentPlugins").mockResolvedValue([{ ...mine, id: "half", name: "Half One", custom: false }, mine]);
  const missing: Check = {
    kind: "agent", agent: "half", name: "Half One", ok: false, command: "half-tui", version: "", minimum: "", app: "",
    install: "npm install -g half", signedIn: null, canInstall: true, canUpdate: false, canSignIn: false, updatable: false,
  };
  const refresh = vi.fn();
  const onError = vi.fn();
  const set = vi.spyOn(api, "setAgentLocation").mockResolvedValue();
  const show = (check: Check) =>
    act(async () => root.render(
      <AgentSettings env={[check, { ...missing, agent: mine.id, name: mine.name }]} onRefreshEnv={refresh} onError={onError} />,
    ));
  const locate = () => page.getByRole("button", { name: "Already installed? Choose where half-tui is" }).elements();
  try {
    await loadPlugins();
    await show(missing);
    refresh.mockClear();
    // Only an icon in the list, and none for one the user added (it says itself what it runs).
    expect(locate()).toHaveLength(1);
    expect(locate()[0].textContent).toBe("");
    // Closed without choosing: nothing happens.
    chooseFile.mockResolvedValueOnce(null);
    await click(locate()[0]);
    expect(set).not.toHaveBeenCalled();
    const wrong = { code: "agentLocationWrong" };
    chooseFile.mockResolvedValue("/tools/half");
    set.mockRejectedValueOnce(wrong);
    await click(locate()[0]);
    expect(onError).toHaveBeenCalledWith(wrong);
    expect(refresh).not.toHaveBeenCalled();
    // Opened, a button with its words instead.
    await click([...div.querySelectorAll(".settings-fold-head")].find((e) => e.textContent?.includes("Half One"))!);
    expect(locate()).toHaveLength(1);
    expect(locate()[0].textContent).toBe("Choose file…");
    chooseFile.mockResolvedValue("/tools/half-tui");
    await click(locate()[0]);
    expect(set).toHaveBeenLastCalledWith("half", "/tools/half-tui");
    expect(refresh).toHaveBeenCalledTimes(1);
    await show({ ...missing, ok: true, version: "0.20.2", location: "/tools/half-tui" });
    expect(locate()).toHaveLength(0);
    expect(div.textContent).toContain("/tools/half-tui");
    await click(page.getByRole("button", { name: "Stop using this file" }).element());
    expect(set).toHaveBeenLastCalledWith("half", null);
    expect(refresh).toHaveBeenCalledTimes(2);
  } finally {
    act(() => root.unmount());
    div.remove();
    vi.restoreAllMocks();
  }
});
