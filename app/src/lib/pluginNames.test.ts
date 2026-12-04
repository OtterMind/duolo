import { beforeEach, describe, expect, it } from "vitest";

import { pluginName, rememberPluginNames, withPluginName } from "./pluginNames";

describe("plugin names in errors", () => {
  beforeEach(() => rememberPluginNames([{ id: "duolo.monitor", name: "System monitor" }]));

  it("names a known plugin and keeps the id of an unknown one", () => {
    expect(withPluginName("pluginUnavailable", { plugin: "duolo.monitor" }))
      .toEqual({ code: "pluginUnavailable", params: { plugin: "System monitor" } });
    expect(withPluginName("pluginFailed", { plugin: "acme.gone", detail: "d" }))
      .toEqual({ code: "pluginFailed", params: { plugin: "acme.gone", detail: "d" } });
  });

  it("says the host has not started when no plugin is named", () => {
    expect(withPluginName("pluginUnavailable", { plugin: "" })).toEqual({ code: "pluginHostNotReady", params: {} });
  });

  it("leaves other errors alone", () => {
    expect(withPluginName("notGitRepo", { path: "/x" })).toEqual({ code: "notGitRepo", params: { path: "/x" } });
    expect(withPluginName("gitMissing")).toEqual({ code: "gitMissing", params: undefined });
  });

  it("forgets plugins that are gone when the list is read again", () => {
    rememberPluginNames([]);
    expect(pluginName("duolo.monitor")).toBe("duolo.monitor");
  });
});
