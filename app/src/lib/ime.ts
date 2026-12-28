// On macOS WKWebView, pressing CapsLock to switch Apple Simplified Pinyin to English ends composition
// ~90-120ms later and commits the syllable-spaced marked text verbatim (e.g. "ag y" instead of "agy")
// in both xterm's hidden textarea and ordinary <textarea>/<input> controls. Strip those IME-inserted
// syllable spaces on compositionend only when all invariants prove the spaces came from Pinyin preedit.

interface CompositionState {
  lastPreedit: string;
  sawTypedKey: boolean;
  sawCapsLock: boolean;
  sawBareSpace: boolean;
}

const SYLLABLE_SPACED_ASCII = /^[\x21-\x7e]+(?: [\x21-\x7e]+)+$/;
const HAS_ASCII_LETTER = /[A-Za-z]/;
const MODIFIER_KEYS = new Set(["Shift", "Control", "Alt", "Meta", "CapsLock", "Unidentified"]);

function isEditableControl(target: EventTarget | null): target is HTMLTextAreaElement | HTMLInputElement {
  if (target instanceof HTMLTextAreaElement) return !target.readOnly && !target.disabled;
  if (target instanceof HTMLInputElement) return !target.readOnly && !target.disabled && target.selectionEnd !== null;
  return false;
}

function isCapsLock(e: KeyboardEvent): boolean {
  return e.key === "CapsLock" || e.code === "CapsLock" || e.keyCode === 20;
}

function isBareSpace(e: KeyboardEvent): boolean {
  return (e.code === "Space" || e.key === " ") && !e.ctrlKey && !e.metaKey && !e.altKey;
}

function isSyllableSpacedAscii(text: string): boolean {
  return SYLLABLE_SPACED_ASCII.test(text) && HAS_ASCII_LETTER.test(text);
}

/**
 * Strips Apple Pinyin's syllable separator spaces when CapsLock switches the input source mid-composition.
 * Installed on macOS in document capture phase so both xterm.js and React controlled inputs see the clean text.
 */
export function normalizeMacImeSwitch(): () => void {
  const sessions = new WeakMap<EventTarget, CompositionState>();

  const onCompositionStart = (e: CompositionEvent) => {
    if (!isEditableControl(e.target)) return;
    sessions.set(e.target, { lastPreedit: "", sawTypedKey: false, sawCapsLock: false, sawBareSpace: false });
  };

  const onCompositionUpdate = (e: CompositionEvent) => {
    const state = e.target ? sessions.get(e.target) : undefined;
    if (!state) return;
    state.lastPreedit = e.data;
    // A real CapsLock input-source switch emits no further compositionupdate before compositionend.
    state.sawCapsLock = false;
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const state = e.target ? sessions.get(e.target) : undefined;
    if (!state) return;
    if (isCapsLock(e)) {
      state.sawCapsLock = true;
      return;
    }
    if (isBareSpace(e)) {
      state.sawBareSpace = true;
      return;
    }
    if (!MODIFIER_KEYS.has(e.key)) state.sawTypedKey = true;
  };

  const onCompositionEnd = (e: CompositionEvent) => {
    const target = e.target;
    if (!target) return;
    const state = sessions.get(target);
    sessions.delete(target);
    if (!state || !state.sawTypedKey || !state.sawCapsLock || state.sawBareSpace || !isEditableControl(target)) return;
    const committed = e.data;
    if (!committed || committed !== state.lastPreedit || !isSyllableSpacedAscii(committed)) return;

    const end = target.selectionEnd ?? target.value.length;
    const start = end - committed.length;
    if (start < 0 || target.value.slice(start, end) !== committed) return;

    const stripped = committed.replace(/ /g, "");
    target.setRangeText(stripped, start, end, "end");
    // Sync React controlled inputs and plain input listeners; xterm's _inputEvent and
    // recoverDroppedInput only react to inputType === "insertText", so xterm will not double-send.
    target.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertReplacementText", data: stripped }));
  };

  document.addEventListener("compositionstart", onCompositionStart, true);
  document.addEventListener("compositionupdate", onCompositionUpdate, true);
  document.addEventListener("keydown", onKeyDown, true);
  document.addEventListener("compositionend", onCompositionEnd, true);

  return () => {
    document.removeEventListener("compositionstart", onCompositionStart, true);
    document.removeEventListener("compositionupdate", onCompositionUpdate, true);
    document.removeEventListener("keydown", onKeyDown, true);
    document.removeEventListener("compositionend", onCompositionEnd, true);
  };
}
