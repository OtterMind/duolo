import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type Agent, type Snapshot, type Task } from "../lib/api";
import { remoteTask } from "../lib/hosts";
import { loadHostAgents, loadPlugins } from "../lib/plugins";
import { MoveTasks, offerToMove } from "./MoveTasks";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root;
const onError = vi.fn();
const rows = () => Array.from(document.querySelectorAll<HTMLLabelElement>(".move-task"));
const click = (selector: string) => act(async () => document.querySelector<HTMLElement>(selector)!.click());

const task = (id: number, title: string, extra: Partial<Task> = {}, kind = "toy") =>
  ({
    id,
    title,
    account: null,
    accountNote: null,
    startedAccount: "",
    agents: [{ id: 0, kind, name: kind, role: "writer", status: "idle" } as Agent],
    ...extra,
  }) as Task;

beforeEach(() => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  onError.mockReset();
  root = createRoot(document.body.appendChild(document.createElement("div")));
  vi.spyOn(api, "followChosenAccount").mockResolvedValue();
});

afterEach(async () => {
  await act(async () => root.unmount());
  document.body.innerHTML = "";
  clearMocks();
  vi.restoreAllMocks();
});

async function switched(tasks: Task[], from?: number) {
  const snap = { projects: [{ id: "p", tasks }] } as unknown as Snapshot;
  await act(async () => root.render(<MoveTasks snap={snap} onError={onError} />));
  await act(async () => offerToMove({ agent: "toy", account: "second", name: "second@example.com", task: from }));
}

it("lists only what still runs with an earlier account and moves the picked ones", async () => {
  await switched([
    task(1, "Fix login"),
    task(2, "Export orders"),
    task(3, "Already there", { startedAccount: "second" }),
    task(4, "Not running", { startedAccount: undefined }),
    task(5, "Has its own", { account: "" }),
    task(6, "Another agent", {}, "other"),
    task(7, "Waits for usage", { accountNote: { kind: "waiting", seq: 1, agent: "toy", until: null } }),
    task(8, "On a server", { host: "box" }),
  ]);
  expect(document.querySelector("h2")!.textContent).toContain("second@example.com");
  expect(rows().map((row) => row.querySelector(".ellipsis")!.textContent)).toEqual(["Fix login", "Export orders"]);
  // One that fails to start doesn't keep the rest from moving.
  vi.mocked(api.followChosenAccount).mockRejectedValueOnce(new Error("gone"));
  await click(".dialog-actions .primary");
  expect(vi.mocked(api.followChosenAccount).mock.calls).toEqual([[{ task: 1, agent: 0 }, "second", false], [{ task: 2, agent: 0 }, "second", false]]);
  expect(onError).toHaveBeenCalledTimes(1);
  expect(document.querySelector(".dialog")).toBeNull();
});

it("leaves out what is unticked, and everything when kept as is", async () => {
  await switched([task(1, "Fix login"), task(2, "Export orders")]);
  await act(async () => rows()[0].querySelector("input")!.click());
  await click(".dialog-actions .primary");
  expect(vi.mocked(api.followChosenAccount).mock.calls).toEqual([[{ task: 2, agent: 0 }, "second", false]]);

  await switched([task(1, "Fix login")]);
  await click(".dialog-actions .btn:not(.primary)");
  expect(document.querySelector(".dialog")).toBeNull();
  expect(api.followChosenAccount).toHaveBeenCalledTimes(1);
});

it("asks about the tasks of the host whose account changed, and not at all without any", async () => {
  // The one it was chosen from was closed meanwhile.
  const [there, closed] = [remoteTask("box", 1), remoteTask("box", 2)];
  const agents = (said: object) =>
    vi.spyOn(api, "agentPlugins").mockResolvedValue([{ id: "toy", name: "Toy", accounts: true, ...said }] as Awaited<ReturnType<typeof api.agentPlugins>>);
  vi.spyOn(api, "agentChecks").mockResolvedValue([]);
  // Its Duolo is too old to bring them over.
  agents({});
  await loadHostAgents("box");
  await switched([task(there, "On a server", { host: "box" })], closed);
  expect(document.querySelector(".dialog")).toBeNull();
  agents({ sessionsApart: false });
  await loadHostAgents("box");
  await switched([task(1, "Here"), task(there, "On a server", { host: "box" })], closed);
  expect(rows().map((row) => row.querySelector(".ellipsis")!.textContent)).toEqual(["On a server"]);
  await switched([task(1, "Here")], closed);
  expect(document.querySelector(".dialog")).toBeNull();
  await switched([task(1, "Here", { startedAccount: "second" })]);
  expect(document.querySelector(".dialog")).toBeNull();
});

it("leaves out those with something typed and not sent, and says so", async () => {
  const typed = task(2, "Export orders");
  typed.agents[0].inputHeld = true;
  await switched([task(1, "Fix login"), typed]);
  expect(rows().map((row) => row.querySelector("input")!.checked)).toEqual([true, false]);
  expect(document.querySelectorAll(".dialog p")[1].textContent).toContain("Export orders");
  await click(".dialog-actions .primary");
  expect(vi.mocked(api.followChosenAccount).mock.calls).toEqual([[{ task: 1, agent: 0 }, "second", false]]);
  // Ticked all the same: the user knows that it is lost.
  await switched([typed]);
  await act(async () => rows()[0].querySelector("input")!.click());
  await click(".dialog-actions .primary");
  expect(vi.mocked(api.followChosenAccount).mock.lastCall).toEqual([{ task: 2, agent: 0 }, "second", true]);
});

it("asks anew when another account is chosen while it is open", async () => {
  await switched([task(1, "Fix login"), task(2, "Export orders")]);
  await act(async () => rows()[0].querySelector("input")!.click());
  const typed = task(2, "Export orders");
  typed.agents[0].inputHeld = true;
  await switched([task(1, "Fix login"), typed]);
  expect(rows().map((row) => row.querySelector("input")!.checked)).toEqual([true, false]);

  // Chosen once more while the picked ones move: they don't close the question about it.
  let moved = () => {};
  vi.mocked(api.followChosenAccount).mockReturnValueOnce(new Promise((resolve) => (moved = resolve)));
  await click(".dialog-actions .primary");
  await switched([task(3, "Add a page")]);
  await act(async () => moved());
  expect(rows().map((row) => row.querySelector(".ellipsis")!.textContent)).toEqual(["Add a page"]);
});

it("says that conversations the account can't open start anew, and leaves finished ones out", async () => {
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    { id: "toy", name: "Toy", accounts: true, sessionsApart: true } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  await loadPlugins();
  const working = task(2, "Export orders");
  working.agents[0].status = "running";
  await switched([task(1, "Fix login"), working]);
  expect(document.querySelector(".dialog p")!.textContent).toContain("new session");
  expect(rows().map((row) => row.querySelector("input")!.checked)).toEqual([false, true]);
  expect(document.activeElement).toBe(document.querySelector(".dialog-actions .primary"));
  // Nothing ticked: the keys stay in the dialog all the same, not with the agent behind it.
  const terminal = document.body.appendChild(document.createElement("textarea"));
  await switched([]);
  terminal.focus();
  await switched([task(1, "Fix login")]);
  expect(document.querySelector<HTMLButtonElement>(".dialog-actions .primary")!.disabled).toBe(true);
  expect(document.activeElement).toBe(document.querySelector(".dialog"));
  await act(async () => terminal.focus());
  expect(document.activeElement).toBe(document.querySelector(".dialog"));
  vi.mocked(api.agentPlugins).mockResolvedValue([]);
  await loadPlugins();
});
