import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { page, userEvent } from "@vitest/browser/context";
import { afterEach, expect, it } from "vitest";

import "../../styles.css";
import type { PanelContext } from "../../ui";
import { FeedbackDialog } from "./FeedbackDialog";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

/** The plugin's side: answers each command, `draft` when the test lets it; records what was asked. */
function plugin() {
  const asked: string[] = [];
  let finishDraft: () => void = () => {};
  const ctx: PanelContext = {
    plugin: "duolo.feedback",
    call: async () => undefined as never,
    run: async () => undefined as never,
    openUrl: async () => {},
    command: async (name: string) => {
      asked.push(name);
      if (name === "status") return { via: "duolo", account: null, problem: null, about: "Duolo 1.0.0" } as never;
      if (name === "search") return [] as never;
      if (name === "draft") {
        await new Promise<void>((resolve) => (finishDraft = resolve));
        return { title: "Crash", kind: "bug" } as never;
      }
      if (name === "submit") return { number: 1, title: "Crash", url: "", mine: true, at: 0 } as never;
      return [] as never;
    },
  };
  return { ctx, asked, finishDraft: () => finishDraft() };
}

/** The dialog as the sidebar shows it: gone once it says it is done. */
function Host({ ctx }: { ctx: PanelContext }) {
  const [open, setOpen] = useState(true);
  return open ? <FeedbackDialog ctx={ctx} onDone={() => setOpen(false)} /> : null;
}

async function show(ctx: PanelContext) {
  root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root!.render(<Host ctx={ctx} />));
}

it("sends nothing when closed while the title is being written", async () => {
  const { ctx, asked, finishDraft } = plugin();
  await show(ctx);
  await userEvent.fill(page.getByRole("textbox"), "It crashes when I open a project");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => asked).toContain("draft");
  await userEvent.click(page.getByRole("button", { name: "Cancel" }));
  await act(async () => finishDraft());
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(asked).not.toContain("submit");
});

it("says how long feedback may be, and keeps it unsent", async () => {
  const { ctx } = plugin();
  await show(ctx);
  await userEvent.fill(page.getByRole("textbox"), "x".repeat(4001));
  await expect.poll(() => document.body.textContent).toContain("Keep it to 4000 characters (4001 now).");
  expect(page.getByRole("button", { name: "Send" }).element()).toHaveProperty("disabled", true);
});
