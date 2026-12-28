import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

import { api } from "./api";
import { normalizeMacImeSwitch } from "./ime";
import { disposeTask, mount, terminalFor } from "./terminals";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const textareaValueSetter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
const inputValueSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;

/** Mutates DOM value the way native WebKit editing does, bypassing React's instance property wrapper. */
function setNativeValue(el: HTMLTextAreaElement | HTMLInputElement, value: string) {
  const setter = el instanceof HTMLTextAreaElement ? textareaValueSetter : inputValueSetter;
  if (setter) setter.call(el, value);
  else el.value = value;
}

let disposeIme: (() => void) | null = null;
let root: Root | null = null;
let host: HTMLDivElement | null = null;

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  disposeIme?.();
  disposeIme = null;
  if (root) {
    act(() => root!.unmount());
    root = null;
  }
  host?.remove();
  host = null;
});

/** Replays the captured macOS WKWebView Simplified Pinyin preedit sequence at the current caret. */
function setPreedit(el: HTMLTextAreaElement | HTMLInputElement, before: string, after: string, preedit: string, key?: { key: string; code: string; keyCode: number }) {
  el.dispatchEvent(new CompositionEvent("compositionupdate", { data: preedit, bubbles: true }));
  el.dispatchEvent(new InputEvent("beforeinput", { inputType: "insertCompositionText", data: preedit, isComposing: true, bubbles: true }));
  setNativeValue(el, before + preedit + after);
  if (el.selectionEnd !== null) {
    const caret = before.length + preedit.length;
    el.setSelectionRange(caret, caret);
  }
  el.dispatchEvent(new InputEvent("input", { inputType: "insertCompositionText", data: preedit, isComposing: true, bubbles: true }));
  if (key) {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: key.key, code: key.code, keyCode: 229, isComposing: true, bubbles: true }));
    el.dispatchEvent(new KeyboardEvent("keyup", { key: key.key, code: key.code, keyCode: key.keyCode, isComposing: true, bubbles: true }));
  }
}

/** Replays WKWebView's deleteCompositionText -> insertFromComposition -> compositionend commit sequence. */
function commitComposition(el: HTMLTextAreaElement | HTMLInputElement, before: string, after: string, committed: string) {
  el.dispatchEvent(new InputEvent("beforeinput", { inputType: "deleteCompositionText", data: null, isComposing: true, bubbles: true }));
  setNativeValue(el, before + after);
  if (el.selectionEnd !== null) el.setSelectionRange(before.length, before.length);
  el.dispatchEvent(new InputEvent("input", { inputType: "deleteCompositionText", data: null, isComposing: true, bubbles: true }));
  el.dispatchEvent(new InputEvent("beforeinput", { inputType: "insertFromComposition", data: committed, isComposing: true, bubbles: true }));
  setNativeValue(el, before + committed + after);
  if (el.selectionEnd !== null) {
    const caret = before.length + committed.length;
    el.setSelectionRange(caret, caret);
  }
  el.dispatchEvent(new InputEvent("input", { inputType: "insertFromComposition", data: committed, isComposing: true, bubbles: true }));
  el.dispatchEvent(new CompositionEvent("compositionend", { data: committed, bubbles: true }));
}

it("strips Apple Pinyin syllable spaces committed on CapsLock in xterm without duplicating output", () => {
  disposeIme = normalizeMacImeSwitch();
  const ref = { task: 135, agent: 0 };
  host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 600px; height: 200px";
  const spy = vi.spyOn(api, "write").mockResolvedValue();
  const unmount = mount(ref, host);
  const { term } = terminalFor(ref)!;
  const textarea = term.textarea!;
  const sent = () => spy.mock.calls.map(([, data]) => data);
  vi.useFakeTimers();
  try {
    term.focus();
    textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
    setPreedit(textarea, "", "", "a", { key: "a", code: "KeyA", keyCode: 65 });
    setPreedit(textarea, "", "", "a g", { key: "g", code: "KeyG", keyCode: 71 });
    setPreedit(textarea, "", "", "ag y", { key: "y", code: "KeyY", keyCode: 89 });

    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
    vi.advanceTimersByTime(7);
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Unidentified", code: "Unidentified", keyCode: 0, isComposing: true, bubbles: true }));
    expect(sent()).toEqual([]);

    vi.advanceTimersByTime(90);
    commitComposition(textarea, "", "", "ag y");
    textarea.dispatchEvent(new KeyboardEvent("keyup", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: false, bubbles: true }));
    vi.advanceTimersByTime(30);

    expect(sent()).toEqual(["agy"]);
    expect(textarea.value).toBe("");
    spy.mockClear();

    // Non-empty hidden textarea prefix (e.g. "/" typed before composition, as in `/agy` + CapsLock)
    // followed immediately by a back-to-back composition before xterm's setTimeout(0) flushes.
    textarea.value = "/";
    textarea.setSelectionRange(1, 1);
    textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
    setPreedit(textarea, "/", "", "a", { key: "a", code: "KeyA", keyCode: 65 });
    setPreedit(textarea, "/", "", "a g", { key: "g", code: "KeyG", keyCode: 71 });
    setPreedit(textarea, "/", "", "ag y", { key: "y", code: "KeyY", keyCode: 89 });
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Unidentified", code: "Unidentified", keyCode: 0, isComposing: true, bubbles: true }));
    commitComposition(textarea, "/", "", "ag y");

    // Second composition starts immediately before xterm flushes the first.
    textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
    setPreedit(textarea, "/agy", "", "ni hao");
    commitComposition(textarea, "/agy", "", "\u4f60\u597d");
    vi.advanceTimersByTime(30);

    expect(sent().join("")).toBe("agy\u4f60\u597d");
    expect(textarea.value).toBe("");
  } finally {
    unmount();
    disposeTask(ref.task);
  }
});

it("strips Apple Pinyin syllable spaces committed on CapsLock in a React controlled textarea and preserves caret and surrounding text", () => {
  disposeIme = normalizeMacImeSwitch();
  host = document.body.appendChild(document.createElement("div"));
  const seenChanges: string[] = [];
  let latest = "";
  let triggerRerender: (() => void) | null = null;
  function ControlledBox() {
    const [value, setValue] = useState("hello world");
    const [, setTick] = useState(0);
    latest = value;
    triggerRerender = () => setTick((n) => n + 1);
    return (
      <textarea
        className="new-task-input"
        value={value}
        onChange={(e) => {
          seenChanges.push(e.target.value);
          setValue(e.target.value);
        }}
      />
    );
  }
  root = createRoot(host);
  act(() => root!.render(<ControlledBox />));
  const textarea = host.querySelector("textarea")!;
  textarea.focus();

  // Reproduce Test B (including a Tab keydown mid-composition) right in the middle of "hello |world",
  // with separate React commit cycles between insertFromComposition and compositionend (matching the 3ms gap in WKWebView).
  act(() => {
    textarea.setSelectionRange(6, 6);
    textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
    setPreedit(textarea, "hello ", "world", "a", { key: "a", code: "KeyA", keyCode: 65 });
    setPreedit(textarea, "hello ", "world", "a g", { key: "g", code: "KeyG", keyCode: 71 });
    setPreedit(textarea, "hello ", "world", "ag y", { key: "y", code: "KeyY", keyCode: 89 });
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", code: "Tab", keyCode: 229, isComposing: true, bubbles: true }));
    textarea.dispatchEvent(new KeyboardEvent("keyup", { key: "Tab", code: "Tab", keyCode: 9, isComposing: true, bubbles: true }));
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Unidentified", code: "Unidentified", keyCode: 0, isComposing: true, bubbles: true }));
  });
  act(() => {
    textarea.dispatchEvent(new InputEvent("beforeinput", { inputType: "deleteCompositionText", data: null, isComposing: true, bubbles: true }));
    setNativeValue(textarea, "hello world");
    textarea.setSelectionRange(6, 6);
    textarea.dispatchEvent(new InputEvent("input", { inputType: "deleteCompositionText", data: null, isComposing: true, bubbles: true }));
    textarea.dispatchEvent(new InputEvent("beforeinput", { inputType: "insertFromComposition", data: "ag y", isComposing: true, bubbles: true }));
    setNativeValue(textarea, "hello ag yworld");
    textarea.setSelectionRange(10, 10);
    textarea.dispatchEvent(new InputEvent("input", { inputType: "insertFromComposition", data: "ag y", isComposing: true, bubbles: true }));
  });
  act(() => {
    textarea.dispatchEvent(new CompositionEvent("compositionend", { data: "ag y", bubbles: true }));
  });

  expect(textarea.value).toBe("hello agyworld");
  expect(latest).toBe("hello agyworld");
  expect(seenChanges[seenChanges.length - 1]).toBe("hello agyworld");
  expect(textarea.selectionStart).toBe(9);
  expect(textarea.selectionEnd).toBe(9);

  // A subsequent React re-render must keep the normalized value rather than reverting to "hello ag yworld".
  act(() => triggerRerender?.());
  expect(textarea.value).toBe("hello agyworld");
  expect(latest).toBe("hello agyworld");
});

it("strips syllable spaces in plain text inputs and safely ignores non-selectable input types", () => {
  disposeIme = normalizeMacImeSwitch();
  host = document.body.appendChild(document.createElement("div"));
  const textInput = host.appendChild(document.createElement("input"));
  textInput.type = "text";
  textInput.focus();

  textInput.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textInput, "", "", "du o lo", { key: "o", code: "KeyO", keyCode: 79 });
  textInput.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
  commitComposition(textInput, "", "", "du o lo");
  expect(textInput.value).toBe("duolo");
  expect(textInput.selectionEnd).toBe(5);

  const emailInput = host.appendChild(document.createElement("input"));
  emailInput.type = "email";
  emailInput.focus();
  expect(() => {
    emailInput.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
    setPreedit(emailInput, "", "", "ag y", { key: "y", code: "KeyY", keyCode: 89 });
    emailInput.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
    commitComposition(emailInput, "", "", "ag y");
  }).not.toThrow();
});

it("leaves Enter commits, Chinese candidates, dictation, Space-confirmed input, and continued compositions untouched", () => {
  disposeIme = normalizeMacImeSwitch();
  host = document.body.appendChild(document.createElement("div"));
  const textarea = host.appendChild(document.createElement("textarea"));
  textarea.focus();

  // 1. Control group: Enter commit already strips spaces ("ne w" -> "new").
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textarea, "", "", "ne w", { key: "w", code: "KeyW", keyCode: 87 });
  commitComposition(textarea, "", "", "new");
  expect(textarea.value).toBe("new");

  // 2. macOS Dictation / voice composition with spaces (even if CapsLock is pressed) has no typed keydowns.
  textarea.value = "";
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textarea, "", "", "hello world");
  textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
  commitComposition(textarea, "", "", "hello world");
  expect(textarea.value).toBe("hello world");

  // 3. CapsLock that does not end composition (followed by more composition updates) must not strip later commits.
  textarea.value = "";
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textarea, "", "", "he l", { key: "l", code: "KeyL", keyCode: 76 });
  textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
  setPreedit(textarea, "", "", "hello world");
  commitComposition(textarea, "", "", "hello world");
  expect(textarea.value).toBe("hello world");

  // 4. Bare Space pressed during composition prevents stripping even if CapsLock follows.
  textarea.value = "";
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textarea, "", "", "ag y", { key: "y", code: "KeyY", keyCode: 89 });
  textarea.dispatchEvent(new KeyboardEvent("keydown", { key: " ", code: "Space", keyCode: 32, isComposing: true, bubbles: true }));
  textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
  commitComposition(textarea, "", "", "ag y");
  expect(textarea.value).toBe("ag y");

  // 5. Chinese candidate commit or non-preedit candidate ("hello world") stays untouched.
  textarea.value = "";
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textarea, "", "", "he l lo", { key: "o", code: "KeyO", keyCode: 79 });
  textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
  commitComposition(textarea, "", "", "hello world");
  expect(textarea.value).toBe("hello world");

  textarea.value = "";
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textarea, "", "", "ni hao", { key: "o", code: "KeyO", keyCode: 79 });
  textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
  commitComposition(textarea, "", "", "\u4f60\u597d");
  expect(textarea.value).toBe("\u4f60\u597d");

  // 6. Digits without Latin letters stay untouched.
  textarea.value = "";
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textarea, "", "", "1 2", { key: "2", code: "Digit2", keyCode: 50 });
  textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
  commitComposition(textarea, "", "", "1 2");
  expect(textarea.value).toBe("1 2");

  // 7. Pointer-leave blur during the 90-120ms CapsLock commit window still normalizes the ending composition,
  // and the next composition starts clean.
  textarea.value = "";
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textarea, "", "", "ag y", { key: "y", code: "KeyY", keyCode: 89 });
  textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
  textarea.dispatchEvent(new FocusEvent("blur"));
  commitComposition(textarea, "", "", "ag y");
  expect(textarea.value).toBe("agy");

  textarea.value = "";
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
  setPreedit(textarea, "", "", "hello world");
  commitComposition(textarea, "", "", "hello world");
  expect(textarea.value).toBe("hello world");
});
