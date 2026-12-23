import { describe, expect, it } from "vitest";
import { highlightLines, languageForPath } from "./highlight";

describe("highlight", () => {
  it("detects languages from file extensions and special names", () => {
    expect(languageForPath("app/src/components/AccountNoteBar.tsx")).toBe("code");
    expect(languageForPath("crates/duolo-app/src/main.rs")).toBe("code");
    expect(languageForPath("Cargo.toml")).toBe("config");
    expect(languageForPath("package.json")).toBe("json");
    expect(languageForPath("README.md")).toBe("md");
    expect(languageForPath("notes.txt")).toBe("plain");
  });

  it("highlights TypeScript keywords, strings, types, functions, and multi-line block comments", () => {
    const code = [
      "/**",
      " * Multi-line comment",
      " */",
      'import { useState } from "react";',
      "export function AccountNoteBar(count: number) {",
      "  return count + 1;",
      "}",
    ].join("\n");
    const lines = highlightLines(code, "AccountNoteBar.tsx");

    expect(lines[0]).toEqual([{ kind: "cmt", text: "/**" }]);
    expect(lines[1]).toEqual([{ kind: "cmt", text: " * Multi-line comment" }]);
    expect(lines[2]).toEqual([{ kind: "cmt", text: " */" }]);
    expect(lines[3]).toContainEqual({ kind: "kw", text: "import" });
    expect(lines[3]).toContainEqual({ kind: "str", text: '"react"' });
    expect(lines[4]).toContainEqual({ kind: "kw", text: "export" });
    expect(lines[4]).toContainEqual({ kind: "type", text: "AccountNoteBar" });
    expect(lines[4]).toContainEqual({ kind: "type", text: "number" });
    expect(lines[5]).toContainEqual({ kind: "num", text: "1" });
  });

  it("highlights JSON keys separately from string values", () => {
    const lines = highlightLines('{"name": "duolo", "ok": true, "n": 42}', "package.json");
    expect(lines[0]).toContainEqual({ kind: "tag", text: '"name"' });
    expect(lines[0]).toContainEqual({ kind: "str", text: '"duolo"' });
    expect(lines[0]).toContainEqual({ kind: "num", text: "true" });
    expect(lines[0]).toContainEqual({ kind: "num", text: "42" });
  });
});
