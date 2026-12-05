import { describe, expect, it } from "vitest";

import type { Draft, Task } from "./api";
import { activity } from "./plans";

const task = (last: string, draft: Draft | null = null) =>
  ({ last, agents: [{ role: "writer", draft }] }) as unknown as Task;

describe("activity", () => {
  it("prefers the tool in use, then what is being written, then the last thing said", () => {
    expect(activity(task("Done.", { text: "", thinking: false, tool: "Edit", target: "src/login.ts" }))).toBe("Edit src/login.ts");
    expect(activity(task("Done.", { text: "Writing the migration\nmore", thinking: false, tool: null, target: null }))).toBe(
      "Writing the migration",
    );
    expect(activity(task("  First line\nsecond"))).toBe("First line");
    expect(activity(task(""))).toBe("");
  });

  it("keeps it to one short line", () => {
    const line = activity(task("x".repeat(200)));
    expect([...line].length).toBe(90);
    expect(line.endsWith("…")).toBe(true);
  });
});
