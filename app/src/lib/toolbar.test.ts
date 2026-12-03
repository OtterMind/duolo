import { describe, expect, it } from "vitest";

import {
  adjustable,
  arrange,
  BUILTIN,
  defaultOrder,
  move,
  NO_PREFS,
  toggleHidden,
  visible,
  type ToolbarEntry,
  type ToolbarPrefs,
} from "./toolbar";
import { When, type WhenContext } from "./when";

/** A writer agent in a terminal, in a git task, shown on its own (not split). */
const NORMAL: WhenContext = {
  "task.inPlace": false,
  "task.isBot": false,
  "task.databases": 0,
  "agent.kind": "toy",
  "agent.surface": "terminal",
  "agent.role": "writer",
  "agent.chat": true,
  "agent.isShell": false,
  "view.inPane": false,
  "view.canSplit": true,
};

const ids = (entries: ToolbarEntry[]) => entries.map((e) => e.id);
const shown = (context: WhenContext, prefs: ToolbarPrefs = NO_PREFS) => ids(visible(BUILTIN, { ...NORMAL, ...context }, prefs));

describe("built-in toolbar buttons", () => {
  it("every condition is a valid when expression", () => {
    for (const entry of BUILTIN) if (entry.when) expect(() => When.parse(entry.when!)).not.toThrow();
  });

  it("keep the order they had before the toolbar became a slot", () => {
    const everything = { ...NORMAL, "task.isBot": true, "task.databases": 2, "view.inPane": true };
    expect(ids(visible(BUILTIN, everything, NO_PREFS))).toEqual([
      "bot.history",
      "bot.archive",
      "database",
      "agent.permission",
      "agent.surface",
      "review",
      "changes",
      "layout.split",
      "shell",
      "layout.zoom",
      "layout.unsplit",
    ]);
  });

  it("show under the same conditions as before", () => {
    expect(shown({})).toEqual(["agent.permission", "agent.surface", "review", "changes", "layout.split", "shell"]);
    // Bot buttons only on the bot; the database button only with databases.
    expect(shown({ "task.isBot": true })).toContain("bot.archive");
    expect(shown({ "task.databases": 1 })).toContain("database");
    // The permission menu is for a writer in a terminal that is not a shell.
    expect(shown({ "agent.surface": "chat" })).not.toContain("agent.permission");
    expect(shown({ "agent.role": "reviewer" })).not.toContain("agent.permission");
    expect(shown({ "agent.isShell": true })).not.toContain("agent.permission");
    // Terminal / chat switching needs an agent that can chat.
    expect(shown({ "agent.chat": false })).not.toContain("agent.surface");
    // No git, no review or changes.
    expect(shown({ "task.inPlace": true })).not.toContain("review");
    expect(shown({ "task.inPlace": true })).not.toContain("changes");
    // In a split pane: no "split", but zoom and close instead.
    expect(shown({ "view.inPane": true, "view.canSplit": false })).toEqual([
      "agent.permission",
      "agent.surface",
      "review",
      "changes",
      "shell",
      "layout.zoom",
      "layout.unsplit",
    ]);
  });
});

describe("ordering", () => {
  const plugin = (id: string, group: ToolbarEntry["group"], order: number): ToolbarEntry => ({
    id,
    group,
    order,
    source: { plugin: "acme.x" },
  });

  it("sorts by group, then order, keeping registration order for ties", () => {
    const entries = [plugin("v", "view", 5), plugin("a2", "agent", 1), plugin("a1", "agent", 1), plugin("g", "git", 0)];
    expect(ids(defaultOrder(entries))).toEqual(["a2", "a1", "g", "v"]);
  });

  it("puts plugin entries among the built-ins by group and order", () => {
    const entries = [...BUILTIN, plugin("acme.tests", "git", 15)];
    expect(ids(visible(entries, NORMAL, NO_PREFS))).toEqual([
      "agent.permission",
      "agent.surface",
      "review",
      "acme.tests",
      "changes",
      "layout.split",
      "shell",
    ]);
  });

  it("hides entries whose condition does not parse", () => {
    const broken: ToolbarEntry = { ...plugin("bad", "view", 1), when: "task.nope" };
    expect(ids(visible([broken], NORMAL, NO_PREFS))).toEqual([]);
  });
});

describe("user preferences", () => {
  it("hide movable buttons but never Duolo's layout buttons", () => {
    const prefs = { hidden: ["changes", "layout.split", "shell"], order: [] };
    expect(shown({}, prefs)).toEqual(["agent.permission", "agent.surface", "review", "layout.split"]);
  });

  it("reorder movable buttons while fixed ones keep their places", () => {
    const prefs = { hidden: [], order: ["shell", "changes"] };
    const order = ids(arrange(BUILTIN, prefs));
    expect(order.slice(0, 2)).toEqual(["shell", "changes"]);
    expect(order.indexOf("layout.split")).toBe(ids(defaultOrder(BUILTIN)).indexOf("layout.split"));
    expect(order.slice(-2)).toEqual(["layout.zoom", "layout.unsplit"]);
  });

  it("ignore ids that are not registered and put new entries after the ordered ones", () => {
    const prefs = { hidden: ["gone"], order: ["gone", "changes"] };
    const entries: ToolbarEntry[] = [...BUILTIN, { id: "acme.new", group: "agent", order: 0 }];
    const movable = ids(adjustable(entries, prefs));
    expect(movable[0]).toBe("changes");
    expect(movable).not.toContain("gone");
    expect(movable.indexOf("acme.new")).toBe(1);
  });

  it("toggle hidden on and off", () => {
    const once = toggleHidden(NO_PREFS, "review");
    expect(once.hidden).toEqual(["review"]);
    expect(toggleHidden(once, "review").hidden).toEqual([]);
  });

  it("move one place at a time and stop at the edges", () => {
    const movable = ids(adjustable(BUILTIN, NO_PREFS));
    const first = movable[0];
    expect(move(BUILTIN, NO_PREFS, first, -1)).toBe(NO_PREFS);
    const moved = move(BUILTIN, NO_PREFS, first, 1);
    expect(ids(adjustable(BUILTIN, moved)).slice(0, 2)).toEqual([movable[1], first]);
    const last = movable[movable.length - 1];
    expect(move(BUILTIN, NO_PREFS, last, 1)).toBe(NO_PREFS);
    expect(move(BUILTIN, NO_PREFS, "layout.zoom", -1)).toBe(NO_PREFS);
  });

  it("keep the place of a plugin that is not installed right now", () => {
    const prefs = { hidden: [], order: ["acme.gone", "shell"] };
    const moved = move(BUILTIN, prefs, "shell", 1);
    expect(moved.order).toContain("acme.gone");
    expect(moved.order[moved.order.length - 1]).toBe("acme.gone");
  });
});
