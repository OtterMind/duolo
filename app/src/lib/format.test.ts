import { describe, expect, it } from "vitest";
import { plainLine } from "./format";

describe("plainLine", () => {
  it("keeps the words of a Markdown summary on one line", () => {
    expect(plainLine("Batch **#36 done**, results in [the sheet](https://example.com/sheet).")).toBe(
      "Batch #36 done, results in the sheet.",
    );
    expect(plainLine("## Report\n- `npm audit`: 2 issues\n- 3 renewals\n")).toBe("Report npm audit: 2 issues 3 renewals");
    expect(plainLine("2 * 3 is 6, a_b stays")).toBe("2 * 3 is 6, a_b stays");
  });
});
