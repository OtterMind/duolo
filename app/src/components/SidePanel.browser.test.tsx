import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockConvertFileSrc, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type Changes, type DocumentView, type Task, type TaskAction } from "../lib/api";
import { bindDocuments } from "../lib/documentLinks";
import { isMac, kbd } from "../lib/platform";
import { initialSidePanelState, openTab, closeTab, type SidePanelState } from "../lib/sidePanel";
import { resetUnsaved } from "../lib/unsaved";
import { FilesPanel } from "./FilesPanel";
import { SidePanel, shortcutParts } from "./SidePanel";
import { TaskContext, useTaskContext } from "./TaskContext";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const task = {
  id: 11,
  title: "Redesign side panel",
  branch: "duolo/11-side-panel",
  base: "main",
  worktree: "/tmp/worktree",
  inPlace: false,
  agents: [{ id: 1, kind: "agent", name: "Agent", role: "writer", status: "running", surface: "terminal" }],
  reviewer: { kind: "reviewer", name: "Reviewer" },
  reviewingSince: null,
  reviewingBase: null,
  review: null,
  earlierReviews: [],
  reviewProgress: [],
  canSelfReview: false,
} as unknown as Task;

const changes = {
  from: "abc",
  to: "def",
  files: [
    { path: "src/app.ts", oldPath: null, kind: "modified", insertions: 5, deletions: 2, binary: false },
    { path: "src/new.ts", oldPath: null, kind: "added", insertions: 10, deletions: 0, binary: false },
  ],
  more: 0,
  uncommitted: true,
  commits: 0,
} as unknown as Changes;

const source = (path: string, content: string, more: Partial<DocumentView> = {}): DocumentView => {
  const lines = content.split("\n").length;
  const text = { content, firstLine: 1, shownLines: lines, totalLines: lines, truncated: false };
  return { path, text, preview: null, token: null, file: null, version: "1", ...more };
};

let root: Root;
let host: HTMLElement;

beforeEach(() => {
  mockWindows("main");
  mockIPC(() => []);
  mockConvertFileSrc("macos");
  vi.spyOn(api, "taskFiles").mockResolvedValue({
    entries: [
      { path: "src", dir: true },
      { path: "src/app.ts", dir: false },
      { path: "src/new.ts", dir: false },
      { path: "README.md", dir: false },
    ],
    truncated: false,
  });
  vi.spyOn(api, "viewDocument").mockResolvedValue(source("src/app.ts", "export const ok = true;\nconsole.log(ok);"));
  // Shown, not edited, unless a test says otherwise.
  vi.spyOn(api, "readDocument").mockResolvedValue(null);
  resetUnsaved();
  vi.spyOn(api, "taskChanges").mockResolvedValue(changes);
  vi.spyOn(api, "fileDiff").mockResolvedValue({ hunks: [], binary: false, tooLarge: false, truncated: false });
  vi.spyOn(api, "taskBranches").mockResolvedValue(["main"]);
  host = document.createElement("div");
  host.style.cssText = "width: 640px; height: 500px; display: flex;";
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  clearMocks();
  vi.restoreAllMocks();
});

it("browses, filters, and previews files with git status indicators in FilesPanel", async () => {
  await act(async () => {
    root.render(<FilesPanel task={task} stamp="1" onError={() => {}} />);
  });
  expect(host.textContent).toContain("Open files appear here");
  expect(host.querySelector(".files-status-dot.is-modified")).not.toBeNull();

  // Expand `src` directory and open `src/app.ts`.
  const srcBtn = [...host.querySelectorAll<HTMLButtonElement>(".files-tree-row")].find((b) => b.textContent?.includes("src"))!;
  await act(async () => srcBtn.click());
  const appBtn = [...host.querySelectorAll<HTMLButtonElement>(".files-tree-row")].find((b) => b.textContent?.includes("app.ts"))!;
  await act(async () => appBtn.click());

  expect(api.viewDocument).toHaveBeenCalledWith("src/app.ts", task, { line: undefined, exact: true });
  expect(host.textContent).toContain("export const ok = true;");
  expect(host.textContent).toContain("console.log(ok);");
  expect(host.querySelector(".files-viewer-head")).toBeNull();
  expect(host.querySelector(".tok-kw")?.textContent).toBe("export");

  // Filter narrows tree to matching files.
  const input = host.querySelector<HTMLInputElement>(".files-filter")!;
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(input, "README");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const rows = [...host.querySelectorAll(".files-tree-row")].map((r) => r.textContent);
  expect(rows).toEqual(["README.md"]);
});

it("previews Markdown with its images, links and HTML, and switches to the source", async () => {
  localStorage.removeItem("duolo.filesPanel.prefs");
  const text = [
    "---\nname: demo\n---\n# Hello World",
    '<p align="center"><img src="img/logo.png" width="40"><script>window.hacked = 1</script></p>',
    '<a id="install"></a>\n\n# Twice\n\n# Twice\n\n[Second](#twice-1) [Install](#install) [Root doc](/docs/a.md) Note[^1]\n\n[^1]: Foot',
    "[Guide](../guide.md#L3) [Jump](#hello-world) ![Root](/top.png) ![Web](https://example.com/x.png) ![Windows](img\\logo.png)",
  ].join("\n\n");
  const served = { preview: "markdown", token: "tok", file: "docs/README.md" } as const;
  vi.mocked(api.viewDocument).mockResolvedValue(source("docs/README.md", text, served));
  const open = vi.spyOn(api, "openDocument").mockResolvedValue(undefined);
  const view = vi.fn();
  const unbind = bindDocuments(host, task, vi.fn(), undefined, view);
  await act(async () => {
    root.render(<FilesPanel task={task} stamp="1" file={{ path: "docs/README.md", opened: 1 }} onError={() => {}} />);
  });
  await vi.waitFor(() => expect(host.querySelector(".files-doc h1")?.textContent).toBe("Hello World"));
  expect(host.querySelector(".files-tree-col")).toBeNull();
  expect(host.querySelector(".files-doc pre")?.textContent).toContain("name: demo");
  expect(host.querySelector(".files-doc script")).toBeNull();
  const images = [...host.querySelectorAll<HTMLImageElement>(".files-doc img")].map((i) => i.getAttribute("src"));
  expect(images[0]).toMatch(/\/tok\/docs\/img\/logo\.png\?v=/);
  expect(images[1]).toMatch(/\/tok\/top\.png\?v=/);
  expect(images[2]).toBe("https://example.com/x.png");
  expect(images[3]).toMatch(/\/tok\/docs\/img\/logo\.png\?v=/);

  const guide = [...host.querySelectorAll<HTMLButtonElement>(".files-doc .md-document")].find((b) => b.textContent === "Guide")!;
  await act(async () => guide.click());
  expect(api.viewDocument).toHaveBeenLastCalledWith("docs/../guide.md", task, { cwd: undefined, terminal: undefined, line: 3 });
  expect(view).toHaveBeenCalledTimes(1);
  expect(open).not.toHaveBeenCalled();
  guide.dispatchEvent(new MouseEvent("click", { bubbles: true, metaKey: isMac, ctrlKey: !isMac }));
  expect(open).toHaveBeenCalledWith("docs/../guide.md", task);

  const button = (text: string) =>
    [...host.querySelectorAll<HTMLButtonElement>(".files-doc .md-document")].find((b) => b.textContent === text)!;
  const scrolled: Element[] = [];
  vi.spyOn(Element.prototype, "scrollIntoView").mockImplementation(function (this: Element) { scrolled.push(this); });
  for (const name of ["Second", "Install", "1"]) button(name).click();
  expect(scrolled.map((el) => [el.tagName, el.textContent?.trim().slice(0, 5).trim()])).toEqual([["H1", "Twice"], ["SPAN", ""], ["LI", "Foot"]]);
  expect(scrolled[0]).toBe([...host.querySelectorAll(".files-doc h1")][2]);

  // No such file at the disk's root: the repository's.
  vi.mocked(api.viewDocument).mockRejectedValueOnce("missing");
  await act(async () => button("Root doc").click());
  expect(vi.mocked(api.viewDocument).mock.calls.slice(-2).map(([path]) => path)).toEqual(["/docs/a.md", "docs/a.md"]);

  await act(async () => host.querySelector<HTMLButtonElement>('button[aria-label="Source"]')!.click());
  expect(host.querySelector(".files-code")?.textContent).toContain("# Hello World");
  expect(JSON.parse(localStorage.getItem("duolo.filesPanel.prefs")!).asSource).toEqual(["markdown"]);
  localStorage.removeItem("duolo.filesPanel.prefs");
  unbind();
});

it("previews pages in a frame without scripts, images as images, and offers other apps for the rest", async () => {
  const html = source("page.html", "<h1>Hi</h1><script src=x></script>", { preview: "html", token: "tok", file: "page.html" });
  vi.mocked(api.viewDocument).mockResolvedValue(html);
  const open = vi.spyOn(api, "openDocument").mockResolvedValue(undefined);
  const show = (path: string, opened: number, line?: number) =>
    act(async () => root.render(<FilesPanel task={task} stamp="1" file={{ path, line, opened }} onError={() => {}} />));
  await show("page.html", 1);
  const frame = host.querySelector("iframe")!;
  expect(frame.getAttribute("sandbox")).toBe("");
  expect(frame.src).toContain("/tok/page.html?v=1-0");
  expect(host.querySelector(".files-note")?.textContent).toContain("Scripts don't run");

  vi.mocked(api.viewDocument).mockResolvedValue({ ...html, path: "a.png", text: null, preview: "image", file: "a.png" });
  await show("a.png", 2);
  expect(host.querySelector<HTMLImageElement>(".files-image img")?.src).toContain("/tok/a.png");
  expect(host.querySelector('button[aria-label="Source"]')).toBeNull();

  vi.mocked(api.viewDocument).mockResolvedValue({ ...html, path: "a.pdf", text: null, preview: null, token: null, file: null });
  await show("a.pdf", 3);
  await act(async () => host.querySelector<HTMLButtonElement>(".files-empty .btn")!.click());
  expect(open).toHaveBeenCalledWith("a.pdf", task);
});

it("goes to the line a link names, showing the source and the numbers of a long file's part", async () => {
  const content = Array.from({ length: 300 }, (_, i) => `line ${i + 801}`).join("\n");
  const text = { content, firstLine: 801, shownLines: 300, totalLines: 5000, truncated: true };
  vi.mocked(api.viewDocument).mockResolvedValue({
    ...source("big.md", ""), text, preview: "markdown", token: "tok", file: "big.md",
  });
  await act(async () => {
    root.render(<FilesPanel task={task} stamp="1" file={{ path: "big.md", line: 1000, opened: 1 }} onError={() => {}} />);
  });
  expect(api.viewDocument).toHaveBeenCalledWith("big.md", task, { line: 1000, exact: true });
  const target = host.querySelector(".files-code-line.is-target")!;
  expect(target.textContent).toBe("1000line 1000");
  const box = host.querySelector(".files-code")!.getBoundingClientRect();
  const at = target.getBoundingClientRect();
  expect(at.top >= box.top && at.bottom <= box.bottom).toBe(true);
  expect(host.textContent).toContain("Showing lines 801–1100 of 5000.");

  // Another line, in both the part shown and the one being read: scrolled to once that has arrived.
  let arrive!: (view: DocumentView) => void;
  vi.mocked(api.viewDocument).mockReturnValue(new Promise((resolve) => (arrive = resolve)));
  await act(async () => {
    root.render(<FilesPanel task={task} stamp="1" file={{ path: "big.md", line: 1090, opened: 2 }} onError={() => {}} />);
  });
  const next = Array.from({ length: 300 }, (_, i) => `line ${i + 890}`).join("\n");
  await act(async () => arrive({ ...source("big.md", ""), text: { ...text, content: next, firstLine: 890 } }));
  const row = host.querySelector(".files-code-line.is-target")!;
  expect(row.textContent).toBe("1090line 1090");
  const moved = row.getBoundingClientRect();
  expect(moved.top >= box.top && moved.bottom <= box.bottom).toBe(true);
});

it("renders empty launcher when no tabs are open, opens tabs via launcher/+ menu, and closes back to launcher", async () => {
  let state: SidePanelState = { ...initialSidePanelState(), open: true };
  const rerender = () =>
    root.render(
      <TaskContext task={task}>
        <SidePanel
          task={task}
          project="duolo"
          agents={[]}
          envStatus="done"
          diff={{ files: 2, insertions: 15, deletions: 2 }}
          localAgent={false}
          panelActions={[]}
          state={state}
          width="100%"
          shells={[]}
          onSelectTab={(id) => {
            state = openTab(state, id);
            rerender();
          }}
          onOpenTab={(id) => {
            state = openTab(state, id);
            rerender();
          }}
          onNewShellTab={() => {}}
          onCloseTab={(id) => {
            state = closeTab(state, id);
            rerender();
          }}
          onToggleExpand={() => {}}
          onCollapse={() => {}}
          onDockTerminal={() => {}}
          onCloseTask={() => {}}
          onSent={() => {}}
          onNative={() => {}}
          onError={() => {}}
        />
      </TaskContext>,
    );

  await act(async () => rerender());
  // Empty state shows launcher with live +15 -2 diff counts next to Changes and shortcut badges.
  const launcher = host.querySelector(".sp-empty-list")!;
  expect(launcher.textContent).toContain("Changes");
  expect(launcher.textContent).toContain("+15");
  expect(launcher.textContent).toContain("Files");
  expect(launcher.textContent).toContain("Terminal");
  expect(launcher.textContent).toContain("Review");

  const shortcutPartsFor = (label: string) =>
    [
      ...([...host.querySelectorAll<HTMLButtonElement>(".sp-empty-item")]
        .find((b) => b.querySelector(".sp-empty-label")?.textContent === label)
        ?.querySelectorAll<HTMLElement>(".sp-empty-keys kbd.sp-empty-kbd") ?? []),
    ].map((el) => el.textContent);
  expect(shortcutPartsFor("Changes")).toEqual(isMac ? ["⌘", "D"] : ["Ctrl", "Shift", "D"]);
  expect(shortcutPartsFor("Files")).toEqual(isMac ? ["⌘", "⇧", "E"] : ["Ctrl", "Shift", "E"]);
  expect(shortcutPartsFor("Terminal")).toEqual(isMac ? ["⌃", "`"] : ["Ctrl", "`"]);
  expect(shortcutPartsFor("Review Changes")).toEqual(isMac ? ["⌘", "⇧", "R"] : ["Ctrl", "Shift", "R"]);
  expect(shortcutParts("Ctrl+Shift+E")).toEqual(["Ctrl", "Shift", "E"]);
  expect(shortcutParts("Ctrl+`")).toEqual(["Ctrl", "`"]);
  expect(shortcutParts("⌘⇧E")).toEqual(["⌘", "⇧", "E"]);
  expect(shortcutParts("⌃`")).toEqual(["⌃", "`"]);

  // Clicking Files opens the Files tab cleanly.
  const filesLauncher = [...host.querySelectorAll<HTMLButtonElement>(".sp-empty-item")].find((b) => b.textContent?.includes("Files"))!;
  await act(async () => filesLauncher.click());
  expect(host.querySelectorAll('[role="tab"]')).toHaveLength(1);
  expect(host.querySelector('[role="tab"]')?.textContent).toContain("Files");

  // Closing the last tab returns to the centered empty launcher.
  const closeBtn = host.querySelector<HTMLButtonElement>(".sp-tab-close")!;
  await act(async () => closeBtn.click());
  expect(host.querySelectorAll('[role="tab"]')).toHaveLength(0);
  expect(host.querySelector(".sp-empty-list")).not.toBeNull();
});

it("FilesPanel right-click menu attaches context / reveals / opens terminal, and More menu toggles viewer prefs", async () => {
  localStorage.removeItem("duolo.filesPanel.prefs");
  const sendText = vi.spyOn(api, "sendText").mockResolvedValue();
  const reveal = vi.spyOn(api, "reveal").mockResolvedValue();
  const openTerminal = vi.spyOn(api, "openTerminal").mockResolvedValue();

  await act(async () => {
    root.render(
      <TaskContext task={task}>
        <SidePanel
          task={task}
          project="duolo"
          agents={[]}
          envStatus="done"
          diff={null}
          localAgent={false}
          panelActions={[]}
          state={{ open: true, tabs: ["files"], active: "files", expanded: false, terminalDocked: false }}
          width="100%"
          shells={[]}
          onSelectTab={() => {}}
          onOpenTab={() => {}}
          onNewShellTab={() => {}}
          onCloseTab={() => {}}
          onToggleExpand={() => {}}
          onCollapse={() => {}}
          onDockTerminal={() => {}}
          onCloseTask={() => {}}
          onSent={() => {}}
          onNative={() => {}}
          onError={() => {}}
        />
      </TaskContext>,
    );
  });

  // Expand src/ and open src/app.ts.
  const srcBtn = [...host.querySelectorAll<HTMLButtonElement>(".files-tree-row")].find((b) =>
    b.textContent?.includes("src"),
  )!;
  await act(async () => srcBtn.click());
  const fileBtn = [...host.querySelectorAll<HTMLButtonElement>(".files-tree-row")].find((b) =>
    b.textContent?.includes("app.ts"),
  )!;
  await act(async () => fileBtn.click());

  // Right-clicking a file shows Attach as context, Copy, Show in Finder/Open Folder, Open in default app, Open in terminal.
  await act(async () => {
    fileBtn.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 80, clientY: 80 }));
  });
  const menuItems = () => [...document.body.querySelectorAll<HTMLButtonElement>('.context-menu [role="menuitem"]')];
  expect(menuItems().some((b) => b.textContent?.includes("Attach as context"))).toBe(true);
  await act(async () => menuItems().find((b) => b.textContent?.includes("Attach as context"))!.click());
  expect(sendText).toHaveBeenCalledWith({ task: 11, agent: 1 }, "@src/app.ts ", false);

  await act(async () => {
    fileBtn.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 80, clientY: 80 }));
  });
  await act(async () =>
    menuItems()
      .find((b) => b.textContent?.includes("Show in Finder") || b.textContent?.includes("Open Folder"))!
      .click(),
  );
  expect(reveal).toHaveBeenCalledWith("/tmp/worktree/src/app.ts", undefined);

  await act(async () => {
    fileBtn.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 80, clientY: 80 }));
  });
  await act(async () => menuItems().find((b) => b.textContent?.includes("Open in system terminal"))!.click());
  expect(openTerminal).toHaveBeenCalledWith("/tmp/worktree/src", undefined);

  // More options (...) menu toggles tree position, word wrap, whitespace, and scroll past end.
  const moreBtn = host.querySelector<HTMLButtonElement>('button[aria-label="More options"]')!;
  await act(async () => moreBtn.click());
  const opts = () => [...host.querySelectorAll<HTMLButtonElement>(".files-more-menu .menu-item")];

  expect(host.querySelector(".files-split")?.classList.contains("is-tree-left")).toBe(true);
  await act(async () => opts().find((b) => b.textContent?.includes("File tree position"))!.click());
  expect(host.querySelector(".files-split")?.classList.contains("is-tree-left")).toBe(false);

  await act(async () => opts().find((b) => b.textContent?.includes("Word wrap"))!.click());
  expect(host.querySelector(".files-code")?.classList.contains("is-nowrap")).toBe(true);

  await act(async () => opts().find((b) => b.textContent?.includes("Show whitespace"))!.click());
  expect(host.querySelector(".files-code .tok-ws")?.textContent).toBe("·");

  await act(async () => opts().find((b) => b.textContent?.includes("Scroll past end"))!.click());
  expect(host.querySelector(".files-code")?.classList.contains("is-scroll-past-end")).toBe(true);
});

it("opens the + add-tab menu outside scrollable .sp-tabs and opens a tab from it", async () => {
  let state: SidePanelState = openTab(initialSidePanelState(), "files");
  const rerender = () =>
    root.render(
      <TaskContext task={task}>
        <SidePanel
          task={task}
          project="duolo"
          agents={[]}
          envStatus="done"
          diff={null}
          localAgent={false}
          panelActions={[]}
          state={state}
          width="100%"
          shells={[]}
          onSelectTab={(id) => {
            state = openTab(state, id);
            rerender();
          }}
          onOpenTab={(id) => {
            state = openTab(state, id);
            rerender();
          }}
          onNewShellTab={() => {}}
          onCloseTab={(id) => {
            state = closeTab(state, id);
            rerender();
          }}
          onToggleExpand={() => {}}
          onCollapse={() => {}}
          onDockTerminal={() => {}}
          onCloseTask={() => {}}
          onSent={() => {}}
          onNative={() => {}}
          onError={() => {}}
        />
      </TaskContext>,
    );

  await act(async () => rerender());
  const addBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Add tab"]')!;
  // Ensure the + anchor is not nested inside `.sp-tabs` (`overflow-x: auto`) which would clip its popover.
  expect(addBtn.closest(".sp-tabs")).toBeNull();

  await act(async () => addBtn.click());
  const menu = host.querySelector(".sp-add-menu");
  expect(menu).not.toBeNull();
  const rect = menu!.getBoundingClientRect();
  expect(rect.height).toBeGreaterThan(20);

  const changesBtn = [...host.querySelectorAll<HTMLButtonElement>(".sp-add-menu .menu-item")].find((b) =>
    b.textContent?.includes("Changes"),
  )!;
  await act(async () => changesBtn.click());
  expect(state.tabs).toEqual(["files", "changes"]);
  expect(state.active).toBe("changes");
  expect(host.querySelector(".sp-add-menu")).toBeNull();
});

it("attaches @path to TaskContext draft in chat mode and resizes the file tree divider", async () => {
  localStorage.removeItem("duolo.filesTreeWidth");
  localStorage.removeItem("duolo.filesPanel.prefs");
  const chatTask = {
    ...task,
    agents: [{ id: 1, kind: "agent", name: "Agent", role: "writer", status: "running", surface: "chat" }],
  } as unknown as Task;
  const sendText = vi.spyOn(api, "sendText").mockResolvedValue();
  let capturedText = "";
  function DraftProbe() {
    capturedText = useTaskContext().text;
    return null;
  }

  await act(async () => {
    root.render(
      <TaskContext task={chatTask}>
        <DraftProbe />
        <FilesPanel task={chatTask} stamp="1" onError={() => {}} />
      </TaskContext>,
    );
  });

  const readmeBtn = [...host.querySelectorAll<HTMLButtonElement>(".files-tree-row")].find((b) =>
    b.textContent?.includes("README.md"),
  )!;
  await act(async () => {
    readmeBtn.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 80, clientY: 80 }));
  });
  const attachBtn = [...document.body.querySelectorAll<HTMLButtonElement>('.context-menu [role="menuitem"]')].find((b) =>
    b.textContent?.includes("Attach as context"),
  )!;
  await act(async () => attachBtn.click());
  expect(sendText).not.toHaveBeenCalled();
  expect(capturedText).toBe("@README.md ");

  // Drag the separator right by 50px to widen the left-docked tree from 220px to 270px.
  const resizer = host.querySelector<HTMLDivElement>(".files-resizer")!;
  await act(async () => {
    resizer.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: 400 }));
  });
  await act(async () => {
    window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, buttons: 1, clientX: 450 }));
  });
  await act(async () => {
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
  });
  expect(localStorage.getItem("duolo.filesTreeWidth")).toBe("270");
  expect(document.body.style.cursor).toBe("");
});

it("puts the file tree on the left unless the user moved it right since that became the default", async () => {
  const treeIsLeft = async (saved: object | null) => {
    if (saved) localStorage.setItem("duolo.filesPanel.prefs", JSON.stringify(saved));
    else localStorage.removeItem("duolo.filesPanel.prefs");
    await act(async () => root.render(<FilesPanel key={JSON.stringify(saved)} task={task} stamp="1" onError={() => {}} />));
    const tree = host.querySelector(".files-tree-col")!.getBoundingClientRect();
    const viewer = host.querySelector(".files-viewer")!.getBoundingClientRect();
    return tree.left < viewer.left;
  };

  expect(await treeIsLeft(null)).toBe(true);
  // Saved before the default changed, by toggling some other preference.
  expect(await treeIsLeft({ treePosition: "right", wordWrap: false })).toBe(true);

  // Moving it right from the menu survives a remount.
  await act(async () => host.querySelector<HTMLButtonElement>('button[aria-label="More options"]')!.click());
  const position = [...host.querySelectorAll<HTMLButtonElement>(".files-more-menu .menu-item")].find((b) =>
    b.textContent?.includes("File tree position"),
  )!;
  await act(async () => position.click());
  const saved = JSON.parse(localStorage.getItem("duolo.filesPanel.prefs")!);
  expect(saved).toMatchObject({ treePosition: "right", wordWrap: false });
  expect(await treeIsLeft(saved)).toBe(false);
  localStorage.removeItem("duolo.filesPanel.prefs");
});

it("hides git-only tabs and browses files without calling taskChanges for in-place (no-worktree) tasks", async () => {
  const inPlaceTask = {
    ...task,
    id: 12,
    branch: "",
    base: "",
    worktree: "/tmp/project-root",
    inPlace: true,
  } as unknown as Task;

  let state: SidePanelState = {
    open: true,
    expanded: false,
    tabs: ["changes", "files", "review"],
    active: "changes",
    terminalDocked: false,
  };

  const rerender = () =>
    root.render(
      <TaskContext task={inPlaceTask}>
        <SidePanel
          task={inPlaceTask}
          project="duolo"
          agents={[]}
          envStatus="done"
          diff={null}
          localAgent={false}
          panelActions={[]}
          state={state}
          width="100%"
          shells={[]}
          onSelectTab={(id) => {
            state = openTab(state, id);
            rerender();
          }}
          onOpenTab={(id) => {
            state = openTab(state, id);
            rerender();
          }}
          onNewShellTab={() => {}}
          onCloseTab={(id) => {
            state = closeTab(state, id);
            rerender();
          }}
          onToggleExpand={() => {}}
          onCollapse={() => {}}
          onDockTerminal={() => {}}
          onCloseTask={() => {}}
          onSent={() => {}}
          onNative={() => {}}
          onError={() => {}}
        />
      </TaskContext>,
    );

  await act(async () => rerender());
  const tabs = [...host.querySelectorAll('[role="tab"]')].map((el) => el.textContent);
  expect(tabs).toHaveLength(1);
  expect(tabs[0]).toContain("Files");
  expect(api.taskFiles).toHaveBeenCalledWith(12);
  expect(api.taskChanges).not.toHaveBeenCalled();

  const readmeBtn = [...host.querySelectorAll<HTMLButtonElement>(".files-tree-row")].find((b) =>
    b.textContent?.includes("README.md"),
  )!;
  await act(async () => readmeBtn.click());
  expect(api.viewDocument).toHaveBeenCalledWith("README.md", inPlaceTask, { line: undefined, exact: true });

  // Closing Files reveals the empty launcher without Changes or Review.
  await act(async () => host.querySelector<HTMLButtonElement>(".sp-tab-close")!.click());
  const launcherText = host.querySelector(".sp-empty-list")!.textContent ?? "";
  expect(launcherText).toContain("Files");
  expect(launcherText).toContain("Terminal");
  expect(launcherText).not.toContain("Changes");
  expect(launcherText).not.toContain("Review");
});

it("renders shortcut badges on plugin empty-state items only when defined and keeps large diff stats uncrowded", async () => {
  const pluginActions: TaskAction[] = [
    {
      id: "plugin:acme.alpha:open",
      plugin: "acme.alpha",
      pluginName: "Alpha",
      action: "open",
      command: "alpha.open",
      title: "Alpha",
      icon: "globe",
      iconSvg: null,
      when: null,
      shortcut: "⌘⇧A",
      group: "view",
      order: 10,
      menu: false,
      panel: { id: "alpha", title: "Alpha Panel", blocks: [] },
    },
    {
      id: "plugin:acme.beta:open",
      plugin: "acme.beta",
      pluginName: "Beta",
      action: "open",
      command: "beta.open",
      title: "Beta",
      icon: "globe",
      iconSvg: null,
      when: null,
      shortcut: null,
      group: "view",
      order: 20,
      menu: false,
      panel: { id: "beta", title: "Beta Panel", blocks: [] },
    },
  ];

  await act(async () => {
    root.render(
      <TaskContext task={task}>
        <SidePanel
          task={task}
          project="duolo"
          agents={[]}
          envStatus="done"
          diff={{ files: 42, insertions: 8309, deletions: 407 }}
          localAgent={false}
          panelActions={pluginActions}
          state={{ ...initialSidePanelState(), open: true }}
          width="360px"
          shells={[]}
          onSelectTab={() => {}}
          onOpenTab={() => {}}
          onNewShellTab={() => {}}
          onCloseTab={() => {}}
          onToggleExpand={() => {}}
          onCollapse={() => {}}
          onDockTerminal={() => {}}
          onCloseTask={() => {}}
          onSent={() => {}}
          onNative={() => {}}
          onError={() => {}}
        />
      </TaskContext>,
    );
  });

  const itemByLabel = (label: string) =>
    [...host.querySelectorAll<HTMLButtonElement>(".sp-empty-item")].find(
      (b) => b.querySelector(".sp-empty-label")?.textContent === label,
    )!;

  expect(
    [...itemByLabel("Alpha Panel").querySelectorAll<HTMLElement>(".sp-empty-keys kbd.sp-empty-kbd")].map(
      (el) => el.textContent,
    ),
  ).toEqual(shortcutParts(kbd("⌘⇧A")));
  expect(itemByLabel("Beta Panel").querySelector("kbd")).toBeNull();

  const changesBtn = itemByLabel("Changes");
  const statRect = changesBtn.querySelector(".sp-empty-stat")!.getBoundingClientRect();
  const changesKeysRect = changesBtn.querySelector(".sp-empty-keys")!.getBoundingClientRect();
  const filesKeysRect = itemByLabel("Files").querySelector(".sp-empty-keys")!.getBoundingClientRect();
  expect(changesKeysRect.left).toBeGreaterThan(statRect.right);
  expect(Math.abs(changesKeysRect.right - filesKeysRect.right)).toBeLessThanOrEqual(1);
});
