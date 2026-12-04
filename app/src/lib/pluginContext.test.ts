import { describe, expect, it, vi } from "vitest";

const { pluginCall } = vi.hoisted(() => ({ pluginCall: vi.fn(async () => null) }));
vi.mock("./api", () => ({ api: { pluginCall } }));
vi.mock("../components/AgentTerminal", () => ({ AgentTerminal: () => null }));
vi.mock("../components/Markdown", () => ({ Markdown: () => null }));
vi.mock("../components/PublishDialogs", () => ({ MergeDialog: () => null, PrDialog: () => null }));

import { panelContext } from "./pluginContext";

describe("panel context", () => {
  it("calls the backend as its plugin, with the protocol's method names", async () => {
    const ctx = panelContext("duolo.changes");
    expect(panelContext("duolo.changes")).toBe(ctx);
    await ctx.changes(3);
    await ctx.fileDiff(3, "a", "b", "src/x.rs", null);
    await ctx.sendText(3, 0, "go");
    await ctx.decideFinding(3, 2, "must_fix");
    expect(pluginCall.mock.calls).toEqual([
      ["duolo.changes", "git/changes", { task: 3 }],
      ["duolo.changes", "git/fileDiff", { task: 3, from: "a", to: "b", path: "src/x.rs", oldPath: null }],
      ["duolo.changes", "message/send", { task: 3, agent: 0, text: "go" }],
      ["duolo.changes", "review/decide", { task: 3, item: 2, decision: "must_fix" }],
    ]);
    await panelContext("duolo.terminal").openShell(5);
    expect(pluginCall).toHaveBeenLastCalledWith("duolo.terminal", "shell/open", { task: 5 });
  });
});
