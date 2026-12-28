import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { api, type Snapshot } from "../lib/api";
import { Onboarding } from "./Onboarding";

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}), emit: vi.fn(async () => {}) }));
vi.mock("./AddProject", () => ({ AddProject: () => null }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let done: ReturnType<typeof vi.fn>;
const button = (selector: string) => document.querySelector<HTMLButtonElement>(`.onboard-foot ${selector}`)!;
const click = (el: HTMLElement) => act(async () => el.click());

/** Opens the guide and goes to its last step. */
beforeEach(async () => {
  // What this test isn't about never answers.
  for (const name of Object.keys(api) as (keyof typeof api)[]) {
    if (typeof api[name] === "function") vi.spyOn(api, name as never).mockReturnValue(new Promise(() => {}) as never);
  }
  vi.spyOn(api, "usageSharing").mockResolvedValue({ on: true, available: true });
  vi.spyOn(api, "setShareUsage").mockResolvedValue();
  done = vi.fn();
  const adder = {} as never;
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(
    <Onboarding snap={{ projects: [], tasks: [] } as unknown as Snapshot} env={[]} dragging={false} adder={adder} onDone={done} onError={(err) => { throw err; }} />,
  ));
  for (let i = 0; i < 5 && !document.querySelector("label.onboard-patrol input.switch"); i++) await click(button(".primary"));
});

afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

const toggle = () => document.querySelector<HTMLInputElement>("label.onboard-patrol input.switch")!;

it("shares usage statistics, shown on, when the user is done", async () => {
  expect(toggle().checked).toBe(true);
  await click(button(".primary"));
  expect(api.setShareUsage).toHaveBeenCalledWith(true);
  expect(done).toHaveBeenCalled();
});

it("leaves the default when the step is skipped", async () => {
  await click(button(".onboard-skip"));
  expect(done).toHaveBeenCalled();
  expect(api.setShareUsage).not.toHaveBeenCalled();
});

it("saves a choice at once, however the guide is left", async () => {
  await click(toggle());
  expect(api.setShareUsage).toHaveBeenCalledWith(false);
  await click(button(".onboard-skip"));
  expect(api.setShareUsage).toHaveBeenCalledTimes(1);
});
