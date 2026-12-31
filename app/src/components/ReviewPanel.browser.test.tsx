import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { page } from "@vitest/browser/context";
import { afterEach, describe, expect, it, vi } from "vitest";

import "../styles.css";
import { api, type AgentPlugin, type Task } from "../lib/api";
import type { AgentOption, EnvStatus } from "../lib/agents";
import { loadPlugins } from "../lib/plugins";
import { QueuedMessagesBar } from "./QueuedMessagesBar";
import { ReviewPanel } from "./ReviewPanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const task = {
  id: 7,
  branch: "duolo/7-export",
  base: "main",
  agents: [{ id: 1, kind: "writer-agent", name: "Writer", role: "writer" }],
  reviewer: { kind: "reviewer-a", name: "Reviewer A" },
  reviewingSince: null,
  reviewingBase: null,
  review: {
    finishedAt: 1_700_000_000,
    ok: true,
    verdict: "issues",
    issues: 1,
    summary: "One issue",
    output: "[ISSUES 1] One issue",
    round: 1,
    reviewer: { kind: "reviewer-a", name: "Reviewer A" },
    reason: null,
    staleBase: null,
    overstepped: [],
    findings: [
      {
        id: 1,
        severity: "critical",
        location: "src/order.rs:42",
        text: "Check the total",
        reply: { fixed: true, note: "Checked", at: 1_700_000_100 },
        decision: null,
        open: false,
      },
    ],
  },
  earlierReviews: [],
} as unknown as Task;

const reviewer = (id: string, name: string): AgentOption => ({
  id,
  name,
  installed: true,
  command: id,
  reviews: true,
  install: "",
  tooOld: null,
  app: "",
  appOpens: false,
  signedIn: true,
  canInstall: false,
  canUpdate: false,
  canSignIn: false,
});

/** More reviewers than fit in the list's 280px, so it scrolls even with room to spare. */
const many = Array.from({ length: 10 }, (_, i) => reviewer(i === 0 ? "reviewer-a" : `agent-${i}`, `Reviewer ${i + 1}`));

let root: Root | null = null;

afterEach(async () => {
  // Unmounted first: the open menu would follow the resize outside act().
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
  await page.viewport(1280, 800);
});

/**
 * Renders the panel the way the app lays it out: under `.main`, which clips, in the top row of the panes. `top` is
 * that row's height, "half" for two rows sharing the window evenly, null for a single pane filling it.
 */
function renderPanel(agents: AgentOption[], envStatus: EnvStatus, top: number | "half" | null, shown: Task = task) {
  document.documentElement.style.height = "100%";
  document.body.style.cssText = "height: 100%; margin: 0";
  const host = document.createElement("div");
  host.id = "root";
  document.body.append(host);
  const pane = (panel: boolean) => (
    <div className="pane" style={{ flex: "1 1 0" }}>
      <div className="task">
        <div className="topbar">Task</div>
        <div className="task-body">
          <div className="task-main" />
          {panel && <ReviewPanel task={shown} agents={agents} envStatus={envStatus} onError={() => {}} onClose={() => {}} />}
        </div>
      </div>
    </div>
  );
  root = createRoot(host);
  act(() =>
    root!.render(
      <div className="app">
        <main className="main">
          <div className={`panes ${top == null ? "" : "is-split"}`}>
            <div className="pane-row" style={typeof top === "number" ? { flex: `0 0 ${top}px` } : { flex: "1 1 0" }}>
              {pane(true)}
            </div>
            {top != null && <div className="pane-row" style={{ flex: "1 1 0" }}>{pane(false)}</div>}
          </div>
        </main>
      </div>,
    ),
  );
}

function openPicker() {
  const button = [...document.querySelectorAll<HTMLButtonElement>(".review-foot button")].find(
    (b) => b.textContent === "Re-review",
  );
  expect(button, "the Re-review button").toBeDefined();
  act(() => button!.click());
  const menu = document.querySelector<HTMLElement>(".review-foot .dropdown");
  expect(menu, "the reviewer menu").not.toBeNull();
  expect(getComputedStyle(menu!).position, "the stylesheet is applied").toBe("absolute");
  return menu!;
}

/** What a click at the middle of `el` lands on: `el` itself only when it is on screen and nothing covers it. */
function reachable(el: HTMLElement): boolean {
  const r = el.getBoundingClientRect();
  const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
  return !!hit && el.contains(hit);
}

/** Scrolls the menu's list so `item` shows, as a user would, then clicks where it is. */
function clickItem(menu: HTMLElement, item: HTMLElement) {
  const list = menu.querySelector<HTMLElement>(".menu-list")!;
  list.scrollTop = item.offsetTop - list.offsetTop;
  expect(reachable(item), `${item.textContent} can be clicked`).toBe(true);
  const r = item.getBoundingClientRect();
  act(() => (document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) as HTMLElement).click());
}

function expectInside(menu: HTMLElement) {
  const r = menu.getBoundingClientRect();
  const main = document.querySelector(".main")!.getBoundingClientRect();
  expect(r.top).toBeGreaterThanOrEqual(main.top);
  expect(r.bottom).toBeLessThanOrEqual(main.bottom);
}

describe("Live findings", () => {
  it("shows only tentative, read-only findings during a new round and replaces them on completion", () => {
    const first = { ...task.review!.findings[0], text: "Possible duplicate", reply: null, open: true };
    const shown = { ...task, reviewingSince: 100, reviewProgress: ["Reading order.rs", "Inspecting files"], reviewPreview: [first] };
    renderPanel(many, "done", null, shown);
    expect(document.querySelector(".review-preview .finding-text")?.textContent).toBe(first.text);
    expect(document.querySelector(".review-progress")?.textContent).toBe("Inspecting files");
    act(() => namedButton("All progress").click());
    expect([...document.querySelectorAll(".review-log > div")].map((d) => d.textContent)).toEqual(["Reading order.rs", "Inspecting files"]);
    expect(document.querySelector(".finding-pick, .finding-actions, .review-round")).toBeNull();
    const update = (next: Task) => act(() => root!.render(
      <ReviewPanel task={next} agents={many} envStatus="done" onError={() => {}} onClose={() => {}} />,
    ));
    update({ ...shown, reviewPreview: [{ ...first, text: "Updated" }, { ...first, id: 2 }] });
    expect(document.querySelectorAll(".finding")).toHaveLength(2);
    expect(document.querySelector(".finding-text")?.textContent).toBe("Updated");
    update({ ...shown, reviewingSince: null });
    expect(document.querySelector(".review-preview")).toBeNull();
    expect(document.querySelector(".finding-text")?.textContent).toBe("Check the total");
  });

  it("shows the whole note until the reviewer's first step", () => {
    renderPanel(many, "done", null, { ...task, reviewingSince: 100, reviewProgress: [] } as Task);
    document.querySelector<HTMLElement>(".review-panel")!.style.width = "260px";
    const note = document.querySelector(".review-summary")!;
    expect(note.textContent).toContain("keep working with Writer");
    expect(note.scrollHeight).toBeLessThanOrEqual(note.clientHeight);
  });
});

describe("Re-review", () => {
  it("opens a menu the first and the last reviewer can be picked from, above the footer", () => {
    const start = vi.spyOn(api, "startReview").mockResolvedValue();
    renderPanel(many, "done", null);
    const menu = openPicker();
    expectInside(menu);
    const foot = document.querySelector(".review-foot")!.getBoundingClientRect();
    expect(menu.getBoundingClientRect().bottom).toBeLessThanOrEqual(foot.bottom);
    const items = [...menu.querySelectorAll<HTMLElement>(".menu-item")];
    expect(items).toHaveLength(many.length);
    clickItem(menu, items[items.length - 1]);
    expect(start).toHaveBeenLastCalledWith(task.id, "agent-9");
    clickItem(openPicker(), [...document.querySelectorAll<HTMLElement>(".review-foot .menu-item")][0]);
    expect(start).toHaveBeenLastCalledWith(task.id, "reviewer-a");
  });

  it("marks a reviewer that can't be limited to reading", async () => {
    const plugin = (id: string, reviewsReadOnly: boolean) => ({ id, reviews: true, reviewsReadOnly }) as unknown as AgentPlugin;
    vi.spyOn(api, "agentPlugins").mockResolvedValue([plugin("reviewer-a", true), plugin("agent-1", false)]);
    await loadPlugins();
    renderPanel(many.slice(0, 2), "done", null);
    const [reader, writer] = [...openPicker().querySelectorAll<HTMLElement>(".menu-item")];
    expect(reader.querySelector("[title]")).toBeNull();
    expect(writer.querySelector("[title]")?.getAttribute("title")).toContain("Reviewer 2 can't be limited to reading");
  });

  it("says how the running review really runs, once that is known", async () => {
    const plugin = { id: "reviewer-a", reviews: true, reviewsReadOnly: true } as unknown as AgentPlugin;
    vi.spyOn(api, "agentPlugins").mockResolvedValue([plugin]);
    await loadPlugins();
    const note = (reviewingReadOnly: boolean | null) => {
      document.body.innerHTML = "";
      renderPanel(many, "done", null, { ...task, reviewingSince: 1_700_000_000, reviewingReadOnly });
      const text = document.body.textContent ?? "";
      act(() => root!.unmount());
      return text.includes("Reviewer A can't be limited to reading");
    };
    expect(note(null)).toBe(false);
    expect(note(true)).toBe(false);
    expect(note(false)).toBe(true);
  });

  it("keeps every reviewer reachable from the top pane of a split at its shortest", () => {
    const start = vi.spyOn(api, "startReview").mockResolvedValue();
    renderPanel(many, "done", 140);
    const menu = openPicker();
    expectInside(menu);
    const items = [...menu.querySelectorAll<HTMLElement>(".menu-item")];
    clickItem(menu, items[0]);
    expect(start).toHaveBeenLastCalledWith(task.id, "reviewer-a");
    const again = openPicker();
    const last = [...again.querySelectorAll<HTMLElement>(".menu-item")];
    clickItem(again, last[last.length - 1]);
    expect(start).toHaveBeenLastCalledWith(task.id, "agent-9");
  });

  it("moves an open menu when the window gets shorter", async () => {
    const start = vi.spyOn(api, "startReview").mockResolvedValue();
    renderPanel(many, "done", "half");
    const menu = openPicker();
    const foot = () => document.querySelector(".review-foot")!.getBoundingClientRect();
    expect(menu.getBoundingClientRect().bottom, "opened upward").toBeLessThanOrEqual(foot().bottom);
    // The app's smallest window: the top pane is now too short for the list above its footer.
    await act(async () => {
      await page.viewport(1280, 480);
      await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    });
    expectInside(menu);
    const items = [...menu.querySelectorAll<HTMLElement>(".menu-item")];
    clickItem(menu, items[items.length - 1]);
    expect(start).toHaveBeenLastCalledWith(task.id, "agent-9");
    const again = openPicker();
    expectInside(again);
    clickItem(again, again.querySelector<HTMLElement>(".menu-item")!);
    expect(start).toHaveBeenLastCalledWith(task.id, "reviewer-a");
  });

  it("caps the menu to the room it has, scrolling the list", () => {
    vi.spyOn(api, "startReview").mockResolvedValue();
    // A short window: neither side fits all ten reviewers.
    renderPanel(many, "done", null);
    document.querySelector<HTMLElement>(".main")!.style.height = "300px";
    const menu = openPicker();
    expectInside(menu);
    const list = menu.querySelector<HTMLElement>(".menu-list")!;
    expect(list.scrollHeight).toBeGreaterThan(list.clientHeight);
    const items = [...menu.querySelectorAll<HTMLElement>(".menu-item")];
    clickItem(menu, items[items.length - 1]);
  });

  it("says a round compared with another base is not about the current change", () => {
    const moved = { ...task, base: "release", review: { ...task.review!, staleBase: "main" } } as Task;
    renderPanel(many, "done", null, moved);
    const note = document.querySelector(".review-note.is-warning")!;
    expect(note.textContent).toContain("main");
  });

  it("says no agent can review once the check found none", () => {
    renderPanel([], "done", null);
    const menu = openPicker();
    const note = menu.querySelector<HTMLElement>(".review-note");
    expect(note?.textContent).toBe("No agent can review yet. Install one, or turn its plugin on in Settings → Plugins.");
    expect(reachable(note!)).toBe(true);
  });

  it("doesn't ask to install a reviewer while the check is still running, or when it failed", () => {
    renderPanel([], "checking", null, { ...task, review: null } as Task);
    expect(document.querySelector(".review-body")?.textContent).toBe("Checking which agents can review…");
    act(() => root?.unmount());
    document.body.innerHTML = "";
    renderPanel([], "checking", null);
    expect(openPicker().querySelector(".review-note")?.textContent).toBe("Checking which agents can review…");
    act(() => root?.unmount());
    document.body.innerHTML = "";
    renderPanel([], "failed", null);
    expect(openPicker().querySelector(".review-note")?.textContent).toBe(
      "Couldn't check which agents are installed. Restart Duolo to check again.",
    );
  });
});

const open = (id: number, severity: string, text: string, blocking = severity === "critical") => ({
  id,
  severity,
  location: null,
  text,
  reply: null,
  decision: null,
  open: true,
  sent: false,
  blocking,
});

/** A round with one finding of each priority, none handled yet. */
const toFix = (verdict: string) =>
  ({
    ...task,
    review: {
      ...task.review!,
      verdict,
      findings: [open(1, "critical", "Charges twice"), open(2, "suggestion", "A rare case"), open(3, "style", "Naming")],
    },
  }) as unknown as Task;

const namedButton = (name: string) =>
  [...document.querySelectorAll<HTMLButtonElement>(".review-panel button")].find((b) => b.textContent === name)!;

const sendButton = () =>
  [...document.querySelectorAll<HTMLButtonElement>(".review-foot .btn-split > .btn")][0];

describe("Sending findings", () => {
  it("sends P0 by default and the rest when ticked, with P2 folded away", () => {
    const send = vi.spyOn(api, "sendFindings").mockResolvedValue();
    renderPanel(many, "done", null, toFix("issues"));
    expect(sendButton().textContent).toBe("Send 1 to Writer");
    expect(document.body.textContent).not.toContain("Naming");
    act(() => namedButton("Optional (1)").click());
    expect(document.body.textContent).toContain("Naming");
    const picks = [...document.querySelectorAll<HTMLInputElement>(".finding-pick")];
    expect(picks.map((p) => p.checked)).toEqual([true, false, false]);
    act(() => picks[1].click());
    expect(sendButton().textContent).toBe("Send 2 to Writer");
    act(() => sendButton().click());
    expect(send).toHaveBeenLastCalledWith(task.id, 1, [1, 2], undefined);
  });

  it("ticks everything at once, showing the optional ones it ticks, and unticks it again", () => {
    renderPanel(many, "done", null, toFix("issues"));
    act(() => namedButton("Select all").click());
    expect([...document.querySelectorAll<HTMLInputElement>(".finding-pick")].map((p) => p.checked)).toEqual([true, true, true]);
    expect(document.body.textContent).toContain("Naming");
    expect(sendButton().textContent).toBe("Send 3 to Writer");
    // Folding them away again works while they are ticked, and unticking doesn't fold them.
    act(() => namedButton("Optional (1)").click());
    expect(document.body.textContent).not.toContain("Naming");
    act(() => namedButton("Optional (1)").click());
    act(() => [...document.querySelectorAll<HTMLInputElement>(".finding-pick")][2].click());
    expect(document.body.textContent).toContain("Naming");
    act(() => namedButton("Select all").click());
    act(() => namedButton("Deselect all").click());
    expect(sendButton().disabled).toBe(true);
    expect(namedButton("Select all")).toBeDefined();
  });

  it("puts what the writer declined first, and folds away what is settled", () => {
    const decide = vi.spyOn(api, "decideFinding").mockResolvedValue();
    const mixed = toFix("issues") as unknown as { review: { findings: unknown[] } };
    mixed.review.findings = [
      open(1, "critical", "Charges twice"),
      { ...open(2, "suggestion", "A rare case"), reply: { fixed: false, note: "Can't happen", at: 1 } },
      { ...open(3, "suggestion", "Already fixed"), reply: { fixed: true, note: "Capped", at: 1 }, open: false },
    ];
    renderPanel(many, "done", null, mixed as unknown as Task);
    expect([...document.querySelectorAll(".finding-text")].map((f) => f.textContent)).toEqual(["A rare case", "Charges twice"]);
    expect(document.querySelector(".finding-note")?.textContent).toBe("Writer isn’t changing it: Can't happen");
    act(() => namedButton("Handled (1)").click());
    expect(document.body.textContent).toContain("Already fixed");
    act(() => namedButton("Leave It").click());
    expect(decide).toHaveBeenCalledWith(task.id, 2, "accepted");
  });

  it("says a review passed that only has optional findings, with nothing to fix", () => {
    const passed = toFix("pass") as unknown as { review: { findings: unknown[] } };
    passed.review.findings = [open(1, "style", "Naming"), open(2, "style", "Wording")];
    renderPanel(many, "done", null, passed as unknown as Task);
    expect(document.querySelector(".review-passed")?.textContent).toBe("Passed");
    expect(document.querySelector(".finding-group")).toBeNull();
    act(() => namedButton("Select all").click());
    expect(sendButton().textContent).toBe("Send 2 to Writer");
  });

  it("still shows an earlier round in full", () => {
    const earlier = { ...task.review!, round: 1, finishedAt: 1, output: "Everything it wrote" };
    renderPanel(many, "done", null, { ...toFix("issues"), earlierReviews: [earlier] } as unknown as Task);
    act(() => namedButton("Earlier rounds (1)").click());
    act(() => [...document.querySelectorAll<HTMLButtonElement>(".is-earlier button")][0].click());
    expect(document.querySelector(".is-earlier")?.textContent).toContain("Everything it wrote");
  });

  it("hands them to another agent, which takes the task over", () => {
    const send = vi.spyOn(api, "sendFindings").mockResolvedValue();
    renderPanel(many, "done", null, toFix("issues"));
    act(() => document.querySelectorAll<HTMLButtonElement>(".review-foot .btn-split > .btn")[1].click());
    const menu = document.querySelector<HTMLElement>(".review-foot .dropdown")!;
    clickItem(menu, [...menu.querySelectorAll<HTMLElement>(".menu-item")].pop()!);
    expect(sendButton().textContent).toBe("Send 1 to Reviewer 10");
    act(() => sendButton().click());
    expect(send).toHaveBeenLastCalledWith(task.id, 1, [1], "agent-9");
  });

  it("sends an unverified possible blocker by default too, to be checked", () => {
    const send = vi.spyOn(api, "sendFindings").mockResolvedValue();
    const unverified = toFix("issues") as unknown as { review: { findings: unknown[] } };
    unverified.review.findings = [open(1, "suggestion", "unverified: may not build", true), open(2, "suggestion", "A rare case")];
    renderPanel(many, "done", null, unverified as unknown as Task);
    expect([...document.querySelectorAll<HTMLInputElement>(".finding-pick")].map((p) => p.checked)).toEqual([true, false]);
    act(() => sendButton().click());
    expect(send).toHaveBeenLastCalledWith(task.id, 1, [1], undefined);
  });

  it("picks nothing when the approach needs rethinking, and says so", () => {
    renderPanel(many, "done", null, toFix("rework"));
    expect(document.querySelector(".review-note.is-warning")?.textContent).toContain("approach itself needs rethinking");
    expect(sendButton().disabled).toBe(true);
    expect(sendButton().textContent).toBe("Send 0 to Writer");
  });

  it("shows queued findings as waiting to send and prevents sending them twice", () => {
    const queued = toFix("issues") as unknown as { review: { findings: Array<Record<string, unknown>> } };
    queued.review.findings = [{ ...open(1, "critical", "Charges twice"), queued: true }];
    renderPanel(many, "done", null, queued as unknown as Task);
    expect(document.querySelector(".finding-note")?.textContent).toBe("Queued to send");
    expect(document.querySelector(".finding-pick")).toBeNull();
    expect(sendButton()).toBeUndefined();
  });
});

describe("QueuedMessagesBar", () => {
  it("says how many wait and cancels them; a draft in the input box offers no send-now", async () => {
    const clear = vi.spyOn(api, "clearQueued").mockResolvedValue();
    const host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
    const agent = { ...task.agents[0], queuedMessages: 2, inputHeld: true };
    act(() => root!.render(<QueuedMessagesBar task={task.id} agent={agent} onError={() => {}} />));
    expect(host.textContent).toContain("2 queued");
    expect(host.textContent).toContain("once the agent is ready");
    expect([...host.querySelectorAll("button")].map((b) => b.textContent)).toEqual([""]);
    const cancel = host.querySelector<HTMLButtonElement>("button[aria-label='Cancel queued messages']")!;
    await act(async () => cancel.click());
    expect(clear).toHaveBeenCalledWith({ task: task.id, agent: task.agents[0].id });
  });
});

describe("Self-review and independent review", () => {
  const writer = reviewer("writer-agent", "Writer");
  const other = reviewer("reviewer-a", "Other");
  const first = { ...task, canSelfReview: true, review: null };

  it("starts the native pass on the current writer without changing the independent reviewer", () => {
    const native = vi.spyOn(api, "startSelfReview").mockResolvedValue();
    const start = vi.spyOn(api, "startReview").mockResolvedValue();
    renderPanel([writer, other], "done", null, first);
    const button = document.querySelector<HTMLButtonElement>(".review-self button")!;
    expect(button.textContent).toContain("Writer");
    act(() => button.click());
    expect(native).toHaveBeenCalledWith(task.id, task.agents[0].id);
    expect(start).not.toHaveBeenCalled();
  });

  /** The agents' names, without the letter that stands for a missing icon. */
  const names = (items: Iterable<HTMLElement>) =>
    [...items].map((item) => [writer, other].find((a) => item.textContent!.endsWith(a.name))?.name);
  const listed = () => [...document.querySelectorAll<HTMLButtonElement>(".review-body .menu-list:not(.review-self) .menu-item")];

  it.each([true, false])("can go straight to another reviewer (native support %s)", (canSelfReview) => {
    const start = vi.spyOn(api, "startReview").mockResolvedValue();
    renderPanel([writer, other, { ...other, id: "other-writer", reviews: false }], "done", null, { ...first, canSelfReview });
    expect(!!document.querySelector(".review-self")).toBe(canSelfReview);
    // The writer is listed once: as its self-review, or as a reviewer like the others, after them.
    const choices = listed();
    expect(names(choices)).toEqual(canSelfReview ? ["Other"] : ["Other", "Writer"]);
    expect(reachable(choices[0])).toBe(true);
    act(() => choices[0].click());
    expect(start).toHaveBeenCalledWith(task.id, other.id);
  });

  it("offers the writer first when it is the task's reviewer", () => {
    const start = vi.spyOn(api, "startReview").mockResolvedValue();
    const shown = { ...first, canSelfReview: false, reviewer: { kind: writer.id, name: writer.name } };
    renderPanel([other, writer], "done", null, shown);
    const choices = listed();
    expect(names(choices)).toEqual(["Writer", "Other"]);
    act(() => choices[0].click());
    expect(start).toHaveBeenCalledWith(task.id, writer.id);
  });

  it("doesn't say no agent can review while the writer's self-review is offered", () => {
    renderPanel([writer], "done", null, first);
    expect(document.querySelector(".review-self")).not.toBeNull();
    expect(listed()).toHaveLength(0);
    expect(document.querySelector(".review-note")).toBeNull();
  });

  it("starts the full review after a self-review with nothing to fix, not the self-review again", () => {
    const review = { ...task.review!, selfReview: true, verdict: "pass" as const, findings: [], reviewer: { kind: writer.id, name: writer.name } };
    renderPanel([writer, other], "done", null, { ...task, canSelfReview: true, review });
    expect(document.querySelector(".review-foot")?.textContent).toBe("Start Review");
  });

  it("lets the writer check the fixes after its self-review when no other agent is there", () => {
    const start = vi.spyOn(api, "startReview").mockResolvedValue();
    const review = { ...task.review!, selfReview: true, reviewer: { kind: writer.id, name: writer.name } };
    renderPanel([writer], "done", null, { ...task, canSelfReview: true, review });
    const menu = openPicker();
    clickItem(menu, menu.querySelector<HTMLElement>(".menu-item")!);
    expect(start).toHaveBeenCalledWith(task.id, writer.id);
  });

  it("waits for the user after fixes and offers another reviewer before the writer", () => {
    const start = vi.spyOn(api, "startReview").mockResolvedValue();
    const review = { ...task.review!, selfReview: true, reviewer: { kind: writer.id, name: writer.name } };
    renderPanel([writer, other], "done", null, { ...task, review });
    expect(document.querySelector(".review-line")?.textContent).toContain(writer.name);
    expect(start).not.toHaveBeenCalled();
    act(() => document.querySelector<HTMLButtonElement>(".review-foot .btn")!.click());
    const menu = document.querySelector<HTMLElement>(".review-foot .dropdown")!;
    const choices = menu.querySelectorAll<HTMLElement>(".menu-item");
    expect(names(choices)).toEqual(["Other", "Writer"]);
    clickItem(menu, choices[0]);
    expect(start).toHaveBeenCalledWith(task.id, other.id);
  });
});
