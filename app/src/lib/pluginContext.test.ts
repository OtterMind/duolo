import { describe, expect, it, vi } from "vitest";

const { pluginCall } = vi.hoisted(() => ({ pluginCall: vi.fn(async () => null) }));
vi.mock("./api", () => ({ api: { pluginCall } }));

import { panelContext } from "./pluginContext";

describe("panel context", () => {
  it("calls the backend as its plugin, with the protocol's method names", async () => {
    const ctx = panelContext("duolo.database");
    expect(panelContext("duolo.database")).toBe(ctx);
    await ctx.command("list", { project: "shop" });
    await ctx.run("list", ["/repo", "", "false"]);
    await ctx.call("git/changes", { task: 3 });
    expect(pluginCall.mock.calls).toEqual([
      ["duolo.database", "command/run", { command: "list", args: ['{"project":"shop"}'] }],
      ["duolo.database", "command/run", { command: "list", args: ["/repo", "", "false"] }],
      ["duolo.database", "git/changes", { task: 3 }],
    ]);
  });
});
