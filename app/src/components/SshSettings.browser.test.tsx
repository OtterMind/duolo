import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type HostQuestion } from "../lib/api";
import { resetHosts, setHostStatus } from "../lib/hosts";
import { HostQuestions } from "./HostQuestion";
import { SshSettings } from "./SshSettings";

const listeners = vi.hoisted(() => new Map<string, (event: { payload: unknown }) => void>());
vi.mock("@tauri-apps/api/event", () => ({
  emit: vi.fn(),
  listen: (name: string, then: (event: { payload: unknown }) => void) => {
    listeners.set(name, then);
    return Promise.resolve(() => listeners.delete(name));
  },
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let page: HTMLElement;

beforeEach(() => {
  page = document.body.appendChild(document.createElement("div"));
  root = createRoot(page);
  vi.spyOn(api, "sshNames").mockResolvedValue(["devbox", "gpu"]);
  vi.spyOn(api, "hostForwards").mockResolvedValue([[5173, 5173], [80, 41000]]);
});

afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
  resetHosts();
  vi.restoreAllMocks();
});

const onError = (err: unknown) => { throw err; };
const button = (label: string) => {
  const found = [...page.querySelectorAll("button")].find((b) => b.textContent === label || b.getAttribute("aria-label") === label);
  if (!found) throw new Error(`no button ${label}`);
  return found;
};
const type = (input: HTMLInputElement, text: string) => {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
  input.dispatchEvent(new Event("input", { bubbles: true }));
};

it("adds a server, suggesting the names of the SSH config that aren't added yet", async () => {
  setHostStatus({ id: "ssh:gpu", name: "gpu", mode: "auto", status: { state: "connecting" } });
  const add = vi.spyOn(api, "hostAddSsh").mockResolvedValue("ssh:me@box");
  await act(async () => root.render(<SshSettings onError={onError} />));
  expect([...page.querySelectorAll("datalist option")].map((o) => o.getAttribute("value"))).toEqual(["devbox"]);
  await act(async () => type(page.querySelector("input")!, "me@box"));
  await act(async () => button("Connect").click());
  // One that is there already keeps the client chosen for it.
  expect(add).toHaveBeenCalledWith("me@box", null);
});

it("shows a server's ports, and asks before stopping its agents", async () => {
  setHostStatus({ id: "ssh:gpu", name: "gpu", mode: "system", status: { state: "connected", os: "linux", arch: "x86_64" } });
  const stop = vi.spyOn(api, "hostStopAgents").mockResolvedValue(undefined);
  await act(async () => root.render(<SshSettings onError={onError} />));
  expect(page.querySelector("select")!.value).toBe("system");
  expect(page.textContent).toContain("localhost:5173");
  expect(page.textContent).toContain("80 → localhost:41000");
  await act(async () => button("Stop all agents and disconnect").click());
  expect(stop).not.toHaveBeenCalled();
  await act(async () => button("Stop agents").click());
  expect(stop).toHaveBeenCalledWith("ssh:gpu");
});

it("offers to update a server only when that waits for the user", async () => {
  const error = { code: "hostUpdateWaiting", params: { host: "gpu", count: "2", theirs: "1", ours: "2" }, message: "" };
  setHostStatus({ id: "ssh:gpu", name: "gpu", status: { state: "failed", error } });
  const update = vi.spyOn(api, "hostUpdate").mockResolvedValue(undefined);
  await act(async () => root.render(<SshSettings onError={onError} />));
  await act(async () => button("Update now").click());
  expect(update).toHaveBeenCalledWith("ssh:gpu");
});

it("asks one question at a time, hides secrets and trusts no server by a stray Enter", async () => {
  const answer = vi.spyOn(api, "hostAnswer").mockResolvedValue(undefined);
  await act(async () => root.render(<HostQuestions onError={onError} />));
  const ask = (id: number, question: Partial<HostQuestion["question"]>) =>
    act(async () => listeners.get("host-question")!({
      payload: { id, host: "ssh:gpu", name: "gpu", question: { kind: "password", detail: "me@gpu", visible: false, again: false, ...question } },
    }));
  await ask(1, { kind: "hostKey", detail: "ssh-ed25519 SHA256:abc" });
  await ask(2, {});
  expect(page.querySelectorAll('[role="dialog"]')).toHaveLength(1);
  expect(page.textContent).toContain("SHA256:abc");
  expect(document.activeElement).toBe(button("Cancel"));
  await act(async () => button("Connect").click());
  expect(answer).toHaveBeenLastCalledWith(1, "");

  const input = page.querySelector("input")!;
  expect(input.type).toBe("password");
  expect(document.activeElement).toBe(input);
  await act(async () => type(input, "secret"));
  await act(async () => page.querySelector("form")!.requestSubmit());
  expect(answer).toHaveBeenLastCalledWith(2, "secret");
  expect(page.querySelector('[role="dialog"]')).toBeNull();

  // Given up elsewhere: the dialog goes.
  await ask(3, { kind: "code", detail: "Verification code:", visible: true });
  expect(page.querySelector("input")!.type).toBe("text");
  await act(async () => listeners.get("host-question-done")!({ payload: 3 }));
  expect(page.querySelector('[role="dialog"]')).toBeNull();

  // Touching a security key: nothing to type or confirm, only to give up.
  await ask(4, { kind: "notice", detail: "Confirm user presence for key ED25519-SK SHA256:abc" });
  expect(page.textContent).toContain("Confirm user presence");
  expect(page.querySelector("input")).toBeNull();
  expect([...page.querySelectorAll('[role="dialog"] button')].map((b) => b.textContent)).toEqual(["Cancel"]);
  await act(async () => button("Cancel").click());
  expect(answer).toHaveBeenLastCalledWith(4, null);
});
