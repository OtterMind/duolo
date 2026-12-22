import { describe, expect, it } from "vitest";
import { plainLine, showSidebarState, sidebarRepoTag } from "./format";

describe("plainLine", () => {
  it("keeps the words of a Markdown summary on one line", () => {
    expect(plainLine("Batch **#36 done**, results in [the sheet](https://example.com/sheet).")).toBe(
      "Batch #36 done, results in the sheet.",
    );
    expect(plainLine("## Report\n- `npm audit`: 2 issues\n- 3 renewals\n")).toBe("Report npm audit: 2 issues 3 renewals");
    expect(plainLine("2 * 3 is 6, a_b stays")).toBe("2 * 3 is 6, a_b stays");
  });
});

describe("sidebarRepoTag", () => {
  it("shows single repo tag or multi-repo primary +N count", () => {
    expect(sidebarRepoTag({ repo: "api" })).toBe("api");
    expect(sidebarRepoTag({ repo: "" })).toBe("");
    expect(
      sidebarRepoTag({
        repo: "api",
        checkouts: [
          { name: "api", branch: "duolo/1", base: "main" },
          { name: "web", branch: "duolo/1", base: "main" },
          { name: "docs", branch: "duolo/1", base: "main" },
        ],
      }),
    ).toBe("api +2");
    expect(
      sidebarRepoTag({
        repo: "",
        checkouts: [
          { name: "api", branch: "duolo/1", base: "main" },
          { name: "web", branch: "duolo/1", base: "main" },
        ],
      }),
    ).toBe("api +1");
  });
});

describe("showSidebarState", () => {
  it("keeps real status hints for in-place and active/attention/error tasks", () => {
    expect(showSidebarState({ inPlace: true, state: "not_started" })).toBe(true);
    expect(showSidebarState({ inPlace: false, state: "needs_you" })).toBe(true);
    expect(showSidebarState({ inPlace: false, state: "crashed" })).toBe(true);
    expect(showSidebarState({ inPlace: false, state: "review_failed" })).toBe(true);
    expect(showSidebarState({ inPlace: false, state: "writing" })).toBe(true);
    expect(showSidebarState({ inPlace: false, state: "written" })).toBe(false);
    expect(showSidebarState({ inPlace: false, state: "not_started" })).toBe(false);
  });
});
