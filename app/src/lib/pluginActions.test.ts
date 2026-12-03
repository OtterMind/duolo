import { describe, expect, it } from "vitest";

import { actionId, clickable, IDLE, isPluginId, reduce, statusOf, type ActionStatuses } from "./pluginActions";

const ID = "plugin:acme.editor:open";

describe("plugin action state", () => {
  it("names actions like the host does", () => {
    expect(actionId("acme.editor", "open")).toBe(ID);
    expect(isPluginId(ID)).toBe(true);
    expect(isPluginId("changes")).toBe(false);
  });

  it("is idle until something happens", () => {
    expect(statusOf({}, 1, ID)).toEqual(IDLE);
    expect(clickable(IDLE)).toBe(true);
  });

  it("runs, finishes and fails per task", () => {
    let s: ActionStatuses = reduce({}, { type: "run", task: 1, id: ID });
    expect(statusOf(s, 1, ID).running).toBe(true);
    expect(clickable(statusOf(s, 1, ID))).toBe(false);
    expect(statusOf(s, 2, ID)).toEqual(IDLE);

    s = reduce(s, { type: "failed", task: 1, id: ID, error: "The plugin did not work" });
    expect(statusOf(s, 1, ID)).toEqual({ ...IDLE, error: "The plugin did not work" });
    expect(clickable(statusOf(s, 1, ID))).toBe(true);

    // Running again clears the error; finishing leaves nothing behind.
    s = reduce(s, { type: "run", task: 1, id: ID });
    expect(statusOf(s, 1, ID).error).toBeNull();
    s = reduce(s, { type: "done", task: 1, id: ID });
    expect(s).toEqual({});
  });

  it("takes badge and busy from the host's events", () => {
    const state = { plugin: "acme.editor", task: 3, action: "open", badge: "2", busy: true };
    let s = reduce({}, { type: "state", state });
    expect(statusOf(s, 3, ID)).toEqual({ ...IDLE, badge: "2", busy: true });
    expect(clickable(statusOf(s, 3, ID))).toBe(false);
    // A run that ends does not clear what the plugin set.
    s = reduce(reduce(s, { type: "run", task: 3, id: ID }), { type: "done", task: 3, id: ID });
    expect(statusOf(s, 3, ID).badge).toBe("2");
    s = reduce(s, { type: "state", state: { ...state, badge: null, busy: false } });
    expect(s).toEqual({});
  });

  it("forgets buttons of plugins that are gone", () => {
    let s = reduce({}, { type: "state", state: { plugin: "acme.editor", task: 1, action: "open", badge: "1", busy: false } });
    s = reduce(s, { type: "state", state: { plugin: "acme.other", task: 1, action: "x", badge: "1", busy: false } });
    s = reduce(s, { type: "plugins", ids: [ID] });
    expect(statusOf(s, 1, ID).badge).toBe("1");
    expect(statusOf(s, 1, "plugin:acme.other:x")).toEqual(IDLE);
  });
});
