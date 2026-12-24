import { expect, it } from "vitest";
import { documentLine, documentPath, printedDocuments } from "./documentLinks";

it("decodes local paths once and strips editor locations", () => {
  for (const [link, path] of [
    ["file:///tmp/iOS%20preview.png", "/tmp/iOS preview.png"],
    ["file://localhost/tmp/image%2520x.jpg", "/tmp/image%20x.jpg"],
    ["file:///C:/Users/me/preview.html", "C:/Users/me/preview.html"],
    ["C:%5Ctemp%5Cimage.png", "C:\\temp\\image.png"],
    ["../docs/setup.md#L30-L32", "../docs/setup.md"],
    ["./src/view.ts:42:5", "./src/view.ts"],
    ["~/preview.html?version=1", "~/preview.html"],
    ["README.md", "README.md"],
  ]) expect(documentPath(link)).toBe(path);
});

it("reads the line a link points at", () => {
  for (const [link, line] of [
    ["./src/view.ts:42:5", 42], ["src/view.ts:7", 7], ["../docs/setup.md#L30-L32", 30], ["a.rs#L9C2", 9],
    ["README.md", undefined], ["C:\\work\\a.png", undefined], ["a.md#start", undefined],
  ] as const) expect(documentLine(link), link).toBe(line);
  expect(printedDocuments("at src/Main.java:42:5, main.rs:7 and package.json, src/a.ts#L9").map(({ path, line }) => [path, line])).toEqual([
    ["src/Main.java", 42], ["main.rs", 7], ["package.json", undefined], ["src/a.ts", 9],
  ]);
  expect(printedDocuments("Node.js console.log example.com:8080 server.js:3").map(({ path }) => path)).toEqual(["server.js"]);
});

it("keeps schemes, shares, invalid escapes and control characters out of file requests", () => {
  for (const href of [
    "https://example.com/x.png", "javascript:alert(1)", "data:image/png;base64,123", "ssh://host",
    "file://server/file.md", "file:////server/path", "//server/x.txt", "\\\\server\\share", "%2F%2Fserver/a",
    "file://localhost/%5Cshare", "%00foo", "%xx", "#section", "mailto:a@b.com", "c:relative",
  ]) expect(documentPath(href), href).toBeNull();
});

it("matches complete printed labels and file paths without taking over web URLs", () => {
  const line = "See [iOS preview](/tmp/screen.png) and ./docs/start.md:23. file:///tmp/a%20b.html C:\\work\\file.png";
  expect(printedDocuments(line).map(({ start, end }) => line.slice(start, end + 1))).toEqual([
    "[iOS preview](/tmp/screen.png)", "./docs/start.md:23", "file:///tmp/a%20b.html", "C:\\work\\file.png",
  ]);
  expect(printedDocuments("see https://example.com/file.html [site](https://host/path.md) //host/path.md")).toEqual([]);
});

it("keeps literal terminal paths distinct from encoded links", () => {
  for (const [text, path] of [
    ["film.mp4", "film.mp4"],
    ["/tmp/issue#42.png", "/tmp/issue#42.png"],
    ["/tmp/100%.png", "/tmp/100%.png"],
    ["/tmp/preview%20one.png", "/tmp/preview%20one.png"],
    ['See "/tmp/iOS Preview.png" now', "/tmp/iOS Preview.png"],
    ["/tmp/iOS Preview.png", "/tmp/iOS Preview.png"],
    ["Preview: /tmp/iOS Preview.png now", "/tmp/iOS Preview.png"],
    ["/tmp/iOS\\ Preview.png", "/tmp/iOS Preview.png"],
    ["/tmp/sample(1).png", "/tmp/sample(1).png"],
    ["[Preview](/tmp/sample(1).png)", "/tmp/sample(1).png"],
    ["[Preview](file:///tmp/a%23b.png)", "/tmp/a#b.png"],
    ["file:///tmp/image%20one.png", "/tmp/image one.png"],
  ]) expect(printedDocuments(text).map((link) => link.path), text).toEqual([path]);
});

it("preserves Windows separators while decoding shell escapes in Unix paths", () => {
  for (const path of [String.raw`C:\work\(archive)\preview.png`, String.raw`d:\work\#1\image.png`]) {
    expect(printedDocuments(path)).toEqual([{start: 0, end: path.length - 1, path}]);
  }
  expect(printedDocuments(String.raw`/tmp/\(archive\)/\#1/image.png`)[0].path).toBe("/tmp/(archive)/#1/image.png");
});

it("keeps the whole Markdown link clickable but excludes optional titles from paths", () => {
  for (const [link, path] of [
    ['[Preview](./img.png "Preview image")', "./img.png"],
    ["![Preview](<./two words.png> 'Image')", "./two words.png"],
    ['[Preview]( ./img.png "Preview ) image" )', "./img.png"],
    ["[Preview](./sample(1).png (Title))", "./sample(1).png"],
    ["[Preview](<./sample (1).png>)", "./sample (1).png"],
    ['[Preview](<./img%20one.png> "Image (1)")', "./img one.png"],
  ]) expect(printedDocuments(link), link).toEqual([{start: 0, end: link.length - 1, path}]);
});
