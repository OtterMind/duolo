import { describe, expect, it } from "vitest";
import behavior from "../../../mobile/contract/behavior.json";
import { fill } from "./index";

describe("fill", () => {
  it("picks the word for the number, as the phone does", () => {
    for (const c of behavior.plurals.cases) expect(fill(c.code, c.text, { n: c.n }), `${c.code} ${c.n}`).toBe(c.expect);
  });

  it("leaves languages without plural words alone", () => {
    expect(fill("zh-CN", "{count} 个文件", { count: 1 })).toBe("1 个文件");
  });
});
