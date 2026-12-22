import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type HostedAction, type HostedResult, type RepoPr } from "../lib/api";
import { HostedReview } from "./HostedReview";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type Pr = NonNullable<RepoPr["pr"]>;
const pr: Pr = {
  number: 4, url: "http://localhost:8930/a/b/-/merge_requests/4", title: "Add a field", state: "open", draft: false,
  checks: "pending", forge: "gitlab", head: "aaaa1111", base: "main",
} as Pr;
const thread = (id: string) => ({ id, resolved: false, resolvable: true, outdated: false, notes: [{ author: "alice", body: "Note " + id }] });
const result = (threads: string[]): HostedResult => ({
  people: [], files: null, below: [], above: [], retargeted: [], watching: null, reviewers: [], autoMerge: false, body: "",
  merged: null, log: null, errors: [], checks: [], threads: threads.map(thread),
} as unknown as HostedResult);

let root: Root;
beforeEach(() => {
  root = createRoot(document.body.appendChild(document.createElement("div")));
});
afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

const render = (shown: Pr) => root.render(
  <HostedReview task={3} repo="" pr={shown} comments={[]} posted={vi.fn()} onDone={vi.fn()} refresh={vi.fn()} />,
);
const dialog = () => document.querySelector<HTMLElement>(".dialog")!;
const button = (text: string) => [...dialog().querySelectorAll("button")].find((b) => b.textContent?.startsWith(text))!;

it("stays busy through a merge when the checks finish meanwhile", async () => {
  let merged!: (value: HostedResult) => void;
  const action = vi.spyOn(api, "hostedReview").mockImplementation((_task, _repo, _pr, what: HostedAction) =>
    what.kind === "merge" ? new Promise((resolve) => (merged = resolve)) : Promise.resolve(result([])));
  await act(async () => render(pr));
  await act(async () => button("Merge →").click());
  await act(async () => button("Merge !4").click());
  expect(action).toHaveBeenLastCalledWith(3, "", pr, { kind: "merge", how: "merge", auto: false });
  // The checks finish while the merge is on its way: the dialog reloads, and must not let a second action go out.
  await act(async () => render({ ...pr, checks: "success" }));
  expect(dialog().querySelector<HTMLFieldSetElement>("fieldset.hosted-body")!.disabled).toBe(true);
  expect(dialog().textContent).toContain("Please wait");
  await act(async () => merged(result([])));
  expect(dialog().textContent).not.toContain("Please wait");
  expect(action.mock.calls.filter((c) => c[3].kind === "merge")).toHaveLength(1);
});

it("keeps the picked discussions across a reload, dropping those gone", async () => {
  const action = vi.spyOn(api, "hostedReview").mockResolvedValue(result(["a", "b"]));
  await act(async () => render(pr));
  const pick = (id: string) => [...dialog().querySelectorAll<HTMLElement>("details")]
    .find((d) => d.textContent?.includes("Note " + id))!.querySelector<HTMLInputElement>(".check-row input")!;
  act(() => pick("a").click());
  act(() => pick("b").click());
  // The checks finish: the details are read again, and `b` was resolved away on the host meanwhile.
  action.mockResolvedValue(result(["a"]));
  await act(async () => render({ ...pr, checks: "success" }));
  expect(pick("a").checked).toBe(true);
  await act(async () => button("Send feedback to agent").click());
  expect(action).toHaveBeenLastCalledWith(3, "", { ...pr, checks: "success" }, { kind: "fix", ci: false, threads: ["a"], conflicts: false });
});
