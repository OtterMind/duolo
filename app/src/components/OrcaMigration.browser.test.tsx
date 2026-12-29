import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, it, vi } from "vitest";

import "../styles.css";
import { OrcaMigration } from "./OrcaMigration";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root;
afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
  clearMocks();
});

const session = (id: string, extra: Record<string, unknown> = {}) => ({
  id, title: `Chat ${id}`, updated: 1700000000, kind: "writer", folder: `/trees/${id}`, task: null, ...extra,
});
const project = (name: string, extra: Record<string, unknown> = {}) => ({
  path: `/work/${name}`, root: `/work/${name}`, name, project: null, problem: null, base: null, setup: null, setup_left: null, sessions: [], ...extra,
});
const scan = (extra: Record<string, unknown> = {}) => ({ projects: [], remote: 0, accounts: [], switches: false, failed: [], ...extra });

async function render(found: unknown, answer: unknown = { projects: 1, tasks: 1, failed: [] }) {
  const moved = vi.fn();
  const onClose = vi.fn();
  mockIPC((cmd, args) => {
    if (cmd === "orca_scan") {
      if (found instanceof Error) throw { code: "orcaUnreadable", message: "locked" };
      return found;
    }
    if (cmd === "orca_import") {
      moved(args);
      return answer;
    }
  });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<OrcaMigration onClose={onClose} />));
  await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
  return { moved, onClose };
}

const row = (text: string) =>
  [...document.querySelectorAll<HTMLElement>(".orca-row")].find((el) => el.textContent!.includes(text))!;
const box = (text: string) => row(text).querySelector<HTMLInputElement>("input")!;
const button = (text: string) => [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text)!;
const click = (el: HTMLElement) => act(async () => {
  el.click();
  await new Promise((r) => setTimeout(r, 0));
});

it("moves what is new, less what the user takes off", async () => {
  const { moved, onClose } = await render(scan({
    projects: [
      project("shop", { path: "/work/shop/web", setup: "pnpm install", sessions: [session("tax"), session("export")] }),
      project("docs", { project: "docs", sessions: [session("old", { task: 7 }), session("new")] }),
      project("api", { sessions: [session("api")] }),
      project("home", { problem: { code: "projectTooBroad", params: { path: "/work/home" } } }),
      project("gone", { problem: { code: "folderGone", params: { path: "/work/gone" } } }),
    ],
    accounts: [["Writer", 2]],
    remote: 1,
  }));
  // The folder that becomes the project and the command it brings along are shown before they are taken over.
  expect(row("shop").textContent).toContain("/work/shop");
  expect(row("shop").textContent).not.toContain("/work/shop/web");
  expect(row("shop").textContent).toContain("pnpm install");
  // There already: shown, nothing to choose.
  expect([box("docs").checked, box("docs").disabled]).toEqual([true, true]);
  expect([box("Chat old").checked, box("Chat old").disabled]).toEqual([true, true]);
  expect(row("Chat old").textContent).toContain("Imported");
  // Can't be added, and says why in words of its own.
  expect([box("home").checked, box("home").disabled]).toEqual([false, true]);
  expect(row("home").textContent).toContain("can’t be a project");
  expect(row("gone").textContent).toContain("isn’t there any more");
  expect(document.body.textContent).toContain("Writer (2)");
  expect(document.body.textContent).toContain("1 project on other computers isn’t included");

  await click(box("Chat export"));
  // A project left out takes its conversations with it.
  await click(box("api"));
  expect([box("Chat api").checked, box("Chat api").disabled]).toEqual([false, true]);
  await click(button("Move over"));
  expect(moved).toHaveBeenCalledWith({
    projects: [{ path: "/work/shop/web", root: "/work/shop", setup: "pnpm install" }],
    sessions: [
      { project: "/work/shop", folder: "/trees/tax", kind: "writer", session: "tax" },
      { project: "/work/docs", folder: "/trees/new", kind: "writer", session: "new" },
    ],
  });
  expect(document.querySelector("[role=status]")!.textContent).toContain("Projects: 1. Conversations: 1.");
  await click(button("Done"));
  expect(onClose).toHaveBeenCalledOnce();
});

it("shows a setup command that is left out", async () => {
  await render(scan({ projects: [project("shop", { setup_left: "./reset-db.sh" })] }));
  expect(row("shop").textContent).toContain("Setup command not moved over");
  expect(row("shop").textContent).toContain("./reset-db.sh");
});

it("has something to move only for what isn't here yet", async () => {
  const moved = project("shop", { project: "shop", sessions: [session("tax", { task: 7 })] });
  await render(scan({ projects: [moved], accounts: [["Writer", 1]] }));
  expect(button("Move over").disabled).toBe(true);
  act(() => root.unmount());
  await render(scan({ projects: [moved], accounts: [["Writer", 1]], switches: true }));
  expect(button("Move over").disabled).toBe(false);
});

it("keeps Esc while it is moving over", async () => {
  // As the settings do behind it: Esc is theirs unless the focus is in a dialog above.
  const behind = vi.fn();
  const key = (e: KeyboardEvent) => { if (e.key === "Escape" && !document.activeElement?.closest(".dialog")) behind(); };
  window.addEventListener("keydown", key, true);
  let finish = (_: unknown) => {};
  const { onClose } = await render(scan({ projects: [project("shop")] }), new Promise((resolve) => { finish = resolve; }));
  button("Move over").focus();
  await click(button("Move over"));
  // A disabled button loses the focus with the next frame.
  await new Promise((r) => requestAnimationFrame(() => setTimeout(r, 0)));
  act(() => {
    (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(document.activeElement!.closest(".dialog")).not.toBeNull();
  expect(behind).not.toHaveBeenCalled();
  expect(onClose).not.toHaveBeenCalled();
  finish({ projects: 1, tasks: 0, failed: [] });
  await vi.waitFor(() => expect(button("Done")).toBeTruthy());
  window.removeEventListener("keydown", key, true);
});

it("says what could not be moved", async () => {
  await render(
    scan({ projects: [project("shop"), project("docs")] }),
    { projects: 1, tasks: 0, failed: [["/work/docs", { code: "projectAccessDenied", params: { path: "/work/docs" } }]] },
  );
  await click(button("Move over"));
  expect(document.querySelector(".orca-warn")!.textContent).toContain("1 item couldn’t be moved over");
  expect(document.querySelector(".orca-failed")!.textContent).toContain("/work/docs");
});

it("has nothing to move without projects, and says when Orca can't be read", async () => {
  await render(scan());
  expect(button("Move over").disabled).toBe(true);
  expect(document.body.textContent).toContain("Orca has no projects on this computer.");
  act(() => root.unmount());
  const { onClose } = await render(new Error());
  expect(document.querySelector("[role=alert]")!.textContent).toContain("Couldn’t read Orca’s data");
  expect(button("Move over").disabled).toBe(true);
  act(() => {
    document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(onClose).toHaveBeenCalledOnce();
});
