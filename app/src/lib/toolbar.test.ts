import { describe, expect, it } from "vitest";

import {
  adjustable,
  arrange,
  BUILTIN as CORE,
  defaultOrder,
  isPluginEntry,
  move,
  NO_PREFS,
  overflowIds,
  pluginEntries,
  pluginMenu,
  registered as fromHost,
  toggleHidden,
  visible,
  type ToolbarEntry,
  type ToolbarPrefs,
} from "./toolbar";
import type { TaskAction } from "./api";
import { When, type WhenContext } from "./when";

/** Native panel actions as returned by the host. The Rust tests verify the bundled manifests. */
const nativeActions: TaskAction[] = [
  { id: "database", group: "agent", order: 30, when: "task.grants > 0", native: "database" },
].map(({ id, group, order, when, native }) => ({
  id, plugin: `duolo.${native}`, action: id, pluginName: native,
  title: id, group: group as TaskAction["group"], order, when, icon: null, iconSvg: null, menu: false, command: "",
  panel: { id: native, native: native as NonNullable<TaskAction["panel"]>["native"], title: native, blocks: [] },
}));
const registered = (actions: TaskAction[]) => fromHost([...nativeActions, ...actions]);
const BUILTIN = registered([]);

/** A writer agent in a terminal, in a git task, shown on its own (not split). */
const NORMAL: WhenContext = {
  "task.inPlace": false,
  "task.isBot": false,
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

  it("keeps the bot controls separate from handoff", () => {
    const everything = { ...NORMAL, "task.isBot": true, "view.inPane": true };
    expect(ids(visible(BUILTIN, everything, NO_PREFS, { "duolo.database": 2 }))).toEqual([
      "bot.home",
      "bot.new",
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

  it("lets users hide review and handoff independently, including in-place tasks", () => {
    expect(shown({}, toggleHidden(NO_PREFS, "review"))).toContain("handoff");
    expect(shown({}, toggleHidden(NO_PREFS, "handoff"))).toContain("review");
    expect(shown({ "task.inPlace": true })).toContain("handoff");
  });

  it("shows the controls available for the current task", () => {
    expect(shown({})).toEqual(["agent.permission", "agent.surface", "handoff", "review", "changes", "layout.split", "shell"]);
    // Bot buttons only on the bot; the database button only with databases.
    expect(shown({ "task.isBot": true })).toContain("bot.archive");
    // `task.grants` counts what the task may use of the button's own plugin.
    expect(ids(visible(BUILTIN, NORMAL, NO_PREFS, { "duolo.database": 1 }))).toContain("database");
    expect(ids(visible(BUILTIN, NORMAL, NO_PREFS, { "acme.other": 1 }))).not.toContain("database");
    // The permission menu is for a writer in a terminal that is not a shell.
    expect(shown({ "agent.surface": "chat" })).not.toContain("agent.permission");
    // The bot's side panel toggle, in chat and in a terminal.
    expect(shown({ "task.isBot": true, "agent.surface": "chat" })[0]).toBe("bot.home");
    expect(shown({ "task.isBot": true })[0]).toBe("bot.home");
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
      "handoff",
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
      "handoff",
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
    expect(shown({}, prefs)).toEqual(["agent.permission", "agent.surface", "handoff", "review", "layout.split"]);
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

describe("plugin buttons", () => {
  /** What the host sends for one plugin action (`task_actions` from crates/duolo-plugin-host/src/actions.rs). */
  const action = (id: string, change: Partial<TaskAction> = {}): TaskAction => ({
    id: `plugin:acme.editor:${id}`,
    plugin: "acme.editor",
    pluginName: "Editor",
    action: id,
    command: "open",
    title: "Open in editor",
    icon: "code",
    iconSvg: null,
    when: null,
    group: "view",
    order: 100,
    menu: false,
    ...change,
  });
  const OPEN = "plugin:acme.editor:open";
  const TESTS = "plugin:acme.editor:tests";

  it("join the built-ins as entries, menu items aside", () => {
    const actions = [action("open"), action("tests", { group: "git", order: 15 }), action("menu", { menu: true })];
    const entries = registered(actions);
    expect(entries.slice(0, BUILTIN.length)).toEqual(BUILTIN);
    expect(ids(pluginEntries(actions))).toEqual([OPEN, TESTS]);
    expect(entries.filter(isPluginEntry).filter((e) => e.action.plugin === "acme.editor").map((e) => e.action.command)).toEqual(["open", "open"]);
    expect(CORE.some(isPluginEntry)).toBe(false);
    expect(ids(visible(entries, NORMAL, NO_PREFS))).toEqual([
      "agent.permission",
      "agent.surface",
      "handoff",
      "review",
      TESTS,
      "changes",
      "layout.split",
      "shell",
      OPEN,
    ]);
  });

  it("never take Duolo's layout group", () => {
    const sneaky = action("open", { group: "layout" as TaskAction["group"] });
    expect(pluginEntries([sneaky])).toEqual([]);
  });

  it("show only when their condition holds", () => {
    const entries = registered([action("open", { when: "!task.inPlace && agent.kind == 'toy'" })]);
    expect(ids(visible(entries, NORMAL, NO_PREFS))).toContain(OPEN);
    expect(ids(visible(entries, { ...NORMAL, "task.inPlace": true }, NO_PREFS))).not.toContain(OPEN);
    expect(ids(visible(entries, { ...NORMAL, "agent.kind": "other" }, NO_PREFS))).not.toContain(OPEN);
  });

  it("are hidden and moved like built-in buttons", () => {
    const entries = registered([action("open")]);
    expect(ids(visible(entries, NORMAL, { hidden: [OPEN], order: [] }))).not.toContain(OPEN);
    const prefs = { hidden: [], order: [OPEN, "changes"] };
    expect(ids(adjustable(entries, prefs)).slice(0, 2)).toEqual([OPEN, "changes"]);
    const moved = move(entries, NO_PREFS, OPEN, -1);
    const movable = ids(adjustable(entries, moved));
    expect(movable.indexOf(OPEN)).toBe(movable.indexOf("shell") - 1);
  });

  it("leave saved preferences alone while their plugin is gone", () => {
    const prefs = { hidden: [OPEN], order: [OPEN, "shell"] };
    // The plugin is off: its id matches nothing, the rest of the order still applies.
    expect(ids(adjustable(registered([]), prefs))[0]).toBe("shell");
    const moved = move(registered([]), prefs, "shell", 1);
    expect(moved.hidden).toEqual([OPEN]);
    expect(moved.order).toContain(OPEN);
    // Back on: still hidden.
    expect(ids(visible(registered([action("open")]), NORMAL, moved))).not.toContain(OPEN);
  });

  it("put menu items whose condition holds into the More menu", () => {
    const actions = [
      action("open"),
      action("always", { menu: true, icon: null }),
      action("git-only", { menu: true, when: "!task.inPlace" }),
      action("broken", { menu: true, when: "task.nope" }),
    ];
    expect(pluginMenu(actions, NORMAL).map((a) => a.action)).toEqual(["always", "git-only"]);
    expect(pluginMenu(actions, { ...NORMAL, "task.inPlace": true }).map((a) => a.action)).toEqual(["always"]);
  });
});

it("keeps fixed layout controls and restores every action on expansion", () => {
  const items = ["one", "two", "zoom", "three"].map((id) => ({ id, fixed: id === "zoom", width: 24 }));
  expect(overflowIds(items, 62, 6)).toEqual(["two", "three"]);
  expect(overflowIds(items, 120, 6)).toEqual([]);
});
