import { describe, expect, it } from "vitest";

import fixtures from "../../../crates/duolo-plugin-api/fixtures/when.json";
import { FIELDS, When, WhenError, type WhenContext, type WhenField } from "./when";

/** Only the known fields of a fixture's context, as the Rust test does. */
function context(json: Record<string, unknown>): WhenContext {
  const out: WhenContext = {};
  for (const name of Object.keys(FIELDS) as WhenField[]) {
    const value = json[name];
    if (typeof value === "boolean" || typeof value === "number" || typeof value === "string") out[name] = value;
  }
  return out;
}

describe("when expressions (shared with when.rs)", () => {
  it.each(fixtures.eval.map((c) => [c.expr, c] as const))("evaluates %s", (_, c) => {
    expect(When.parse(c.expr).eval(context(c.context))).toBe(c.result);
  });

  it.each(fixtures.errors.map((c) => [c.expr, c] as const))("rejects %j at the same position", (_, c) => {
    let error: unknown;
    try {
      When.parse(c.expr);
    } catch (err) {
      error = err;
    }
    expect(error).toBeInstanceOf(WhenError);
    expect((error as WhenError).at).toBe(c.at);
  });
});

describe("when expressions (TypeScript only)", () => {
  it("counts offsets in characters, not UTF-16 units", () => {
    // ' 😀 ' space = = space → the unknown field starts at index 7, "character 8".
    expect(() => When.parse("'😀' == task.nope")).toThrowError(/character 8\b/);
  });

  it("rejects overly long expressions", () => {
    expect(() => When.parse(`${"!".repeat(600)}true`)).toThrowError(WhenError);
  });

  it("can be evaluated many times with different tasks", () => {
    const when = When.parse("!task.inPlace");
    expect(when.eval({ "task.inPlace": false })).toBe(true);
    expect(when.eval({ "task.inPlace": true })).toBe(false);
    expect(when.eval({})).toBe(true);
  });
});
