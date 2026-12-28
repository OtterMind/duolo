import { useEffect, useRef, useState, type RefObject } from "react";
import { ArrowDown, ArrowUp, X } from "lucide-react";

import { useT } from "../i18n";
import { composing, isMac, matches } from "../lib/platform";

/** Every place `word` is in the text under `root`, whatever its case; not across blocks. */
export function findText(root: Node, word: string): Range[] {
  const found: Range[] = [];
  const wanted = word.toLowerCase();
  if (!wanted) return found;
  // Runs of text nodes in one block are read as one: a word may be partly bold.
  let nodes: Text[] = [];
  let block: Element | null = null;
  const look = () => {
    const text = nodes.map((n) => n.data).join("");
    const lower = text.toLowerCase();
    // A few letters change length in lower case: then places in one are not places in the other.
    const hay = lower.length === text.length ? lower : text;
    const place = (at: number): [Text, number] => {
      let left = at;
      for (const node of nodes) {
        if (left <= node.length) return [node, left];
        left -= node.length;
      }
      return [nodes[nodes.length - 1], nodes[nodes.length - 1].length];
    };
    for (let at = hay.indexOf(wanted); at >= 0; at = hay.indexOf(wanted, at + wanted.length)) {
      const range = document.createRange();
      range.setStart(...place(at));
      range.setEnd(...place(at + wanted.length));
      found.push(range);
    }
    nodes = [];
  };
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) {
    const node = walker.currentNode as Text;
    let parent = node.parentElement;
    while (parent && parent !== root && getComputedStyle(parent).display === "inline") parent = parent.parentElement;
    if (parent !== block && nodes.length > 0) look();
    block = parent;
    nodes.push(node);
  }
  if (nodes.length > 0) look();
  return found;
}

const ALL = "chat-find";
const CURRENT = "chat-find-current";
type Highlights = { set(name: string, value: object): void; delete(name: string): void };
/** Older WebKit has none: the place found is selected instead. */
const highlights = (): Highlights | undefined => (CSS as unknown as { highlights?: Highlights }).highlights;

/** ⌘F in the chat. `version`: changes when the conversation does. */
export function ChatFind({ chat, column, version, onJump }: {
  chat: RefObject<HTMLElement>;
  column: RefObject<HTMLElement>;
  version: unknown;
  /** It scrolls to a place found: the chat no longer follows its end. */
  onJump(): void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [word, setWord] = useState("");
  const [found, setFound] = useState<Range[]>([]);
  const [index, setIndex] = useState(0);
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const key = (event: Event) => {
      const e = (event as CustomEvent<globalThis.KeyboardEvent>).detail;
      const pane = chat.current?.closest(".pane");
      if (pane?.closest(".panes.is-split") && !pane.classList.contains("is-active")) return;
      // On Windows and Linux that is Ctrl+F, which programs in a terminal use themselves.
      if (!isMac && e.target instanceof Element && e.target.closest(".xterm")) return;
      if (e.defaultPrevented || !matches(e, "⌘F") || document.querySelector('[aria-modal="true"], .scrim, .context-menu')) return;
      e.preventDefault();
      setOpen(true);
      requestAnimationFrame(() => input.current?.select());
    };
    window.addEventListener("duolo:task-shortcut", key);
    return () => window.removeEventListener("duolo:task-shortcut", key);
  }, []);
  // The last one first: what is looked for was more likely said lately.
  const last = useRef("");
  useEffect(() => {
    if (!open || !column.current) return;
    const timer = window.setTimeout(() => {
      const ranges = findText(column.current!, word);
      setFound(ranges);
      const end = Math.max(0, ranges.length - 1);
      const same = last.current === word;
      last.current = word;
      setIndex((now) => (same ? Math.min(now, end) : end));
    }, 120);
    return () => clearTimeout(timer);
  }, [open, word, version]);
  const current = open ? found[index] : undefined;
  useEffect(() => {
    const api = highlights();
    const Highlight = (window as unknown as { Highlight?: new (...ranges: Range[]) => object }).Highlight;
    if (!api || !Highlight) return;
    if (current) {
      api.set(ALL, new Highlight(...found));
      api.set(CURRENT, new Highlight(current));
    }
    return () => {
      api.delete(ALL);
      api.delete(CURRENT);
    };
  }, [found, current]);
  const seen = useRef("");
  useEffect(() => {
    // Only when the user moved: not because more was said meanwhile.
    const place = `${word}\n${index}`;
    if (!current || seen.current === place) return;
    seen.current = place;
    onJump();
    current.startContainer.parentElement?.scrollIntoView({ block: "center" });
    if (!highlights()) {
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(current);
      input.current?.focus();
    }
  }, [current, word, index]);

  if (!open) return null;
  const clearMatches = () => {
    setFound([]);
    seen.current = "";
  };
  const close = () => {
    setOpen(false);
    clearMatches();
    chat.current?.querySelector<HTMLElement>(".chat-input textarea")?.focus();
  };
  const step = (by: number) => found.length > 0 && setIndex((index + by + found.length) % found.length);
  return (
    <div className="chat-find" role="search">
      <input
        ref={input}
        type="text"
        value={word}
        placeholder={t("chat.find")}
        aria-label={t("chat.find")}
        onChange={(e) => {
          // The old ranges must not count as a jump for the new word while its search is pending.
          clearMatches();
          setWord(e.target.value);
        }}
        onKeyDown={(e) => {
          if (composing(e.nativeEvent)) return;
          if (e.key === "Escape") close();
          else if (e.key === "Enter") step(e.shiftKey ? 1 : -1);
          else return;
          e.preventDefault();
          e.stopPropagation();
        }}
      />
      <span className="chat-find-count" aria-live="polite">{word && `${found.length ? index + 1 : 0}/${found.length}`}</span>
      <button className="icon-btn" title={t("chat.findPrevious")} aria-label={t("chat.findPrevious")} disabled={!found.length} onClick={() => step(-1)}>
        <ArrowUp size={13} strokeWidth={2} />
      </button>
      <button className="icon-btn" title={t("chat.findNext")} aria-label={t("chat.findNext")} disabled={!found.length} onClick={() => step(1)}>
        <ArrowDown size={13} strokeWidth={2} />
      </button>
      <button className="icon-btn" title={t("common.collapse")} aria-label={t("common.collapse")} onClick={close}>
        <X size={13} strokeWidth={2} />
      </button>
    </div>
  );
}
