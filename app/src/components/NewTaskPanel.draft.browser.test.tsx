import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC, mockConvertFileSrc } from "@tauri-apps/api/mocks";
import { page } from "@vitest/browser/context";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type Image, type IssueDraft, type Project, type Snapshot, type Surface } from "../lib/api";
import { dropImages } from "../lib/images";
import { loadPlugins } from "../lib/plugins";
import { loadBundledPlugins } from "../lib/bundledPlugins";
import { newTaskDraftKey, openTaskPanel, readNewTaskDraft, saveNewTaskDraft, type NewTaskDraft } from "../lib/newTaskDraft";
import type { Voice } from "../lib/voice";
import { NewTaskPanel } from "./NewTaskPanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const project = (id: string): Project => ({ id, name: id, root: `/work/${id}`, setup: null, tasks: [] });
const a = project("a");
const b = project("b");
/** A project of a remote host (WSL). */
const far = { ...project("wsl:Ubuntu\u001fshop"), host: "wsl:Ubuntu" };
const snap = { projects: [a, b, far], botProject: null } as unknown as Snapshot;
const voice = { phase: { kind: "idle" }, ready: false, targetKind: null, levels: [] } as unknown as Voice;
const issue = {
  issue: { number: 42, url: "https://github.com/o/r/issues/42", title: "Login fails" },
  prompt: "Fix the login (#42)",
  branchLabel: "fix-42",
} as IssueDraft;

const roots: Root[] = [];
/** How long project `a`'s repos take to arrive. */
let slowA = 0;
/** Project `a`'s repos (one shows no repo menu). */
let reposA: string[] = [];

beforeEach(async () => {
  slowA = 0;
  reposA = ["/work/a"];
  localStorage.clear();
  // The writer is a plain terminal: no agent to install.
  localStorage.setItem("duolo.lastAgents", JSON.stringify({ writer: "shell" }));
  mockIPC(
    async (cmd, args) => {
      if (cmd === "plugins") return { plugins: [], natives: [{ point: "task_sources", native: "github_issues", plugin: "github" }] };
      if (cmd === "project_repos") {
        const id = (args as { project: string }).project;
        if (id === "a" && slowA) await new Promise((r) => setTimeout(r, slowA));
        if (id === "a") return reposA.map((path) => ({ name: path.split("/").pop(), path }));
        if (id === far.id) return ["/srv/shop/api", "/srv/shop/web"].map((path) => ({ name: path.split("/").pop(), path }));
        return [{ name: "", path: `/work/${id}` }];
      }
      if (cmd === "add_repo") {
        reposA = [...reposA, "/work/a/new"];
        return "/work/a/new";
      }
      if (cmd === "agent_defaults") return { writer: "shell", reviewer: "", surface: "terminal" };
      if (cmd === "branches" || cmd === "fetch_branches") return [{ name: "main" }, { name: "release" }];
      return undefined;
    },
    { shouldMockEvents: true },
  );
  await loadBundledPlugins();
});

afterEach(async () => {
  await act(async () => roots.splice(0).forEach((r) => r.unmount()));
  document.body.innerHTML = "";
  clearMocks();
  vi.restoreAllMocks();
});

async function open(onCreate: () => Promise<boolean> = async () => true, at = "a") {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  roots.push(root);
  function Panel() {
    const [selected, select] = useState(at);
    return (
      <NewTaskPanel
        snap={snap}
        project={selected}
        onProjectChange={select}
        voice={voice}
        setVoiceTarget={() => {}}
        env={null}
        defaults={null}
        onRefreshEnv={() => {}}
        onCreate={onCreate}
        onAddProject={() => {}}
        onError={() => {}}
        onClose={() => {}}
      />
    );
  }
  await act(async () => root.render(<Panel />));
  // Its repos are read.
  await act(async () => await new Promise((r) => setTimeout(r, 20)));
  return host;
}

const input = (host: HTMLElement) => host.querySelector<HTMLTextAreaElement>(".new-task-input")!;
const chip = (host: HTMLElement) => host.querySelector(".issue-chip")?.textContent ?? null;
const save = (p: Project, draft: Omit<NewTaskDraft, "project">) => saveNewTaskDraft({ project: newTaskDraftKey(p), ...draft });
const saved = () => {
  const draft = readNewTaskDraft();
  return draft && { ...draft, project: draft.project.split("\n")[0] };
};
const enter = (host: HTMLElement) =>
  act(() => {
    input(host).focus();
    input(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  });

function type(host: HTMLElement, value: string) {
  const el = input(host);
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/** Opens the repositories the task changes (a project with several), then Manage repositories: the project's. */
function manage(host: HTMLElement) {
  act(() => host.querySelector<HTMLButtonElement>(".task-context .repos-chip")!.click());
  act(() => host.querySelector<HTMLButtonElement>(".menu-foot .menu-item")!.click());
  expect(document.querySelector(".project-repos")).toBeTruthy();
}

async function pick(host: HTMLElement, name: string) {
  const chips = [...host.querySelectorAll<HTMLButtonElement>(".chip")];
  act(() => chips.find((c) => c.textContent === "a" || c.textContent === "b")!.click());
  // By the whole name: the quick tasks item ("Quick tasks") holds the letters of short names too.
  const item = [...host.querySelectorAll<HTMLButtonElement>(".menu-item")].find((m) => m.textContent?.trim() === name);
  act(() => item!.click());
  await act(async () => await new Promise((r) => setTimeout(r, 20)));
}

async function draftPanel() {
  mockConvertFileSrc("macos");
  localStorage.setItem("duolo.lastAgents", JSON.stringify({ writer: "demo" }));
  vi.spyOn(api, "agentPlugins").mockResolvedValue([
    {
      id: "demo", name: "Demo", chat: true, models: true, permissions: ["ask"], chatPermissions: ["ask", "auto"],
    } as Awaited<ReturnType<typeof api.agentPlugins>>[number],
  ]);
  vi.spyOn(api, "launchSettings").mockResolvedValue({ permission: "ask", agentPermissions: {}, agentArgs: {}, agentEnv: {} });
  await loadPlugins();
  let auto = "a";
  let surface: Surface = "terminal";
  const accounts = vi.spyOn(api, "agentAccounts").mockImplementation(async () => ["a", "b"].map((id) => ({
    id, source: "duolo" as const, email: id + "@example.org", signedIn: true, chosen: id === auto,
  })));
  vi.spyOn(api, "agentUsage").mockResolvedValue([]);
  const models = vi.spyOn(api, "agentModels").mockImplementation(async (_, account) => ({
    account: account ?? auto, models: [{ id: "for-" + (account ?? auto) }, { id: "custom" }],
    terminal: true, checkedAt: 1, canList: true, stale: false,
  }));
  for (const id of ["a", "b"]) {
    localStorage.setItem("duolo.lastModel." + JSON.stringify(["demo", id]), JSON.stringify({ id: "for-" + id, typed: false }));
  }
  vi.spyOn(api, "agentDefaults").mockImplementation(async () => ({ surface, writer: "demo", reviewer: "" }));
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  roots.push(root);
  const create = vi.fn().mockResolvedValue(true);
  const addProject = vi.fn();
  let panel = openTaskPanel(null, snap.projects, "a", null, 1)!;
  const draw = async (visible: boolean, project = "a") => {
    panel = visible ? openTaskPanel(panel, snap.projects, project, null, panel.key + 1)! : { ...panel, visible: false };
    await act(async () => root.render(
      <NewTaskPanel key={panel.key} visible={panel.visible} snap={snap} project={panel.project} voice={voice} onProjectChange={() => {}}
        setVoiceTarget={() => {}} env={null} defaults={null} onRefreshEnv={() => {}}
        onCreate={create} onAddProject={addProject} onError={() => {}} onClose={() => {}} />,
    ));
  };
  const click = async (selector: string) => act(async () => host.querySelector<HTMLButtonElement>(selector)!.click());
  await draw(true);
  type(host, "Keep this draft");
  return {
    host, create, draw, click, addProject, models,
    changeAuto() {
      auto = "b";
      accounts.mockImplementation(() => new Promise(() => {}));
    },
    changeSurface() { surface = "chat"; },
  };
}

describe("new task panel draft", () => {
  it("keeps the controls visible and the start button in place when the request changes", async () => {
    const { host } = await draftPanel();
    const rect = (selector: string) => host.querySelector(selector)!.getBoundingClientRect();
    const panel = rect(".new-task");
    for (const selector of [
      ".task-context .project-chip", ".task-context .branch-chip",
      ".task-editor .task-tools [title='Attach files']", ".task-tools .issue-anchor button",
      ".task-tools .agent-picker .chip", ".task-tools .model-picker .chip", ".task-tools .account-picker:not(.model-picker) .chip",
      ".task-actions .segmented .is-on", ".task-actions .permission-anchor > button", ".task-actions .again-toggle", ".task-actions .send-btn",
    ]) {
      const bounds = rect(selector);
      expect(bounds.width, selector).toBeGreaterThan(0);
      expect(bounds.left, selector).toBeGreaterThanOrEqual(panel.left);
      expect(bounds.right, selector).toBeLessThanOrEqual(panel.right);
    }
    const start = host.querySelector<HTMLButtonElement>(".send-btn")!;
    const filled = start.getBoundingClientRect();
    const again = rect(".again-toggle");
    expect(start.textContent).toContain("Start");
    expect(start.textContent).not.toContain("Start blank");
    type(host, "");
    expect(input(host).placeholder).toBe("What should Demo do?");
    expect(start.textContent).toContain("Start blank");
    expect(start.getBoundingClientRect().width).toBe(filled.width);
    expect(start.getBoundingClientRect().left).toBe(filled.left);
    expect(rect(".again-toggle").left).toBe(again.left);
  });

  it("keeps the header, editor and footer menus in the smallest desktop window", async () => {
    const { innerWidth, innerHeight } = window;
    try {
      await page.viewport(760, 480);
      const { host, click } = await draftPanel();
      for (const selector of [
        ".project-chip", ".agent-picker .chip", ".model-picker .chip",
        ".account-picker:not(.model-picker) .chip", ".permission-anchor > button",
      ]) {
        await click(selector);
        const menu = host.querySelector<HTMLElement>(".menu.dropdown")!;
        const rect = menu.getBoundingClientRect();
        expect(rect.left, selector).toBeGreaterThanOrEqual(0);
        expect(rect.top, selector).toBeGreaterThanOrEqual(0);
        expect(rect.right, selector).toBeLessThanOrEqual(window.innerWidth);
        expect(rect.bottom, selector).toBeLessThanOrEqual(window.innerHeight);
        await act(async () => { menu.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
        expect(host.querySelector(".menu.dropdown")).toBeNull();
      }
    } finally {
      await page.viewport(innerWidth, innerHeight);
    }
  });

  it("switches modes and chooses a chat permission from the footer without losing the draft", async () => {
    const { host, click, create } = await draftPanel();
    const mode = () => host.querySelector(".task-actions .segmented .is-on")?.textContent;
    const permission = ".task-actions .permission-anchor > button";
    expect(mode()).toBe("Terminal");
    await click(".segmented button:last-child");
    expect(mode()).toBe("Chat");
    expect(host.querySelector(permission)?.textContent).toContain("Ask every time");
    expect(host.querySelector(`${permission} > .lucide-hand`)).toBeTruthy();
    await click(permission);
    expect(host.querySelector(".permission-item:last-child .lucide-sparkles")).toBeTruthy();
    await click(".permission-item:last-child");
    expect(host.querySelector(permission)?.textContent).toContain("Approve for me");
    expect(host.querySelector(`${permission} > .lucide-sparkles`)).toBeTruthy();
    expect(document.activeElement).toBe(input(host));
    await click(".send-btn");
    expect(create.mock.calls[0]).toMatchObject(["a", "Keep this draft", { surface: "chat", permission: "auto" }, false]);
  });

  it("drops the agent settings when switching to a plain terminal", async () => {
    const { host, click } = await draftPanel();
    await click(".agent-picker .chip");
    await click(".agent-picker .menu-item:last-child");
    expect(host.querySelector(".model-picker, .account-picker, .segmented, .permission-anchor")).toBeNull();
    expect(input(host).placeholder).toContain("Command to run");
    expect(input(host).value).toBe("Keep this draft");
    expect(document.activeElement).toBe(input(host));
  });

  it("uses the new Auto account even when sign-in checks are slow", async () => {
    const { host, create, draw, changeAuto, click } = await draftPanel();
    await click(".model-picker .chip");
    await click(".model-picker .menu-item:last-child");
    await draw(false);
    await draw(true);
    expect(host.querySelector(".model-picker .chip")?.textContent).toContain("custom");
    await draw(false);
    changeAuto();
    await draw(true);
    expect(host.querySelector(".model-picker .chip")?.textContent).toContain("for-b");
    enter(host);
    await act(async () => {});
    expect(create.mock.calls[0][2]).toMatchObject({ account: null, model: "for-b" });
  });

  it("never submits the previous owner's choice while Auto is resolving or if the lookup fails", async () => {
    const { host, create, draw, changeAuto, models } = await draftPanel();
    await draw(false);
    changeAuto();
    let fail!: () => void;
    models.mockImplementationOnce(() => new Promise((_, reject) => { fail = () => reject(new Error("offline")); }));
    await draw(true);
    enter(host);
    expect(create).not.toHaveBeenCalled();
    await act(async () => fail());
    enter(host);
    await act(async () => {});
    expect(create.mock.calls[0][2].model).toBeNull();
  });

  it("refreshes an implicit mode and submits the displayed mode", async () => {
    const { host, create, draw, changeSurface } = await draftPanel();
    await draw(false);
    changeSurface();
    await draw(true);
    expect(host.querySelector(".segmented button:last-child")?.classList.contains("is-on")).toBe(true);
    enter(host);
    await act(async () => {});
    expect(create.mock.calls[0][2].surface).toBe("chat");
  });

  it("waits for refreshed repos and keeps an explicitly selected mode", async () => {
    const { host, create, draw, changeSurface, click } = await draftPanel();
    await click(".segmented button:first-child");
    await draw(false);
    changeSurface();
    reposA = ["/work/a/new"];
    slowA = 100;
    await draw(true);
    enter(host);
    expect(create).not.toHaveBeenCalled();
    await act(async () => await new Promise((r) => setTimeout(r, 150)));
    enter(host);
    await act(async () => {});
    expect(create.mock.calls[0][2]).toMatchObject({ repo: "/work/a/new", surface: "terminal" });
  });

  it.each(["project picker", "hidden panel"])("keeps the draft and attachments on a new repo from the %s", async (from) => {
    const { host, create, draw, click, addProject } = await draftPanel();
    const image = { id: "image-000000000001", mime: "image/png" } as Image;
    vi.spyOn(api, "saveImageFile").mockResolvedValue(image);
    const discard = vi.spyOn(api, "discardImage").mockImplementation(() => {});
    await act(async () => { dropImages(["diagram.png"]); });
    await click(".account-picker:not(.model-picker) .chip");
    await click(".account-picker:not(.model-picker) .menu-item:last-child");
    await click(".model-picker .chip");
    await click(".model-picker .menu-item:last-child");
    await click(".segmented button:last-child");
    if (from === "hidden panel") {
      await draw(false);
    } else {
      await click(".task-context .project-chip");
      await click(".task-context .menu-foot .menu-item:last-child");
      expect(addProject).toHaveBeenCalledOnce();
    }
    await draw(true, "b");
    expect(input(host).value).toBe("Keep this draft");
    expect(host.querySelector(".draft-image img")).toBeTruthy();
    expect(discard).not.toHaveBeenCalled();
    enter(host);
    await act(async () => {});
    expect(create.mock.calls[0]).toMatchObject(["b", "Keep this draft", {
      repo: "/work/b", account: "b", model: "custom", surface: "chat", images: [image],
    }, false]);
  });

  it("keeps the mounted form and in-flight images while hidden and after a failed creation", async () => {
    mockConvertFileSrc("macos");
    localStorage.setItem("duolo.lastAgents", JSON.stringify({ writer: "demo" }));
    vi.spyOn(api, "agentPlugins").mockResolvedValue([{ id: "demo", name: "Demo", chat: true, models: true } as Awaited<ReturnType<typeof api.agentPlugins>>[number]]);
    await loadPlugins();
    vi.spyOn(api, "agentAccounts").mockResolvedValue(["a", "b"].map((id) => ({
      id, source: "duolo", email: id + "@example.com", signedIn: true, chosen: id === "a",
    })));
    vi.spyOn(api, "agentUsage").mockResolvedValue([]);
    vi.spyOn(api, "agentModels").mockResolvedValue({
      account: "a", models: [{ id: "fast" }], terminal: true, checkedAt: 1, canList: true, stale: false,
    });
    const discard = vi.spyOn(api, "discardImage").mockImplementation(() => {});
    let finish!: (image: Image) => void;
    vi.spyOn(api, "saveImageFile").mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const host = document.body.appendChild(document.createElement("div"));
    const root = createRoot(host);
    roots.push(root);
    const create = vi.fn().mockResolvedValueOnce(false).mockResolvedValue(true);
    const target = vi.fn();
    const close = vi.fn();
    const draw = async (visible: boolean, key = 1) => {
      await act(async () => root.render(
        <NewTaskPanel key={key} visible={visible} snap={snap} project="a" onProjectChange={() => {}} voice={voice}
          setVoiceTarget={target} env={null} defaults={null} onRefreshEnv={() => {}}
          onCreate={create} onAddProject={() => {}} onError={() => {}} onClose={close} />,
      ));
    };
    const click = async (selector: string) => act(async () => host.querySelector<HTMLButtonElement>(selector)!.click());
    const account = ".account-picker:not(.model-picker)";
    await draw(true);
    type(host, "Keep this");
    act(() => input(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, bubbles: true })));
    expect(create).not.toHaveBeenCalled();
    act(() => input(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", keyCode: 229, bubbles: true })));
    expect(close).not.toHaveBeenCalled();
    await click(".segmented button:last-child");
    await click(account + " .chip");
    await click(account + " .menu-item:last-child");
    await click(".model-picker .chip");
    await click(".model-picker .menu-item:last-child");
    await click(".branch-chip");
    const branch = host.querySelector<HTMLInputElement>(".branch-input")!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(branch, "custom-branch");
      branch.dispatchEvent(new Event("input", { bubbles: true }));
    });
    act(() => branch.blur());
    act(() => { expect(dropImages(["diagram.png"])).toBe(true); });
    act(() => input(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(close).toHaveBeenCalledOnce();
    await draw(false);
    expect(host.querySelector(".scrim")).toBeNull();
    expect(target).toHaveBeenLastCalledWith(null);
    expect(dropImages(["other.png"])).toBe(false);
    const image = { id: "image-000000000001", mime: "image/png" } as Image;
    await act(async () => finish(image));
    await draw(true);
    expect(input(host).value).toBe("Keep this");
    expect(document.activeElement).toBe(input(host));
    expect(host.querySelector(".draft-image img")).toBeTruthy();
    expect(host.querySelector(".model-picker .chip")?.textContent).toContain("fast");
    enter(host);
    await act(async () => {});
    expect(create.mock.calls[0]).toMatchObject(["a", "Keep this", {
      account: "b", model: "fast", surface: "chat", images: [image], branch: "custom-branch",
    }, false]);
    expect(host.querySelector(".draft-image img")).toBeTruthy();
    expect(discard).not.toHaveBeenCalled();
    enter(host);
    await act(async () => {});
    expect(create.mock.calls[1]).toEqual(create.mock.calls[0]);
    await draw(true, 2);
    expect(input(host).value).toBe("");
    expect(host.querySelector(".draft-image")).toBeNull();
    expect(host.querySelector(".model-picker .chip")?.textContent).toContain("Default");
    await click(account + " .chip");
    await click(account + " .menu-item:last-child");
    expect(host.querySelector(".model-picker .chip")?.textContent).toContain("fast");
    await click(".model-picker .chip");
    await click(".model-picker .menu-item");
    enter(host);
    await act(async () => {});
    await draw(true, 3);
    await click(account + " .chip");
    await click(account + " .menu-item:last-child");
    expect(host.querySelector(".model-picker .chip")?.textContent).toContain("Default");
    expect(discard).not.toHaveBeenCalled();
  });

  it("comes back when the panel opens again", async () => {
    let host = await open();
    type(host, "Fix the login page");
    act(() => roots.pop()!.unmount());
    host = await open();
    expect(input(host).value).toBe("Fix the login page");
    expect(input(host).selectionStart).toBe("Fix the login page".length);
  });

  it("comes back only for its project, and stays until something is written there", async () => {
    save(b, { text: "B request" });
    let host = await open();
    expect(input(host).value).toBe("");
    act(() => roots.pop()!.unmount());
    expect(saved()?.text).toBe("B request");

    host = await open(undefined, "b");
    expect(input(host).value).toBe("B request");
    act(() => roots.pop()!.unmount());

    host = await open();
    type(host, "A request");
    expect(saved()).toMatchObject({ project: "a", text: "A request" });
  });

  it("isn't taken by a task made in another project", async () => {
    save(b, { text: "B request" });
    const host = await open();
    enter(host);
    await act(async () => {});
    expect(saved()).toMatchObject({ project: "b", text: "B request" });
  });

  it("stays as it is when the project is switched, and is then for that project", async () => {
    const onCreate = vi.fn(async () => true);
    const host = await open(onCreate);
    type(host, "A request");
    await pick(host, "b");
    expect(input(host).value).toBe("A request");
    expect(saved()).toMatchObject({ project: "b", text: "A request" });
    await pick(host, "a");
    expect(saved()).toMatchObject({ project: "a", text: "A request" });
  });

  it("keeps the issue it was filled from", async () => {
    save(a, { text: issue.prompt, issue: { repo: "/work/a", draft: issue, filled: issue.prompt } });
    const onCreate = vi.fn(async () => true);
    const host = await open(onCreate);
    expect(input(host).value).toBe(issue.prompt);
    expect(chip(host)).toContain("#42");
    enter(host);
    await act(async () => {});
    expect(onCreate.mock.calls[0]).toMatchObject(["a", issue.prompt, { repo: "/work/a", issue: issue.issue }, false]);
  });

  it("isn't another project's that had the same id", async () => {
    saveNewTaskDraft({ project: newTaskDraftKey({ id: "a", root: "/old/a" }), text: "Old request" });
    const host = await open();
    expect(input(host).value).toBe("");
  });

  it("is gone once the task is made, and back when making it failed", async () => {
    let host = await open(async () => true);
    type(host, "Fix the login page");
    enter(host);
    await act(async () => {});
    expect(saved()).toBeNull();
    act(() => roots.pop()!.unmount());

    host = await open(async () => false);
    type(host, "Fix the login page");
    enter(host);
    await act(async () => {});
    expect(saved()).toMatchObject({ project: "a", text: "Fix the login page" });
  });

  it("doesn't pick a repo added in a project left before its list arrived", async () => {
    reposA = ["/work/a/x", "/work/a/y"];
    const onCreate = vi.fn(async () => true);
    const host = await open(onCreate);
    manage(host);
    // The project's repositories: New repository, then cloning one and adding one from elsewhere.
    act(() => host.querySelector<HTMLButtonElement>(".project-repos-actions .btn")!.click());
    const name = host.querySelector<HTMLInputElement>(".project-repos-add input")!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name, "new");
      name.dispatchEvent(new Event("input", { bubbles: true }));
    });
    slowA = 100;
    await act(async () => name.form!.requestSubmit());
    await pick(host, "b");
    await act(async () => await new Promise((r) => setTimeout(r, 150)));
    enter(host);
    await act(async () => {});
    expect(onCreate.mock.calls[0]).toMatchObject(["b", "", { repo: "/work/b" }, false]);
  });

  it("keeps the project's repositories open while adding one turns one repository into several", async () => {
    const host = await open();
    // One repository: from the project menu.
    act(() => host.querySelector<HTMLButtonElement>(".task-context .project-chip")!.click());
    act(() => [...host.querySelectorAll<HTMLButtonElement>(".menu-item")].find((m) => m.textContent?.trim() === "Manage repositories…")!.click());
    const dialog = document.querySelector(".project-repos");
    expect(dialog).toBeTruthy();
    act(() => host.querySelector<HTMLButtonElement>(".project-repos-actions .btn")!.click());
    const name = host.querySelector<HTMLInputElement>(".project-repos-add input")!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name, "new");
      name.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => name.form!.requestSubmit());
    await act(async () => await new Promise((r) => setTimeout(r, 50)));
    expect(host.querySelector(".repos-chip")).toBeTruthy();
    expect(document.querySelector(".project-repos")).toBe(dialog);
  });

  it("offers cloning and adding a repository from this computer only in a project of this computer", async () => {
    const foot = async (at: string) => {
      const host = await open(undefined, at);
      manage(host);
      const items = [...host.querySelectorAll(".project-repos-actions .btn")].map((i) => i.textContent);
      await act(async () => roots.splice(0).forEach((r) => r.unmount()));
      document.body.innerHTML = "";
      return items;
    };
    reposA = ["/work/a/x", "/work/a/y"];
    expect(await foot("a")).toEqual([
      "New repository…",
      "Clone a repository into the project…",
      "Add a repository from this computer…",
    ]);
    expect(await foot(far.id)).toEqual(["New repository…"]);
  });

  it("changes every repository of a small group by default, in the order chosen, each from its own branch", async () => {
    reposA = ["/work/a/api", "/work/a/web", "/work/a/docs"];
    const onCreate = vi.fn(async () => true);
    const host = await open(onCreate);
    const reposSlot = () => host.querySelector<HTMLButtonElement>(".task-context .repos-chip")!;
    const pills = () => [...reposSlot().querySelectorAll(".repo-pill")].map((p) => p.firstChild!.textContent);
    expect(pills()).toEqual(["api", "web", "docs"]);
    act(() => reposSlot().click());
    const row = (name: string) =>
      [...host.querySelectorAll<HTMLElement>(".scope-repo")].find((r) => r.querySelector(".scope-check")?.textContent === name)!;
    act(() => row("docs").querySelector<HTMLButtonElement>(".scope-check")!.click());
    act(() => row("web").querySelector<HTMLButtonElement>(".scope-up")!.click());
    // Its first and only the chosen ones are in order, then the rest.
    expect([...host.querySelectorAll(".scope-check")].map((c) => c.textContent)).toEqual(["web", "api", "docs"]);
    expect(row("web").querySelector(".scope-first")).toBeTruthy();
    // The branch api starts from: its menu, then back to the repositories.
    act(() => row("api").querySelector<HTMLButtonElement>(".scope-base")!.click());
    await act(async () => await new Promise((r) => setTimeout(r, 20)));
    const release = [...host.querySelectorAll<HTMLButtonElement>(".menu-item")].find((m) => m.textContent?.includes("release"))!;
    act(() => release.click());
    expect(row("api").querySelector(".scope-base")?.textContent).toContain("release");
    // The last one chosen stays.
    act(() => row("api").querySelector<HTMLButtonElement>(".scope-check")!.click());
    expect(row("web").querySelector<HTMLButtonElement>(".scope-check")!.disabled).toBe(true);
    act(() => row("api").querySelector<HTMLButtonElement>(".scope-check")!.click());
    enter(host);
    await act(async () => {});
    expect(onCreate.mock.calls[0]).toMatchObject(["a", "", { repo: "/work/a/web", repos: ["/work/a/api"], base: null, bases: {} }, false]);
  });

  it("keeps each repository's branch when the order changes", async () => {
    reposA = ["/work/a/api", "/work/a/web"];
    const onCreate = vi.fn(async () => true);
    const host = await open(onCreate);
    act(() => host.querySelector<HTMLButtonElement>(".task-context .repos-chip")!.click());
    const row = (name: string) =>
      [...host.querySelectorAll<HTMLElement>(".scope-repo")].find((r) => r.querySelector(".scope-check")?.textContent === name)!;
    act(() => row("web").querySelector<HTMLButtonElement>(".scope-base")!.click());
    await act(async () => await new Promise((r) => setTimeout(r, 20)));
    act(() => [...host.querySelectorAll<HTMLButtonElement>(".menu-item")].find((m) => m.textContent?.includes("release"))!.click());
    act(() => row("web").querySelector<HTMLButtonElement>(".scope-up")!.click());
    enter(host);
    await act(async () => {});
    expect(onCreate.mock.calls[0]).toMatchObject(["a", "", { repo: "/work/a/web", repos: ["/work/a/api"], base: "release", bases: {} }, false]);
  });

  it("lets the task branch be named in the repositories menu, over the one in the panel", async () => {
    reposA = ["/work/a/api", "/work/a/web"];
    const onCreate = vi.fn(async () => true);
    const host = await open(onCreate);
    act(() => host.querySelector<HTMLButtonElement>(".task-context .repos-chip")!.click());
    act(() => host.querySelector<HTMLButtonElement>(".scope-branch .branch-chip")!.click());
    // Only the menu's field turns into a box: two would take the focus from each other and both close.
    expect(host.querySelectorAll(".branch-input")).toHaveLength(1);
    const box = host.querySelector<HTMLInputElement>(".scope-branch .branch-input")!;
    expect(document.activeElement).toBe(box);
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box, "feat/csv");
      box.dispatchEvent(new Event("input", { bubbles: true }));
    });
    act(() => box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    expect(host.querySelector(".task-context .branch-chip")?.textContent).toContain("feat/csv");
  });

  it("opens the project's repositories from the project menu, also with one repository", async () => {
    const host = await open();
    act(() => host.querySelector<HTMLButtonElement>(".task-context .project-chip")!.click());
    act(() => [...host.querySelectorAll<HTMLButtonElement>(".menu-item")].find((m) => m.textContent?.trim() === "Manage repositories…")!.click());
    expect(document.querySelector(".project-repos")).toBeTruthy();
  });

  it("turns into a quick task from the project menu, and back to a project from it", async () => {
    const host = await open();
    await pick(host, "Quick task");
    expect(host.querySelector(".task-context .project-chip")?.textContent).toBe("Quick task");
    expect(host.querySelector(".task-context")?.textContent).toContain("a new empty folder");
    expect(host.querySelector(".branch-chip, .repos-chip, .issue-anchor")).toBeNull();
    expect(host.querySelector(".task-tools .agent-picker")).toBeTruthy();
    act(() => host.querySelector<HTMLButtonElement>(".task-context .project-chip")!.click());
    act(() => [...host.querySelectorAll<HTMLButtonElement>(".menu-item")].find((m) => m.textContent?.trim() === "b")!.click());
    await act(async () => await new Promise((r) => setTimeout(r, 20)));
    expect(host.querySelector(".task-context .project-chip")?.textContent).toBe("b");
    expect(host.querySelector(".task-context .branch-chip")).toBeTruthy();
  });

  it("changes only the first of a folder of many repositories until more are chosen", async () => {
    reposA = ["/work/a/r1", "/work/a/r2", "/work/a/r3", "/work/a/r4", "/work/a/r5"];
    const onCreate = vi.fn(async () => true);
    const host = await open(onCreate);
    const pills = host.querySelectorAll(".task-context .repos-chip .repo-pill");
    expect([...pills].map((p) => p.firstChild!.textContent)).toEqual(["r1"]);
    enter(host);
    await act(async () => {});
    expect(onCreate.mock.calls[0]).toMatchObject(["a", "", { repo: "/work/a/r1", repos: [] }, false]);
  });

  it("keeps repository pills on one line when their names are long", async () => {
    reposA = ["/work/a/common-helms", "/work/a/common-logistics-rainbow", "/work/a/common-tms-compass"];
    const host = await open();
    const slot = host.querySelector<HTMLButtonElement>(".task-context .repos-chip[title='Repositories to change']")!;
    const pills = [...slot.querySelectorAll<HTMLElement>(".repo-pill")];
    expect(pills).toHaveLength(3);
    const slotRect = slot.getBoundingClientRect();
    const tops = pills.map((pill) => pill.getBoundingClientRect().top);
    expect(Math.max(...tops) - Math.min(...tops)).toBeLessThanOrEqual(1);
    for (const pill of pills) {
      const rect = pill.getBoundingClientRect();
      expect(rect.height).toBeLessThanOrEqual(20);
      expect(pill.scrollHeight).toBeLessThanOrEqual(pill.clientHeight);
      expect(rect.left).toBeGreaterThanOrEqual(slotRect.left);
      expect(rect.right).toBeLessThanOrEqual(slotRect.right);
    }
    expect(slot.scrollWidth).toBeLessThanOrEqual(slot.clientWidth);
  });

  it("stays open for another task with the request cleared", async () => {
    const onCreate = vi.fn(async () => true);
    const host = await open(onCreate);
    act(() => host.querySelector<HTMLButtonElement>(".again-toggle")!.click());
    type(host, "First task");
    enter(host);
    await act(async () => {});
    expect(onCreate.mock.calls[0]).toMatchObject(["a", "First task", { repo: "/work/a" }, true]);
    expect(host.querySelector(".new-task")).toBeTruthy();
    expect(input(host).value).toBe("");
    type(host, "Second task");
    enter(host);
    await act(async () => {});
    expect(onCreate.mock.calls[1]).toMatchObject(["a", "Second task", { repo: "/work/a" }, true]);
  });

  it("uses the repo of the project picked, whatever arrives late", async () => {
    slowA = 100;
    const onCreate = vi.fn(async () => true);
    const host = await open(onCreate);
    await pick(host, "b");
    await act(async () => await new Promise((r) => setTimeout(r, 150)));
    enter(host);
    await act(async () => {});
    expect(onCreate.mock.calls[0]).toMatchObject(["b", "", { repo: "/work/b" }, false]);
  });
});
