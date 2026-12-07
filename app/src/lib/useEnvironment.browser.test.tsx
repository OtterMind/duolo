import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { api, type Check } from "./api";
import { useEnvironment, type Environment } from "./useEnvironment";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** Each call to `api.environment` waits until the test answers it. */
function pendingChecks() {
  const calls: { resolve(c: Check[]): void; reject(e: unknown): void }[] = [];
  vi.spyOn(api, "environment").mockImplementation(() => new Promise((resolve, reject) => calls.push({ resolve, reject })));
  return calls;
}

const checks = (n: number) => Array.from({ length: n }, (_, i) => ({ kind: "agent", agent: `a${i}` }) as unknown as Check);

let root: Root | null = null;
let current: Environment;

function Probe() {
  current = useEnvironment();
  return null;
}

function mount() {
  root = createRoot(document.body.appendChild(document.createElement("div")));
  act(() => root!.render(<Probe />));
}

/** Lets the answered promises run their callbacks. */
const settle = () => act(async () => {});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("useEnvironment", () => {
  it("is checking until the first answer", async () => {
    const calls = pendingChecks();
    mount();
    expect([current.env, current.status]).toEqual([null, "checking"]);
    act(() => void current.check());
    calls[0].resolve(checks(2));
    await settle();
    expect([current.env?.length, current.status]).toEqual([2, "done"]);
  });

  it("goes back to checking for every new check, and says when one fails", async () => {
    const calls = pendingChecks();
    mount();
    act(() => void current.check());
    calls[0].resolve(checks(2));
    await settle();
    // E.g. a review plugin was turned on.
    act(() => void current.check());
    expect(current.status).toBe("checking");
    calls[1].reject(new Error("environment check failed"));
    await settle();
    expect(current.status).toBe("failed");
    expect(current.env?.length, "keeps the last answer").toBe(2);
  });

  it("says the first check failed with nothing to show", async () => {
    const calls = pendingChecks();
    mount();
    act(() => void current.check());
    calls[0].reject(new Error("environment check failed"));
    await settle();
    expect([current.env, current.status]).toEqual([[], "failed"]);
  });

  it("ignores an earlier check answering after a later one", async () => {
    const calls = pendingChecks();
    mount();
    act(() => void current.check());
    act(() => void current.check());
    calls[1].resolve(checks(3));
    await settle();
    calls[0].reject(new Error("stale"));
    await settle();
    expect([current.env?.length, current.status]).toEqual([3, "done"]);
  });

  // The setup dialog checks after each step; meanwhile the user may close it and turn on a review plugin, which
  // checks again. The dialog's check answering last, or after it closed, must not bring back the list from before.
  it("keeps a check started later when the setup dialog's earlier check answers", async () => {
    const calls = pendingChecks();
    mount();
    let dialogGot: Check[] | null | undefined;
    act(() => void current.check().then((env) => (dialogGot = env)));
    act(() => void current.check());
    calls[0].resolve(checks(1));
    await settle();
    expect(dialogGot?.length, "the dialog still gets its own answer").toBe(1);
    expect([current.env, current.status]).toEqual([null, "checking"]);
    calls[1].resolve(checks(4));
    await settle();
    expect([current.env?.length, current.status]).toEqual([4, "done"]);
  });

  it("keeps a check started later when the setup dialog's earlier check answers after it", async () => {
    const calls = pendingChecks();
    mount();
    let dialogGot: Check[] | null | undefined;
    act(() => void current.check().then((env) => (dialogGot = env)));
    act(() => void current.check());
    calls[1].resolve(checks(4));
    await settle();
    calls[0].resolve(checks(1));
    await settle();
    expect(dialogGot?.length).toBe(1);
    expect([current.env?.length, current.status]).toEqual([4, "done"]);
  });

  it("gives a failed check's caller null", async () => {
    const calls = pendingChecks();
    mount();
    let got: Check[] | null | undefined;
    act(() => void current.check().then((env) => (got = env)));
    calls[0].reject(new Error("environment check failed"));
    await settle();
    expect(got).toBeNull();
  });
});
