// The phone's view of a computer's terminal (docs/mobile.md, "Terminal on the phone"), shared by iOS (WKWebView) and
// Android (WebView). Modeled on Orca's mobile terminal document: xterm.js draws what the computer's terminal shows.
// As Orca's phone fit (the default), the page works out how many columns and rows fit the phone at a readable size and
// asks for the terminal at that size (`fit`), so programs lay themselves out for the phone; in desktop width, the
// terminal stays at the computer's size and the page fits it to the phone's width. Two fingers zoom in either.
// Everything about the connection (frames, acknowledgements, input numbering, modifiers) is the native core's: this
// page only draws, measures and reports what was typed.
//
// Native -> page: window.duolo.receive({ t, ... })
//   init { theme, zoom, fontFamily, phoneFit }   write { seq, data (base64) }   reset { seq, cols, rows, data }
//   resize { cols, rows }   input { enabled }   focus   blur   paste { text }   clear   text   bottom   zoom { value }
//   phoneFit { on }
// Page -> native (post): ready   written { seq }   data { text }   modes { appCursor, bracketedPaste, mouse }
//   link { url }   text { text }   zoom { value }   tap   size { width, height }   scroll { text }
//   fit { cols, rows } (0 x 0: the computer's size)
(function () {
  "use strict";

  function post(message) {
    var json = JSON.stringify(message);
    if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.duolo) {
      window.webkit.messageHandlers.duolo.postMessage(json);
    } else if (window.DuoloBridge) {
      window.DuoloBridge.post(json);
    }
  }

  var FONT = '"SF Mono", Menlo, ui-monospace, "Roboto Mono", "Noto Sans Mono", "Droid Sans Mono", "PingFang SC", "Noto Sans CJK SC", monospace';
  // As the desktop's terminal (app/src/styles.css, --term-*).
  var THEME = {
    background: "#161616", foreground: "#d6d6d6", cursor: "#d6d6d6", cursorAccent: "#161616", selectionBackground: "#3a3a3a",
    black: "#1e1e1e", red: "#e0716c", green: "#8fc286", yellow: "#d9b45f", blue: "#7aa2d6", magenta: "#c493d1", cyan: "#71bcbc",
    white: "#d6d6d6", brightBlack: "#6b6b6b", brightRed: "#ec8a85", brightGreen: "#a6d49d", brightYellow: "#e6c57a",
    brightBlue: "#94b8e6", brightMagenta: "#d4aade", brightCyan: "#8dd0d0", brightWhite: "#f2f2f2"
  };
  var MIN_FONT = 4;
  var MAX_FONT = 28;
  var MIN_ZOOM = 0.5;
  var MAX_ZOOM = 4;
  // The font size at the phone's own size, before zooming (Orca's phone fit uses the same).
  var PHONE_FONT = 12;
  // The keyboard sliding in resizes the page many times: the size asked for waits for it to settle.
  var FIT_SETTLE_MS = 250;

  var frame = document.getElementById("frame");
  var host = document.getElementById("term");
  var fontFamily = FONT;
  var zoom = 1;
  var cols = 80;
  var rows = 24;
  var inputEnabled = false;
  var phoneFit = true;
  var asked = null;
  var fitTimer = 0;
  var modes = { appCursor: false, bracketedPaste: false, mouse: false };

  var term = new Terminal({
    allowProposedApi: true,
    cols: cols,
    rows: rows,
    scrollback: 5000,
    fontFamily: fontFamily,
    fontSize: 12,
    lineHeight: 1.0,
    theme: THEME,
    cursorBlink: false,
    disableStdin: true,
    convertEol: false,
    macOptionIsMeta: true,
    drawBoldTextInBrightColors: true,
    // The computer's terminal answers queries; the phone's answers are dropped by the native side (contract replies).
    windowsMode: false
  });
  var unicode = new Unicode11Addon.Unicode11Addon();
  term.loadAddon(unicode);
  term.unicode.activeVersion = "11";
  term.loadAddon(new WebLinksAddon.WebLinksAddon(function (_event, uri) { post({ t: "link", url: uri }); }));
  term.open(host);
  // xterm's own textarea never takes the keyboard: input methods (Android's Gboard in particular) rewrite and resend
  // what they compose, which xterm types again. The page's field does it as Orca's live input: see `field` below.
  if (term.textarea) {
    term.textarea.setAttribute("tabindex", "-1");
    term.textarea.addEventListener("focus", function () {
      term.textarea.blur();
      if (inputEnabled) field.focus();
    });
  }

  function reportModes() {
    var m = term.modes;
    var next = { appCursor: !!m.applicationCursorKeysMode, bracketedPaste: !!m.bracketedPasteMode, mouse: m.mouseTrackingMode !== "none" };
    if (next.appCursor !== modes.appCursor || next.bracketedPaste !== modes.bracketedPaste || next.mouse !== modes.mouse) {
      modes = next;
      post({ t: "modes", appCursor: next.appCursor, bracketedPaste: next.bracketedPaste, mouse: next.mouse });
    }
  }

  // Whether the program asked for SGR mouse reports (1006): xterm keeps its encoding to itself. The snapshot carries
  // the computer's terminal modes, so the page knows it from the start.
  var sgrMouse = false;
  function trackMouseEncoding(on) {
    return function (params) {
      for (var i = 0; i < params.length; i++) if (params[i] === 1006) sgrMouse = on;
      return false;
    };
  }
  term.parser.registerCsiHandler({ prefix: "?", final: "h" }, trackMouseEncoding(true));
  term.parser.registerCsiHandler({ prefix: "?", final: "l" }, trackMouseEncoding(false));

  // As Orca's routeScrollLines: a program that takes the mouse wheel, or a full-screen one (no scrollback here),
  // scrolls itself; it gets wheel reports, or arrow keys, as a computer's terminal sends them. "" when the phone
  // scrolls its own scrollback instead. `lines` < 0 is up.
  function wheelMode() {
    var m = term.modes.mouseTrackingMode;
    return m === "vt200" || m === "drag" || m === "any";
  }
  function scrollInput(lines, x, y) {
    var count = Math.min(Math.abs(lines), 32);
    if (count === 0) return "";
    var sequence = "";
    if (wheelMode()) {
      sequence = wheelSequence(lines < 0 ? 64 : 65, x, y);
    } else if (term.buffer.active.type !== "alternate") {
      return "";
    }
    if (!sequence) sequence = "\x1b" + (term.modes.applicationCursorKeysMode ? "O" : "[") + (lines < 0 ? "A" : "B");
    var out = "";
    for (var i = 0; i < count; i++) out += sequence;
    return out;
  }
  function wheelSequence(button, x, y) {
    var screen = host.querySelector(".xterm-screen");
    if (!screen) return "";
    var rect = screen.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return "";
    var col = Math.max(0, Math.min(cols - 1, Math.floor((x - rect.left) / (rect.width / cols)))) + 1;
    var row = Math.max(0, Math.min(rows - 1, Math.floor((y - rect.top) / (rect.height / rows)))) + 1;
    if (sgrMouse) return "\x1b[<" + button + ";" + col + ";" + row + "M";
    // Legacy reports past printable ASCII don't survive the bridge: arrows instead.
    if (button + 32 > 126 || col + 32 > 126 || row + 32 > 126) return "";
    return "\x1b[M" + String.fromCharCode(button + 32) + String.fromCharCode(col + 32) + String.fromCharCode(row + 32);
  }

  function decode(base64) {
    var binary = atob(base64 || "");
    var bytes = new Uint8Array(binary.length);
    for (var i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
    return bytes;
  }

  // The width of one cell at `size` px, as xterm lays it out (its measure is the same canvas text measure).
  var measure = document.createElement("canvas").getContext("2d");
  function cellWidth(size) {
    measure.font = size + "px " + fontFamily;
    return measure.measureText("W").width;
  }

  function clampFont(size) {
    return Math.max(MIN_FONT, Math.min(MAX_FONT, Math.floor(size * 10) / 10));
  }

  // A cell's height as xterm draws it at the current font size (its own measure once it has drawn), else a
  // generous guess: too many rows would hide the last one, where programs ask and are typed into.
  function cellHeight(size) {
    var core = term._core;
    var cell = core && core._renderService && core._renderService.dimensions && core._renderService.dimensions.css.cell;
    if (cell && cell.height > 0 && term.options.fontSize === size) return cell.height;
    return Math.ceil(size * 1.25);
  }

  // Phone fit: the phone's own font size (times the zoom) when the terminal is at most as wide as that fits, else (the
  // computer hasn't taken the phone's size yet, or can't) the size that fits its width. Desktop width: fitted to the
  // width, times the zoom; past the width, the frame scrolls sideways.
  function fit() {
    var width = frame.clientWidth - 12;
    if (width <= 0) return;
    var perPx = cellWidth(100) / 100;
    var own = clampFont(PHONE_FONT * zoom);
    var size;
    if (phoneFit && cols * perPx * own <= width + 1) {
      size = own;
    } else {
      size = clampFont((width / (cols * perPx)) * (phoneFit ? 1 : zoom));
    }
    if (term.options.fontSize !== size) term.options.fontSize = size;
    host.style.width = Math.max(width, Math.ceil(cols * perPx * size) + 2) + 12 + "px";
    // Rows fill the height as the computer's; the rest stays empty below.
    post({ t: "size", width: frame.clientWidth, height: frame.clientHeight });
    window.clearTimeout(fitTimer);
    fitTimer = window.setTimeout(askSize, FIT_SETTLE_MS);
  }

  // The size the terminal should be: what fits the phone at its own font size, or 0 x 0 for the computer's.
  function askSize() {
    var want = { cols: 0, rows: 0 };
    if (phoneFit) {
      var own = clampFont(PHONE_FONT * zoom);
      var width = frame.clientWidth - 12;
      var height = frame.clientHeight - 4;
      if (width <= 0 || height <= 0) return;
      want.cols = Math.floor(width / cellWidth(own));
      want.rows = Math.floor(height / cellHeight(own));
    }
    if (asked && asked.cols === want.cols && asked.rows === want.rows) return;
    asked = want;
    post({ t: "fit", cols: want.cols, rows: want.rows });
  }

  function resizeTo(c, r) {
    cols = Math.max(2, c | 0);
    rows = Math.max(1, r | 0);
    term.resize(cols, rows);
    fit();
  }

  // Typing, as Orca's live input (mobile/src/terminal/live-input, terminal-live-preedit-mirror.ts): the field holds
  // the line being typed and `sent` what of it the terminal already got. Each change sends the difference: DEL for
  // what no longer matches, then the new text. What the input method is still composing stays in the field until it
  // settles, so a rewritten or resent word is corrected rather than typed twice. Return sends a carriage return and
  // starts an empty field.
  var DEL = "\x7f";
  var field = document.getElementById("field");
  var sent = "";
  var composing = false;
  // iOS marks exactly what is pre-edit (pinyin, kana): all of it waits. Android's keyboards compose every word, also
  // plain English, so there only a trailing non-ASCII run waits and letters reach the terminal as they are typed (a
  // one-key prompt answers at once); Orca's rule for platforms without marked-text ranges.
  var marksPreedit = !/Android/i.test(navigator.userAgent);

  function send(text) {
    if (inputEnabled && text) post({ t: "data", text: text });
  }

  function commonPrefix(a, b) {
    var n = 0;
    while (n < a.length && n < b.length && a[n] === b[n]) n++;
    return n;
  }

  // Code points, so a surrogate pair (an emoji) is erased with one DEL as the terminal counts it.
  function mirror(commitHeld) {
    var have = Array.from(sent);
    var want = Array.from(field.value.replace(/\r?\n/g, ""));
    var stable = commonPrefix(have, want);
    var held = 0;
    if (!commitHeld && composing) {
      if (marksPreedit) {
        held = want.length - stable;
      } else {
        while (held < want.length - stable && want[want.length - 1 - held].codePointAt(0) > 0x7f) held++;
      }
    }
    var target = want.slice(0, want.length - held);
    var kept = Math.min(stable, target.length);
    send(DEL.repeat(have.length - kept) + target.slice(kept).join(""));
    sent = target.join("");
  }

  // Ends the field's line: what it holds goes to the terminal as it is, and the next keys start afresh.
  function settle() {
    mirror(true);
    field.value = "";
    sent = "";
  }

  var KEYS = {
    Escape: "\x1b", Esc: "\x1b", Tab: "\t", Backspace: DEL, Delete: "\x1b[3~", Insert: "\x1b[2~",
    PageUp: "\x1b[5~", PageDown: "\x1b[6~",
    F1: "\x1bOP", F2: "\x1bOQ", F3: "\x1bOR", F4: "\x1bOS", F5: "\x1b[15~", F6: "\x1b[17~", F7: "\x1b[18~",
    F8: "\x1b[19~", F9: "\x1b[20~", F10: "\x1b[21~", F11: "\x1b[23~", F12: "\x1b[24~"
  };
  var CURSOR = { ArrowUp: "A", ArrowDown: "B", ArrowRight: "C", ArrowLeft: "D", Home: "H", End: "F" };

  function keyBytes(e) {
    if (CURSOR[e.key]) return (modes.appCursor ? "\x1bO" : "\x1b[") + CURSOR[e.key];
    if (KEYS[e.key]) return KEYS[e.key];
    if (e.key.length === 1 && e.ctrlKey && !e.metaKey) {
      var code = e.key.toUpperCase().charCodeAt(0);
      if (code >= 64 && code <= 95) return String.fromCharCode(code - 64);
      if (e.key === " ") return "\x00";
    }
    if (e.key.length === 1 && e.altKey && !e.metaKey && !e.ctrlKey) return "\x1b" + e.key;
    return null;
  }

  field.addEventListener("compositionstart", function () { composing = true; });
  field.addEventListener("compositionend", function () {
    composing = false;
    mirror(false);
  });
  field.addEventListener("input", function (e) {
    if (e.inputType === "insertLineBreak" || e.inputType === "insertParagraph" || /\n/.test(field.value)) {
      composing = false;
      settle();
      send("\r");
      return;
    }
    mirror(false);
  });
  field.addEventListener("keydown", function (e) {
    if (!inputEnabled || e.isComposing || e.keyCode === 229) return;
    if (e.key === "Enter") {
      e.preventDefault();
      composing = false;
      settle();
      send("\r");
      return;
    }
    // In the field's text, erasing is the field's own edit: the difference reaches the terminal as DEL.
    if (e.key === "Backspace" && field.value) return;
    var bytes = keyBytes(e);
    if (bytes === null) return;
    e.preventDefault();
    settle();
    send(bytes);
  });
  field.addEventListener("paste", function (e) {
    e.preventDefault();
    paste((e.clipboardData && e.clipboardData.getData("text")) || "");
  });

  // Wrapped in bracketed paste when the program asked for it; line ends as Return, as xterm's own paste.
  function paste(text) {
    if (!text) return;
    settle();
    text = text.replace(/\r?\n/g, "\r");
    send(modes.bracketedPaste ? "\x1b[200~" + text + "\x1b[201~" : text);
  }

  function setInput(enabled) {
    if (!enabled) settle();
    inputEnabled = !!enabled;
    term.options.cursorBlink = inputEnabled;
    if (!inputEnabled) field.blur();
  }

  function bufferText() {
    var buffer = term.buffer.active;
    var lines = [];
    for (var i = 0; i < buffer.length; i++) {
      var line = buffer.getLine(i);
      lines.push(line ? line.translateToString(true) : "");
    }
    while (lines.length && lines[lines.length - 1] === "") lines.pop();
    return lines.join("\n");
  }

  window.duolo = {
    receive: function (message) {
      switch (message.t) {
        case "init":
          if (message.fontFamily) fontFamily = message.fontFamily + ", " + FONT;
          term.options.fontFamily = fontFamily;
          if (message.zoom) zoom = message.zoom;
          if (message.phoneFit === false) phoneFit = false;
          fit();
          break;
        case "phoneFit":
          phoneFit = !!message.on;
          fit();
          break;
        case "reset":
          term.reset();
          sgrMouse = false;
          resizeTo(message.cols, message.rows);
          term.write(decode(message.data), function () {
            reportModes();
            post({ t: "written", seq: message.seq });
          });
          break;
        case "write":
          term.write(decode(message.data), function () {
            reportModes();
            post({ t: "written", seq: message.seq });
          });
          break;
        case "resize":
          resizeTo(message.cols, message.rows);
          break;
        case "input":
          setInput(message.enabled);
          break;
        case "focus":
          if (inputEnabled) field.focus();
          break;
        case "blur":
          field.blur();
          break;
        case "paste":
          paste(message.text || "");
          break;
        case "clear":
          // The native side typed a key or a held modifier's chord itself: the field's line is over.
          field.value = "";
          sent = "";
          break;
        case "text":
          post({ t: "text", text: bufferText() });
          break;
        case "bottom":
          term.scrollToBottom();
          break;
        case "zoom":
          zoom = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, message.value || 1));
          fit();
          break;
      }
    }
  };

  // One finger drags the scrollback (xterm's own scrolling doesn't follow touch), or scrolls a program that scrolls
  // itself (scrollInput); two fingers zoom. A tap shows the keyboard when typing is on.
  var touch = null;
  function distance(t) {
    var dx = t[0].clientX - t[1].clientX;
    var dy = t[0].clientY - t[1].clientY;
    return Math.sqrt(dx * dx + dy * dy);
  }
  function lineHeight() {
    var row = host.querySelector(".xterm-rows > div");
    return (row && row.getBoundingClientRect().height) || term.options.fontSize * 1.2;
  }
  frame.addEventListener("touchstart", function (e) {
    if (e.touches.length === 2) {
      touch = { pinch: distance(e.touches), zoom: zoom };
    } else if (e.touches.length === 1) {
      touch = { x: e.touches[0].clientX, y: e.touches[0].clientY, scrollX: frame.scrollLeft, moved: false, rest: 0, at: Date.now() };
    }
  }, { passive: true });
  frame.addEventListener("touchmove", function (e) {
    if (!touch) return;
    if (touch.pinch && e.touches.length === 2) {
      zoom = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, touch.zoom * distance(e.touches) / touch.pinch));
      fit();
      e.preventDefault();
      return;
    }
    if (touch.pinch || e.touches.length !== 1) return;
    var t = e.touches[0];
    var dx = t.clientX - touch.x;
    var dy = t.clientY - touch.y;
    if (!touch.moved && Math.abs(dx) < 6 && Math.abs(dy) < 6) return;
    touch.moved = true;
    if (Math.abs(dx) > Math.abs(dy) && frame.scrollWidth > frame.clientWidth) {
      frame.scrollLeft = touch.scrollX - dx;
    } else {
      var h = lineHeight();
      var lines = (dy + touch.rest) / h;
      var whole = lines > 0 ? Math.floor(lines) : Math.ceil(lines);
      if (whole !== 0) {
        var input = scrollInput(-whole, t.clientX, t.clientY);
        if (input) post({ t: "scroll", text: input });
        else term.scrollLines(-whole);
        touch.rest = (dy + touch.rest) - whole * h;
        touch.y = t.clientY;
        touch.x = t.clientX;
      }
    }
    e.preventDefault();
  }, { passive: false });
  frame.addEventListener("touchend", function (e) {
    if (!touch) return;
    if (touch.pinch) {
      if (e.touches.length === 0) {
        post({ t: "zoom", value: zoom });
        touch = null;
      }
      return;
    }
    if (!touch.moved && Date.now() - touch.at < 500) {
      post({ t: "tap" });
      if (inputEnabled) field.focus();
    }
    touch = null;
  }, { passive: true });

  window.addEventListener("resize", fit);
  fit();
  post({ t: "ready" });
})();
