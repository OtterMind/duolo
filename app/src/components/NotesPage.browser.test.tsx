// Notes are saved as they are typed; other files only when asked.

import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockConvertFileSrc, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { EditorView } from "@codemirror/view";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type Note, type Task } from "../lib/api";
import { requestNotes } from "../lib/notes";
import { resetUnsaved, unsavedOf } from "../lib/unsaved";
import { Confirm, type ConfirmSpec } from "./Confirm";
import { NotesPage } from "./NotesPage";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const DIR = "/home/me/DuoloProjects/DuoloNotes";
const task = { id: 3, title: "Fix login", worktree: "/tmp/w", agents: [] } as unknown as Task;

/** By full path; a file's version is its text. */
let disk: Record<string, string>;
let host: HTMLDivElement;
let root: Root;
const errors: unknown[] = [];
const onSendTo = vi.fn();
const onNewTask = vi.fn();

const full = (path: string, place: { worktree: string }) => (path.startsWith("/") ? path : `${place.worktree}/${path}`);

function Page() {
  const [confirm, setConfirm] = useState<ConfirmSpec | null>(null);
  return (
    <>
      <NotesPage tasks={[task]} onSendTo={onSendTo} onNewTask={onNewTask} onConfirm={setConfirm} onError={(err) => errors.push(err)} />
      {confirm && <Confirm spec={confirm} onDone={() => setConfirm(null)} onError={(err) => errors.push(err)} />}
    </>
  );
}

const wait = (ms: number) => act(() => new Promise<void>((resolve) => setTimeout(resolve, ms)));
const until = async (check: () => boolean) => {
  for (let i = 0; i < 150 && !check(); i++) await wait(20);
  expect(check()).toBe(true);
};
const editor = () => EditorView.findFromDOM(host.querySelector<HTMLElement>(".cm-editor")!)!;
const shows = (text: string) => until(() => !!host.querySelector(".cm-editor") && editor().state.doc.toString() === text);
const type = (text: string) => act(async () => editor().dispatch({ changes: { from: editor().state.doc.length, insert: text } }));
const button = (label: string) => host.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
const byText = (text: string) => [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text)!;
const titles = () => [...host.querySelectorAll(".notes-row-title")].map((row) => row.textContent);

beforeEach(async () => {
  mockWindows("main");
  mockIPC(() => []);
  mockConvertFileSrc("macos");
  localStorage.clear();
  resetUnsaved();
  errors.length = 0;
  disk = { [`${DIR}/ideas.md`]: "# Ideas\nfirst\n", "/etc/app.conf": "port=1\n" };
  vi.spyOn(api, "notesDir").mockResolvedValue(DIR);
  vi.spyOn(api, "listNotes").mockImplementation(async (query) =>
    Object.keys(disk)
      .filter((path) => path.startsWith(DIR) && disk[path].includes(query))
      .map((path): Note => {
        const [title, ...rest] = disk[path].split("\n");
        return { path: path.slice(DIR.length + 1), title: title.replace(/^# /, ""), excerpt: rest.join(" "), modified: 0 };
      }),
  );
  vi.spyOn(api, "viewDocument").mockImplementation(async (path, place) => {
    const content = disk[full(path, place)];
    if (content === undefined) throw new Error("gone");
    const lines = content.split("\n").length;
    const text = { content, firstLine: 1, shownLines: lines, totalLines: lines, truncated: false };
    const md = path.endsWith(".md");
    return { path, text, preview: md ? "markdown" : null, token: md ? "tok" : null, file: md ? path : null, version: content };
  });
  vi.spyOn(api, "readDocument").mockImplementation(async (path, place) => {
    const content = disk[full(path, place)];
    return { content, version: content };
  });
  vi.spyOn(api, "saveDocument").mockImplementation(async (path, place, content, version) => {
    if (version !== null && (disk[full(path, place)] ?? "") !== version) throw { code: "fileChanged", message: "changed" };
    return (disk[full(path, place)] = content);
  });
  vi.spyOn(api, "createDocument").mockImplementation(async (path, place) => {
    if (full(path, place) in disk) throw { code: "fileExists", message: "exists" };
    disk[full(path, place)] = "";
  });
  vi.spyOn(api, "trashDocument").mockImplementation(async (path, place) => void delete disk[full(path, place)]);
  host = document.createElement("div");
  host.style.cssText = "width: 1000px; height: 500px; display: flex;";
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

it("makes a note named after the time, saves it while typing and lists it by its first line", async () => {
  await act(async () => root.render(<Page />));
  expect(titles()).toEqual(["Ideas"]);
  await act(async () => button("New note").click());
  await shows("");
  await until(() => !!document.activeElement?.closest(".cm-editor"));
  const [path] = Object.keys(disk).filter((p) => p.startsWith(DIR) && !p.endsWith("ideas.md"));
  expect(path).toMatch(/\/\d{4}-\d\d-\d\d-\d{4}\.md$/);
  await type("# Shopping\nmilk");
  await until(() => disk[path] === "# Shopping\nmilk");
  await until(() => titles().includes("Shopping"));

  // Another one in the same minute doesn't replace it, and leaving saves without waiting.
  await type(" and eggs");
  await act(async () => button("New note").click());
  await shows("");
  expect(disk[path]).toBe("# Shopping\nmilk and eggs");
  expect(Object.keys(disk)).toHaveLength(4);
  expect(errors).toEqual([]);
});

it("saves what was just typed when the page is left", async () => {
  await act(async () => root.render(<Page />));
  await act(async () => host.querySelector<HTMLButtonElement>(".notes-row-open")!.click());
  await shows("# Ideas\nfirst\n");
  await type("second");
  await act(async () => root.render(<div />));
  expect(disk[`${DIR}/ideas.md`]).toBe("# Ideas\nfirst\nsecond");
});

it("deletes a note for good, with what was typed last", async () => {
  await act(async () => root.render(<Page />));
  await act(async () => host.querySelector<HTMLButtonElement>(".notes-row-open")!.click());
  await shows("# Ideas\nfirst\n");
  await type("second");
  await act(async () => button("More").click());
  await act(async () => byText("Delete").click());
  await act(async () => document.querySelector<HTMLButtonElement>(".modal .btn.danger, .btn.is-danger, .btn.primary")!.click());
  await wait(900);
  expect(disk[`${DIR}/ideas.md`]).toBeUndefined();
  expect(titles()).toEqual([]);
  expect(errors).toEqual([]);
});

it("opens any other file, which is saved only when asked", async () => {
  requestNotes({ do: "open", path: "/etc/app.conf" });
  await act(async () => root.render(<Page />));
  await shows("port=1\n");
  await type("host=a\n");
  await wait(900);
  expect(disk["/etc/app.conf"]).toBe("port=1\n");
  expect(host.querySelector(".notes-unsaved")).not.toBeNull();
  await act(async () => button("Save").click());
  expect(disk["/etc/app.conf"]).toBe("port=1\nhost=a\n");
  expect(unsavedOf({ worktree: "/etc" }, "/etc/app.conf")).toBeUndefined();
  expect(host.querySelector(".notes-unsaved")).toBeNull();
});

it("sends a note to a task as a mention of its file, saved first", async () => {
  await act(async () => root.render(<Page />));
  await act(async () => host.querySelector<HTMLButtonElement>(".notes-row-open")!.click());
  await shows("# Ideas\nfirst\n");
  await type("second");
  await act(async () => button("Send to an agent").click());
  await act(async () => byText("Fix login").click());
  expect(disk[`${DIR}/ideas.md`]).toBe("# Ideas\nfirst\nsecond");
  expect(onSendTo).toHaveBeenCalledWith(task, `@${DIR}/ideas.md `);
  await act(async () => button("Send to an agent").click());
  await type(" third");
  await act(async () => byText("New task with this file…").click());
  // Still there behind the new task's panel, and still saved to the same file.
  expect(editor().state.doc.toString()).toBe("# Ideas\nfirst\nsecond third");
  await type("!");
  await until(() => disk[`${DIR}/ideas.md`].endsWith("third!"));
  expect(host.querySelector(".files-conflict")).toBeNull();
  expect(onNewTask).toHaveBeenCalledWith(`@${DIR}/ideas.md `);
});

it("shows a note again that is opened while it is still being saved", async () => {
  disk[`${DIR}/other.md`] = "# Other\n";
  await act(async () => root.render(<Page />));
  const open = (title: string) =>
    act(async () => [...host.querySelectorAll<HTMLButtonElement>(".notes-row-open")].find((r) => r.textContent?.includes(title))!.click());
  await open("Ideas");
  await shows("# Ideas\nfirst\n");
  let finish!: () => void;
  vi.mocked(api.saveDocument).mockImplementationOnce(async (path, place, content) => {
    await new Promise<void>((resolve) => (finish = resolve));
    return (disk[full(path, place)] = content);
  });
  await type("second");
  await open("Other");
  await open("Ideas");
  await act(async () => finish());
  await shows("# Ideas\nfirst\nsecond");
  expect(host.querySelector(".files-conflict")).toBeNull();
});

it("keeps what was typed when a note can't be deleted", async () => {
  await act(async () => root.render(<Page />));
  await act(async () => host.querySelector<HTMLButtonElement>(".notes-row-open")!.click());
  await shows("# Ideas\nfirst\n");
  await type("second");
  vi.mocked(api.trashDocument).mockRejectedValue(new Error("no trash"));
  await act(async () => button("More").click());
  await act(async () => byText("Delete").click());
  await act(async () => document.querySelector<HTMLButtonElement>(".btn.primary.danger")!.click());
  expect(errors).toHaveLength(1);
  expect(editor().state.doc.toString()).toBe("# Ideas\nfirst\nsecond");
  expect(unsavedOf({ worktree: DIR }, "ideas.md")?.content).toBe("# Ideas\nfirst\nsecond");
});

it("marks a note whose changes were refused when it was left", async () => {
  disk[`${DIR}/other.md`] = "# Other\n";
  await act(async () => root.render(<Page />));
  const rows = () => [...host.querySelectorAll<HTMLElement>(".notes-row")];
  await act(async () => rows()[0].querySelector("button")!.click());
  await shows("# Ideas\nfirst\n");
  await type("mine");
  disk[`${DIR}/ideas.md`] = "# Ideas\ntheirs\n";
  await act(async () => rows()[1].querySelector("button")!.click());
  await shows("# Other\n");
  expect(rows()[0].querySelector(".notes-unsaved")).not.toBeNull();
  expect(rows()[1].querySelector(".notes-unsaved")).toBeNull();
  // Also when the folder doesn't have it anymore.
  delete disk[`${DIR}/ideas.md`];
  await act(async () => void window.dispatchEvent(new Event("focus")));
  expect(rows().some((r) => r.querySelector(".notes-unsaved"))).toBe(true);
});

it("follows a link in a note's preview to another note", async () => {
  disk[`${DIR}/ideas.md`] = "[the plan](work/plan.md)\n";
  disk[`${DIR}/work/plan.md`] = "# Plan\n";
  await act(async () => root.render(<Page />));
  await act(async () => host.querySelector<HTMLButtonElement>(".notes-row-open")!.click());
  await shows("[the plan](work/plan.md)\n");
  await act(async () => button("Preview").click());
  await until(() => !!byText("the plan"));
  await act(async () => byText("the plan").click());
  await until(() => host.querySelector(".files-doc h1")?.textContent === "Plan");
  expect(errors).toEqual([]);
});

it("opens a new note to write in, also when notes were last shown as a preview", async () => {
  await act(async () => root.render(<Page />));
  await act(async () => host.querySelector<HTMLButtonElement>(".notes-row-open")!.click());
  await shows("# Ideas\nfirst\n");
  await act(async () => button("Preview").click());
  await until(() => !!host.querySelector(".files-doc h1"));
  await act(async () => button("New note").click());
  await shows("");
  await until(() => !!document.activeElement?.closest(".cm-editor"));
  // The choice stays for the others.
  await act(async () => [...host.querySelectorAll<HTMLButtonElement>(".notes-row-open")].find((r) => r.textContent?.includes("Ideas"))!.click());
  await until(() => !!host.querySelector(".files-doc h1"));
});
