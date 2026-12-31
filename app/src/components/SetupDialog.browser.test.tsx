import { act, useEffect, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => "/tools/reviewer-a" }));

import "../styles.css";
import { api, type Check, type Task } from "../lib/api";
import { agentOptions } from "../lib/agents";
import { useEnvironment, type Environment } from "../lib/useEnvironment";
import { ReviewPanel } from "./ReviewPanel";
import { loadPlugins } from "../lib/plugins";
import { onSetupReady } from "../lib/setup";
import { SetupDialog } from "./SetupDialog";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const task = {
  id: 7,
  branch: "duolo/7-export",
  base: "main",
  agents: [{ id: 1, kind: "writer-agent", name: "Writer", role: "writer" }],
  reviewer: { kind: "reviewer-a", name: "Reviewer A" },
  reviewingSince: null,
  reviewingBase: null,
  review: null,
  earlierReviews: [],
} as unknown as Task;

const agent = (id: string, name: string, ok: boolean): Check => ({
  kind: "agent",
  agent: id,
  install: `npm install -g ${id}`,
  name,
  ok,
  command: id,
  version: ok ? "1.0.0" : "",
  minimum: "",
  app: "",
  signedIn: ok ? true : null,
  canInstall: true,
  canUpdate: false,
  canSignIn: false,
  updatable: false,
});

let root: Root | null = null;
let environment: Environment;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  clearMocks();
  vi.restoreAllMocks();
});

/** The app's wiring: one shared environment check, the setup dialog checking through it, the review panel's list. */
function App() {
  environment = useEnvironment();
  const { check } = environment;
  useEffect(() => void check(), [check]);
  const [setup, setSetup] = useState(true);
  const agents = agentOptions(environment.env);
  const installing = agents.find((a) => a.id === "reviewer-a") ?? agentOptions([agent("reviewer-a", "Reviewer A", false)])[0];
  return (
    <>
      {setup && <SetupDialog agent={installing} step="install" checkEnv={environment.check} onClose={() => setSetup(false)} />}
      <ReviewPanel task={task} agents={agents} envStatus={environment.status} onError={() => {}} onClose={() => {}} />
    </>
  );
}

const settle = () => act(async () => {});

describe("SetupDialog", () => {
  // Installing a reviewer: the dialog checks once the install ends; the user cancels before it answers and turns on a
  // review plugin, which checks again. The dialog's check answering last must not drop the new reviewer.
  it("can't undo a check started after its own, even once it is closed", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const checks: { resolve(c: Check[]): void }[] = [];
    vi.spyOn(api, "environment").mockImplementation(() => new Promise((resolve) => checks.push({ resolve })));
    const start = vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: null });
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();

    root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() => root!.render(<App />));
    // The app's first check: the reviewer isn't installed yet.
    checks[0].resolve([agent("writer-agent", "Writer", true), agent("reviewer-a", "Reviewer A", false)]);
    await settle();
    expect(environment.status).toBe("done");
    await vi.waitFor(() => expect(start).toHaveBeenCalled());

    await act(() => emit("setup-exit", { run: 1, success: true }));
    await vi.waitFor(() => expect(checks).toHaveLength(2));
    expect(environment.status, "the dialog checks through the app's shared check").toBe("checking");

    const cancel = [...document.querySelectorAll<HTMLButtonElement>(".setup-dialog button")].find(
      (b) => b.textContent === "Cancel",
    );
    act(() => cancel!.click());
    expect(document.querySelector(".setup-dialog")).toBeNull();

    // A review plugin was turned on: the app checks again, and sees its agent.
    act(() => void environment.check());
    checks[2].resolve([agent("writer-agent", "Writer", true), agent("reviewer-a", "Reviewer A", true), agent("reviewer-b", "Reviewer B", true)]);
    await settle();
    // The dialog's check answers last, from before the plugin was on.
    checks[1].resolve([agent("writer-agent", "Writer", true), agent("reviewer-a", "Reviewer A", true)]);
    await settle();

    expect(environment.status).toBe("done");
    const reviewers = [...document.querySelectorAll(".review-body .menu-item")].map((item) => item.textContent ?? "");
    expect(reviewers, "both new reviewers are listed with the writer").toHaveLength(3);
    expect(reviewers.some((name) => name.includes("Reviewer B"))).toBe(true);
  });

  // Signing in the way a task's chat offered: once done, that task's chat starts again, and no other task of the
  // same agent hears of it.
  it("starts only the chat that asked for signing in again", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const start = vi.spyOn(api, "setupStart").mockResolvedValue({ run: 3, account: null });
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();
    const checked = vi.spyOn(api, "environment");
    const signIn = vi.spyOn(api, "chatSignIn").mockResolvedValue();
    const ready = vi.fn();
    const stop = onSetupReady(ready);
    const option = agentOptions([agent("writer-agent", "Writer", true)])[0];
    try {
      root = createRoot(document.body.appendChild(document.createElement("div")));
      act(() =>
        root!.render(
          <SetupDialog
            agent={option}
            step="chatLogin"
            chat={{ task: 11, method: "pi_terminal_login" }}
            checkEnv={async () => []}
            onClose={() => {}}
          />,
        ),
      );
      await vi.waitFor(() => expect(start).toHaveBeenCalled());
      expect(start.mock.calls[0][1]).toBe("chatLogin");
      expect(start.mock.calls[0][6]).toEqual({ task: 11, method: "pi_terminal_login" });
      await act(() => emit("setup-exit", { run: 3, success: true }));
      await vi.waitFor(() => expect(signIn).toHaveBeenCalledWith(11, "pi_terminal_login"));
      expect(signIn).toHaveBeenCalledTimes(1);
      expect(ready).not.toHaveBeenCalled();
      expect(checked).not.toHaveBeenCalled();
      expect(document.body.textContent).toContain("You can go on with Writer in chat. If it still isn't signed in, it asks again.");
      // Only the agent knows whether signing in worked.
      expect(document.querySelector(".setup-title")?.textContent).toContain("Sign in to Writer");
      // Closed while events are still mocked: it stops listening.
      act(() => root!.unmount());
      root = null;
      await settle();
    } finally {
      stop();
    }
  });
  // It could chat before the install already: that it still can doesn't mean its terminal interface is there now.
  it("isn't done while the terminal interface it was to install is missing", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const start = vi.spyOn(api, "setupStart").mockResolvedValue({ run: 9, account: null });
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();
    vi.spyOn(api, "setupAiPrompt").mockResolvedValue("");
    const half: Check = { ...agent("half", "Half", true), command: "half-tui", part: "half" };
    root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() =>
      root!.render(<SetupDialog agent={agentOptions([half])[0]} step="install" checkEnv={async () => [half]} onClose={() => {}} />),
    );
    await vi.waitFor(() => expect(start).toHaveBeenCalled());
    await act(() => emit("setup-exit", { run: 9, success: true, helpers: [] }));
    await vi.waitFor(() => expect(document.body.textContent).toContain("can't find half-tui's command yet"));
    expect(document.querySelector(".setup-help"), "it can be shown where it is").not.toBeNull();
    act(() => root!.unmount());
    root = null;
    await settle();
  });

  it("isn't fixed while the terminal interface is still missing", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const start = vi.spyOn(api, "setupStart").mockResolvedValueOnce({ run: 5, account: null });
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();
    vi.spyOn(api, "setupAiPrompt").mockResolvedValue("help");
    const half: Check = { ...agent("half", "Half", true), command: "half-tui", part: "half" };
    const env = [agent("writer-agent", "Writer", true), half];
    root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() => root!.render(<SetupDialog agent={agentOptions(env)[1]} step="install" checkEnv={async () => env} onClose={() => {}} />));
    await vi.waitFor(() => expect(start).toHaveBeenCalled());
    await act(() => emit("setup-exit", { run: 5, success: false, cause: "network", helpers: ["writer-agent"] }));
    await vi.waitFor(() => expect(document.body.textContent).toContain("Couldn't reach the download server."));
    start.mockResolvedValueOnce({ run: 6, account: null });
    const help = [...document.querySelectorAll<HTMLButtonElement>(".setup-help button")].find((b) => b.textContent === "Let Writer install it");
    act(() => help!.click());
    await vi.waitFor(() => expect(start).toHaveBeenCalledTimes(2));
    await act(() => emit("setup-exit", { run: 6, success: false, cause: "network", helpers: ["writer-agent"] }));
    await vi.waitFor(() => expect(document.body.textContent).toContain("Couldn't reach the download server."));
    act(() => root!.unmount());
    root = null;
    await settle();
  });

  it("goes on once the user shows where it is, after an install Duolo doesn't find", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const start = vi.spyOn(api, "setupStart").mockResolvedValue({ run: 8, account: null });
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();
    vi.spyOn(api, "setupAiPrompt").mockResolvedValue("");
    let found = false;
    let checked = () => {};
    const set = vi.spyOn(api, "setAgentLocation").mockImplementation(
      () => new Promise<void>((resolve) => (checked = () => ((found = true), resolve()))),
    );
    const ready = vi.fn();
    const stop = onSetupReady(ready);
    const checkEnv = async () => [agent("reviewer-a", "Reviewer A", found)];
    const option = agentOptions(await checkEnv())[0];
    root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() => root!.render(<SetupDialog agent={option} step="install" checkEnv={checkEnv} onClose={() => {}} />));
    await vi.waitFor(() => expect(start).toHaveBeenCalled());
    await act(() => emit("setup-exit", { run: 8, success: true }));
    const choose = () =>
      [...document.querySelectorAll<HTMLButtonElement>(".setup-help button")].find((b) => b.textContent === "Choose file…");
    await vi.waitFor(() => expect(choose()).toBeDefined());
    await act(async () => choose()!.click());
    expect(set).toHaveBeenCalledWith("reviewer-a", "/tools/reviewer-a");
    // Its answer would cut off whatever else was started meanwhile.
    const retry = [...document.querySelectorAll<HTMLButtonElement>(".setup-dialog button")].find((b) => b.textContent === "Try again");
    expect(retry!.disabled).toBe(true);
    await act(async () => checked());
    await vi.waitFor(() => expect(document.querySelector(".setup-title")?.textContent).toContain("Reviewer A is ready"));
    // Told with what its own check found, which the app's shared one may not have yet.
    expect(ready).toHaveBeenCalledWith("reviewer-a", expect.objectContaining({ ok: true, version: "1.0.0" }));
    stop();
    act(() => root!.unmount());
    root = null;
    await settle();
  });
  it("says which other command is too old for the agent", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const start = vi.spyOn(api, "setupStart").mockResolvedValueOnce({ run: 5, account: null });
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();
    vi.spyOn(api, "setupAiPrompt").mockResolvedValue("");
    const env = [agent("reviewer-a", "Reviewer A", false)];
    root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() => root!.render(<SetupDialog agent={agentOptions(env)[0]} step="install" checkEnv={async () => env} onClose={() => {}} />));
    await vi.waitFor(() => expect(start).toHaveBeenCalled());
    await act(() => emit("setup-exit", { run: 5, success: false, cause: "toolTooOld", detail: "pnpm 10.0.0", helpers: [] }));
    await vi.waitFor(() => expect(document.body.textContent).toContain("Reviewer A needs pnpm 10.0.0 or later"));
    act(() => root!.unmount());
    root = null;
    await settle();
  });

  // An npm agent the user's Node is too old for: the dialog says which Node it needs, and another agent on this
  // computer installs it in the same window, or the user copies what happened for their own AI.
  it("hands a failed install to another agent, or to the user's AI", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const start = vi.spyOn(api, "setupStart").mockResolvedValueOnce({ run: 5, account: null });
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();
    vi.spyOn(api, "setupAiPrompt").mockResolvedValue("Please help me install Reviewer A");
    const copied = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    const env = [agent("writer-agent", "Writer", true), { ...agent("reviewer-a", "Reviewer A", false), app: "Reviewer Desktop", appOpens: true }];
    const option = agentOptions(env)[1];
    root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() => root!.render(<SetupDialog agent={option} step="install" checkEnv={async () => env} onClose={() => {}} />));
    await vi.waitFor(() => expect(start).toHaveBeenCalled());
    await act(() =>
      emit("setup-exit", { run: 5, success: false, cause: "nodeNeeded", detail: ">=30", helpers: ["writer-agent"] }),
    );
    await vi.waitFor(() => expect(document.body.textContent).toContain("Reviewer A needs Node.js >=30"));
    const button = (text: string) =>
      [...document.querySelectorAll<HTMLButtonElement>(".setup-help button")].find((b) => b.textContent === text);
    expect(button("Open Reviewer Desktop"), "its desktop app can be asked too").toBeDefined();

    // Fetched once it failed: the click writes it at once, as WebKit only allows within the click.
    await vi.waitFor(() => expect(button("Copy for your AI")!.disabled).toBe(false));
    act(() => button("Copy for your AI")!.click());
    expect(copied).toHaveBeenCalledWith("Please help me install Reviewer A");
    await vi.waitFor(() => expect(document.body.textContent).toContain("Paste it into Reviewer Desktop"));

    start.mockResolvedValueOnce({ run: 6, account: null });
    act(() => button("Let Writer install it")!.click());
    await vi.waitFor(() => expect(start).toHaveBeenCalledTimes(2));
    expect(start.mock.calls[1][1]).toBe("fix");
    expect(start.mock.calls[1][7]).toBe("writer-agent");
    expect(document.querySelector(".setup-title")?.textContent).toContain("Writer is installing Reviewer A");

    // Writer couldn't either: why is said, and Writer isn't offered again.
    await act(() => emit("setup-exit", { run: 6, success: false, cause: "network", helpers: ["writer-agent"] }));
    await vi.waitFor(() => expect(document.body.textContent).toContain("Couldn't reach the download server."));
    expect(button("Let Writer install it"), "each helper is asked once").toBeUndefined();
    expect(document.body.textContent, "copied before the retry").not.toContain("Paste it into Reviewer Desktop");
    // Closed while events are still mocked: it stops listening.
    act(() => root!.unmount());
    root = null;
    await settle();
  });

  it.each([
    { step: "update", helper: false, signedIn: false, login: false },
    { step: "update", helper: true, signedIn: false, login: false },
    { step: "update", helper: false, signedIn: null, login: false },
    { step: "install", helper: false, signedIn: false, login: true },
    { step: "install", helper: true, signedIn: null, login: true },
    { step: "install", helper: false, signedIn: true, login: false },
  ] as const)("after $step (helper=$helper, signedIn=$signedIn) starts login=$login", async ({ step, helper, signedIn, login }) => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    let run = 0;
    const start = vi.spyOn(api, "setupStart").mockImplementation(async () => ({ run: ++run, account: null }));
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();
    vi.spyOn(api, "setupAiPrompt").mockResolvedValue("help");
    const ready = vi.fn();
    const stop = onSetupReady(ready);
    const initial = { ...agent("reviewer-a", "Reviewer A", step === "update"), canSignIn: true };
    const fresh = { ...initial, ok: true, version: "2.0.0", signedIn };
    const checkEnv = async () => [agent("writer-agent", "Writer", true), run === 1 && helper ? initial : fresh];
    try {
      root = createRoot(document.body.appendChild(document.createElement("div")));
      act(() =>
        root!.render(<SetupDialog agent={agentOptions([initial])[0]} step={step} checkEnv={checkEnv} onClose={() => {}} />),
      );
      await vi.waitFor(() => expect(start).toHaveBeenCalledTimes(1));
      if (helper) {
        await act(() => emit("setup-exit", { run, success: false, helpers: ["writer-agent"] }));
        const help = () =>
          [...document.querySelectorAll<HTMLButtonElement>(".setup-help button")].find((b) => b.textContent === "Let Writer install it");
        await vi.waitFor(() => expect(help()).toBeDefined());
        act(() => help()!.click());
        await vi.waitFor(() => expect(start).toHaveBeenCalledTimes(2));
      }
      await act(() => emit("setup-exit", { run, success: true }));
      const steps = helper ? [step, "fix"] : [step];
      if (login) {
        await vi.waitFor(() => expect(start).toHaveBeenCalledTimes(steps.length + 1));
        expect(ready).not.toHaveBeenCalled();
      } else {
        await vi.waitFor(() => expect(ready).toHaveBeenCalledWith(initial.agent, expect.objectContaining({ agent: initial.agent })));
        if (step === "update") expect(document.querySelector(".setup-result")?.textContent).toContain("Reviewer A is installed.");
      }
      expect(start.mock.calls.map((call) => call[1])).toEqual(login ? [...steps, "login"] : steps);
    } finally {
      stop();
      act(() => root?.unmount());
      root = null;
      await settle();
    }
  });

  // The installer ended well, but the copy found first still has no Node to run with: restarting Duolo wouldn't help.
  it("says the command can't be run when it is there but broken", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const start = vi.spyOn(api, "setupStart").mockResolvedValue({ run: 8, account: null });
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();
    vi.spyOn(api, "setupAiPrompt").mockResolvedValue("help");
    const env = [{ ...agent("reviewer-a", "Reviewer A", false), broken: true }];
    root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() => root!.render(<SetupDialog agent={agentOptions(env)[0]} step="install" checkEnv={async () => env} onClose={() => {}} />));
    await vi.waitFor(() => expect(start).toHaveBeenCalled());
    await act(() => emit("setup-exit", { run: 8, success: true }));
    await vi.waitFor(() => expect(document.body.textContent).toContain("reviewer-a is installed but can't be run"));
    expect(document.body.textContent).not.toContain("Restart Duolo");
    act(() => root!.unmount());
    root = null;
    await settle();
  });

  // The old version still runs: an update that failed, and a helper that failed too, didn't make it ready.
  it("doesn't call a failed update done while the old version is there", async () => {
    mockIPC(() => undefined, { shouldMockEvents: true });
    const start = vi.spyOn(api, "setupStart").mockResolvedValueOnce({ run: 8, account: null });
    vi.spyOn(api, "setupStop").mockResolvedValue();
    vi.spyOn(api, "setupResize").mockResolvedValue();
    vi.spyOn(api, "setupAiPrompt").mockResolvedValue("help");
    const old = { ...agent("reviewer-a", "Reviewer A", true), minimum: "2.0.0", canUpdate: true, updatable: true };
    const env = [agent("writer-agent", "Writer", true), old];
    root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() => root!.render(<SetupDialog agent={agentOptions(env)[1]} step="update" checkEnv={async () => env} onClose={() => {}} />));
    await vi.waitFor(() => expect(start).toHaveBeenCalled());
    await act(() => emit("setup-exit", { run: 8, success: false, helpers: ["writer-agent"] }));
    const help = () =>
      [...document.querySelectorAll<HTMLButtonElement>(".setup-help button")].find((b) => b.textContent === "Let Writer install it");
    await vi.waitFor(() => expect(help()).toBeDefined());
    start.mockResolvedValueOnce({ run: 9, account: null });
    act(() => help()!.click());
    await vi.waitFor(() => expect(start).toHaveBeenCalledTimes(2));
    await act(() => emit("setup-exit", { run: 9, success: false, helpers: [] }));
    await vi.waitFor(() => expect(document.body.textContent).toContain("Didn't finish."));
    expect(document.body.textContent).not.toContain("Reviewer A is installed.");
    act(() => root!.unmount());
    root = null;
    await settle();
  });
});

it("says what to type in an agent that signs in from its own interface, and ends when the user is done", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "inside", name: "Inside", accounts: false, loginCommand: "/login" } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  const checks = [agent("inside", "Inside", true)];
  const start = vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: null });
  const stopped = vi.spyOn(api, "setupStop").mockResolvedValue(undefined);
  vi.spyOn(api, "setupSignedIn").mockResolvedValue(null);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(<SetupDialog agent={agentOptions(checks)[0]} account="" checkEnv={async () => checks} onClose={() => {}} />),
  );
  await settle();
  expect(start.mock.calls[0].slice(0, 3)).toEqual(["inside", "login", ""]);
  expect(document.body.textContent).toContain("Type /login in it");
  await act(async () => document.querySelector<HTMLElement>(".dialog-actions .btn.primary")!.click());
  await settle();
  expect(stopped).toHaveBeenCalled();
  expect(document.querySelector(".setup-result")?.textContent).toContain("Inside uses this sign-in the next time it starts");
  // Its listener ends a moment after it closes: before the mocks go.
  await act(async () => root!.unmount());
  root = null;
  await settle();
});

it("adds an account to an agent that signs in from its own interface, and sees by itself that it is signed in", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "inside", name: "Inside", accounts: true, switchesAccounts: false, loginCommand: "/login" } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  const checks = [agent("inside", "Inside", true)];
  vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: "/accounts/2", signsIn: "/accounts/2" });
  vi.spyOn(api, "setupStop").mockResolvedValue(undefined);
  const removed = vi.spyOn(api, "removeAccount").mockResolvedValue(undefined);
  const signedIn = vi.spyOn(api, "setupSignedIn").mockResolvedValue(true);
  const told = vi.spyOn(api, "accountSignedIn").mockResolvedValue(undefined);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(<SetupDialog agent={agentOptions(checks)[0]} account="new" checkEnv={async () => checks} onClose={() => {}} />),
  );
  await settle();
  expect(document.body.textContent).toContain("Type /login in it");
  await vi.waitFor(() => expect(document.querySelector(".setup-result")).not.toBeNull(), { timeout: 5000 });
  expect(signedIn).toHaveBeenCalledWith("inside", "/accounts/2");
  expect(told.mock.calls, "switching may use it again").toEqual([["inside", "/accounts/2"]]);
  expect(document.querySelector(".setup-result")?.textContent).toContain("Click it in the list");
  expect(removed).not.toHaveBeenCalled();
  await act(async () => root!.unmount());
  root = null;
  await settle();
}, 10_000);

// Signed in already, or nothing tells (a sign-in page that keeps serving).
it.each([true, null])("lets signing in run to its end when the account counts as signed in: %s", async (signedIn) => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "toy", name: "Toy", accounts: true } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  const checks = [{ ...agent("toy", "Toy", true), canSignIn: true }];
  vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: null });
  vi.spyOn(api, "setupStop").mockResolvedValue(undefined);
  vi.spyOn(api, "setupSignedIn").mockResolvedValue(signedIn);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(<SetupDialog agent={agentOptions(checks)[0]} account="/accounts/2" checkEnv={async () => checks} onClose={() => {}} />),
  );
  await act(async () => new Promise((done) => setTimeout(done, 3500)));
  expect(document.querySelector(".setup-result")).toBeNull();
  await act(async () => document.querySelector<HTMLElement>(".dialog-actions .btn.primary")!.click());
  await settle();
  expect(document.querySelector(".setup-result")).not.toBeNull();
  await act(async () => root!.unmount());
  root = null;
  await settle();
}, 10_000);

it.each([
  ["", false, true],
  ["/accounts/2", false, true],
  ["/accounts/2", true, false],
  ["/accounts/2", null, false],
] as const)("checks the change in sign-in after an interrupted interactive login (%s, %s)", async (account, before, expected) => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "inside", name: "Inside", accounts: !!account, loginCommand: "/login" } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  const checks = [agent("inside", "Inside", true)];
  vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: null });
  vi.spyOn(api, "setupStop").mockResolvedValue(undefined);
  const check = vi.spyOn(api, "setupSignedIn").mockResolvedValueOnce(before).mockResolvedValue(true);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(<SetupDialog agent={agentOptions(checks)[0]} account={account} checkEnv={async () => checks} onClose={() => {}} />),
  );
  await settle();
  await act(async () => emit("setup-exit", { run: 1, success: false }));
  await settle();
  expect(check).toHaveBeenCalledWith("inside", account);
  expect(document.querySelector(".setup-result .warn") === null).toBe(expected);
  expect(document.querySelector(".setup-result")).not.toBeNull();
  await act(async () => root!.unmount());
  root = null;
  await settle();
});

it.each([true, false])("checks usage after an interrupted reset and closes only when the change is confirmed (%s)", async (changed) => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "inside", name: "Inside", accounts: true, resetCommand: "/reset" } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  const checks = [agent("inside", "Inside", true)];
  vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: null });
  vi.spyOn(api, "setupStop").mockResolvedValue(undefined);
  const refresh = vi.spyOn(api, "limitResetUsed").mockResolvedValue(changed);
  const close = vi.fn();
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(<SetupDialog agent={agentOptions(checks)[0]} step="limitReset" account="/accounts/2" checkEnv={async () => checks} onClose={close} />),
  );
  await settle();
  await act(async () => emit("setup-exit", { run: 1, success: false }));
  await settle();
  expect(refresh).toHaveBeenCalledWith("inside", "/accounts/2");
  expect(close).toHaveBeenCalledTimes(changed ? 1 : 0);
  expect(document.querySelector(".setup-result .warn") === null).toBe(changed);
  await act(async () => root!.unmount());
  root = null;
  await settle();
});

it("does not accept a failed sign-in just because its interface was open for several seconds", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "inside", name: "Inside", accounts: true, loginCommand: "/auth" } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  const checks = [agent("inside", "Inside", true)];
  const now = Date.now();
  const time = vi.spyOn(Date, "now").mockReturnValue(now);
  vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: "/accounts/2" });
  vi.spyOn(api, "setupStop").mockResolvedValue(undefined);
  vi.spyOn(api, "setupSignedIn").mockResolvedValue(null);
  const removed = vi.spyOn(api, "removeAccount").mockResolvedValue(undefined);
  const ready = vi.fn();
  const stop = onSetupReady(ready);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(<SetupDialog agent={agentOptions(checks)[0]} account="new" checkEnv={async () => checks} onClose={() => {}} />),
  );
  await settle();
  time.mockReturnValue(now + 6000);
  await act(async () => emit("setup-exit", { run: 1, success: false }));
  await settle();
  stop();
  expect(ready).not.toHaveBeenCalled();
  expect(document.querySelector(".setup-result .warn")).not.toBeNull();
  await act(async () => document.querySelector<HTMLElement>(".dialog-actions .btn")!.click());
  expect(removed).toHaveBeenCalledWith("inside", "/accounts/2");
  await act(async () => root!.unmount());
  root = null;
  await settle();
});

it("says so when an agent that signs in from its own interface can't start", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "inside", name: "Inside", accounts: false, loginCommand: "/login" } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  const checks = [agent("inside", "Inside", true)];
  vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: null });
  vi.spyOn(api, "setupStop").mockResolvedValue(undefined);
  vi.spyOn(api, "setupSignedIn").mockResolvedValue(null);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(<SetupDialog agent={agentOptions(checks)[0]} account="" checkEnv={async () => checks} onClose={() => {}} />),
  );
  await settle();
  await act(async () => emit("setup-exit", { run: 1, success: false }));
  await settle();
  expect(document.querySelector(".setup-result .warn")).not.toBeNull();
  await act(async () => root!.unmount());
  root = null;
  await settle();
});

// Switching by itself may choose another account while the browser is open.
it("says which account was signed in when none was given", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  const signedOut = { ...agent("toy", "Toy", true), canSignIn: true, signedIn: false };
  vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: null, signsIn: "/accounts/1" });
  vi.spyOn(api, "setupStop").mockResolvedValue(undefined);
  const asked = vi.spyOn(api, "setupSignedIn").mockResolvedValue(false);
  const told = vi.spyOn(api, "accountSignedIn").mockResolvedValue(undefined);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(<SetupDialog agent={agentOptions([signedOut])[0]} checkEnv={async () => [{ ...signedOut, signedIn: true }]} onClose={() => {}} />),
  );
  await settle();
  asked.mockResolvedValue(true);
  await act(async () => { await emit("setup-exit", { run: 1, success: true }); });
  await vi.waitFor(() => expect(told.mock.calls).toEqual([["toy", "/accounts/1"]]));
  await act(async () => root!.unmount());
  root = null;
});

it("follows the account it signs in to when another is chosen meanwhile", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  const signedOut = { ...agent("toy", "Toy", true), canSignIn: true, signedIn: false };
  vi.spyOn(api, "setupStart").mockResolvedValue({ run: 1, account: null, signsIn: "/accounts/1" });
  const stop = vi.spyOn(api, "setupStop").mockResolvedValue(undefined);
  // The one new tasks use by now is signed in; this one isn't yet.
  let another = false;
  const asked = vi.spyOn(api, "setupSignedIn").mockImplementation(async (_, id) => (id === "/accounts/1" ? false : another));
  const told = vi.spyOn(api, "accountSignedIn").mockResolvedValue(undefined);
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(<SetupDialog agent={agentOptions([signedOut])[0]} checkEnv={async () => [{ ...signedOut, signedIn: true }]} onClose={() => {}} />),
  );
  await settle();
  another = true;
  asked.mockClear();
  await vi.waitFor(() => expect(asked).toHaveBeenCalled(), 10_000);
  await settle();
  expect(stop).not.toHaveBeenCalled();
  // Ended without signing in: the other account being signed in doesn't make it look done.
  await act(async () => { await emit("setup-exit", { run: 1, success: true }); });
  await settle();
  expect(asked.mock.calls.every(([, id]) => id === "/accounts/1")).toBe(true);
  expect(told).not.toHaveBeenCalled();
  await act(async () => root!.unmount());
  root = null;
});
