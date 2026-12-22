import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

import "../styles.css";
import type { Task } from "../lib/api";
import { WorktreeMeta } from "./WorktreePopover";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const roots: Root[] = [];

afterEach(async () => {
  await act(async () => roots.splice(0).forEach((r) => r.unmount()));
  document.body.innerHTML = "";
  clearMocks();
  vi.restoreAllMocks();
});

const baseTask: Task = {
  id: 1,
  title: "Fix login",
  prompt: "Fix login",
  untitled: false,
  branch: "duolo/1-fix-login",
  base: "main",
  worktree: "/Users/me/.duolo/worktrees/app/1-fix-login",
  createdAt: 1,
  agents: [],
  reviewer: { kind: "codex", name: "Codex" },
  repo: "api",
  reviewingSince: null,
  reviewingBase: null,
  reviewProgress: [],
  review: null,
  earlierReviews: [],
  state: "written",
  resumable: [],
  forkedFrom: null,
  automation: null,
  issue: null,
  permission: null,
  inPlace: false,
  grants: {},
  diff: null,
  plan: null,
  last: "",
  waiting: null,
  freshSession: null,
  accountNote: null,
  account: null,
  modelNote: null,
};

function renderPill(task: Task) {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  roots.push(root);
  act(() => {
    root.render(<WorktreeMeta task={task} projectName="App" diff={null} onError={() => {}} />);
  });
  return host;
}

describe("WorktreeMeta", () => {
  it("opens single-repo details, copies branch/path, reveals path, and closes on Escape or outside click", async () => {
    const calls: { cmd: string; args: unknown }[] = [];
    mockIPC(async (cmd, args) => {
      calls.push({ cmd, args });
      return undefined;
    });
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });

    const host = renderPill(baseTask);
    const pill = host.querySelector<HTMLButtonElement>(".topbar-meta-btn")!;
    expect(pill.textContent).toContain("api · duolo/1-fix-login");

    act(() => pill.click());
    const popover = host.querySelector(".worktree-popover")!;
    expect(popover).toBeTruthy();
    expect(popover.textContent).toContain("api");
    expect(popover.textContent).toContain("main");
    expect(popover.textContent).toContain("duolo/1-fix-login");
    expect(popover.textContent).toContain("~/.duolo/worktrees/app/1-fix-login");

    const copyBranch = popover.querySelector<HTMLButtonElement>("button[title='Copy branch name']")!;
    const revealBtn = popover.querySelector<HTMLButtonElement>("button[aria-label='Show in Finder'], button[aria-label='Open folder']")!;
    await act(async () => copyBranch.click());
    await act(async () => revealBtn.click());
    expect(writeText).toHaveBeenCalledWith("duolo/1-fix-login");
    expect(calls).toContainEqual({ cmd: "reveal", args: { path: baseTask.worktree } });

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(host.querySelector(".worktree-popover")).toBeNull();

    act(() => pill.click());
    expect(host.querySelector(".worktree-popover")).toBeTruthy();
    act(() => {
      document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    });
    expect(host.querySelector(".worktree-popover")).toBeNull();
  });

  it("renders multi-repo root and each checkout with reveal buttons", async () => {
    const calls: { cmd: string; args: unknown }[] = [];
    mockIPC(async (cmd, args) => {
      calls.push({ cmd, args });
      return undefined;
    });

    const multiTask: Task = {
      ...baseTask,
      worktree: "/Users/me/.duolo/worktrees/shop/2-sync",
      branch: "duolo/2-sync",
      checkouts: [
        { name: "api", branch: "duolo/2-sync", base: "main" },
        { name: "web", branch: "duolo/2-sync", base: "release" },
      ],
    };

    const host = renderPill(multiTask);
    act(() => host.querySelector<HTMLButtonElement>(".topbar-meta-btn")!.click());
    const popover = host.querySelector(".worktree-popover")!;
    expect(popover.textContent).toContain("~/.duolo/worktrees/shop/2-sync");
    const cards = [...popover.querySelectorAll(".wt-repo-card")];
    expect(cards).toHaveLength(2);
    expect(cards[0].textContent).toContain("api");
    expect(cards[1].textContent).toContain("web");
    expect(cards[1].textContent).toContain("release");

    const webReveal = cards[1].querySelector<HTMLButtonElement>("button[aria-label='Show in Finder'], button[aria-label='Open folder']")!;
    await act(async () => webReveal.click());
    expect(calls).toContainEqual({ cmd: "reveal", args: { path: "/Users/me/.duolo/worktrees/shop/2-sync/web" } });
  });
});
