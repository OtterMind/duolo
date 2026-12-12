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

/** The plugin's side, with `gh` signed in as `account` or not at all; records what was asked and opened. */
function plugin(account: string | null) {
  const asked: string[] = [];
  const opened: string[] = [];
  const ctx: PanelContext = {
    plugin: "duolo.feedback",
    call: async () => undefined as never,
    run: async () => undefined as never,
    openUrl: async (url: string) => void opened.push(url),
    command: async (name: string) => {
      asked.push(name);
      if (name === "status") return { account, about: "Duolo 1.0.0" } as never;
      if (name === "submit") return { number: 12, url: "https://github.com/OtterMind/duolo/issues/12" } as never;
      if (name === "link") return { url: "https://github.com/OtterMind/duolo/issues/new?title=Crash" } as never;
      return undefined as never;
    },
  };
  return { ctx, asked, opened };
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

it("sends with the user's gh and says the issue's number", async () => {
  const { ctx, asked } = plugin("alice");
  await show(ctx);
  await expect.poll(() => document.body.textContent).toContain("alice");
  await userEvent.fill(page.getByRole("textbox"), "It crashes when I open a project");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => document.body.textContent).toContain("Sent as #12");
  expect(asked).toContain("submit");
});

it("without gh, opens GitHub's page filled in and closes", async () => {
  const { ctx, asked, opened } = plugin(null);
  await show(ctx);
  await userEvent.fill(page.getByRole("textbox"), "It crashes when I open a project");
  await userEvent.click(page.getByRole("button", { name: "Continue on GitHub" }));
  await expect.poll(() => opened).toEqual(["https://github.com/OtterMind/duolo/issues/new?title=Crash"]);
  expect(asked).not.toContain("submit");
  await expect.poll(() => document.querySelector(".feedback-dialog")).toBeNull();
});

it("says how long feedback may be, and keeps it unsent", async () => {
  const { ctx } = plugin("alice");
  await show(ctx);
  await userEvent.fill(page.getByRole("textbox"), "x".repeat(4001));
  await expect.poll(() => document.body.textContent).toContain("Keep it to 4000 characters (4001 now).");
  expect(page.getByRole("button", { name: "Send" }).element()).toHaveProperty("disabled", true);
});
