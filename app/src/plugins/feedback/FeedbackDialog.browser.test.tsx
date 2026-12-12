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

/** The plugin's side, with `gh` signed in as `account` or not at all; records what was sent and opened. The first
 *  `failures` sends fail, as when `gh` gives up waiting on GitHub. */
function plugin(account: string | null, failures = 0) {
  const sent: Record<string, unknown>[] = [];
  const opened: string[] = [];
  const ctx: PanelContext = {
    plugin: "duolo.feedback",
    call: async (method: string, params: unknown) => {
      if (method === "url/open") opened.push((params as { url: string }).url);
      return undefined as never;
    },
    run: async () => undefined as never,
    command: async (name: string, args?: unknown) => {
      if (name === "status") return { repo: "OtterMind/duolo", account, about: "Duolo 1.0.0" } as never;
      if (name === "submit") {
        sent.push(args as Record<string, unknown>);
        if (sent.length <= failures) throw new Error("gh timed out");
        return { number: 12, url: "https://github.com/OtterMind/duolo/issues/12" } as never;
      }
      return undefined as never;
    },
  };
  return { ctx, sent, opened };
}

/** The dialog as the sidebar shows it: gone once it says it is done, back with the button. */
function Host({ ctx }: { ctx: PanelContext }) {
  const [open, setOpen] = useState(true);
  return open ? <FeedbackDialog ctx={ctx} onDone={() => setOpen(false)} /> : <button onClick={() => setOpen(true)}>Feedback</button>;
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
  const { title, body } = issueFor("It crashes when I open a project", "Duolo 1.0.0");
  expect(sent).toEqual([{ title, body, account: "alice", key: expect.any(String), again: false }]);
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

it("keeps what was written when closed, and doesn't close while composing or on a click outside", async () => {
  const { ctx } = plugin("alice");
  await show(ctx);
  await userEvent.fill(page.getByRole("textbox"), "Half a thought");
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", isComposing: true }));
  document.querySelector(".scrim")!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(document.querySelector(".feedback-dialog")).not.toBeNull();
  await userEvent.click(page.getByRole("button", { name: "Cancel" }));
  await expect.poll(() => document.querySelector(".feedback-dialog")).toBeNull();
  await userEvent.click(page.getByRole("button", { name: "Feedback" }));
  await expect.poll(() => (document.querySelector("textarea") as HTMLTextAreaElement | null)?.value).toBe("Half a thought");
});

it("sends a retry as the same submission, so it is filed once", async () => {
  const { ctx, sent } = plugin("alice", 1);
  await show(ctx);
  await expect.poll(() => document.body.textContent).toContain("alice");
  await userEvent.fill(page.getByRole("textbox"), "Search misses archived tasks");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => document.body.textContent).toContain("gh timed out");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => document.body.textContent).toContain("Sent as #12");
  expect(sent.map((s) => s.again)).toEqual([false, true]);
  expect(sent[1].key).toBe(sent[0].key);
});

it("can't be changed while sending, so what is cleared is what was sent", async () => {
  const { ctx } = plugin("alice");
  let answer: (sent: unknown) => void = () => {};
  const slow: PanelContext = {
    ...ctx,
    command: (name: string, args?: unknown) =>
      name === "submit" ? new Promise<never>((resolve) => (answer = resolve as typeof answer)) : ctx.command(name, args),
  };
  await show(slow);
  await expect.poll(() => document.body.textContent).toContain("alice");
  await userEvent.fill(page.getByRole("textbox"), "Tabs lose their order");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => (document.querySelector("textarea") as HTMLTextAreaElement).readOnly).toBe(true);
  await act(async () => answer({ number: 12, url: "https://github.com/OtterMind/duolo/issues/12" }));
  await expect.poll(() => document.body.textContent).toContain("Sent as #12");
});

it("says why the sent issue couldn't be opened", async () => {
  const { ctx } = plugin("alice");
  const noBrowser: PanelContext = {
    ...ctx,
    call: async () => {
      throw new Error("no browser here");
    },
  };
  await show(noBrowser);
  await expect.poll(() => document.body.textContent).toContain("alice");
  await userEvent.fill(page.getByRole("textbox"), "Search is slow");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => document.body.textContent).toContain("Sent as #12");
  await userEvent.click(page.getByRole("button", { name: "View on GitHub" }));
  await expect.poll(() => document.body.textContent).toContain("no browser here");
});

it("after a send that may have filed it, changed words are still the same submission", async () => {
  const { ctx, sent } = plugin("alice", 1);
  await show(ctx);
  await expect.poll(() => document.body.textContent).toContain("alice");
  await userEvent.fill(page.getByRole("textbox"), "Sarch misses archived tasks");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => document.body.textContent).toContain("gh timed out");
  await userEvent.fill(page.getByRole("textbox"), "Search misses archived tasks");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => document.body.textContent).toContain("Sent as #12");
  expect(sent.map((s) => [s.title, s.again])).toEqual([
    ["Sarch misses archived tasks", false],
    ["Search misses archived tasks", true],
  ]);
  expect(sent[1].key).toBe(sent[0].key);
});

it("says what was filed while the window was away, and waits on a send still going", async () => {
  const { ctx } = plugin("alice");
  let answer: (sent: unknown) => void = () => {};
  const slow: PanelContext = {
    ...ctx,
    command: (name: string, args?: unknown) =>
      name === "submit" ? new Promise<never>((resolve) => (answer = resolve as typeof answer)) : ctx.command(name, args),
  };
  await show(slow);
  await expect.poll(() => document.body.textContent).toContain("alice");
  await userEvent.fill(page.getByRole("textbox"), "Logs scroll to the top");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  // Another window takes its place, and this one comes back while the send still goes.
  act(() => root!.unmount());
  await show(slow);
  await expect.poll(() => (document.querySelector("textarea") as HTMLTextAreaElement).readOnly).toBe(true);
  act(() => root!.unmount());
  await act(async () => answer({ number: 13, url: "https://github.com/OtterMind/duolo/issues/13" }));
  await show(slow);
  await expect.poll(() => document.body.textContent).toContain("Sent as #13");
  // Said once.
  act(() => root!.unmount());
  await show(slow);
  await expect.poll(() => (document.querySelector("textarea") as HTMLTextAreaElement | null)?.value).toBe("");
});

it("says when an earlier try filed it without the latest words, and keeps them", async () => {
  const { ctx } = plugin("alice");
  const earlier: PanelContext = {
    ...ctx,
    command: async (name: string, args?: unknown) =>
      name === "submit"
        ? ({ number: 14, url: "https://github.com/OtterMind/duolo/issues/14", changed: true } as never)
        : ctx.command(name, args),
  };
  await show(earlier);
  await expect.poll(() => document.body.textContent).toContain("alice");
  await userEvent.fill(page.getByRole("textbox"), "Crash on open, and here is how");
  await userEvent.click(page.getByRole("button", { name: "Send" }));
  await expect.poll(() => document.body.textContent).toContain("An earlier try already sent this");
  await userEvent.click(page.getByRole("button", { name: "Done" }));
  await userEvent.click(page.getByRole("button", { name: "Feedback" }));
  await expect.poll(() => (document.querySelector("textarea") as HTMLTextAreaElement | null)?.value).toBe(
    "Crash on open, and here is how",
  );
  // Gone again, for the next test.
  await userEvent.fill(page.getByRole("textbox"), "");
});
