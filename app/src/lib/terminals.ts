// 每个 Agent 一个常驻的 xterm 实例。切换任务时只是把它挂到另一个位置，
// 回滚历史和光标状态都保留，后台的 Agent 输出也会继续写进去。

import { Terminal, type IDecoration, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebglAddon } from "@xterm/addon-webgl";
import { WebLinksAddon } from "@xterm/addon-web-links";

import { agentKey, api, type AgentRef } from "./api";
import { isMac } from "./platform";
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
    background: "rgba(0, 0, 0, 0)", // fixed: transparent, not a color
  };
  for (const [key, name] of TERMINAL_COLORS) (theme as Record<string, string>)[key] = cssColor(name);
  return theme;
}

/** 终端字体：和 Warp 一样默认用 Hack；中文等字形回退到系统字体。 */
export const FONT_FAMILY =
  'Hack, "SF Mono", Menlo, "Cascadia Mono", Consolas, "DejaVu Sans Mono", "PingFang SC", "Hiragino Sans", "Apple SD Gothic Neo", "Microsoft YaHei", "Noto Sans CJK SC", monospace';

/** 输入块在输入行上下留出的内边距（像素），参考 Warp。要大于半行，才能盖住被隐藏的横线。 */
const INPUT_PAD_Y = 12;
/** 只在光标上下这么多行里找输入框的分隔线。 */
const INPUT_SEARCH_ROWS = 24;

interface Entry {
  term: Terminal;
  /** 当前输入框的装饰和它覆盖的行范围，范围不变时不重画。 */
  input: { key: string; decorations: IDecoration[] };
  /** 垫在终端文字下面的输入块（终端背景透明，所以能透出来）。 */
  block: HTMLDivElement;
  fit: FitAddon;
  el: HTMLDivElement;
  /** xterm 要在元素挂到页面上之后才能初始化渲染（需要测量字符尺寸）。 */
  opened: boolean;
  paintFrame: number | null;
  /** Only the current attachment may write into this terminal. */
  attachment: { session: number } | null;
  /** 只在显示时有：WebView 能同时用的 WebGL 有限（WebKit 大约 16 个），切走的终端要让出来（见 [`mount`]）。 */
  webgl: WebglAddon | null;
  /** 切走时停在最新的输出上：挂回来时照样停在最新（见 [`mount`]）。 */
  follow: boolean;
  /** 输入块位置变化时通知（录音条跟着它）。 */
  blockListeners: Set<() => void>;
  /** 画面往下挪了多少像素，见 `alignBottom`。 */
  shift: number;
  /** 输入框空着（连 Agent 的灰字提示都没有）时，提示文字放在哪；不该显示时为 null。 */
  hint: { left: number; top: number; height: number } | null;
  /** 最近发给 Agent 的几段输入，见 `recoverDroppedInput`。 */
  sent: { data: string; at: number }[];
  /** An input method is composing: its unfinished text is drawn at the cursor, where the hint is. */
  composing: boolean;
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
 * only once chosen: while composing, the line still looks empty, so the hint is hidden by hand.
 */
function followComposition(entry: Entry, textarea: HTMLTextAreaElement) {
  textarea.addEventListener("compositionstart", () => {
    entry.composing = true;
    hideHint(entry);
  });
  const end = () => {
    if (!entry.composing) return;
    entry.composing = false;
    schedulePaint(entry);
  };
  textarea.addEventListener("compositionend", end);
  // Some input methods end without saying so when the terminal loses focus.
  textarea.addEventListener("blur", end);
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
  // 输出里的网址：点一下用默认浏览器打开。按住拖动是选文字，不打开。
  // 两种链接：文字里看起来像网址的（WebLinksAddon），和程序用终端超链接（OSC 8）标出来的（Claude Code
  // 就这样输出链接）。后一种 xterm 默认先弹浏览器的确认框再 window.open，在桌面应用里打不开，换成一样的处理。
  //
  // 不用 xterm 的"点了链接"：它要同一个链接上先收到按下、再收到松开。macOS 的 WebView 里终端有焦点、开着第三方
  // 输入法时，按下要先经过输入法、比松开晚到（见 lib/focus.ts），xterm 就认为没点中。改成记住指针停在哪个链接上，
  // 自己看松开的那一下。
  let hovered: string | null = null;
  const hover = (_event: MouseEvent, uri: string) => {
    hovered = uri;
    if (linkHint) el.title = linkHint;
  };
  const leave = () => {
    hovered = null;
    el.removeAttribute("title");
  };
  const none = () => {};
  term.loadAddon(new WebLinksAddon(none, { hover, leave, urlRegex: URL_IN_TEXT }));
  term.options.linkHandler = { activate: none, hover, leave };
  term.unicode.activeVersion = "11";

  const el = document.createElement("div");
  el.className = "xterm-host";
  // 指针离开终端时暂时拿走它的焦点，见 lib/focus.ts。
  el.dataset.focusHome = "";
  // 按下的位置：松开时离得远（拖动选文字）就不算点链接。
  let down = { x: 0, y: 0 };
  el.addEventListener(
    "mousedown",
    (e) => {
      pressedInTerminal = true;
      down = { x: e.clientX, y: e.clientY };
    },
    true,
  );
  el.addEventListener(
    "mouseup",
    (e) => {
      if (!hovered || e.button !== 0 || term.hasSelection()) return;
      if (Math.abs(e.clientX - down.x) > 4 || Math.abs(e.clientY - down.y) > 4) return;
      void api.openUrl(hovered).catch(() => {});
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
    if (pcClipboard(term, e) || isAppShortcut(e)) return false;
    // ⇧↵ 换行：各个 Agent 的按键不同，由插件决定。
    if (e.type === "keydown" && e.key === "Enter" && e.shiftKey) {
      void api.newline(ref).catch(() => {});
      return false;
    }
    return true;
  });
  const entry: Entry = {
    term, fit, el, input: { key: "", decorations: [] }, block, opened: false,
    paintFrame: null, attachment: null, webgl: null, follow: true,
    blockListeners: new Set(), shift: 0, hint: null, sent: [], composing: false,
  };
  term.onData((data) => {
    entry.sent.push({ data, at: performance.now() });
    if (entry.sent.length > 8) entry.sent.shift();
    // What was typed shows once the agent echoes it; until then the hint would sit under it. Escape sequences (keys
    // that move, focus and mouse reports) put no text in the line.
    if (!data.startsWith("\x1b")) hideHint(entry);
    inputListener?.(ref, data);
    void api.write(ref, data).catch(() => {});
  });
  term.onWriteParsed(() => schedulePaint(entry));
  term.onResize(() => schedulePaint(entry));
  return entry;
}

// Keep parsing output for scrollback while hidden, but only scan lines and measure the visible terminal.
function schedulePaint(entry: Entry) {
  if (entry.paintFrame !== null || !entry.el.isConnected || document.hidden) return;
  entry.paintFrame = requestAnimationFrame(() => {
    entry.paintFrame = null;
    if (entry.el.isConnected && !document.hidden) paintInputBlock(entry);
  });
}

function cancelPaint(entry: Entry) {
  if (entry.paintFrame !== null) cancelAnimationFrame(entry.paintFrame);
  entry.paintFrame = null;
}

/**
 * 把 Agent 的终端挂到 `container` 里，返回卸载函数。切走前停在最新的输出上时，挂回来也停在最新。
 *
 * 切走的终端不显示，但 Agent 的输出照样写进去；不再占着 WebGL，挂回来时重新建一个，整屏重画。
 */
export function mount(ref: AgentRef, container: HTMLElement): () => void {
  const entry = terminalFor(ref);
  if (!entry) return () => {};
  const { term } = entry;
  container.appendChild(entry.el);
  if (!entry.opened) {
    entry.opened = true;
    term.open(entry.el);
    if (term.textarea) {
      recoverDroppedInput(entry, term.textarea);
      followComposition(entry, term.textarea);
    }
  }
  drawWithWebgl(entry);
  const syncVisibility = () => document.hidden ? cancelPaint(entry) : schedulePaint(entry);
  document.addEventListener("visibilitychange", syncVisibility);
  syncVisibility();
  if (entry.follow) term.scrollToBottom();
  return () => {
    // 这时元素可能已经不在页面上了（React 先拿下元素再清理），所以看 xterm 自己的数据。
    entry.follow = atBottom(term);
    document.removeEventListener("visibilitychange", syncVisibility);
    cancelPaint(entry);
    entry.webgl?.dispose();
    entry.webgl = null;
    entry.el.remove();
    if (isClosedShell(ref)) disposeTerminal(agentKey(ref), entry);
  };
}

/** 用 WebGL 画（比默认的快）；不支持或者被系统收回时用默认的。 */
function drawWithWebgl(entry: Entry) {
  if (entry.webgl) return;
  try {
    const webgl = new WebglAddon();
    webgl.onContextLoss(() => {
      webgl.dispose();
      if (entry.webgl === webgl) entry.webgl = null;
    });
    entry.term.loadAddon(webgl);
    entry.webgl = webgl;
  } catch {
    // 不支持 WebGL 时退回默认渲染。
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

/** Subscribe once per session and discard late messages from an earlier channel. */
export async function attach(ref: AgentRef, session: number) {
  const entry = terminalFor(ref);
  if (!entry || entry.attachment?.session === session) return;
  const attachment = { session };
  entry.attachment = attachment;
  entry.term.reset();
  try {
    await api.attach(ref, session, (bytes) => {
      if (entry.attachment === attachment) entry.term.write(bytes);
    });
  } catch (err) {
    if (entry.attachment !== attachment) return;
    entry.attachment = null;
    throw err;
  }
}

/** 按容器大小调整列数和行数，返回新的尺寸。原来停在最新的输出上时，调整完还停在最新。 */
export function fit(ref: AgentRef): { rows: number; cols: number } | null {
  const entry = pool.get(agentKey(ref));
  if (!entry || isClosedShell(ref) || !entry.opened || !entry.el.isConnected) return null;
  const follow = atBottom(entry.term);
  entry.fit.fit();
  if (follow) entry.term.scrollToBottom();
  return { rows: entry.term.rows, cols: entry.term.cols };
}

/**
 * 把 Agent 的输入框画成一块圆角浅色底（参考 Warp）。
 *
 * Claude Code 用上下两条横线（─）围出输入框。这里在光标上下找到这两条线：输入块覆盖中间的输入行，
 * 上下再留出内边距；横线染成输入块的颜色，正好落在内边距里看不出来。找不到横线时隐藏输入块。
 */
function paintInputBlock(entry: Entry) {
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
  if (screen && rowHeight) alignBottom(entry, screen, rowHeight);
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
function alignBottom(entry: Entry, screen: HTMLElement, rowHeight: number) {
  const { term } = entry;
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
  if (shift === entry.shift) return;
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
