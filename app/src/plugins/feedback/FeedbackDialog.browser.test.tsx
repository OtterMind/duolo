import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { page, userEvent } from "@vitest/browser/context";
import { afterEach, expect, it } from "vitest";

import "../../styles.css";
import type { PanelContext } from "../../ui";
import { issueFor } from "./api";
import { FeedbackDialog } from "./FeedbackDialog";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

/** The plugin's side, with `gh` signed in as `account` or not at all; records what was sent and opened. */
function plugin(account: string | null) {
  const sent: unknown[] = [];
  const opened: string[] = [];
  const ctx: PanelContext = {
    plugin: "duolo.feedback",
    call: async () => undefined as never,
    run: async () => undefined as never,
    openUrl: async (url: string) => void opened.push(url),
    command: async (name: string, args?: unknown) => {
      if (name === "status") return { repo: "OtterMind/duolo", account, about: "Duolo 1.0.0" } as never;
      if (name === "submit") {
        sent.push(args);
        return { number: 12, url: "https://github.com/OtterMind/duolo/issues/12" } as never;
      }
      return undefined as never;
    },
  };
  return { ctx, sent, opened };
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

it("titles the issue with the first line and puts the user's words first", () => {
  expect(issueFor("\n  Export fails  \nwith & in the name\n", "Duolo 1.0.0")).toEqual({
    title: "Export fails",
    body: "Export fails  \nwith & in the name\n\n---\nDuolo 1.0.0\nSent from Duolo\n",
  });
  const long = issueFor("字".repeat(200), "about").title;
  expect([...long].length).toBe(80);
  expect(long.endsWith("…")).toBe(true);
});

it("sends with the user's gh and says the issue's number", async () => {
  const { ctx, sent } = plugin("alice");
  await show(ctx);
  await expect.poll(() => document.body.textContent).toContain("alice");
  await userEvent.fill(page.getByRole("textbox"), "It crashes when I open a project");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => document.body.textContent).toContain("Sent as #12");
  expect(sent).toEqual([issueFor("It crashes when I open a project", "Duolo 1.0.0")]);
});

it("without gh, opens GitHub's page filled in and closes", async () => {
  const { ctx, sent, opened } = plugin(null);
  await show(ctx);
  await userEvent.fill(page.getByRole("textbox"), "Export fails & stops");
  await userEvent.click(page.getByRole("button", { name: "Continue on GitHub" }));
  await expect.poll(() => opened).toEqual([
    "https://github.com/OtterMind/duolo/issues/new?title=Export+fails+%26+stops" +
      "&body=Export+fails+%26+stops%0A%0A---%0ADuolo+1.0.0%0ASent+from+Duolo%0A",
  ]);
  expect(sent).toEqual([]);
  await expect.poll(() => document.querySelector(".feedback-dialog")).toBeNull();
});

it("says when it is too long for GitHub's page, and keeps it unsent", async () => {
  const { ctx } = plugin(null);
  await show(ctx);
  await expect.poll(() => document.body.textContent).toContain("in your browser");
  await userEvent.fill(page.getByRole("textbox"), "字".repeat(1000));
  await expect.poll(() => document.body.textContent).toContain("Too long to open on GitHub.");
  expect(page.getByRole("button", { name: "Continue on GitHub" }).element()).toHaveProperty("disabled", true);
});
