// Editing, saving, making and renaming files in the Files tab.

import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockConvertFileSrc, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { openSearchPanel } from "@codemirror/search";
import { EditorView } from "@codemirror/view";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type DocumentView, type Task } from "../lib/api";
import {
  closeFiles,
  initialSidePanelState,
  keepFile,
  openTab,
  pickFile,
  renameFiles,
  type SidePanelState,
} from "../lib/sidePanel";
import { resetUnsaved, unsavedIn, unsavedOf } from "../lib/unsaved";
import { Confirm, type ConfirmSpec } from "./Confirm";
import { FilesPanel } from "./FilesPanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const task = { id: 11, worktree: "/tmp/worktree", agents: [] } as unknown as Task;

/** The files on disk; their version is their text. */
let disk: Record<string, string>;
let host: HTMLDivElement;
let root: Root;
let state: SidePanelState;
const errors: unknown[] = [];

const view = (path: string): DocumentView => {
  const content = disk[path];
  if (content === undefined) throw new Error("gone");
  const lines = content.split("\n").length;
  const preview = path.endsWith(".md") ? "markdown" : path.endsWith(".html") ? "html" : null;
  const text = { content, firstLine: 1, shownLines: lines, totalLines: lines, truncated: false };
  return { path, text, preview, token: preview && "tok", file: preview && path, page: null, version: content };
};

function Panel({ stamp }: { stamp: string }) {
  const [side, setSide] = useState(state);
  const [confirm, setConfirm] = useState<ConfirmSpec | null>(null);
  state = side;
  return (
    <>
      <FilesPanel
        task={task}
        stamp={stamp}
        file={side.file}
        files={side.files}
        passing={side.passing}
        onSelectedChange={(path) => setSide((s) => pickFile(s, path))}
        onKeepFile={(path) => setSide((s) => keepFile(s, path))}
        onCloseFiles={(path) => setSide((s) => closeFiles(s, path))}
        onRenameFiles={(from, to) => setSide((s) => renameFiles(s, from, to))}
        onConfirm={setConfirm}
        onError={(err) => errors.push(err)}
      />
      {confirm && <Confirm spec={confirm} onDone={() => setConfirm(null)} onError={(err) => errors.push(err)} />}
    </>
  );
}

const render = (stamp = "1") => act(async () => root.render(<Panel stamp={stamp} />));
const editor = () => EditorView.findFromDOM(host.querySelector<HTMLElement>(".cm-editor")!)!;
/** Parts of the app loaded when first needed arrive between the checks. */
const until = async (check: () => boolean) => {
  for (let i = 0; i < 100 && !check(); i++) await act(() => new Promise<void>((resolve) => setTimeout(resolve, 20)));
  expect(check()).toBe(true);
};
const editorShown = () => until(() => !!host.querySelector(".cm-editor"));
const type = (text: string) => act(async () => editor().dispatch({ changes: { from: editor().state.doc.length, insert: text } }));
const row = (name: string) =>
  [...host.querySelectorAll<HTMLElement>(".files-tree-row")].find((r) => r.textContent?.trim() === name)!;
const button = (text: string) => [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text)!;
const press = (key: string) =>
  act(async () => {
    const mac = navigator.platform.startsWith("Mac");
    editor().contentDOM.dispatchEvent(
      new KeyboardEvent("keydown", { key, code: "KeyS", metaKey: mac, ctrlKey: !mac, bubbles: true, cancelable: true }),
    );
  });
const open = async (name: string) => {
  await act(async () => row(name).click());
  await editorShown();
};
const giveName = async (name: string) => {
  const input = host.querySelector<HTMLInputElement>(".files-name-input")!;
  expect(document.activeElement).toBe(input);
  input.value = name;
  await act(async () => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
};
const menu = async (name: string, item: string) => {
  await act(async () => void row(name).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 })));
  await act(async () => button(item).click());
};

beforeEach(() => {
  mockWindows("main");
  mockIPC(() => []);
  mockConvertFileSrc("macos");
  localStorage.clear();
  resetUnsaved();
  errors.length = 0;
  disk = { "src/app.ts": "const a = 1;\n", "README.md": "# Hello\n", "notes.txt": "one\n" };
  state = openTab(initialSidePanelState(), "files");
  vi.spyOn(api, "taskFiles").mockImplementation(async () => ({
    entries: [{ path: "src", dir: true }, ...Object.keys(disk).map((path) => ({ path, dir: false }))],
    truncated: false,
  }));
  vi.spyOn(api, "taskChanges").mockResolvedValue({ files: [] } as never);
  vi.spyOn(api, "viewDocument").mockImplementation(async (path) => view(path));
  vi.spyOn(api, "documentVersion").mockImplementation(async (path) => disk[path] ?? null);
  vi.spyOn(api, "readDocument").mockImplementation(async (path) => ({ content: disk[path], version: disk[path] }));
  vi.spyOn(api, "saveDocument").mockImplementation(async (path, _place, content, version) => {
    if (version !== null && (disk[path] ?? "") !== version) throw { code: "fileChanged", message: "changed" };
    return (disk[path] = content);
  });
  vi.spyOn(api, "createDocument").mockImplementation(async (path) => void (disk[path] = ""));
  vi.spyOn(api, "renameDocument").mockImplementation(async (path, to) => {
    disk[to] = disk[path];
    delete disk[path];
  });
  vi.spyOn(api, "trashDocument").mockImplementation(async (path) => void delete disk[path]);
  host = document.createElement("div");
  host.style.cssText = "width: 900px; height: 500px; display: flex;";
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  clearMocks();
  vi.restoreAllMocks();
  resetUnsaved();
});

it("edits a file and saves it with ⌘S, keeping the cursor", async () => {
  await render();
  await open("notes.txt");
  expect(state.passing).toBe("notes.txt");
  await type("two");
  expect(host.querySelector(".files-tab.is-unsaved")?.textContent).toBe("notes.txt");
  // Edited: the next file opened doesn't take its tab.
  expect(state.passing).toBeNull();
  await act(async () => editor().dispatch({ selection: { anchor: 5 } }));
  await press("s");
  expect(disk["notes.txt"]).toBe("one\ntwo");
  expect(unsavedOf(task, "notes.txt")).toBeUndefined();
  expect(host.querySelector(".is-unsaved")).toBeNull();
  expect(editor().state.doc.toString()).toBe("one\ntwo");
  expect(editor().state.selection.main.head).toBe(5);
  expect(errors).toEqual([]);
});

it("keeps what is typed while a save is under way", async () => {
  await render();
  await open("notes.txt");
  let finish!: () => void;
  vi.mocked(api.saveDocument).mockImplementationOnce(async (path, _place, content) => {
    await new Promise<void>((resolve) => (finish = resolve));
    return (disk[path] = content);
  });
  await type("two");
  await press("s");
  await type(" three");
  await act(async () => finish());
  expect(disk["notes.txt"]).toBe("one\ntwo");
  expect(editor().state.doc.toString()).toBe("one\ntwo three");
  expect(host.querySelector(".files-conflict")).toBeNull();
  await press("s");
  expect(disk["notes.txt"]).toBe("one\ntwo three");
});

it("shows what an agent wrote, and asks when the user changed the file too", async () => {
  await render();
  await open("notes.txt");
  disk["notes.txt"] = "zero\none\n";
  await render("2");
  expect(editor().state.doc.toString()).toBe("zero\none\n");
  expect(host.querySelector(".files-conflict")).toBeNull();

  await type("mine");
  disk["notes.txt"] = "theirs\n";
  // Not seen yet: the save finds out.
  await press("s");
  expect(disk["notes.txt"]).toBe("theirs\n");
  expect(host.querySelector(".files-conflict")).not.toBeNull();
  expect(editor().state.doc.toString()).toBe("zero\none\nmine");
  expect(errors).toEqual([]);

  await act(async () => button("Compare").click());
  expect(host.querySelector(".cm-deletedChunk")?.textContent).toContain("theirs");
  await act(async () => button("Overwrite with mine").click());
  expect(disk["notes.txt"]).toBe("zero\none\nmine");
  expect(host.querySelector(".files-conflict")).toBeNull();
  expect(host.querySelector(".cm-deletedChunk")).toBeNull();

  await type("!");
  disk["notes.txt"] = "again\n";
  await render("3");
  await act(async () => button("Use the version on disk").click());
  expect(editor().state.doc.toString()).toBe("again\n");
  expect(unsavedIn(task)).toEqual([]);
});

it("keeps the changes to a file that was removed, to save it again", async () => {
  await render();
  await open("notes.txt");
  await type("two");
  delete disk["notes.txt"];
  await render("2");
  expect(host.querySelector(".files-conflict")?.textContent).toContain("removed");
  expect(editor().state.doc.toString()).toBe("one\ntwo");
  await act(async () => button("Save it again").click());
  expect(disk["notes.txt"]).toBe("one\ntwo");
  expect(host.querySelector(".files-conflict")).toBeNull();
});

it("switches between tabs without losing changes, and asks before closing one with some", async () => {
  await render();
  await open("notes.txt");
  await type("two");
  await act(async () => row("src").click());
  await open("app.ts");
  expect(editor().state.doc.toString()).toBe("const a = 1;\n");
  const tabs = () => [...host.querySelectorAll<HTMLElement>(".files-tab")];
  expect(tabs().map((tab) => tab.textContent)).toEqual(["notes.txt", "app.ts"]);
  await act(async () => tabs()[0].click());
  await until(() => editor().state.doc.toString() === "one\ntwo");

  const close = () => act(async () => tabs()[0].querySelector<HTMLButtonElement>(".files-tab-close")!.click());
  await close();
  await act(async () => button("Cancel").click());
  expect(tabs()).toHaveLength(2);
  await close();
  await act(async () => button("Don’t save").click());
  expect(state.files).toEqual(["src/app.ts"]);
  expect(state.file?.path).toBe("src/app.ts");
  expect(disk["notes.txt"]).toBe("one\n");
  expect(unsavedIn(task)).toEqual([]);
});

it("shows Markdown beside its source, following the typing", async () => {
  await render();
  await act(async () => row("README.md").click());
  await until(() => host.querySelector(".files-doc h1")?.textContent === "Hello");
  await act(async () => host.querySelector<HTMLButtonElement>('button[aria-label="Side by side"]')!.click());
  await editorShown();
  await type("\n## More\n");
  await until(() => host.querySelector(".files-doc h2")?.textContent === "More");
});

it("renames a file found by filtering inside a collapsed folder", async () => {
  await render();
  const input = host.querySelector<HTMLInputElement>(".files-filter")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "app.ts");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await menu("app.ts", "Rename");
  expect(input.value).toBe("");
  await giveName("main.ts");
  expect(row("main.ts").title).toBe("src/main.ts");
});

it("makes, renames and deletes files in the tree", async () => {
  await render();
  await act(async () => host.querySelector<HTMLButtonElement>('button[aria-label="New file"]')!.click());
  await giveName("todo.txt");
  await editorShown();
  expect(api.createDocument).toHaveBeenCalledWith("todo.txt", task, false);
  expect(state.files).toEqual(["todo.txt"]);
  await until(() => !!document.activeElement?.closest(".cm-editor"));

  await type("milk");
  await menu("todo.txt", "Rename");
  await giveName("list.txt");
  // Its changes go with it.
  expect(state.file?.path).toBe("list.txt");
  expect(unsavedOf(task, "list.txt")?.content).toBe("milk");
  await editorShown();
  expect(editor().state.doc.toString()).toBe("milk");
  await press("s");
  expect(disk["list.txt"]).toBe("milk");

  await menu("src", "New file");
  await giveName("new.ts");
  expect(api.createDocument).toHaveBeenLastCalledWith("src/new.ts", task, false);

  await menu("list.txt", "Delete");
  expect(disk["list.txt"]).toBe("milk");
  await act(async () => [...document.querySelectorAll<HTMLButtonElement>(".btn")].find((b) => b.textContent === "Delete")!.click());
  expect(disk["list.txt"]).toBeUndefined();
  expect(state.files).toEqual(["src/new.ts"]);
  expect(errors).toEqual([]);
});

it("shows the same text in two panes with one file, whichever is typed in", async () => {
  state = keepFile(pickFile(state, "notes.txt"), "notes.txt");
  await act(async () => root.render(<><Panel stamp="1" /><Panel stamp="1" /></>));
  await until(() => host.querySelectorAll(".cm-editor").length === 2);
  const [one, two] = [...host.querySelectorAll<HTMLElement>(".cm-editor")].map((el) => EditorView.findFromDOM(el)!);
  const end = (view: EditorView, insert: string) => act(async () => view.dispatch({ changes: { from: view.state.doc.length, insert } }));
  await end(one, "a");
  await end(one, "bc");
  expect(two.state.doc.toString()).toBe("one\nabc");
  await end(two, "d");
  expect(one.state.doc.toString()).toBe("one\nabcd");
  // Back to what the first pane was last drawn with.
  await act(async () => two.dispatch({ changes: { from: 7, to: 8 } }));
  expect(one.state.doc.toString()).toBe("one\nabc");
});

it("saves with ⌘S from the preview and the find box too, but not from elsewhere", async () => {
  await render();
  await open("notes.txt");
  await type("two");
  const mac = navigator.platform.startsWith("Mac");
  const saveKey = (target: EventTarget) =>
    act(async () => void target.dispatchEvent(new KeyboardEvent("keydown", { key: "s", code: "KeyS", metaKey: mac, ctrlKey: !mac, bubbles: true, cancelable: true })));
  const outside = document.body.appendChild(document.createElement("textarea"));
  await saveKey(outside);
  await saveKey(document.body);
  outside.remove();
  expect(disk["notes.txt"]).toBe("one\n");
  await act(async () => void openSearchPanel(editor()));
  await saveKey(host.querySelector(".cm-search input")!);
  expect(disk["notes.txt"]).toBe("one\ntwo");
  await type("!");
  await act(async () => void host.querySelector(".files-viewer")!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })));
  await saveKey(document.body);
  expect(disk["notes.txt"]).toBe("one\ntwo!");
});

it("doesn't call a file removed that can only no longer be edited", async () => {
  await render();
  await open("notes.txt");
  await type("two");
  disk["notes.txt"] = "huge";
  vi.mocked(api.readDocument).mockResolvedValue(null);
  await render("2");
  expect(host.querySelector(".files-conflict")?.textContent).toContain("can no longer be edited here");
  expect(button("Save it again")).toBeUndefined();
  expect(editor().state.doc.toString()).toBe("one\ntwo");
  // Not read this once: no reason to think anything of the file.
  await act(async () => button("Use the version on disk").click());
  expect(host.querySelector(".files-conflict")).toBeNull();
});

it("keeps editing when the file can't be read for a moment", async () => {
  await render();
  await open("notes.txt");
  await type("two");
  vi.mocked(api.readDocument).mockRejectedValueOnce(new Error("busy"));
  await render("2");
  expect(host.querySelector(".files-conflict")).toBeNull();
  await press("s");
  expect(disk["notes.txt"]).toBe("one\ntwo");
});

it("shows what an agent wrote though the task's line counts stay as they were", async () => {
  await render();
  await open("notes.txt");
  disk["notes.txt"] = "two\n";
  const reads = vi.mocked(api.viewDocument).mock.calls.length;
  await act(() => new Promise<void>((resolve) => setTimeout(resolve, 2200)));
  await until(() => editor().state.doc.toString() === "two\n");
  // Only once: the file is as it was read.
  await act(() => new Promise<void>((resolve) => setTimeout(resolve, 2200)));
  expect(vi.mocked(api.viewDocument).mock.calls.length).toBe(reads + 1);
});

it("says once that a file is gone, and in its place", async () => {
  await render();
  await open("notes.txt");
  delete disk["notes.txt"];
  for (let i = 0; i < 3; i++) await act(async () => void window.dispatchEvent(new Event("focus")));
  expect(errors).toHaveLength(1);
  expect(host.querySelector(".files-viewer")?.textContent).toContain("notes.txt");
});

it("draws only the beginning of a long Markdown file", async () => {
  disk["README.md"] = Array.from({ length: 5000 }, (_, i) => `- item ${i + 1}`).join("\n");
  await render();
  await act(async () => row("README.md").click());
  await until(() => !!host.querySelector(".files-doc li"));
  expect(host.querySelectorAll(".files-doc li")).toHaveLength(2000);
  expect(host.querySelector(".files-doc")?.textContent).toContain("Showing lines 1–2000 of 5000.");
});

it("opens a new Markdown file to write in, not its empty preview", async () => {
  await render();
  await act(async () => host.querySelector<HTMLButtonElement>('button[aria-label="New file"]')!.click());
  await giveName("plan.md");
  await editorShown();
  await until(() => !!document.activeElement?.closest(".cm-editor"));
});
