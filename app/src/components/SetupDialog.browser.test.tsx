import { act, useEffect, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type Check, type Task } from "../lib/api";
import { agentOptions } from "../lib/agents";
import { useEnvironment, type Environment } from "../lib/useEnvironment";
import { ReviewPanel } from "./ReviewPanel";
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
    const button = [...document.querySelectorAll<HTMLButtonElement>(".review-foot button")].find(
      (b) => b.textContent === "Start Review",
    );
    act(() => button!.click());
    const reviewers = [...document.querySelectorAll(".review-foot .menu-item")].map((item) => item.textContent ?? "");
    expect(reviewers, "the reviewer the plugin brought is still there").toHaveLength(3);
    expect(reviewers.some((name) => name.includes("Reviewer B"))).toBe(true);
  });
});
