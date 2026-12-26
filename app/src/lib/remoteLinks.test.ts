import { afterEach, describe, expect, it, vi } from "vitest";

import { api, type Snapshot } from "./api";
import { remoteTask, resetHosts } from "./hosts";
import { endingWithDuolo, localPort, openTaskUrl } from "./remoteLinks";

afterEach(() => {
  resetHosts();
  vi.restoreAllMocks();
});

it("counts the agents that end with Duolo, not those on servers", () => {
  const task = (host?: string) => ({ host, agents: [{ status: "running" }, { status: "exited" }] });
  const snap = { projects: [{ tasks: [task(), task("wsl:Ubuntu"), task("ssh:me@box")] }] } as unknown as Snapshot;
  expect(endingWithDuolo(snap)).toBe(2);
  expect(endingWithDuolo(null)).toBe(0);
});

describe("links of tasks on servers", () => {
  it("tells which links lead to the machine itself", () => {
    expect(localPort("http://localhost:5173/a?b#c")).toBe(5173);
    expect(localPort("https://127.0.0.1/")).toBe(443);
    expect(localPort("http://[::1]:3000")).toBe(3000);
    expect(localPort("http://0.0.0.0:8000/")).toBe(8000);
    expect(localPort("http://localhost.example.com:3000")).toBeNull();
    expect(localPort("ftp://localhost")).toBeNull();
    expect(localPort("not a link")).toBeNull();
  });

  it("opens a server's localhost through a forwarded port, and everything else as it is", async () => {
    const open = vi.spyOn(api, "openUrl").mockResolvedValue(undefined);
    const forward = vi.spyOn(api, "hostForward").mockResolvedValue(41234);
    const task = remoteTask("ssh:me@box", 3);
    await openTaskUrl(task, "http://0.0.0.0:5173/a?b=1#c");
    expect(forward).toHaveBeenCalledWith("ssh:me@box", 5173);
    expect(open).toHaveBeenLastCalledWith("http://localhost:41234/a?b=1#c");
    await openTaskUrl(task, "https://example.com/x");
    expect(open).toHaveBeenLastCalledWith("https://example.com/x");
    // This computer's own, and WSL's, which Windows forwards itself.
    await openTaskUrl(3, "http://localhost:5173/");
    await openTaskUrl(remoteTask("wsl:Ubuntu", 3), "http://localhost:5173/");
    expect(open).toHaveBeenLastCalledWith("http://localhost:5173/");
    expect(forward).toHaveBeenCalledTimes(1);
  });
});
