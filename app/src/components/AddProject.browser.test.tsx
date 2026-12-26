import { act, StrictMode, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ProjectAdder } from "../lib/projects";
import { AddProject } from "./AddProject";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLElement;
const added = vi.fn();
const create = vi.fn();
const clone = vi.fn();
const cloneMany = vi.fn();
const add = vi.fn();
const addTogether = vi.fn();
const adder = {
  hostChoices: [], host: null, wslOffer: null, busy: false, cloning: null, cloneStep: null, cloneName: null,
  create, clone, cloneMany, add, addTogether, choose: vi.fn(), pickFolder: vi.fn(), scan: vi.fn(),
  setHost: vi.fn(), cancelClone: vi.fn(), answerWslOffer: vi.fn(), dismissWslOffer: vi.fn(),
} satisfies ProjectAdder;

function Window({ start }: { start?: { path: string; n: number } }) {
  const [visible, show] = useState(false);
  return (
    <>
      <button id="open" onClick={() => show(true)}>Open</button>
      <AddProject adder={adder} visible={visible} start={start} onClose={() => show(false)} onAdded={(id) => {
        added(id);
        show(false);
      }} />
    </>
  );
}

const storageChanged = vi.hoisted(() => new Set<() => void>());
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/event")>()),
  listen: async (_event: string, heard: () => void) => {
    storageChanged.add(heard);
    return () => storageChanged.delete(heard);
  },
}));

/** What `projects_home` answers. */
let storage = "/work";

beforeEach(async () => {
  storage = "/work";
  mockIPC(async (cmd, args) => {
    if (cmd === "projects_home") return storage;
    if (cmd === "plugin:dialog|open") return "/custom";
    if (cmd === "folder_repos") {
      const path = (args as { path: string }).path;
      return [{ name: "server", path: `${path}/server` }, { name: "client", path: `${path}/client` }];
    }
    if (cmd === "github_repos") {
      return [
        { name: "me/app", url: "https://github.com/me/app", description: "The app", private: true },
        { name: "me/site", url: "https://github.com/me/site", description: "", private: false },
      ];
    }
    throw new Error(cmd);
  });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () => root.render(<StrictMode><Window /></StrictMode>));
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  clearMocks();
  vi.clearAllMocks();
});

const box = () => host.querySelector<HTMLTextAreaElement>("textarea.add-input")!;
const hint = () => host.querySelector(".add-hint")!.textContent;
const primary = () => host.querySelector<HTMLButtonElement>(".add-primary")!;
async function click(selector: string) {
  await act(async () => host.querySelector<HTMLElement>(selector)!.click());
}
async function clickText(text: string) {
  const button = [...host.querySelectorAll<HTMLElement>("button")].find((b) => b.textContent?.trim() === text);
  if (!button) throw new Error(`no button ${text}`);
  await act(async () => button.click());
}
function type(value: string, el: HTMLInputElement | HTMLTextAreaElement = box()) {
  act(() => {
    const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
function key(key: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  act(() => { (document.activeElement ?? box()).dispatchEvent(event); });
  return event;
}
const finish = () => click(".add-primary");
const settle = () => act(async () => await new Promise((r) => setTimeout(r, 10)));
const folderNames = () => [...host.querySelectorAll(".add-folder .repo-name")].map((r) => r.textContent);
function clickBackdrop() {
  const backdrop = host.querySelector<HTMLElement>(".scrim")!;
  act(() => {
    backdrop.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    backdrop.click();
  });
}

it("starts a new project from a name, kept across dismissal and failure, then cleared after success", async () => {
  const open = host.querySelector<HTMLElement>("#open")!;
  open.focus();
  await click("#open");
  expect(document.activeElement).toBe(box());
  expect(primary().disabled).toBe(true);
  type("notes");
  expect(hint()).toContain("/work/notes");
  expect(primary().textContent).toBe("Create");
  await clickText("Change…");
  expect(key("Enter", { keyCode: 229 }).defaultPrevented).toBe(true);
  expect(create).not.toHaveBeenCalled();
  key("Escape");
  expect(host.querySelector(".scrim")).toBeNull();
  expect(document.activeElement).toBe(open);

  await click("#open");
  expect(box().value).toBe("notes");
  expect(hint()).toContain("/custom/notes");
  create.mockResolvedValueOnce(null).mockResolvedValueOnce("id");
  await finish();
  expect(create).toHaveBeenCalledWith("notes", "/custom");
  expect(box().value).toBe("notes");
  key("Enter");
  await settle();
  expect(create).toHaveBeenCalledTimes(2);
  expect(added).toHaveBeenCalledWith("id");
  expect(host.querySelector(".scrim")).toBeNull();
  await click("#open");
  expect(box().value).toBe("");
});

it("clones several pasted URLs into one project named after their owner, renamed if wanted", async () => {
  await click("#open");
  type("https://example.org/team/api.git\n\nexample.org/team/web/");
  expect(box().classList).toContain("mono");
  expect(primary().textContent).toBe("Clone");
  const name = host.querySelector<HTMLInputElement>(".add-group")!;
  expect(name.placeholder).toBe("team");
  expect(hint()).toContain("/work/team");
  cloneMany.mockResolvedValueOnce(null);
  await finish();
  expect(cloneMany).toHaveBeenCalledWith(["https://example.org/team/api.git", "https://example.org/team/web/"], "team");
  type("shop", name);
  expect(hint()).toContain("/work/shop");
  await finish();
  expect(cloneMany).toHaveBeenLastCalledWith(["https://example.org/team/api.git", "https://example.org/team/web/"], "shop");
  expect(clone).not.toHaveBeenCalled();
});

it("clones one URL into a folder of its name, and asks for one URL a line when lines are mixed", async () => {
  await click("#open");
  type("github.com/me/app");
  expect(hint()).toContain("/work/app");
  key("Enter", { shiftKey: true });
  expect(clone).not.toHaveBeenCalled();
  type("github.com/me/app\nnotes");
  expect(primary().disabled).toBe(true);
  expect(host.querySelector(".add-hint.is-warn")).toBeTruthy();
  type("github.com/me/app");
  clone.mockResolvedValueOnce(null);
  await finish();
  expect(clone).toHaveBeenCalledWith("https://github.com/me/app");
});

it("adds a chosen repository as it is, and more chosen ones as one project, in the order chosen", async () => {
  adder.pickFolder.mockResolvedValueOnce("/Users/me/code/web").mockResolvedValueOnce("/Users/me/code/api");
  adder.scan
    .mockResolvedValueOnce([{ name: "web", path: "/Users/me/code/web" }])
    .mockResolvedValueOnce([{ name: "api", path: "/Users/me/code/api" }]);
  await click("#open");
  await clickText("Open Folder…");
  await settle();
  expect(folderNames()).toEqual(["web"]);
  expect(hint()).toBe("A git repository, added as it is.");
  await clickText("Add another repository…");
  await settle();
  expect(folderNames()).toEqual(["web", "api"]);
  addTogether.mockResolvedValueOnce("web");
  await finish();
  expect(addTogether).toHaveBeenCalledWith(["/Users/me/code/web", "/Users/me/code/api"]);
  expect(added).toHaveBeenCalledWith("web");

  adder.pickFolder.mockResolvedValueOnce("/Users/me/code/api");
  adder.scan.mockResolvedValueOnce([{ name: "api", path: "/Users/me/code/api" }]);
  await click("#open");
  await clickText("Open Folder…");
  await settle();
  add.mockResolvedValueOnce("api");
  await finish();
  expect(add).toHaveBeenCalledWith("/Users/me/code/api", null);
});

it("adds a chosen folder that isn't a repository with the repositories in it, on its own", async () => {
  adder.pickFolder.mockResolvedValueOnce("/Users/me/work");
  adder.scan.mockResolvedValueOnce([
    { name: "server", path: "/Users/me/work/server" },
    { name: "client", path: "/Users/me/work/client" },
  ]);
  await click("#open");
  await clickText("Open Folder…");
  await settle();
  expect(folderNames()).toEqual(["work"]);
  expect(hint()).toContain("server, client");
  expect(host.textContent).not.toContain("Add another repository…");
  add.mockResolvedValueOnce("work");
  await finish();
  expect(add).toHaveBeenCalledWith("/Users/me/work", null);
});

it("keeps the dropped folder open on backdrop clicks until the user dismisses or removes it", async () => {
  await act(async () => root.render(<StrictMode><Window start={{ path: "/work/drop", n: 1 }} /></StrictMode>));
  await click("#open");
  clickBackdrop();
  expect(folderNames()).toEqual(["drop"]);
  expect(hint()).toContain("server, client");
  expect(add).not.toHaveBeenCalled();
  key("Escape");
  expect(host.querySelector(".scrim")).toBeNull();

  await click("#open");
  await click(".add-head .icon-btn");
  expect(host.querySelector(".scrim")).toBeNull();
  await click("#open");
  await click(".add-folder .icon-btn");
  clickBackdrop();
  expect(host.querySelector(".scrim")).toBeNull();
});

it("opens with a folder dropped on the window, its repositories listed, and goes back to the box without it", async () => {
  await act(async () => root.render(<StrictMode><Window start={{ path: "/Users/me/drop", n: 1 }} /></StrictMode>));
  await click("#open");
  await settle();
  expect(folderNames()).toEqual(["drop"]);
  expect(hint()).toContain("server, client");
  await click(".add-folder .icon-btn");
  expect(box()).toBeTruthy();

  await act(async () => root.render(<StrictMode><Window start={{ path: "/Users/me/drop", n: 2 }} /></StrictMode>));
  await settle();
  add.mockResolvedValueOnce("drop");
  await finish();
  expect(add).toHaveBeenCalledWith("/Users/me/drop", null);
});

it("adds a repository dropped on the window on this computer, also with a host chosen", async () => {
  mockIPC(async (cmd, args) => {
    if (cmd === "folder_repos") return [{ name: "", path: (args as { path: string }).path }];
    if (cmd === "projects_home") return "/work";
    throw new Error(cmd);
  });
  Object.assign(adder, { host: "wsl:Ubuntu" });
  try {
    await act(async () => root.render(<StrictMode><Window start={{ path: "/Users/me/drop", n: 1 }} /></StrictMode>));
    await click("#open");
    await settle();
    expect(hint()).toBe("A git repository, added as it is.");
    add.mockResolvedValueOnce("drop");
    await finish();
    expect(add).toHaveBeenCalledWith("/Users/me/drop", null);
  } finally {
    Object.assign(adder, { host: null });
  }
});

it("says the new place when the storage location changes while the form is there", async () => {
  await click("#open");
  type("shop");
  expect(hint()).toContain("/work");
  storage = "/big/DuoloProjects";
  await act(async () => storageChanged.forEach((heard) => heard()));
  await settle();
  expect(hint()).toContain("/big/DuoloProjects");
});

it("adds a folder whose path is typed", async () => {
  await click("#open");
  type("/Users/me/code/shop");
  expect(hint()).toBe("Adds this folder as a project.");
  add.mockResolvedValueOnce("shop");
  await finish();
  expect(add).toHaveBeenCalledWith("/Users/me/code/shop");
});

it("ticks the user's GitHub repositories into the URLs to clone", async () => {
  await click("#open");
  await clickText("Choose from GitHub or GitLab…");
  await settle();
  const rows = () => [...host.querySelectorAll<HTMLElement>(".github-list .repo")];
  expect(rows().map((r) => r.querySelector(".repo-name")!.textContent)).toEqual(["me/app", "me/site"]);
  await act(async () => rows()[1].click());
  expect(box().value).toBe("https://github.com/me/site");
  await act(async () => rows()[0].click());
  expect(box().value).toBe("https://github.com/me/site\nhttps://github.com/me/app");
  await act(async () => rows()[1].click());
  expect(box().value).toBe("https://github.com/me/app");
  clone.mockResolvedValueOnce(null);
  await finish();
  expect(clone).toHaveBeenCalledWith("https://github.com/me/app");
});

it("keeps clone cancellation in view when the welcome page remounts", async () => {
  const draw = async (busy: boolean, key = 1) => {
    const cloning = busy ? { phase: "connecting" as const, percent: null, detail: "" } : null;
    await act(async () => root.render(<AddProject key={key} adder={{ ...adder, busy, cloning }} onAdded={added} />));
  };
  await draw(true);
  expect(host.querySelector(".clone-progress button")).toBeTruthy();
  await draw(true, 2);
  await click(".clone-progress button");
  expect(adder.cancelClone).toHaveBeenCalledOnce();
});

it("finishes a pending clone in the reopened dialog", async () => {
  let done!: (id: string) => void;
  clone.mockImplementationOnce(() => new Promise<string>((resolve) => { done = resolve; }));
  const first = vi.fn();
  const reopened = vi.fn();
  function Dialog() {
    const [visible, show] = useState(true);
    const [again, reopen] = useState(false);
    return <>
      <button id="open" onClick={() => { reopen(true); show(true); }}>Open</button>
      <AddProject adder={adder} visible={visible} onClose={() => show(false)} onAdded={(id) => {
        (again ? reopened : first)(id);
        show(false);
      }} />
    </>;
  }
  await act(async () => root.render(<Dialog />));
  type("https://example.org/team/repo.git");
  await finish();
  key("Escape");
  expect(host.querySelector(".scrim")).toBeNull();
  await click("#open");
  await act(async () => done("repo"));
  expect(first).not.toHaveBeenCalled();
  expect(reopened).toHaveBeenCalledWith("repo");
  expect(host.querySelector(".scrim")).toBeNull();
});

it("finishes a clone in the background if the dialog stays hidden", async () => {
  let done!: (id: string) => void;
  clone.mockImplementationOnce(() => new Promise<string>((resolve) => { done = resolve; }));
  await click("#open");
  type("https://example.org/team/repo.git");
  await finish();
  key("Escape");
  await act(async () => done("repo"));
  expect(added).toHaveBeenCalledWith("repo");
  expect(host.querySelector(".scrim")).toBeNull();
});

it("ignores an earlier request once another addition has started", async () => {
  let first!: (id: string) => void;
  let second!: (id: string) => void;
  add.mockImplementationOnce(() => new Promise<string>((resolve) => { first = resolve; }))
    .mockImplementationOnce(() => new Promise<string>((resolve) => { second = resolve; }));
  await click("#open");
  type("/Users/me/code/api");
  await finish();
  await finish();
  await act(async () => first("old"));
  expect(added).not.toHaveBeenCalled();
  expect(host.querySelector(".scrim")).toBeTruthy();
  await act(async () => second("new"));
  expect(added).toHaveBeenCalledWith("new");
});

it("integrates a clickable dropzone in onboarding mode without the duplicate folder button", async () => {
  adder.pickFolder.mockResolvedValueOnce("/Users/me/code/web").mockResolvedValueOnce("/Users/me/code/api");
  adder.scan
    .mockResolvedValueOnce([{ name: "web", path: "/Users/me/code/web" }])
    .mockResolvedValueOnce([{ name: "api", path: "/Users/me/code/api" }]);
  await act(async () =>
    root.render(
      <StrictMode>
        <AddProject adder={adder} onAdded={added} finishLabel="Add Project" dropzone dragging={false} />
      </StrictMode>,
    ),
  );
  const dropzone = () => host.querySelector<HTMLButtonElement>("button.dropzone.onboard-drop")!;
  expect(dropzone()).toBeTruthy();
  expect(dropzone().type).toBe("button");
  expect(dropzone().textContent).toBe("Drop a folder here, or click to choose");
  expect(dropzone().classList.contains("is-over")).toBe(false);
  expect(hint()).toBe("Paste several URLs, one a line, for one project.");
  expect(host.textContent).not.toContain("Open Folder…");
  expect(host.textContent).toContain("Choose from GitHub or GitLab…");
  expect(primary().textContent).toBe("Add Project");

  await click("button.dropzone.onboard-drop");
  await settle();
  expect(adder.pickFolder).toHaveBeenCalledTimes(1);
  expect(folderNames()).toEqual(["web"]);
  expect(dropzone().textContent).toBe("Drop another folder here, or click to add");
  expect(host.textContent).not.toContain("Add another repository…");

  await click("button.dropzone.onboard-drop");
  await settle();
  expect(adder.pickFolder).toHaveBeenCalledTimes(2);
  expect(folderNames()).toEqual(["web", "api"]);
  addTogether.mockResolvedValueOnce("web");
  await finish();
  expect(addTogether).toHaveBeenCalledWith(["/Users/me/code/web", "/Users/me/code/api"]);
  expect(added).toHaveBeenCalledWith("web");
});

it("highlights onboarding dropzone while dragging and disables it while busy or cloning", async () => {
  await act(async () =>
    root.render(<AddProject adder={adder} onAdded={added} finishLabel="Add Project" dropzone dragging />),
  );
  const dropzone = () => host.querySelector<HTMLButtonElement>("button.dropzone.onboard-drop")!;
  expect(dropzone().classList.contains("is-over")).toBe(true);
  expect(dropzone().disabled).toBe(false);

  await act(async () =>
    root.render(<AddProject adder={{ ...adder, busy: true }} onAdded={added} finishLabel="Add Project" dropzone />),
  );
  expect(dropzone().disabled).toBe(true);

  const cloning = { phase: "connecting" as const, percent: null, detail: "" };
  await act(async () =>
    root.render(<AddProject adder={{ ...adder, cloning }} onAdded={added} finishLabel="Add Project" dropzone />),
  );
  expect(dropzone().disabled).toBe(true);
});

it("closes the GitHub list when choosing a folder from the onboarding dropzone and resets the label when removed", async () => {
  adder.pickFolder.mockResolvedValueOnce("/Users/me/code/web");
  adder.scan.mockResolvedValueOnce([{ name: "web", path: "/Users/me/code/web" }]);
  await act(async () =>
    root.render(<AddProject adder={adder} onAdded={added} finishLabel="Add Project" dropzone />),
  );
  const dropzone = () => host.querySelector<HTMLButtonElement>("button.dropzone.onboard-drop")!;

  await clickText("Choose from GitHub or GitLab…");
  await settle();
  expect(host.querySelector(".github-repos")).toBeTruthy();

  await click("button.dropzone.onboard-drop");
  await settle();
  expect(folderNames()).toEqual(["web"]);
  expect(host.querySelector(".github-repos")).toBeNull();
  expect(dropzone().textContent).toBe("Drop another folder here, or click to add");

  await click(".add-folder .icon-btn");
  expect(folderNames()).toEqual([]);
  expect(host.querySelector(".github-repos")).toBeNull();
  expect(dropzone().textContent).toBe("Drop a folder here, or click to choose");
  expect(host.textContent).toContain("Choose from GitHub or GitLab…");
});
