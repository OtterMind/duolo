import { afterEach, beforeAll, expect, it } from "vitest";

import { parkFocusOffInput } from "./focus";
import { isMac } from "./platform";

let input: HTMLTextAreaElement;
let reply: HTMLParagraphElement;

beforeAll(() => {
  document.body.innerHTML = `<div data-focus-home><textarea></textarea></div><p>A completed reply to copy from</p>`;
  input = document.querySelector("textarea")!;
  reply = document.querySelector("p")!;
  parkFocusOffInput();
});

afterEach(() => {
  document.getSelection()?.removeAllRanges();
  // An ordinary key ends any parking a test left behind.
  press("Escape");
});

/** Focus the input, move the pointer to the reply so the input is parked, and select part of the reply. */
function parkAndSelect() {
  input.focus();
  reply.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
  expect(document.activeElement).toBe(document.body);
  const range = document.createRange();
  range.setStart(reply.firstChild!, 2);
  range.setEnd(reply.firstChild!, 11);
  document.getSelection()!.removeAllRanges();
  document.getSelection()!.addRange(range);
}

const press = (key: string, init: KeyboardEventInit = {}) =>
  document.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, ...init }));
const mod = isMac ? { metaKey: true } : { ctrlKey: true };

it("keeps a page selection through the modifier and the copy shortcut, and gives focus back on typing", () => {
  parkAndSelect();
  press(isMac ? "Meta" : "Control", mod);
  press("c", { code: "KeyC", ...mod });
  expect(document.activeElement).toBe(document.body);
  expect(document.getSelection()!.toString()).toBe("completed");

  // The input is still parked: the next ordinary key returns focus to it.
  press("a", { code: "KeyA" });
  expect(document.activeElement).toBe(input);
});

it("keeps the selection when copying on a layout that moves C (Dvorak sends it from the I key)", () => {
  parkAndSelect();
  press(isMac ? "Meta" : "Control", mod);
  press("c", { code: "KeyI", ...mod });
  expect(document.activeElement).toBe(document.body);
  expect(document.getSelection()!.toString()).toBe("completed");
});

it("gives focus back on a modifier when nothing on the page is selected", () => {
  input.focus();
  reply.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
  expect(document.activeElement).toBe(document.body);
  press(isMac ? "Meta" : "Control", mod);
  expect(document.activeElement).toBe(input);
});
