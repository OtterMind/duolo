// One xterm instance per agent. Switching tasks only moves it to another place, keeping its scrollback and cursor, and
// output of agents in the background keeps being written into it.

import { Terminal, type IDecoration, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebglAddon } from "@xterm/addon-webgl";
import { WebLinksAddon } from "@xterm/addon-web-links";

import { agentKey, api, type AgentRef } from "./api";
import {
  documentLine, documentPath, hasDocumentsAside, registerDocumentLabels, registerDocuments, requestDocument, trackDirectories,
  type DocumentAction,
} from "./documentLinks";
import { composing, forcesTerminalSelection, isMac, isWindows, modKey, reflowsCursorLine } from "./platform";
import { isSsh, openTaskUrl } from "./remoteLinks";
import { taskOn } from "./hosts";
import { onTerminalFontSizeChange, terminalFontSize } from "./terminalFont";

/** Reads a color variable: the `:root` block in styles.css, or the theme set on top of it (lib/theme.ts). */
export function cssColor(name: string) {
  return getComputedStyle(document.documentElement).getPropertyValue(`--${name}`).trim();
}

/** Which color variable each xterm theme entry comes from. */
const TERMINAL_COLORS: [keyof ITheme, string][] = [
  ["foreground", "term-foreground"],
  ["cursor", "term-cursor"],
  ["cursorAccent", "term-cursor-accent"],
  ["selectionBackground", "term-selection"],
  ["scrollbarSliderBackground", "term-scrollbar"],
  ["scrollbarSliderHoverBackground", "term-scrollbar-hover"],
  ["scrollbarSliderActiveBackground", "term-scrollbar-active"],
  ["black", "term-black"],
  ["red", "term-red"],
  ["green", "term-green"],
  ["yellow", "term-yellow"],
  ["blue", "term-blue"],
  ["magenta", "term-magenta"],
  ["cyan", "term-cyan"],
  ["white", "term-white"],
  ["brightBlack", "term-bright-black"],
  ["brightRed", "term-bright-red"],
  ["brightGreen", "term-bright-green"],
  ["brightYellow", "term-bright-yellow"],
  ["brightBlue", "term-bright-blue"],
  ["brightMagenta", "term-bright-magenta"],
  ["brightCyan", "term-bright-cyan"],
  ["brightWhite", "term-bright-white"],
];

/** The terminal colors, read from the `--term-*` variables. */
export function terminalTheme(): ITheme {
  const theme: ITheme = {
    // Transparent: the surrounding element paints the background, so the input block can sit under the text.
    // In the terminal's own color, though: the WebGL renderer draws dim text on it made opaque, which was black.
    background: transparentOf(cssColor("bg")),
  };
  for (const [key, name] of TERMINAL_COLORS) (theme as Record<string, string>)[key] = cssColor(name);
  return theme;
}

/** `color` (`#rgb`, `#rrggbb` or `rgb()`) with no opacity; transparent black when it is not one of those. */
export function transparentOf(color: string): string {
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(color)?.[1];
  if (hex) {
    const n = parseInt(hex.length === 3 ? [...hex].map((c) => c + c).join("") : hex, 16);
    return `rgba(${n >> 16}, ${(n >> 8) & 255}, ${n & 255}, 0)`;
  }
  const rgb = /^rgba?\(\s*(\d+)[\s,]+(\d+)[\s,]+(\d+)/i.exec(color);
  return rgb ? `rgba(${rgb[1]}, ${rgb[2]}, ${rgb[3]}, 0)` : "rgba(0, 0, 0, 0)"; // fixed: transparent, not a color
}

/** 终端字体：和 Warp 一样默认用 Hack；中文等字形回退到系统字体。 */
export const FONT_FAMILY =
  'Hack, "SF Mono", Menlo, "Cascadia Mono", Consolas, "DejaVu Sans Mono", "PingFang SC", "Hiragino Sans", "Apple SD Gothic Neo", "Microsoft YaHei", "Noto Sans CJK SC", monospace';

/** 输入块在输入行上下留出的内边距（像素），参考 Warp。要大于半行，才能盖住被隐藏的横线。 */
const INPUT_PAD_Y = 12;
/** 只在光标上下这么多行里找输入框的分隔线。 */
const INPUT_SEARCH_ROWS = 24;
/** Window after a horizontal resize during which transient `alignBottom` shifts wait for PTY redraws to settle. */
const RESIZE_SHIFT_HOLD_MS = 250;
/** Delay before committing a downward/post-resize `alignBottom` jump so multi-chunk screen clears do not bounce. */
const ALIGN_SETTLE_MS = 80;

interface Entry {
  term: Terminal;
  directories: ReturnType<typeof trackDirectories>;
  disposeLabels: () => void;
  /** 当前输入框的装饰和它覆盖的行范围，范围不变时不重画。 */
  input: { key: string; decorations: IDecoration[] };
  /** 垫在终端文字下面的输入块（终端背景透明，所以能透出来）。 */
  block: HTMLDivElement;
  fit: FitAddon;
  el: HTMLDivElement;
  /** xterm 要在元素挂到页面上之后才能初始化渲染（需要测量字符尺寸）。 */
  opened: boolean;
  paintFrame: number | null;
  /** A paint was skipped while DEC mode 2026 synchronized output was active; flush it on the next render. */
  deferredPaint: boolean;
  /** Only the current attachment may write into this terminal. */
  attachment: { session: number } | null;
  /** The session last asked for, also when that failed: its server may only be away for a moment. */
  wanted: number | null;
  /**
   * Only while shown, with the window visible: WebGL contexts are few (WebKit allows about 16) and each holds
   * window-sized drawing buffers, so a terminal out of sight gives its context back (see `releaseWebgl`).
   */
  webgl: { addon: WebglAddon; canvases: HTMLCanvasElement[] } | null;
  /** 切走时停在最新的输出上：挂回来时照样停在最新（见 [`mount`]）。 */
  follow: boolean;
  /** 输入块位置变化时通知（录音条跟着它）。 */
  blockListeners: Set<() => void>;
  /** 画面往下挪了多少像素，见 `alignBottom`。 */
  shift: number;
  /** Row count from the last `alignBottom` pass; vertical resizes realign immediately. */
  lastRows: number;
  /** Timestamp until which `alignBottom` waits for horizontal-resize redraws to settle before shifting. */
  holdShiftUntil: number;
  /** Pending settle timer for deferred `alignBottom` shifts. */
  shiftTimer: number | null;
  /** 输入框空着（连 Agent 的灰字提示都没有）时，提示文字放在哪；不该显示时为 null。 */
  hint: { left: number; top: number; height: number } | null;
  /** 最近发给 Agent 的几段输入，见 `recoverDroppedInput`。 */
  sent: { data: string; at: number }[];
  /** An input method is composing: its unfinished text is drawn at the cursor, where the hint is. */
  composing: boolean;
  /** Reflow the cursor's line when the terminal gets narrower (see `reflowsCursorLine`); set by `mount`. */
  reflowCursorLine: boolean;
  /** Since when (`Date.now()`) the attached session has shown nothing at all; null once it did, or before attaching. */
  emptySince: number | null;
  /** Told when `emptySince` changes. */
  emptyListeners: Set<() => void>;
  /** Keep the prompt pinned to the bottom (agent TUIs); disabled for normal interactive shells. */
  bottomAlign: boolean;
}

const pool = new Map<string, Entry>();
// Shell ids are retired for the lifetime of the task. Old snapshots can outlive the terminal itself.
const closedShells = new Map<number, Set<number>>();

export function isClosedShell({ task, agent }: AgentRef) {
  return closedShells.get(task)?.has(agent) ?? false;
}

let pluginFont: string | null = null;

export const terminalFamily = () => pluginFont ? `${pluginFont}, ${FONT_FAMILY}` : FONT_FAMILY;

export function setPluginTerminalFont(font: string | null) {
  if (pluginFont === font) return;
  pluginFont = font;
  for (const entry of pool.values()) entry.term.options.fontFamily = terminalFamily();
  window.dispatchEvent(new Event("duolo:terminal-font"));
}

// 改了字号：所有终端跟着换，输入块重画。格子数也变了，界面会重新量（见 TaskView）。
onTerminalFontSizeChange(() => {
  for (const entry of pool.values()) {
    entry.term.options.fontSize = terminalFontSize();
    entry.input = { key: "", decorations: entry.input.decorations };
    schedulePaint(entry);
  }
});

/** Repaints every terminal in the current theme's colors, including the input block's decorations. */
export function refreshTerminalColors() {
  const theme = terminalTheme();
  for (const entry of pool.values()) {
    entry.term.options.theme = theme;
    entry.input = { key: "", decorations: entry.input.decorations };
    schedulePaint(entry);
  }
}

/**
 * macOS 的 WebView 里开着中文输入法时，要按 Shift 的标点（？！：）第一下会被 xterm 丢掉，要按两次。
 *
 * Safari 内核先发输入法交来的字（input 事件），后发这个键的 keydown。xterm 看到之前按下的 Shift
 * 还没松开，以为这个字已经由按键处理过，就不发；随后 keydown 的 keyCode 是 229，xterm 去比对输入框
 * 前后的内容，可字已经在里面了，比不出差别，也不发（xterm.js #5374，修复 #5614 还没合并）。
 *
 * 办法：输入法交来字以后稍等一下，xterm 各条路（按键、输入事件、输入法组字、比对输入框）都没把它发出去，
 * 就由我们补发。xterm 发过的不会重复发。
 */
function recoverDroppedInput(entry: Entry, textarea: HTMLTextAreaElement) {
  textarea.addEventListener("input", (e) => {
    const ev = e as InputEvent;
    if (ev.inputType !== "insertText" || !ev.data || ev.isComposing) return;
    const data = ev.data;
    const at = performance.now();
    // xterm 自己的补发也是 setTimeout(0)，等它之后再看。
    window.setTimeout(() => {
      if (entry.sent.some((s) => s.at >= at - 50 && s.data.includes(data))) return;
      entry.term.input(data, true);
    }, 20);
  });
}

/**
 * The input method's unfinished text (pinyin, say) is drawn over the input line at the cursor and reaches the agent
 * only once chosen: while composing, the line still looks empty, so the hint is hidden by hand. After a composition
 * commits, clear xterm's hidden textarea once xterm's own deferred flush has read it so stale letters do not trigger
 * macOS Pinyin's automatic English spacing on the next commit.
 */
function followComposition(entry: Entry, textarea: HTMLTextAreaElement) {
  let clearTimer: number | null = null;
  const cancelClear = () => {
    if (clearTimer !== null) {
      window.clearTimeout(clearTimer);
      clearTimer = null;
    }
  };
  textarea.addEventListener("compositionstart", () => {
    cancelClear();
    entry.composing = true;
    hideHint(entry);
  });
  const end = () => {
    if (!entry.composing) return;
    entry.composing = false;
    schedulePaint(entry);
  };
  textarea.addEventListener("compositionend", () => {
    end();
    cancelClear();
    // Registered after `term.open`, so this `setTimeout(0)` runs strictly after xterm's own flush reads `textarea.value`.
    clearTimer = window.setTimeout(() => {
      clearTimer = null;
      if (textarea.isConnected && !entry.composing && !entry.term.hasSelection() && textarea.value) {
        textarea.value = "";
      }
    }, 0);
  });
  // Some input methods end without saying so when the terminal loses focus.
  textarea.addEventListener("blur", () => {
    cancelClear();
    end();
  });
}

/** Hides the hint until the input line is drawn again (see `paintInputBlock`). */
function hideHint(entry: Entry) {
  if (!entry.hint) return;
  entry.hint = null;
  entry.blockListeners.forEach((listener) => listener());
}

/**
 * xterm 按下鼠标开始拖选，等 document 收到 mouseup 才结束。macOS 的 WebView 有时收不到这个 mouseup
 * （比如从别的应用点回来、在窗口外松开），xterm 就一直以为还在拖：之后鼠标一动，选区就跟着变大，
 * 鼠标移到终端上下边外面时还会自动滚动着往下选。这里在鼠标移动时看一眼：键其实已经松开了，就补一个 mouseup。
 *
 * Only mouse moves tell: WebKit's wheel events always say no button is down (WebKit bug 201497), so judging by them
 * ended every selection the moment the user scrolled to extend it.
 */
let pressedInTerminal = false;
const releaseIfUp = (e: MouseEvent) => {
  if (!pressedInTerminal || e.buttons !== 0) return;
  pressedInTerminal = false;
  document.dispatchEvent(new MouseEvent("mouseup", { bubbles: true, clientX: e.clientX, clientY: e.clientY }));
};
window.addEventListener("mousemove", releaseIfUp, true);
window.addEventListener("mouseup", () => (pressedInTerminal = false), true);
// Scrolling while dragging: the selection follows to where the pointer now is in the scrolled text, as in a browser.
// xterm only moves the selection's end on a mouse move, so one is sent once the scroll is drawn.
window.addEventListener(
  "wheel",
  (e) => {
    if (!pressedInTerminal) return;
    const { clientX, clientY } = e;
    requestAnimationFrame(() => {
      if (!pressedInTerminal) return;
      document.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, clientX, clientY, buttons: 1 }));
    });
  },
  { capture: true, passive: true },
);

/** 用户在终端里的输入（发给 Agent 之前），App 用它给新任务起名。 */
/**
 * 文字里的网址：和 WebLinksAddon 自带的一样，另外遇到非 ASCII 字符就结束。中文里网址后面紧跟着的
 * "，看到"这类全角标点和汉字不算进网址，否则打开的是一个不存在的地址。
 */
export const URL_IN_TEXT = /(https?|HTTPS?):[/]{2}[^\s"'!*(){}|\\^<>`\u0080-\uffff]*[^\s"':,.!?{}|\\^~[\]`()<>\u0080-\uffff]/;

/** 鼠标停在链接上时的提示（当前语言，由界面设置）。 */
let linkHint = "";
export function setLinkHint(text: string) {
  linkHint = text;
}
/** The same for a file; `aside`: it can open in the task's side panel. */
let documentHint: (aside: boolean) => string = () => "";
export function setDocumentHint(hint: typeof documentHint) {
  documentHint = hint;
}

let inputListener: ((ref: AgentRef, data: string) => void) | null = null;
export function setInputListener(listener: typeof inputListener) {
  inputListener = listener;
}

/** 应用自己处理的按键，不交给 Agent。 */
function isAppShortcut(e: KeyboardEvent) {
  // macOS：⌘ 组合键都是应用菜单的。Windows / Linux：Ctrl+Shift+字母是应用的（见 lib/platform.ts），
  // Ctrl+字母留给 Agent。
  if (isMac ? e.metaKey : e.ctrlKey && e.shiftKey && /^Key[A-Z]$/.test(e.code)) return true;
  if (e.ctrlKey && e.key === "Tab") return true;
  return false;
}

/**
 * Windows / Linux 上的复制粘贴，和 Windows Terminal 一样：有选中文字时 Ctrl+C 复制，否则照常发给 Agent（中断）；
 * Ctrl+V 粘贴。返回 true 表示已经处理，不再交给终端。
 */
function pcClipboard(term: Terminal, e: KeyboardEvent) {
  if (isMac || e.type !== "keydown" || !e.ctrlKey || e.altKey || e.metaKey) return false;
  if (e.code === "KeyC" && (e.shiftKey || term.hasSelection())) {
    if (term.hasSelection()) void navigator.clipboard.writeText(term.getSelection());
    term.clearSelection();
    e.preventDefault();
    return true;
  }
  // 交给浏览器的默认行为：触发 paste 事件，由 xterm 当作粘贴发给 Agent。
  return e.code === "KeyV";
}

/**
 * 剪贴板里是文件或图片时，把路径粘贴进终端（复制的图片先存成临时 PNG），返回粘贴了没有。
 * 路径里的空格等字符照访达拖文件进终端的写法转义，Agent 能认出这是一个路径。
 */
async function pasteFiles(term: Terminal, task: number): Promise<boolean> {
  const paths = await api.clipboardPaths(task).catch(() => [] as string[]);
  if (paths.length === 0) return false;
  term.paste(paths.map(quotePath).join(" ") + " ");
  return true;
}

function quotePath(path: string): string {
  if (!isMac && path.includes("\\")) return /\s/.test(path) ? `"${path}"` : path;
  return path.replace(/([\s'"()&;|<>$`!*?[\]{}#~\\])/g, "\\$1");
}

function create(ref: AgentRef): Entry {
  const term = new Terminal({
    // 和 Warp 一样默认用 Hack；中文等字形回退到系统字体。
    // Windows 回退到 Cascadia Mono / Consolas，Linux 回退到 DejaVu Sans Mono。
    fontFamily: terminalFamily(),
    // 字号默认和 Warp 一样（13），可以在设置里改；行高和 Warp 一样。
    fontSize: terminalFontSize(),
    lineHeight: 1.2,
    cursorStyle: "bar",
    allowTransparency: true,
    cursorBlink: true,
    scrollback: 10000,
    allowProposedApi: true,
    macOptionClickForcesSelection: true,
    theme: terminalTheme(),
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.loadAddon(new Unicode11Addon());
  // Route both printed links and OSC 8 through the same checks. Use hover and
  // mouseup because a macOS input method can delay mousedown (see focus.ts).
  const directories = trackDirectories(term);
  type Files = Map<string, number | undefined>;
  let hovered: { paths: Files; cwd?: string; valid?: () => boolean } | { url: string } | null = null;
  const hoverFiles = (paths: Files, row: number, valid?: () => boolean) => {
    hovered = { paths, cwd: directories.at(row), valid };
    el.title = [...paths.keys(), documentHint(hasDocumentsAside(el))].filter(Boolean).join("\n");
  };
  const hoverFile = (path: string, row: number, line?: number) => hoverFiles(new Map([[path, line]]), row);
  const hover = (_event: MouseEvent, uri: string, range: { start: { y: number } }) => {
    const path = documentPath(uri);
    if (path) return hoverFile(path, range.start.y, documentLine(uri));
    hovered = /^https?:\/\//i.test(uri) ? { url: uri } : null;
    el.title = hovered ? linkHint : "";
  };
  const leave = () => {
    hovered = null;
    el.removeAttribute("title");
  };
  const none = () => {};
  term.loadAddon(new WebLinksAddon(none, { hover, leave, urlRegex: URL_IN_TEXT }));
  term.options.linkHandler = { activate: none, hover, leave, allowNonHttpProtocols: true };
  const disposeLabels = registerDocumentLabels(term, ref, hoverFiles, leave);
  registerDocuments(term, hoverFile, leave);
  term.unicode.activeVersion = "11";

  const el = document.createElement("div");
  el.className = "xterm-host";
  // 指针离开终端时暂时拿走它的焦点，见 lib/focus.ts。
  el.dataset.focusHome = "";
  // Track wheel events so Up/Down arrows synthesized by xterm's alternateScroll are told apart from keyboard arrows.
  // xterm turns the wheel into arrows in its own listener, later in the same dispatch; browsers run microtasks
  // between the listeners of a real event, so the flag is cleared by a task that runs once the dispatch is over.
  let wheelScroll = false;
  let wheelReset: ReturnType<typeof setTimeout> | undefined;
  el.addEventListener(
    "wheel",
    () => {
      wheelScroll = true;
      clearTimeout(wheelReset);
      wheelReset = setTimeout(() => {
        wheelScroll = false;
      });
    },
    { capture: true, passive: true },
  );
  const request = ({ paths, cwd }: { paths: Files; cwd?: string }, e: MouseEvent, action: DocumentAction) =>
    requestDocument(el, {
      paths: [...paths.keys()], lines: paths, terminal: ref, cwd, at: { x: e.clientX, y: e.clientY }, action,
    });
  el.addEventListener(
    "contextmenu",
    (e) => {
      if (!hovered || !("paths" in hovered) || (hovered.valid && !hovered.valid())) return;
      e.preventDefault();
      e.stopPropagation();
      request(hovered, e, "menu");
    },
    true,
  );
  // A drag or forced selection is never a link click, even if the modifier is released first.
  let down = { x: 0, y: 0, selecting: false, intercepted: false };
  el.addEventListener(
    "mousedown",
    (e) => {
      if (hovered && "paths" in hovered && hovered.valid && !hovered.valid()) leave();
      pressedInTerminal = true;
      const selecting = forcesTerminalSelection(e);
      const intercepted = !selecting && !!hovered && "paths" in hovered && (e.button === 0 || e.button === 2) && term.modes.mouseTrackingMode !== "none";
      down = { x: e.clientX, y: e.clientY, selecting, intercepted };
      if (intercepted) e.stopPropagation();
    },
    true,
  );
  el.addEventListener(
    "mouseup",
    (e) => {
      if (e.button === 2 && down.intercepted) e.stopPropagation();
      // On macOS ⌃-click is a right click.
      if (!hovered || e.button !== 0 || (isMac && e.ctrlKey) || down.selecting || forcesTerminalSelection(e) || term.hasSelection()) return;
      if (Math.abs(e.clientX - down.x) > 4 || Math.abs(e.clientY - down.y) > 4) return;
      if ("paths" in hovered) {
        // A delayed label lookup must not claim a click already sent to the terminal.
        if (hovered.valid && !down.intercepted) return;
        if (term.modes.mouseTrackingMode !== "none") e.stopPropagation();
        if (!hovered.valid || hovered.valid()) request(hovered, e, modKey(e) ? "other" : "click");
      } else {
        void openTaskUrl(ref.task, hovered.url, modKey(e)).catch(() => {});
      }
    },
    true,
  );
  const block = document.createElement("div");
  block.className = "input-block";
  el.appendChild(block);

  // 粘贴（⌘V，Windows / Linux 上 Ctrl+V）：剪贴板里是文件或图片时，粘贴它们的路径，Agent 会当成附件；
  // 只有文字时照常粘贴。见 `pasteFiles`。
  el.addEventListener(
    "paste",
    (e) => {
      // 不看网页给的类型：从访达复制文件时 WebKit 可能只给出文件名文字。问系统的剪贴板（不到 0.1 秒）。
      e.preventDefault();
      e.stopPropagation();
      const text = e.clipboardData?.getData("text/plain") ?? "";
      void pasteFiles(term, ref.task).then((pasted) => {
        if (!pasted && text) term.paste(text);
      });
    },
    true,
  );
  term.attachCustomKeyEventHandler((e) => {
    // macOS 上 ⌃V 是 Claude Code 这些 Agent 自己读剪贴板里的图片。复制的是文件时它读到的是文件图标，
    // 所以先看剪贴板：有文件或图片就粘贴路径，没有再把 ⌃V 交给 Agent。
    if (isMac && e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && e.code === "KeyV") {
      if (e.type === "keydown") {
        void pasteFiles(term, ref.task).then((pasted) => {
          if (!pasted) void api.write(ref, "\x16").catch(() => {});
        });
      }
      return false;
    }
    // Map Backspace editing shortcuts that xterm.js does not translate:
    // - macOS Cmd+Backspace -> Ctrl+U (\x15), clearing to the start of the line.
    // - Ctrl+Backspace (all platforms) -> Ctrl+W (\x17), deleting the previous word (xterm defaults to \b).
    if (e.key === "Backspace" && !e.altKey && !e.shiftKey) {
      const seq = isMac && e.metaKey && !e.ctrlKey ? "\x15" : e.ctrlKey && !e.metaKey ? "\x17" : null;
      if (seq) {
        if (e.type === "keydown" && !composing(e)) {
          e.preventDefault();
          if (seq === "\x15" && term.textarea && !term.hasSelection()) term.textarea.value = "";
          term.input(seq, true);
        }
        return false;
      }
    }
    // Map horizontal cursor navigation shortcuts:
    // - macOS Cmd+Left/Right -> Ctrl+A (\x01) / Ctrl+E (\x05), jumping to the start or end of the line.
    // - macOS Option+Left/Right and Linux Ctrl+Left/Right -> ESC b (\x1bb) / ESC f (\x1bf), jumping by word
    //   (macOS and Windows Ctrl+Left/Right keep xterm's native \x1b[1;5D / \x1b[1;5C for tmux/vim and PSReadLine).
    if ((e.key === "ArrowLeft" || e.key === "ArrowRight") && !e.shiftKey) {
      const left = e.key === "ArrowLeft";
      const lineBound = isMac && e.metaKey && !e.ctrlKey && !e.altKey;
      const wordJump = isMac
        ? e.altKey && !e.metaKey && !e.ctrlKey
        : !isWindows && e.ctrlKey && !e.metaKey && !e.altKey;
      const seq = lineBound ? (left ? "\x01" : "\x05") : wordJump ? (left ? "\x1bb" : "\x1bf") : null;
      if (seq) {
        if (e.type === "keydown" && !composing(e)) {
          e.preventDefault();
          term.input(seq, true);
        }
        return false;
      }
    }
    if (pcClipboard(term, e) || isAppShortcut(e)) return false;
    // macOS WKWebView emits a synthetic `Unidentified` (keyCode 0, isComposing: true) keydown ~10ms after
    // CapsLock switches a Chinese IME to English, ~100ms before `compositionend`. xterm's `CompositionHelper.keydown`
    // only ignores keyCodes 16/17/18/20/229 and flushes the syllable-spaced preedit immediately on any other keydown,
    // causing duplicate text and stray spaces once `compositionend` commits.
    if (e.type === "keydown" && e.isComposing && (!e.ctrlKey || e.keyCode === 0)) return false;
    // Shift+Enter newline: each agent takes a different key sequence, defined by its plugin.
    if (e.type === "keydown" && e.key === "Enter" && e.shiftKey) {
      void api.newline(ref).catch(() => {});
      return false;
    }
    return true;
  });
  const entry: Entry = {
    term, directories, disposeLabels, fit, el, input: { key: "", decorations: [] }, block, opened: false,
    paintFrame: null, deferredPaint: false, attachment: null, wanted: null, webgl: null, follow: true,
    blockListeners: new Set(), shift: 0, lastRows: 0, holdShiftUntil: 0, shiftTimer: null,
    hint: null, sent: [], composing: false, reflowCursorLine: false,
    bottomAlign: true, emptySince: null, emptyListeners: new Set(),
  };
  term.onData((data) => {
    entry.sent.push({ data, at: performance.now() });
    if (entry.sent.length > 8) entry.sent.shift();
    // What was typed shows once the agent echoes it; until then the hint would sit under it. Escape sequences (keys
    // that move, focus and mouse reports) put no text in the line.
    if (!data.startsWith("\x1b")) hideHint(entry);
    inputListener?.(ref, data);
    const fromWheel = wheelScroll && /^(?:\x1b(?:\[|O)[AB])+$/.test(data);
    void (fromWheel ? api.write(ref, data, true) : api.write(ref, data)).catch(() => {});
  });
  term.onWriteParsed(() => {
    if (entry.emptySince !== null && hasText(term)) setEmptySince(entry, null);
    schedulePaint(entry);
  });
  term.onRender(() => {
    if (!entry.deferredPaint || entry.term.modes.synchronizedOutputMode) return;
    entry.deferredPaint = false;
    if (entry.el.isConnected && !document.hidden) paintInputBlock(entry);
  });
  term.onResize(() => schedulePaint(entry));
  return entry;
}

// Keep parsing output for scrollback while hidden, but only scan lines and measure the visible terminal.
function schedulePaint(entry: Entry) {
  if (!entry.el.isConnected || document.hidden) return;
  if (entry.term.modes.synchronizedOutputMode) {
    entry.deferredPaint = true;
    return;
  }
  if (entry.paintFrame !== null) return;
  entry.paintFrame = requestAnimationFrame(() => {
    entry.paintFrame = null;
    if (!entry.el.isConnected || document.hidden) return;
    if (entry.term.modes.synchronizedOutputMode) {
      entry.deferredPaint = true;
      return;
    }
    paintInputBlock(entry);
  });
}

function cancelPaint(entry: Entry) {
  if (entry.paintFrame !== null) cancelAnimationFrame(entry.paintFrame);
  entry.paintFrame = null;
  entry.deferredPaint = false;
  if (entry.shiftTimer !== null) {
    window.clearTimeout(entry.shiftTimer);
    entry.shiftTimer = null;
  }
}

/**
 * Puts the agent's terminal into `container` and returns the function that takes it out. If it was at the latest
 * output when taken out, it is again when put back.
 *
 * A terminal taken out keeps receiving the agent's output, but gives back its WebGL context (so does a shown one while
 * the window is hidden); it gets a new one when shown, redrawing the whole screen.
 */
export function mount(ref: AgentRef, container: HTMLElement, remote = false, bottomAlign = true): () => void {
  const entry = terminalFor(ref);
  if (!entry) return () => {};
  const { term } = entry;
  // Left alone, the prompt line was cut off at the narrower width (see `reflowsCursorLine`). A shell on another host
  // (WSL, SSH) redraws it itself.
  entry.reflowCursorLine = reflowsCursorLine && !remote;
  entry.bottomAlign = bottomAlign;
  container.appendChild(entry.el);
  if (!entry.opened) {
    entry.opened = true;
    term.open(entry.el);
    if (term.textarea) {
      recoverDroppedInput(entry, term.textarea);
      followComposition(entry, term.textarea);
    }
  }
  const syncVisibility = () => {
    if (document.hidden) {
      cancelPaint(entry);
      releaseWebgl(entry);
    } else {
      drawWithWebgl(entry);
      schedulePaint(entry);
    }
  };
  document.addEventListener("visibilitychange", syncVisibility);
  syncVisibility();
  // xterm may give the screen its new height after the resize, and while the screen is out of sight (as when
  // `alignBottom` pushed it down in a pane that just got shorter) it doesn't render at all. Measured in between, the
  // rows came out too tall and the content stayed out of sight: align again when the screen's size changes.
  const screen = entry.el.querySelector<HTMLElement>(".xterm-screen");
  const screenSize = new ResizeObserver(() => schedulePaint(entry));
  if (screen) screenSize.observe(screen);
  if (entry.follow) term.scrollToBottom();
  return () => {
    screenSize.disconnect();
    // 这时元素可能已经不在页面上了（React 先拿下元素再清理），所以看 xterm 自己的数据。
    entry.follow = atBottom(term);
    document.removeEventListener("visibilitychange", syncVisibility);
    cancelPaint(entry);
    releaseWebgl(entry);
    entry.el.remove();
    if (isClosedShell(ref)) disposeTerminal(agentKey(ref), entry);
  };
}

/** Draws with WebGL (faster than the default renderer); without WebGL, or once the system takes it back, the default. */
function drawWithWebgl(entry: Entry) {
  if (entry.webgl) return;
  try {
    const before = new Set(entry.el.querySelectorAll("canvas"));
    const addon = new WebglAddon();
    const webgl = { addon, canvases: [] as HTMLCanvasElement[] };
    addon.onContextLoss(() => {
      if (entry.webgl === webgl) releaseWebgl(entry);
    });
    entry.term.loadAddon(addon);
    webgl.canvases = [...entry.el.querySelectorAll("canvas")].filter((canvas) => !before.has(canvas));
    webgl.canvases.forEach(keepTextOpaque);
    entry.webgl = webgl;
  } catch {
    // Without WebGL the default renderer draws.
  }
}

/**
 * Makes the WebGL renderer draw translucent text (dim words, the soft edges of every letter) as dark as it should be.
 *
 * It blends the canvas's opacity the way it blends colors, so half-transparent text leaves the canvas more transparent
 * than it was, even over a cell with a background of its own, and the page behind shines through. Behind a dark theme
 * that adds next to nothing; behind a light one it bleached dim text to about a quarter of its strength.
 */
function keepTextOpaque(canvas: HTMLCanvasElement) {
  // The link layer is a 2D canvas, for which this returns null.
  const gl = canvas.getContext("webgl2") as WebGL2RenderingContext | null;
  if (!gl) return;
  // Replaced on the context, not only set once: the renderer sets it again after the system restores a lost context.
  gl.blendFunc = (source, destination) => gl.blendFuncSeparate(source, destination, gl.ONE, destination);
  gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
}

/**
 * Gives the WebGL context back. Disposing the addon only takes its canvases off the page: the context and its drawing
 * buffers (three surfaces the size of the terminal in WebKit, about 20 MB each on a Retina screen) stay until garbage
 * collection, which an app that allocates little may not run for hours. Shrinking the canvas frees the buffers at once;
 * losing the context alone doesn't in WebKit, which keeps it for `restoreContext`.
 */
function releaseWebgl(entry: Entry) {
  const webgl = entry.webgl;
  if (!webgl) return;
  entry.webgl = null;
  webgl.addon.dispose();
  for (const canvas of webgl.canvases) {
    // The text layer is WebGL; the link layer is a 2D canvas, for which this returns null.
    const gl = canvas.getContext("webgl2") as WebGL2RenderingContext | null;
    if (gl && !gl.isContextLost()) gl.getExtension("WEBGL_lose_context")?.loseContext();
    canvas.width = 0;
    canvas.height = 0;
  }
}

const atBottom = (term: Terminal) => term.buffer.active.viewportY >= term.buffer.active.baseY;

export function terminalFor(ref: AgentRef): Entry | null {
  if (isClosedShell(ref)) return null;
  const key = agentKey(ref);
  let entry = pool.get(key);
  if (!entry) {
    entry = create(ref);
    pool.set(key, entry);
  }
  return entry;
}

function hasText(term: Terminal) {
  const buffer = term.buffer.active;
  for (let y = 0; y < buffer.length; y++) if (buffer.getLine(y)?.translateToString(true).trim()) return true;
  return false;
}

function setEmptySince(entry: Entry, since: number | null) {
  entry.emptySince = since;
  entry.emptyListeners.forEach((listener) => listener());
}

/** Since when the agent's current session has shown nothing (see `Entry.emptySince`). */
export const emptySince = (ref: AgentRef) => pool.get(agentKey(ref))?.emptySince ?? null;

/** Calls back when `emptySince` changes; returns how to stop. */
export function onEmptyChange(ref: AgentRef, callback: () => void): () => void {
  const listeners = terminalFor(ref)?.emptyListeners;
  listeners?.add(callback);
  return () => listeners?.delete(callback);
}

/** Subscribe once per session and discard late messages from an earlier channel. */
export async function attach(ref: AgentRef, session: number) {
  const entry = terminalFor(ref);
  if (!entry || entry.attachment?.session === session) return;
  const attachment = { session };
  entry.attachment = attachment;
  entry.wanted = session;
  entry.directories.reset();
  entry.term.reset();
  setEmptySince(entry, Date.now());
  try {
    await api.attach(ref, session, (bytes) => {
      if (entry.attachment === attachment) entry.term.write(bytes);
    });
  } catch (err) {
    if (entry.attachment !== attachment) return;
    entry.attachment = null;
    setEmptySince(entry, null);
    // The page says so itself, and asks for its terminals again (below).
    if (__WEB__ && (err as { code?: string } | null)?.code === "webOffline") return;
    throw err;
  }
}

/** A server was connected again: its terminals went on meanwhile, and are watched again from their screens now. */
export function reattachHost(host: string) {
  if (isSsh(host)) reattach((task) => taskOn(task)?.host === host);
}

function reattach(on: (task: number) => boolean) {
  for (const [key, entry] of pool) {
    const [task, agent] = key.split(":").map(Number);
    const session = entry.wanted;
    if (session === null || !on(task)) continue;
    entry.attachment = null;
    // Another computer may have had it at another size, and one set here meanwhile didn't get there. Those off screen
    // give theirs when they are shown.
    // (In a browser the terminal has the server's size; what fits here is what `fit` says.)
    const size = __WEB__ ? fit({ task, agent }) : entry.opened && entry.el.isConnected ? entry.term : null;
    if (size) void api.resize({ task, agent }, size.rows, size.cols).catch(() => {});
    // One that ended meanwhile: the snapshot says so.
    void attach({ task, agent }, session).catch(() => {});
  }
}

/** 按容器大小调整列数和行数，返回新的尺寸。原来停在最新的输出上时，调整完还停在最新。 */
export function fit(ref: AgentRef): { rows: number; cols: number } | null {
  const entry = pool.get(agentKey(ref));
  if (!entry || isClosedShell(ref) || !entry.opened || !entry.el.isConnected) return null;
  const dims = entry.fit.proposeDimensions();
  // In a browser this is what the server is asked for; the terminal takes the size it answers with, which is another
  // window's when that one is in use (below).
  if (__WEB__) return dims ? { rows: dims.rows, cols: dims.cols } : null;
  if (!dims || (dims.cols === entry.term.cols && dims.rows === entry.term.rows)) {
    return { rows: entry.term.rows, cols: entry.term.cols };
  }
  const follow = atBottom(entry.term);
  const horizontalOnly = dims.rows === entry.term.rows && dims.cols !== entry.term.cols;
  if (horizontalOnly) entry.holdShiftUntil = performance.now() + RESIZE_SHIFT_HOLD_MS;
  const reflow = entry.reflowCursorLine && dims.cols < entry.term.cols;
  const cell = reflow ? cursorCell(entry.term) : null;
  entry.term.options.reflowCursorLine = reflow;
  entry.fit.fit();
  if (cell !== null) placeCursor(entry.term, cell);
  if (follow) entry.term.scrollToBottom();
  return { rows: entry.term.rows, cols: entry.term.cols };
}

if (__WEB__) {
  window.addEventListener("duolo:reconnected", () => reattach(() => true));
  // The size the server's terminal has now: what it writes next is laid out for it.
  window.addEventListener("duolo:terminal-size", (e) => {
    const { task, agent, rows, cols } = (e as CustomEvent<AgentRef & { rows: number; cols: number }>).detail;
    const entry = terminalFor({ task, agent });
    // After what was written before it, which xterm parses later; another size may be waiting there too.
    entry?.term.write("", () => {
      if (entry.term.rows === rows && entry.term.cols === cols) return;
      const follow = atBottom(entry.term);
      entry.term.resize(cols, rows);
      if (follow) entry.term.scrollToBottom();
    });
  });
}

/** The row the cursor's line starts on: the cursor's row, or the first of the rows it wraps over. */
function cursorLineStart(term: Terminal): number {
  const buf = term.buffer.active;
  let start = buf.baseY + buf.cursorY;
  while (start > 0 && buf.getLine(start)?.isWrapped) start--;
  return start;
}

/** Which cell of its line (counting the rows it wraps over) the cursor is on, in the normal screen. */
function cursorCell(term: Terminal): number | null {
  const buf = term.buffer.active;
  if (buf.type !== "normal") return null;
  return (buf.baseY + buf.cursorY - cursorLineStart(term)) * term.cols + buf.cursorX;
}

/**
 * Puts the cursor back on `cell` of its line after xterm reflowed that line, which keeps the cursor in the line but
 * not in its column: at a narrower width it stood at the right edge instead of after the prompt.
 */
function placeCursor(term: Terminal, cell: number) {
  const buf = term.buffer.active;
  const row = cursorLineStart(term) + Math.floor(cell / term.cols) - buf.baseY;
  const col = cell % term.cols;
  if (row < 0 || row >= term.rows || (row === buf.cursorY && col === buf.cursorX)) return;
  term.write(`\x1b[${row + 1};${col + 1}H`);
}

/**
 * 把 Agent 的输入框画成一块圆角浅色底（参考 Warp）。
 *
 * Claude Code 用上下两条横线（─）围出输入框。这里在光标上下找到这两条线：输入块覆盖中间的输入行，
 * 上下再留出内边距；横线染成输入块的颜色，正好落在内边距里看不出来。找不到横线时隐藏输入块。
 */
function paintInputBlock(entry: Entry, forceAlign = false) {
  const { term, block } = entry;
  const buf = term.buffer.active;
  const cursor = buf.baseY + buf.cursorY;
  const isRule = (y: number) => {
    const text = buf.getLine(y)?.translateToString(true).trim() ?? "";
    return text.length >= Math.min(20, term.cols / 2) && /^[─━]+$/.test(text);
  };
  let top = -1;
  let bottom = -1;
  // 普通屏幕和备用屏幕（新版 Claude Code 用备用屏幕）都适用。
  for (let y = cursor; y >= Math.max(0, cursor - INPUT_SEARCH_ROWS); y--) {
    if (isRule(y)) {
      top = y;
      break;
    }
  }
  for (let y = cursor; y <= Math.min(buf.length - 1, cursor + INPUT_SEARCH_ROWS); y++) {
    if (isRule(y)) {
      bottom = y;
      break;
    }
  }
  const found = top >= 0 && bottom > top + 1;

  // 输入块的位置每次都更新（滚动或改变窗口大小时行的位置会变）。
  const screen = entry.el.querySelector<HTMLElement>(".xterm-screen");
  const before = `${block.style.display}:${block.style.top}:${block.style.height}:${JSON.stringify(entry.hint)}`;
  const rowHeight = screen && term.rows > 0 ? screen.offsetHeight / term.rows : 0;
  if (screen && rowHeight) alignBottom(entry, screen, rowHeight, forceAlign);
  if (found && screen && rowHeight) {
    const first = top + 1 - buf.viewportY;
    const rows = bottom - top - 1;
    block.style.display = "block";
    block.style.top = `${screen.offsetTop + entry.shift + first * rowHeight - INPUT_PAD_Y}px`;
    block.style.height = `${rows * rowHeight + INPUT_PAD_Y * 2}px`;
    entry.hint = entry.composing ? null : emptyInput(term, top + 1, bottom - 1, screen, rowHeight, entry.shift);
  } else {
    block.style.display = "none";
    entry.hint = null;
  }
  if (`${block.style.display}:${block.style.top}:${block.style.height}:${JSON.stringify(entry.hint)}` !== before) {
    entry.blockListeners.forEach((listener) => listener());
  }

  const runs = found ? Array.from({ length: bottom - top - 1 }, (_, i) => plainRuns(term, top + 1 + i)) : [];
  const key = found ? `${top}:${bottom}:${term.cols}:${JSON.stringify(runs)}` : "";
  if (key === entry.input.key) return;
  entry.input.decorations.forEach((d) => d.dispose());
  entry.input = { key, decorations: [] };
  if (!found) return;
  const add = (y: number, options: { x?: number; width: number; foregroundColor?: string; backgroundColor?: string }) => {
    const marker = term.registerMarker(y - cursor);
    const decoration = marker && term.registerDecoration({ marker, ...options });
    if (decoration) entry.input.decorations.push(decoration);
  };
  // The input box color (`--input`), one step lighter than the terminal, like Warp's input area.
  // The rule lines are painted in it to hide them.
  const inputBg = cssColor("input");
  add(top, { width: term.cols, foregroundColor: inputBg });
  add(bottom, { width: term.cols, foregroundColor: inputBg });
  // 中间的行铺上同样的底色，透明背景上的字形渲染才不会带出黑底。只铺默认背景的格子：装饰的底色会盖掉格子
  // 自己的背景色，Claude Code 选择题上的标签（蓝底黑字）就只剩黑字了。
  runs.forEach((row, i) => row.forEach(([x, width]) => add(top + 1 + i, { x, width, backgroundColor: inputBg })));
}

/** 一行里用默认背景的几段（开始的列、列数）。有自己背景色的格子、反色显示的格子不算。 */
function plainRuns(term: Terminal, y: number): [number, number][] {
  const buf = term.buffer.active;
  const line = buf.getLine(y);
  if (!line) return [[0, term.cols]];
  const cell = buf.getNullCell();
  const runs: [number, number][] = [];
  let start = -1;
  for (let x = 0; x <= term.cols; x++) {
    const plain = x < term.cols && (!line.getCell(x, cell) || (cell.isBgDefault() && !cell.isInverse()));
    if (plain && start < 0) start = x;
    if (!plain && start >= 0) {
      runs.push([start, x - start]);
      start = -1;
    }
  }
  return runs;
}

/**
 * 输入框里除了开头的提示符（❯ > ›）什么都没有时，返回提示文字的位置（提示符后面，第一行）。
 * 用户打的字、Agent 灰着写的提示或建议，都算有内容，这时不显示，免得叠在一起。
 */
function emptyInput(term: Terminal, first: number, last: number, screen: HTMLElement, rowHeight: number, shift: number) {
  const buf = term.buffer.active;
  const lines: string[] = [];
  for (let y = first; y <= last; y++) lines.push(buf.getLine(y)?.translateToString(true) ?? "");
  const prompt = /^(\s*)([❯>›])\s?/.exec(lines[0] ?? "");
  const rest = [prompt ? lines[0].slice(prompt[0].length) : lines[0], ...lines.slice(1)];
  if (!prompt || rest.some((line) => line.trim())) return null;
  const cellWidth = screen.offsetWidth / term.cols;
  return {
    left: screen.offsetLeft + (prompt[1].length + 2) * cellWidth,
    top: screen.offsetTop + shift + (first - buf.viewportY) * rowHeight,
    height: rowHeight,
  };
}

/**
 * 输入框始终在底部（参考 Warp）：内容还没占满一屏时，把画面整体往下挪，让最后一行内容（或光标）贴着底边。
 * 只挪画面，终端的行数不变，Agent 看到的尺寸也不变；点击和选中按挪过的位置算，xterm 自己会换算。
 * 有回滚历史时不挪（上面空出来的地方没法显示历史），这时内容一般已经占满一屏。
 */
function alignBottom(entry: Entry, screen: HTMLElement, rowHeight: number, force = false) {
  if (!entry.bottomAlign) {
    if (entry.shiftTimer !== null) {
      window.clearTimeout(entry.shiftTimer);
      entry.shiftTimer = null;
    }
    if (entry.shift !== 0) {
      entry.shift = 0;
      screen.style.transform = "";
    }
    return;
  }
  const { term } = entry;
  const rowsChanged = entry.lastRows !== term.rows;
  entry.lastRows = term.rows;
  const buf = term.buffer.active;
  let rows = 0;
  if (buf.baseY === 0) {
    let last = buf.cursorY;
    for (let y = term.rows - 1; y > last; y--) {
      if (buf.getLine(y)?.translateToString(true).trim()) {
        last = y;
        break;
      }
    }
    rows = term.rows - 1 - last;
  }
  const shift = Math.round(rows * rowHeight);
  if (shift === entry.shift) {
    if (entry.shiftTimer !== null) {
      window.clearTimeout(entry.shiftTimer);
      entry.shiftTimer = null;
    }
    return;
  }
  // Hold the current offset briefly while a horizontal resize or screen clear redraws across multiple chunks,
  // so partial frames do not bounce the terminal content down and back up.
  if (!force && !rowsChanged && (performance.now() < entry.holdShiftUntil || shift > entry.shift)) {
    if (entry.shiftTimer !== null) window.clearTimeout(entry.shiftTimer);
    entry.shiftTimer = window.setTimeout(() => {
      entry.shiftTimer = null;
      if (entry.el.isConnected && !document.hidden) paintInputBlock(entry, true);
    }, ALIGN_SETTLE_MS);
    return;
  }
  if (entry.shiftTimer !== null) {
    window.clearTimeout(entry.shiftTimer);
    entry.shiftTimer = null;
  }
  entry.shift = shift;
  screen.style.transform = shift ? `translateY(${shift}px)` : "";
}

/** 输入块相对终端元素的位置，`hint` 见 `emptyInput`；Agent 没有显示输入框时为 null。 */
export function inputBlock(
  ref: AgentRef,
): { top: number; height: number; hint: { left: number; top: number; height: number } | null } | null {
  const entry = pool.get(agentKey(ref));
  if (!entry || entry.block.style.display !== "block") return null;
  return { top: entry.block.offsetTop, height: entry.block.offsetHeight, hint: entry.hint };
}

/** 输入块出现、消失或移动时回调，返回取消函数。 */
export function onInputBlockChange(ref: AgentRef, callback: () => void): () => void {
  const listeners = terminalFor(ref)?.blockListeners;
  if (!listeners) return () => {};
  listeners.add(callback);
  return () => listeners.delete(callback);
}

function disposeTerminal(key: string, entry: Entry) {
  if (pool.get(key) !== entry) return;
  pool.delete(key);
  entry.attachment = null;
  cancelPaint(entry);
  entry.disposeLabels();
  entry.term.dispose();
}

/** A closed shell cannot be reopened. The snapshot removing its tab may arrive after the reply. */
export async function closeShell(task: number, agent: number) {
  const closed = closedShells.get(task) ?? new Set<number>();
  closedShells.set(task, closed);
  await api.closeShell(task, agent);
  // A late reply must not affect a task that has already been disposed.
  if (closedShells.get(task) !== closed) return;
  closed.add(agent);
  const key = agentKey({ task, agent });
  const entry = pool.get(key);
  if (!entry) return;
  entry.attachment = null;
  if (!entry.el.parentElement) disposeTerminal(key, entry);
}

/** Release the terminals and invalidate their output channels when a task closes. */
export function disposeTask(task: number) {
  closedShells.delete(task);
  for (const [key, entry] of pool) {
    if (key.startsWith(`${task}:`)) disposeTerminal(key, entry);
  }
}
