// On macOS WKWebView, pressing CapsLock to switch Apple Simplified Pinyin to English ends composition
// ~90-120ms later and commits the syllable-spaced marked text verbatim (e.g. "ag y" instead of "agy")
// in both xterm's hidden textarea and ordinary <textarea>/<input> controls.

interface CompositionState {
  lastPreedit: string;
  sawTypedKey: boolean;
  sawCapsLock: boolean;
  sawBareSpace: boolean;
}

interface PendingFix {
  target: HTMLTextAreaElement | HTMLInputElement;
  committed: string;
  stripped: string;
  start: number;
  end: number;
}

const SYLLABLE_SPACED_ASCII = /^[\x21-\x7e]+(?: [\x21-\x7e]+)+$/;
const HAS_ASCII_LETTER = /[A-Za-z]/;
const inputValueSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;

function isEditableControl(target: EventTarget | null): target is HTMLTextAreaElement | HTMLInputElement {
  if (target instanceof HTMLTextAreaElement) return !target.readOnly && !target.disabled;
  if (target instanceof HTMLInputElement) {
    return !target.readOnly && !target.disabled && (target.selectionEnd !== null || target.type === "email");
  }
  return false;
}

function isBareCapsLock(e: KeyboardEvent): boolean {
  return (
    (e.key === "CapsLock" || e.code === "CapsLock" || e.keyCode === 20) &&
    !e.shiftKey &&
    !e.ctrlKey &&
    !e.metaKey &&
    !e.altKey
  );
}

function isSyntheticSwitchKey(e: KeyboardEvent): boolean {
  return e.key === "Unidentified" && e.keyCode === 0;
}

function isBareSpace(e: KeyboardEvent): boolean {
  return (e.code === "Space" || e.key === " ") && !e.ctrlKey && !e.metaKey && !e.altKey;
}

function isTypedCharacterKey(e: KeyboardEvent): boolean {
  if (e.ctrlKey || e.metaKey || e.altKey) return false;
  if (e.key.length === 1 && e.key !== " ") return true;
  return e.key === "Process" && (/^Key[A-Z]$/.test(e.code) || /^Digit[0-9]$/.test(e.code));
}

function isSyllableSpacedAscii(text: string): boolean {
  return SYLLABLE_SPACED_ASCII.test(text) && HAS_ASCII_LETTER.test(text);
}

function isXtermTextarea(target: HTMLTextAreaElement | HTMLInputElement): boolean {
  return target instanceof HTMLTextAreaElement && target.classList.contains("xterm-helper-textarea");
}

function applyDeferredFix(fix: PendingFix) {
  const { target, committed, stripped, start, end } = fix;
  if (!target.isConnected || !isEditableControl(target)) return;
  if (target.value.slice(start, end) !== committed) return;

  // Prefer execCommand("insertText") on focused standard inputs so WebKit keeps its native Undo stack
  // and fires a normal input event after compositionend completes.
  if (target.selectionEnd !== null && document.activeElement === target && typeof document.execCommand === "function") {
    target.setSelectionRange(start, end);
    if (document.execCommand("insertText", false, stripped) && target.value.slice(start, start + stripped.length) === stripped) {
      return;
    }
  }

  if (target.selectionEnd !== null) {
    target.setRangeText(stripped, start, end, "end");
  } else if (inputValueSetter) {
    inputValueSetter.call(target, target.value.slice(0, start) + stripped + target.value.slice(end));
  } else {
    target.value = target.value.slice(0, start) + stripped + target.value.slice(end);
  }
  // HTML setRangeText and prototype value setters do not dispatch an input event, so notify React
  // controlled inputs and plain input listeners explicitly.
  target.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertReplacementText", data: stripped }));
}

/**
 * Strips Apple Pinyin's syllable separator spaces when CapsLock switches the input source mid-composition.
 * Installed on macOS at the document level so both xterm.js and standard/React inputs see clean text.
 */
export function normalizeMacImeSwitch(): () => void {
  const sessions = new WeakMap<EventTarget, CompositionState>();
  const pendingFixes = new WeakMap<Event, PendingFix>();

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
    const state =
      (e.target ? sessions.get(e.target) : undefined) ??
      (document.activeElement ? sessions.get(document.activeElement) : undefined);
    if (!state) return;
    if (isBareCapsLock(e)) {
      state.sawCapsLock = true;
      return;
    }
    if (isSyntheticSwitchKey(e)) return;
    state.sawCapsLock = false;
    if (isBareSpace(e)) {
      state.sawBareSpace = true;
      return;
    }
    if (isTypedCharacterKey(e)) state.sawTypedKey = true;
  };

  const onCompositionEndCapture = (e: CompositionEvent) => {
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
    // xterm's CompositionHelper flushes textarea.value on its own compositionend setTimeout(0) and its
    // _inputEvent would double-send on inputType === "insertText", so rewrite its hidden textarea in place.
    if (isXtermTextarea(target)) {
      target.setRangeText(stripped, start, end, "end");
      return;
    }

    const fix: PendingFix = { target, committed, stripped, start, end };
    if (e.bubbles) {
      pendingFixes.set(e, fix);
    } else {
      queueMicrotask(() => applyDeferredFix(fix));
    }
  };

  const onCompositionEndBubble = (e: CompositionEvent) => {
    const fix = pendingFixes.get(e);
    if (!fix) return;
    pendingFixes.delete(e);
    applyDeferredFix(fix);
  };

  document.addEventListener("compositionstart", onCompositionStart, true);
  document.addEventListener("compositionupdate", onCompositionUpdate, true);
  document.addEventListener("keydown", onKeyDown, true);
  document.addEventListener("compositionend", onCompositionEndCapture, true);
  document.addEventListener("compositionend", onCompositionEndBubble, false);

  return () => {
    document.removeEventListener("compositionstart", onCompositionStart, true);
    document.removeEventListener("compositionupdate", onCompositionUpdate, true);
    document.removeEventListener("keydown", onKeyDown, true);
    document.removeEventListener("compositionend", onCompositionEndCapture, true);
    document.removeEventListener("compositionend", onCompositionEndBubble, false);
  };
}
