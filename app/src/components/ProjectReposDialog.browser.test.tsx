import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { Repo } from "../lib/api";
import { ProjectReposDialog } from "./ProjectReposDialog";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLElement;
let repos: Repo[];
const calls: { cmd: string; args: unknown }[] = [];
const done = vi.fn();
const onError = vi.fn();

beforeEach(async () => {
  repos = [
    { name: "api", path: "/work/app/api", base: "release" },
    { name: "web", path: "/work/web", extra: true },
  ];
  calls.length = 0;
  mockIPC(async (cmd, args) => {
    calls.push({ cmd, args });
    if (cmd === "project_repos") return repos;
    if (cmd === "branches" || cmd === "fetch_branches") return [{ name: "main" }, { name: "release" }];
    if (cmd === "set_repo_base" || cmd === "remove_project_repo") return null;
    throw new Error(cmd);
  });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () =>
    root.render(<ProjectReposDialog project={{ id: "app", name: "app" }} locked={[]} onDone={done} onError={onError} />),
  );
  await act(async () => await new Promise((r) => setTimeout(r, 10)));
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  clearMocks();
  vi.clearAllMocks();
});

const rows = () => [...host.querySelectorAll<HTMLElement>(".project-repo")];
const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd).map((c) => c.args);

it("shows the branch new tasks start from in each repository, chosen or the one checked out", () => {
  expect(rows().map((r) => r.querySelector(".chip")!.textContent)).toEqual(["release", "main"]);
  // A chosen branch is shown as it is; only the repository without one reads its branches.
  expect(sent("branches")).toMatchObject([{ repo: "/work/web", project: "app" }]);
  // Only one added from elsewhere can be taken off; only a chosen branch can be unset.
  expect(rows().map((r) => !!r.querySelector(".btn"))).toEqual([false, true]);
  expect(rows().map((r) => !!r.querySelector(".icon-btn"))).toEqual([true, false]);
});

it("sets and unsets a repository's default branch", async () => {
  await act(async () => rows()[1].querySelector<HTMLElement>(".chip")!.click());
  const item = [...host.querySelectorAll<HTMLElement>(".menu-item")].find((m) => m.textContent?.trim() === "release");
  await act(async () => item!.click());
  expect(sent("set_repo_base")).toMatchObject([{ project: "app", repo: "/work/web", base: "release" }]);
  expect(rows()[1].querySelector(".chip")!.textContent).toBe("release");

  await act(async () => rows()[0].querySelector<HTMLElement>(".icon-btn")!.click());
  expect(sent("set_repo_base")[1]).toMatchObject({ repo: "/work/app/api", base: null });
});

it("takes a repository added from elsewhere off the project, unless the task being written changes it", async () => {
  repos = repos.slice(0, 1);
  await act(async () => rows()[1].querySelector<HTMLElement>(".btn")!.click());
  expect(sent("remove_project_repo")).toMatchObject([{ project: "app", path: "/work/web" }]);
  expect(rows()).toHaveLength(1);

  repos = [...repos, { name: "web", path: "/work/web", extra: true }];
  await act(async () =>
    root.render(<ProjectReposDialog key="again" project={{ id: "app", name: "app" }} locked={["/work/web"]} onDone={done} onError={onError} />),
  );
  await act(async () => await new Promise((r) => setTimeout(r, 10)));
  expect(rows()[1].querySelector(".btn")).toBeNull();
});

it("closes on Escape, a branch menu open in it first", async () => {
  await act(async () => rows()[0].querySelector<HTMLElement>(".chip")!.click());
  expect(host.querySelector(".menu-search")).toBeTruthy();
  act(() => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(host.querySelector(".menu-search")).toBeNull();
  expect(done).not.toHaveBeenCalled();
  act(() => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(done).toHaveBeenCalledOnce();
});

it("names the project folder's own repository after the project", async () => {
  repos = [{ name: "", path: "/work/app" }, ...repos];
  act(() => root.unmount());
  root = createRoot(host);
  await act(async () =>
    root.render(<ProjectReposDialog project={{ id: "app", name: "billing" }} onDone={done} onError={onError} />),
  );
  await act(async () => await new Promise((r) => setTimeout(r, 10)));
  expect(rows().map((r) => r.querySelector(".project-repo-name .ellipsis")!.textContent)).toEqual(["billing", "api", "web"]);
});
