import { beforeEach, describe, expect, it } from "vitest";

import { pluginName, rememberPluginNames, withPluginName } from "./pluginNames";

describe("plugin names in errors", () => {
  beforeEach(() => rememberPluginNames([{ id: "acme.clock", name: "Clock" }]));

  it("names a known plugin and keeps the id of an unknown one", () => {
    expect(withPluginName("pluginUnavailable", { plugin: "acme.clock" }))
      .toEqual({ code: "pluginUnavailable", params: { plugin: "Clock" } });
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
    expect(pluginName("acme.clock")).toBe("acme.clock");
  });
});
