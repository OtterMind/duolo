import { describe, expect, it } from "vitest";
import { describeError, parseStack } from "./errorReport";

const MAC = "tauri://localhost";
const WINDOWS = "http://tauri.localhost";

const failed = (name: string, message: string, stack: string) => Object.assign(new Error(message), { name, stack });

describe("parseStack", () => {
  it("reads WebKit's stacks", () => {
    const stack = `save@${MAC}/assets/index-a1.js:12:34\n@${MAC}/assets/index-a1.js:5:6\nforEach@[native code]\nglobal code@${MAC}/assets/index-a1.js:1:2`;
    expect(parseStack(stack, MAC)).toEqual([
      { name: "save", file: "index-a1.js", line: 12, column: 34 },
      { file: "index-a1.js", line: 5, column: 6 },
      { name: "global code", file: "index-a1.js", line: 1, column: 2 },
    ]);
  });

  it("reads Chromium's stacks", () => {
    const stack = `    at async Store.save (${WINDOWS}/assets/index-a1.js:12:34)\n    at ${WINDOWS}/assets/index-a1.js?t=1:5:6\n    at div`;
    expect(parseStack(stack, WINDOWS)).toEqual([
      { name: "Store.save", file: "index-a1.js", line: 12, column: 34 },
      { file: "index-a1.js", line: 5, column: 6 },
    ]);
  });

  it("leaves out scripts that aren't Duolo's", () => {
    expect(parseStack("run@file:///home/someone/secret.js:1:2\nrun@https://example.com/x.js:1:2", MAC)).toEqual([]);
  });
});

describe("describeError", () => {
  it("never holds the error's text", () => {
    const message = `"token=abc" in /home/someone/repo is not valid JSON\n    at secret (${WINDOWS}/assets/leak.js:1:1)`;
    const error = failed("SyntaxError", message, `SyntaxError: ${message}\n    at parse (${WINDOWS}/assets/index-a1.js:3:4)`);
    expect(describeError("uncaught", error, "", WINDOWS)).toEqual({
      source: "uncaught",
      name: "SyntaxError",
      frames: [{ name: "parse", file: "index-a1.js", line: 3, column: 4 }],
      components: [],
    });
  });

  it("doesn't take a name that isn't one", () => {
    expect(describeError("pane", failed("/home/someone: failed", "", ""), "", MAC)?.name).toBe("Error");
  });

  it("skips what isn't an Error", () => {
    expect(describeError("unhandled", { message: "git failed in /home/someone" }, "", MAC)).toBeNull();
    expect(describeError("unhandled", "failed", "", MAC)).toBeNull();
  });
});
