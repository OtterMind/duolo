import { expect, it } from "vitest";

it("adds the built-ins Safari 15.0 lacks without replacing ones that exist", async () => {
  const o = Object as { hasOwn?: unknown };
  const a = Array.prototype as { at?: unknown };
  const s = String.prototype as { at?: unknown };
  const c = crypto as { randomUUID?: unknown };
  const hasOwn = o.hasOwn;
  const at = a.at;
  const stringAt = s.at;
  const uuid = c.randomUUID;
  delete o.hasOwn;
  delete a.at;
  delete s.at;
  delete c.randomUUID;
  try {
    await import("./compat");
    const own = (Object as unknown as { hasOwn(o: object, k: string): boolean }).hasOwn;
    expect(own({ a: 1 }, "a")).toBe(true);
    expect(own(Object.create({ a: 1 }), "a")).toBe(false);
    // TypeScript's lib here is older than `at` (tsconfig.json), as the oldest WebKit is.
    const list = [1, 2, 3] as unknown as { at(i: number): unknown };
    expect(list.at(-1)).toBe(3);
    expect(list.at(3)).toBeUndefined();
    expect(list.at(-4)).toBeUndefined();
    expect(("abc" as unknown as { at(i: number): unknown }).at(0)).toBe("a");
    expect(crypto.randomUUID()).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  } finally {
    Object.defineProperty(Object, "hasOwn", { value: hasOwn, configurable: true, writable: true });
    Object.defineProperty(Array.prototype, "at", { value: at, configurable: true, writable: true });
    Object.defineProperty(String.prototype, "at", { value: stringAt, configurable: true, writable: true });
    Object.defineProperty(crypto, "randomUUID", { value: uuid, configurable: true, writable: true });
  }
});
