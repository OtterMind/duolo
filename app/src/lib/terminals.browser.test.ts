import { expect, it, vi } from "vitest";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import "../styles.css";
import { api } from "./api";
import { remoteTask } from "./hosts";
import { bindDocuments, type DocumentChoice } from "./documentLinks";
import { isMac, isWindows } from "./platform";
import { attach, closeShell, disposeTask, fit, inputBlock, mount, reattachHost, refreshTerminalColors, terminalFor } from "./terminals";

it("opens OSC 8 targets and wrapped file paths on click but not on drag", async () => {
  const ref = { task: 14, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  const task = { worktree: "/work" };
  const open = vi.spyOn(api, "openDocument").mockResolvedValue(undefined);
  const web = vi.spyOn(api, "openUrl").mockResolvedValue(undefined);
  const unbind = bindDocuments(host, task, vi.fn());
  const unmount = mount(ref, host);
  const { term, el } = terminalFor(ref)!;
  try {
    term.resize(28, 8);
    const output = "\x1b]8;;file:///tmp/iOS.png\x07View iOS\x1b]8;;\x07\r\n" +
      "图片 /tmp/very-long-path/image.png\r\n" +
      "\x1b]8;;ssh://other\x07Other\x1b]8;;\x07\r\nhttps://example.com\r\n" +
      "./before.md\r\n\x1b]7;file://myhost/tmp/a%20b\x07./issue#42.png\r\n" +
      "\x1b]7;file:///tmp/c\x07./after.md";
    await new Promise<void>((resolve) => term.write(output, resolve));
    await new Promise(requestAnimationFrame);
    const screen = el.querySelector(".xterm-screen")!;
    const click = (col: number, row: number, drag = 0) => {
      const bounds = screen.getBoundingClientRect();
      const clientX = bounds.left + (col + 0.5) * bounds.width / term.cols;
      const clientY = bounds.top + (row + 0.5) * bounds.height / term.rows;
      for (const type of ["mousemove", "mousedown", "mouseup"]) {
        screen.dispatchEvent(new MouseEvent(type, {
          bubbles: true, clientX: clientX + (type === "mouseup" ? drag : 0), clientY,
        }));
      }
    };
    click(1, 0, 10);
    expect(open).not.toHaveBeenCalled();
    click(1, 0);
    click(1, 2);
    click(1, 3);
    click(1, 4);
    click(1, 5);
    click(1, 6);
    click(1, 7);
    const write = async (output: string) => {
      await new Promise<void>((resolve) => term.write(output, resolve));
      await new Promise(requestAnimationFrame);
    };
    await write("\x1b[?1049h\x1b[7;1H./alternate.md");
    expect(term.buffer.active.getLine(6)?.translateToString(true)).toBe("./alternate.md");
    click(3, 6);
    expect(el.title).toBe("./alternate.md");
    await write("\x1b[?1049l");
    click(1, 7);
    click(1, 6);
    expect(open.mock.calls).toEqual([
      ["/tmp/iOS.png", task], ["/tmp/very-long-path/image.png", task],
      ["./before.md", task, ref], ["./issue#42.png", {worktree: "/tmp/a b"}], ["./after.md", {worktree: "/tmp/c"}],
      ["./alternate.md", {worktree: "/tmp/c"}], ["./after.md", {worktree: "/tmp/c"}],
      ["./issue#42.png", {worktree: "/tmp/a b"}],
    ]);
    expect(web.mock.calls).toEqual([["https://example.com"]]);
  } finally {
    unbind();
    unmount();
    disposeTask(ref.task);
    host.remove();
    vi.restoreAllMocks();
  }
});

it("shows files in the side panel, other apps for the rest, and a menu on right click", async () => {
  const ref = { task: 17, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  const task = { worktree: "/work" };
  const open = vi.spyOn(api, "openDocument").mockResolvedValue(undefined);
  const shown = { path: "src/a.rs", text: { content: "", firstLine: 1, shownLines: 1, totalLines: 1, truncated: false },
    preview: null, token: null, file: null, page: null, version: "1" };
  const read = vi.spyOn(api, "viewDocument").mockImplementation((path) =>
    Promise.resolve(path.endsWith(".pdf") ? { ...shown, path, text: null } : shown));
  const view = vi.fn();
  const choose = vi.fn<(choice: DocumentChoice) => void>();
  const unbind = bindDocuments(host, task, vi.fn(), choose, view);
  const unmount = mount(ref, host);
  const { term, el } = terminalFor(ref)!;
  try {
    term.resize(40, 8);
    await new Promise<void>((resolve) => term.write("src/a.rs:12\r\n/tmp/report.pdf", resolve));
    await new Promise(requestAnimationFrame);
    const screen = el.querySelector(".xterm-screen")!;
    const mouse = (types: string[], row: number, init: MouseEventInit = {}) => {
      const bounds = screen.getBoundingClientRect();
      const at = { clientX: bounds.left + 2.5 * bounds.width / term.cols, clientY: bounds.top + (row + 0.5) * bounds.height / term.rows };
      for (const type of types) screen.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, ...at, ...init }));
    };
    const click = ["mousemove", "mousedown", "mouseup"];
    mouse(click, 0);
    await vi.waitFor(() => expect(view).toHaveBeenCalledWith(shown, 12));
    expect(read).toHaveBeenCalledWith("src/a.rs", task, { cwd: undefined, terminal: ref, line: 12 });
    expect(open).not.toHaveBeenCalled();
    mouse(click, 1);
    await vi.waitFor(() => expect(open).toHaveBeenCalledWith("/tmp/report.pdf", task));
    mouse(click, 0, { metaKey: isMac, ctrlKey: !isMac });
    expect(open).toHaveBeenLastCalledWith("src/a.rs", task, ref);
    expect(view).toHaveBeenCalledTimes(1);
    mouse(["mousemove", "mousedown", "contextmenu", "mouseup"], 0, { button: 2 });
    expect(choose).toHaveBeenCalledTimes(1);
    choose.mock.calls[0][0].menu!.aside!();
    await vi.waitFor(() => expect(view).toHaveBeenCalledTimes(2));
  } finally {
    unbind();
    unmount();
    disposeTask(ref.task);
    host.remove();
    vi.restoreAllMocks();
  }
});

it("lets xterm force selection over a file in mouse tracking mode", async () => {
  const ref = { task: 15, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  const task = { worktree: "/work" };
  const open = vi.spyOn(api, "openDocument").mockResolvedValue(undefined);
  vi.spyOn(api, "write").mockResolvedValue(undefined);
  const unbind = bindDocuments(host, task, vi.fn());
  const unmount = mount(ref, host);
  const { term, el } = terminalFor(ref)!;
  try {
    term.resize(28, 8);
    await new Promise<void>((resolve) => term.write("\x1b[?1000h/tmp/image.png", resolve));
    await new Promise(requestAnimationFrame);
    expect(term.modes.mouseTrackingMode).not.toBe("none");
    const screen = el.querySelector(".xterm-screen")!;
    const bounds = screen.getBoundingClientRect();
    const mouse = (type: string, col: number, buttons: number, force = false) => {
      screen.dispatchEvent(new MouseEvent(type, {
        bubbles: true, cancelable: true, detail: 1, buttons,
        clientX: bounds.left + (col + 0.25) * bounds.width / term.cols,
        clientY: bounds.top + 0.5 * bounds.height / term.rows,
        altKey: force && isMac, shiftKey: force && !isMac,
      }));
    };
    mouse("mousemove", 1, 0);
    expect(el.title).toBe("/tmp/image.png");
    mouse("mousedown", 1, 1, true);
    mouse("mousemove", 8, 1, true);
    mouse("mouseup", 8, 0, true);
    expect(term.getSelection()).toContain("tmp");
    term.clearSelection();
    mouse("mousedown", 1, 1, true);
    mouse("mouseup", 1, 0);
    expect(open).not.toHaveBeenCalled();
    mouse("mousedown", 1, 1);
    mouse("mouseup", 1, 0);
    expect(open.mock.calls).toEqual([["/tmp/image.png", task]]);
  } finally {
    unbind();
    unmount();
    disposeTask(ref.task);
    host.remove();
    vi.restoreAllMocks();
  }
});

it("opens an underlined document label from the same agent without sending a mouse click to its preview", async () => {
  mockIPC(() => undefined, { shouldMockEvents: true });
  const ref = { task: 16, agent: 2 };
  const host = document.body.appendChild(document.createElement("div"));
  const task = { worktree: "/work" };
  const open = vi.spyOn(api, "openDocument").mockResolvedValue(undefined);
  const write = vi.spyOn(api, "write").mockResolvedValue(undefined);
  const message = { type: "message", speaker: "agent", ...ref, seq: 1, at: 1 } as const;
  const events = vi.spyOn(api, "taskEvents").mockResolvedValue([
    { ...message, text: "| [15 秒精简版](</tmp/Film 15s.mp4>) | [Slides](/tmp/one.pdf) | [Page](./page.html) | [film.mp4](/tmp/film.mp4) |" },
    { ...message, seq: 2, text: "[Slides](/tmp/one.pdf) [Slides](/tmp/two.pdf) [Web](/tmp/web.pdf) [Web](https://example.org) `[Code](/tmp/fake.mp4)`" },
    { ...message, seq: 3, agent: 1, text: "[Other](/tmp/other.mp4)" },
    { ...message, seq: 4, speaker: "user", text: "[User](/tmp/user.pdf)" },
  ]);
  const choose = vi.fn<(choice: DocumentChoice) => void>();
  const unbind = bindDocuments(host, task, vi.fn(), choose);
  const unmount = mount(ref, host);
  const { term, el } = terminalFor(ref)!;
  try {
    term.resize(50, 10);
    const line = (label: string) => "\x1b[4m" + label + "\x1b[24m";
    const output = ["15 秒精简版", "Slides", "Page", "Other", "User", "Web", "Code"].map(line);
    output.push("Page", "\x1b]8;;file:///tmp/explicit.pdf\x07" + line("Page") + "\x1b]8;;\x07", line("film.mp4"));
    await new Promise<void>((done) => term.write("\x1b[?1049h\x1b[?1003h\x1b[?1006h" + output.join("\r\n"), done));
    await new Promise(requestAnimationFrame);
    const screen = el.querySelector(".xterm-screen")!;
    const bounds = screen.getBoundingClientRect();
    const mouse = (type: string, row: number) => screen.dispatchEvent(new MouseEvent(type, {
      bubbles: true, cancelable: true, detail: 1, buttons: type === "mousedown" ? 1 : 0,
      clientX: bounds.left + 2.5 * bounds.width / term.cols,
      clientY: bounds.top + (row + 0.5) * bounds.height / term.rows,
    }));
    const click = (row: number) => {
      mouse("mousemove", row);
      mouse("mousedown", row);
      mouse("mouseup", row);
    };
    expect(events).not.toHaveBeenCalled();
    mouse("mousemove", 0);
    await vi.waitFor(() => expect(el.title).toBe("/tmp/Film 15s.mp4"));
    click(0);
    click(2);
    click(8);
    click(9);
    click(1);
    expect(choose.mock.calls[0][0].paths).toEqual(["/tmp/one.pdf", "/tmp/two.pdf"]);
    const nativeClicks = () => write.mock.calls.filter(([, data]) => data.includes("<0;")).length;
    expect(nativeClicks()).toBe(0);
    for (const row of [3, 4, 5, 6, 7]) click(row);
    expect(nativeClicks()).toBeGreaterThan(0);
    mouse("mousemove", 2);
    await emit("task-events", [{ ...message, seq: 5, text: "[Page](./other.html)" }]);
    click(2);
    const choice = choose.mock.calls[1][0];
    expect(choice.paths).toEqual(["./page.html", "./other.html"]);
    choice.open(choice.paths[1]);
    await emit("task-events", [{ ...ref, seq: 6, type: "conversation_started" }]);
    click(0);
    expect(open.mock.calls).toEqual([
      ["/tmp/Film 15s.mp4", task], ["./page.html", task, ref], ["/tmp/explicit.pdf", task],
      ["/tmp/film.mp4", task], ["./other.html", task, ref],
    ]);
    expect(events).toHaveBeenCalledTimes(1);
  } finally {
    unbind();
    unmount();
    disposeTask(ref.task);
    host.remove();
    vi.restoreAllMocks();
    clearMocks();
  }
});

it("keeps terminal output but defers input decorations while detached or hidden", async () => {
  const ref = { task: 12, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  const entry = terminalFor(ref)!;
  const write = (text: string) => new Promise<void>((resolve) => entry.term.write(text, resolve));
  const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  const rule = "─".repeat(30);
  const prompt = rule + "\r\ninput\r\n" + rule + "\x1b[A";
  const original = Object.getOwnPropertyDescriptor(document, "hidden");
  let hidden = false;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  const visibility = (value: boolean) => {
    hidden = value;
    document.dispatchEvent(new Event("visibilitychange"));
  };
  let unmount = mount(ref, host);
  try {
    await frame();
    unmount();
    await write(prompt);
    await frame();
    expect(entry.term.buffer.active.getLine(1)?.translateToString(true)).toBe("input");
    expect(entry.paintFrame).toBeNull();
    expect(inputBlock(ref)).toBeNull();
    unmount = mount(ref, host);
    await frame();
    expect(inputBlock(ref)).not.toBeNull();
    visibility(true);
    await write("\x1b[2J\x1b[Hnew output");
    await frame();
    expect(inputBlock(ref)).not.toBeNull();
    visibility(false);
    await frame();
    expect(inputBlock(ref)).toBeNull();
    expect(entry.term.buffer.active.getLine(0)?.translateToString(true)).toBe("new output");
  } finally {
    if (original) Object.defineProperty(document, "hidden", original);
    else Reflect.deleteProperty(document, "hidden");
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("does not recreate or reconnect a closed shell when a stale snapshot remounts its tab", async () => {
  const ref = { task: 13, agent: 1 };
  const host = document.body.appendChild(document.createElement("div"));
  const close = vi.spyOn(api, "closeShell").mockResolvedValue(undefined);
  const connect = vi.spyOn(api, "attach").mockResolvedValue(undefined);
  let unmount = mount(ref, host);
  const entry = terminalFor(ref)!;
  const dispose = vi.spyOn(entry.term, "dispose");
  try {
    await attach(ref, 4);
    await closeShell(ref.task, ref.agent);
    await attach(ref, 5);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(dispose).not.toHaveBeenCalled();
    unmount();
    expect(dispose).toHaveBeenCalledTimes(1);
    unmount = mount(ref, host);
    await attach(ref, 4);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(host.childElementCount).toBe(0);
    expect(terminalFor(ref)).toBeNull();
  } finally {
    connect.mockRestore();
    close.mockRestore();
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("draws dim text at half strength on a light page, on the terminal's background and on a cell's own", async () => {
  const ref = { task: 16, agent: 0 };
  const root = document.documentElement;
  root.style.setProperty("--bg", "#ffffff"); // fixed: a light theme
  root.style.setProperty("--term-foreground", "#202020"); // fixed: the same
  const host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 600px; height: 300px";
  const unmount = mount(ref, host);
  const { term, webgl } = terminalFor(ref)!;
  try {
    term.resize(20, 5);
    // Solid blocks, so the middle of a cell is the text's color whatever the font.
    await new Promise<void>((resolve) => term.write("\x1b[2m██\x1b[48;2;240;240;240m██\x1b[0m██\r\n", resolve));
    const canvas = webgl!.canvases.find((c) => c.getContext("webgl2"))!;
    // The canvas over a white page. It can only be read right after it is drawn.
    const shown = () => new Promise<number[]>((resolve) => {
      const drawn = term.onRender(() => {
        drawn.dispose();
        const page = document.createElement("canvas");
        page.width = canvas.width;
        page.height = canvas.height;
        const context = page.getContext("2d")!;
        context.fillStyle = "white";
        context.fillRect(0, 0, page.width, page.height);
        context.drawImage(canvas, 0, 0);
        const cell = { width: canvas.width / term.cols, height: canvas.height / term.rows };
        resolve([0, 2, 4].map((x) => context.getImageData(Math.floor((x + 0.5) * cell.width), Math.floor(cell.height / 2), 1, 1).data[0]));
      });
      term.refresh(0, term.rows - 1);
    });
    const near = (value: number) => expect.closeTo(value, -1); // within 5 of 255
    // Halfway from #202020 to white, halfway from #202020 to #f0f0f0, and #202020 itself.
    await expect.poll(shown).toEqual([near(0x90), near(0x88), near(0x20)]);
  } finally {
    unmount();
    disposeTask(ref.task);
    host.remove();
    root.style.removeProperty("--bg");
    root.style.removeProperty("--term-foreground");
  }
});

it("gives the WebGL context back when taken out or while the window is hidden", async () => {
  const ref = { task: 15, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 600px; height: 300px";
  const original = Object.getOwnPropertyDescriptor(document, "hidden");
  let hidden = false;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  const visibility = (value: boolean) => {
    hidden = value;
    document.dispatchEvent(new Event("visibilitychange"));
  };
  let unmount = mount(ref, host);
  const entry = terminalFor(ref)!;
  const released = (webgl: typeof entry.webgl) => webgl!.canvases.every((canvas) => canvas.width === 0 && !canvas.isConnected);
  try {
    let webgl = entry.webgl;
    expect(webgl).not.toBeNull();
    visibility(true);
    expect(entry.webgl).toBeNull();
    expect(released(webgl)).toBe(true);
    visibility(false);
    webgl = entry.webgl;
    expect(webgl).not.toBeNull();
    unmount();
    expect(entry.webgl).toBeNull();
    expect(released(webgl)).toBe(true);
    unmount = mount(ref, host);
    expect(entry.webgl).not.toBeNull();
  } finally {
    if (original) Object.defineProperty(document, "hidden", original);
    else Reflect.deleteProperty(document, "hidden");
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("reflows the prompt line when the terminal gets narrower but leaves it when it gets wider", async () => {
  const ref = { task: 23, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 900px; height: 200px";
  const unmount = mount(ref, host);
  const entry = terminalFor(ref)!;
  const { term } = entry;
  const write = (data: string) => new Promise<void>((resolve) => term.write(data, resolve));
  const buf = () => term.buffer.active;
  const row = (y: number) => buf().getLine(y)?.translateToString(true) ?? "";
  try {
    // As on Windows (see `reflowsCursorLine`).
    entry.reflowCursorLine = true;
    fit(ref);
    const prompt = "PS " + "x".repeat(60) + "> ";
    expect(term.cols).toBeGreaterThan(prompt.length);
    await write("out\r\n" + prompt);
    host.style.width = "300px";
    fit(ref);
    const narrow = term.cols;
    const end = [1 + Math.floor(prompt.length / narrow), prompt.length % narrow];
    expect([1, 2, 3].map(row).join("").trimEnd()).toBe(prompt.trimEnd());
    await write("");
    expect([buf().cursorY, buf().cursorX]).toEqual(end);
    host.style.width = "900px";
    fit(ref);
    expect(term.cols).toBeGreaterThan(narrow);
    expect([buf().cursorY, buf().cursorX]).toEqual(end);
    await write("echo");
    expect(row(end[0])).toBe(prompt.slice((end[0] - 1) * narrow) + "echo");
  } finally {
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("marks alternate-screen wheel arrows as scroll input while keyboard Up stays plain input", async () => {
  const ref = { task: 24, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 600px; height: 200px";
  const spy = vi.spyOn(api, "write").mockResolvedValue();
  const unmount = mount(ref, host);
  const { term, el } = terminalFor(ref)!;
  try {
    await new Promise<void>((resolve) => term.write("\x1b[?1049hhello", resolve));
    const target = el.querySelector<HTMLElement>(".xterm-screen") ?? el;
    target.dispatchEvent(new WheelEvent("wheel", { deltaY: -120, bubbles: true, cancelable: true }));
    expect(spy).toHaveBeenCalledWith(ref, expect.stringMatching(/^(?:\x1b(?:\[|O)A)+$/), true);
    spy.mockClear();
    // Once the wheel event is over (after a task, not only a microtask), a keyboard Up arrow is plain input.
    await new Promise((resolve) => setTimeout(resolve, 0));
    term.focus();
    term.textarea!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", code: "ArrowUp", keyCode: 38, bubbles: true, cancelable: true }));
    expect(spy).toHaveBeenCalledWith(ref, "\x1b[A");
  } finally {
    spy.mockRestore();
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("commits English switched via CapsLock in a Chinese IME once and clears stale textarea text", () => {
  const ref = { task: 25, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 600px; height: 200px";
  const spy = vi.spyOn(api, "write").mockResolvedValue();
  const unmount = mount(ref, host);
  const { term } = terminalFor(ref)!;
  const textarea = term.textarea!;
  const sent = () => spy.mock.calls.map(([, data]) => data);
  vi.useFakeTimers();
  try {
    term.focus();

    // Case 1: Real macOS WKWebView CapsLock IME-switch sequence — CapsLock (20) is followed ~10ms later by
    // a synthetic `Unidentified` (keyCode 0, isComposing: true) keydown ~100ms before `compositionend`.
    // Must not prematurely flush the syllable-spaced preedit ("de e") or duplicate the committed word ("dee").
    textarea.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    textarea.value = "de e";
    textarea.dispatchEvent(new CompositionEvent("compositionupdate", { data: "de e", bubbles: true }));
    textarea.dispatchEvent(new KeyboardEvent("keyup", { key: "e", code: "KeyE", keyCode: 69, isComposing: true, bubbles: true }));
    vi.advanceTimersByTime(1);
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "CapsLock", code: "CapsLock", keyCode: 20, isComposing: true, bubbles: true }));
    vi.advanceTimersByTime(10);
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Unidentified", code: "Unidentified", keyCode: 0, isComposing: true, bubbles: true }));
    expect(sent()).toEqual([]);
    vi.advanceTimersByTime(100);
    textarea.value = "";
    textarea.dispatchEvent(new InputEvent("input", { inputType: "deleteCompositionText", data: null, isComposing: true, bubbles: true }));
    textarea.value = "dee";
    textarea.dispatchEvent(new InputEvent("input", { inputType: "insertFromComposition", data: "dee", isComposing: true, bubbles: true }));
    textarea.dispatchEvent(new CompositionEvent("compositionend", { data: "dee", bubbles: true }));
    vi.advanceTimersByTime(30);
    expect(sent()).toEqual(["dee"]);
    expect(textarea.value).toBe("");
    spy.mockClear();

    // Case 2: Back-to-back compositions (second starts before first flushes) still send both in order.
    textarea.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    textarea.value = "abc";
    textarea.dispatchEvent(new CompositionEvent("compositionupdate", { data: "abc", bubbles: true }));
    textarea.dispatchEvent(new CompositionEvent("compositionend", { data: "abc", bubbles: true }));
    textarea.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    textarea.value = "abcdef";
    textarea.dispatchEvent(new CompositionEvent("compositionupdate", { data: "def", bubbles: true }));
    textarea.dispatchEvent(new CompositionEvent("compositionend", { data: "def", bubbles: true }));
    vi.advanceTimersByTime(30);
    expect(sent().join("")).toBe("abcdef");
    expect(textarea.value).toBe("");
    spy.mockClear();

    // Case 3: Direct-commit Shift+punctuation recovery outside composition still works.
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Shift", code: "ShiftLeft", keyCode: 16, shiftKey: true, bubbles: true }));
    textarea.value = "\uff1f";
    textarea.dispatchEvent(new InputEvent("input", { inputType: "insertText", data: "\uff1f", composed: true, bubbles: true }));
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Process", code: "Slash", keyCode: 229, shiftKey: true, bubbles: true }));
    vi.advanceTimersByTime(30);
    expect(sent()).toEqual(["\uff1f"]);
    spy.mockClear();

    // Case 4: Ctrl+C is still delivered even if a browser marks `isComposing: true`.
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "c", code: "KeyC", keyCode: 67, ctrlKey: true, isComposing: true, bubbles: true }));
    expect(sent()).toEqual(["\x03"]);
  } finally {
    vi.useRealTimers();
    spy.mockRestore();
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("maps Ctrl+Backspace to Ctrl+W (\\x17) and macOS Cmd+Backspace to Ctrl+U (\\x15)", () => {
  const ref = { task: 26, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 600px; height: 200px";
  const spy = vi.spyOn(api, "write").mockResolvedValue();
  const unmount = mount(ref, host);
  const { term } = terminalFor(ref)!;
  const textarea = term.textarea!;
  const sent = () => spy.mock.calls.map(([, data]) => data);
  try {
    term.focus();

    // Ctrl+Backspace deletes the previous word on all platforms.
    const ctrlBs = new KeyboardEvent("keydown", { key: "Backspace", code: "Backspace", keyCode: 8, ctrlKey: true, bubbles: true, cancelable: true });
    textarea.dispatchEvent(ctrlBs);
    expect(ctrlBs.defaultPrevented).toBe(true);
    expect(sent()).toEqual(["\x17"]);
    spy.mockClear();

    // Composing Ctrl+Backspace (including WebKit's post-composition keyCode 229) must not emit `\x17`.
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", code: "Backspace", keyCode: 8, ctrlKey: true, isComposing: true, bubbles: true, cancelable: true }));
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", code: "Backspace", keyCode: 229, ctrlKey: true, bubbles: true, cancelable: true }));
    expect(sent()).toEqual([]);
    spy.mockClear();

    if (isMac) {
      textarea.value = "stale";
      const cmdBs = new KeyboardEvent("keydown", { key: "Backspace", code: "Backspace", keyCode: 8, metaKey: true, bubbles: true, cancelable: true });
      textarea.dispatchEvent(cmdBs);
      expect(cmdBs.defaultPrevented).toBe(true);
      expect(sent()).toEqual(["\x15"]);
      expect(textarea.value).toBe("");
      spy.mockClear();

      textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", code: "Backspace", keyCode: 8, metaKey: true, isComposing: true, bubbles: true, cancelable: true }));
      textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", code: "Backspace", keyCode: 229, metaKey: true, bubbles: true, cancelable: true }));
      expect(sent()).toEqual([]);
      spy.mockClear();
    }

    // Plain Backspace still sends DEL (`\x7f`), and Alt/Option+Backspace still sends ESC+DEL (`\x1b\x7f`).
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", code: "Backspace", keyCode: 8, bubbles: true, cancelable: true }));
    textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", code: "Backspace", keyCode: 8, altKey: true, bubbles: true, cancelable: true }));
    expect(sent()).toEqual(["\x7f", "\x1b\x7f"]);
  } finally {
    spy.mockRestore();
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("maps Cmd+Left/Right to line bounds and Option/Linux Ctrl+Left/Right to word jumps", () => {
  const ref = { task: 110, agent: 0 };
  const host = document.createElement("div");
  document.body.appendChild(host);
  host.style.cssText = "width: 600px; height: 200px";
  const spy = vi.spyOn(api, "write").mockResolvedValue();
  const unmount = mount(ref, host);
  const { term } = terminalFor(ref)!;
  const textarea = term.textarea!;
  const sent = () => spy.mock.calls.map(([, data]) => data);
  const press = (key: "ArrowLeft" | "ArrowRight", init: KeyboardEventInit = {}) => {
    const ev = new KeyboardEvent("keydown", {
      key,
      code: key,
      keyCode: key === "ArrowLeft" ? 37 : 39,
      bubbles: true,
      cancelable: true,
      ...init,
    });
    textarea.dispatchEvent(ev);
    return ev;
  };
  try {
    term.focus();

    if (isMac) {
      // Cmd+Left/Right jumps to line start/end.
      const cmdLeft = press("ArrowLeft", { metaKey: true });
      const cmdRight = press("ArrowRight", { metaKey: true });
      expect(cmdLeft.defaultPrevented).toBe(true);
      expect(cmdRight.defaultPrevented).toBe(true);
      expect(sent()).toEqual(["\x01", "\x05"]);
      spy.mockClear();

      // Option+Left/Right jumps by word.
      const optLeft = press("ArrowLeft", { altKey: true });
      const optRight = press("ArrowRight", { altKey: true });
      expect(optLeft.defaultPrevented).toBe(true);
      expect(optRight.defaultPrevented).toBe(true);
      expect(sent()).toEqual(["\x1bb", "\x1bf"]);
      spy.mockClear();

      // Ctrl+Left/Right keeps xterm's native sequences on macOS (for tmux/vim).
      press("ArrowLeft", { ctrlKey: true });
      press("ArrowRight", { ctrlKey: true });
      expect(sent()).toEqual(["\x1b[1;5D", "\x1b[1;5C"]);
      spy.mockClear();

      // Cmd+Option+Left/Right stays reserved for pane switching (`prev-pane` / `next-pane`).
      press("ArrowLeft", { metaKey: true, altKey: true });
      press("ArrowRight", { metaKey: true, altKey: true });
      expect(sent()).toEqual([]);
      spy.mockClear();
    } else if (!isWindows) {
      // Ctrl+Left/Right jumps by word on Linux.
      const ctrlLeft = press("ArrowLeft", { ctrlKey: true });
      const ctrlRight = press("ArrowRight", { ctrlKey: true });
      expect(ctrlLeft.defaultPrevented).toBe(true);
      expect(ctrlRight.defaultPrevented).toBe(true);
      expect(sent()).toEqual(["\x1bb", "\x1bf"]);
      spy.mockClear();
    } else {
      // Ctrl+Left/Right keeps xterm's native sequences on Windows.
      press("ArrowLeft", { ctrlKey: true });
      press("ArrowRight", { ctrlKey: true });
      expect(sent()).toEqual(["\x1b[1;5D", "\x1b[1;5C"]);
      spy.mockClear();
    }

    // Composing events (including WebKit keyCode 229 after compositionend) must not emit cursor jump sequences.
    if (isMac) {
      press("ArrowLeft", { metaKey: true, isComposing: true });
      press("ArrowRight", { metaKey: true, keyCode: 229 });
      press("ArrowRight", { altKey: true, isComposing: true });
      press("ArrowLeft", { altKey: true, keyCode: 229 });
    } else if (!isWindows) {
      press("ArrowLeft", { ctrlKey: true, isComposing: true });
      press("ArrowRight", { ctrlKey: true, keyCode: 229 });
    }
    expect(sent()).toEqual([]);
    spy.mockClear();

    // Plain arrows still emit standard CSI cursor movement.
    press("ArrowLeft");
    press("ArrowRight");
    expect(sent()).toEqual(["\x1b[D", "\x1b[C"]);
  } finally {
    spy.mockRestore();
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("holds alignBottom steady across synchronized output and horizontal resize redraws", async () => {
  const ref = { task: 109, agent: 0 };
  const host = document.createElement("div");
  document.body.appendChild(host);
  host.style.cssText = "width: 600px; height: 400px";
  const unmount = mount(ref, host);
  const entry = terminalFor(ref)!;
  const { term } = entry;
  const write = (data: string) => new Promise<void>((resolve) => term.write(data, resolve));
  const waitFrames = () =>
    new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
  try {
    fit(ref);
    await write("line 1\r\nline 2\r\nline 3\r\nline 4\r\nline 5\r\nline 6\r\nline 7\r\nline 8");
    await waitFrames();
    const screen = host.querySelector<HTMLElement>(".xterm-screen")!;
    const initialTransform = screen.style.transform;
    expect(initialTransform).toMatch(/^translateY\(\d+px\)$/);

    // Mid-synchronized-output screen clear must not jump `alignBottom` before `\x1b[?2026l`.
    await write("\x1b[?2026h\x1b[2J\x1b[Hheader");
    await waitFrames();
    expect(screen.style.transform).toBe(initialTransform);

    await write("\r\nline 2\r\nline 3\r\nline 4\r\nline 5\r\nline 6\r\nline 7\r\nline 8\x1b[?2026l");
    await waitFrames();
    expect(screen.style.transform).toBe(initialTransform);

    // Horizontal resize followed by a multi-chunk clear + redraw holds the offset steady.
    host.style.width = "820px";
    fit(ref);
    await write("\x1b[2J\x1b[Hheader");
    await waitFrames();
    expect(screen.style.transform).toBe(initialTransform);

    await write("\r\nline 2\r\nline 3\r\nline 4\r\nline 5\r\nline 6\r\nline 7\r\nline 8");
    await waitFrames();
    expect(screen.style.transform).toBe(initialTransform);

    // A genuine screen clear that stays short still settles to the bottom after ALIGN_SETTLE_MS.
    await write("\x1b[2J\x1b[Honly one line");
    await new Promise((resolve) => setTimeout(resolve, 140));
    expect(screen.style.transform).not.toBe(initialTransform);
    expect(screen.style.transform).toMatch(/^translateY\(\d+px\)$/);
  } finally {
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("keeps shell terminals top-aligned when mounted with bottomAlign disabled", async () => {
  const ref = { task: 111, agent: 1 };
  const host = document.createElement("div");
  document.body.appendChild(host);
  host.style.cssText = "width: 600px; height: 320px";
  const unmount = mount(ref, host, false, false);
  const { term } = terminalFor(ref)!;
  try {
    fit(ref);
    await new Promise<void>((resolve) => term.write("prompt% ", resolve));
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const screen = host.querySelector<HTMLElement>(".xterm-screen")!;
    expect(screen.style.transform).toBe("");
  } finally {
    unmount();
    disposeTask(ref.task);
    host.remove();
  }
});

it("shows a terminal opened while its server was away once that is back", async () => {
  const ref = { task: remoteTask("ssh:box", 3), agent: 0 };
  const connect = vi.spyOn(api, "attach").mockRejectedValue({ code: "hostNotConnected" });
  try {
    await expect(attach(ref, 4)).rejects.toMatchObject({ code: "hostNotConnected" });
    // Gone again under the first try.
    reattachHost("ssh:box");
    await new Promise((done) => setTimeout(done, 10));
    connect.mockResolvedValue(undefined);
    reattachHost("ssh:box");
    expect(connect.mock.calls.map(([, session]) => session)).toEqual([4, 4, 4]);
  } finally {
    connect.mockRestore();
    disposeTask(ref.task);
  }
});

it("gives a server its terminals' sizes again once it is back, but only those on screen", async () => {
  const [shown, hidden] = [3, 4].map((id) => ({ task: remoteTask("ssh:box", id), agent: 0 }));
  const host = document.body.appendChild(document.createElement("div"));
  host.style.cssText = "width: 640px; height: 320px;";
  const connect = vi.spyOn(api, "attach").mockResolvedValue(undefined);
  const resize = vi.spyOn(api, "resize").mockResolvedValue(undefined);
  const unmount = mount(shown, host);
  try {
    const size = fit(shown)!;
    await attach(shown, 1);
    await attach(hidden, 1);
    // Another computer had it at another size, or it was changed here while the server was away.
    reattachHost("ssh:box");
    expect(resize.mock.calls).toEqual([[shown, size.rows, size.cols]]);
  } finally {
    unmount();
    connect.mockRestore();
    resize.mockRestore();
    disposeTask(shown.task);
    disposeTask(hidden.task);
    host.remove();
  }
});

it("outlines the light input block without recoloring the terminal's ANSI palette", async () => {
  const ref = { task: 91, agent: 0 };
  const host = document.body.appendChild(document.createElement("div"));
  const style = document.documentElement.style;
  const original = style.cssText;
  try {
    style.colorScheme = "light";
    style.setProperty("--bg", "#ffffff"); // fixed: the light theme
    style.setProperty("--line-strong", "#d0d7de"); // fixed: the light theme
    style.setProperty("--term-blue", "#0969da"); // fixed: ANSI blue
    style.setProperty("--term-bright-blue", "#218bff"); // fixed: bright ANSI blue
    const { term, block, el } = terminalFor(ref)!;
    // Open the DOM renderer to inspect the colors of the text and the prompt independently.
    host.appendChild(el);
    term.open(el);
    const rule = "─".repeat(30);
    await new Promise<void>((done) => term.write(`\x1b[34mBlue\x1b[94mBright\x1b[0m\r\n${rule}\r\ninput\r\n${rule}\x1b[A`, done));
    await expect.poll(() => inputBlock(ref)).not.toBeNull();
    const shadow = () => getComputedStyle(block).boxShadow;
    expect(shadow()).toContain("rgb(208, 215, 222)"); // fixed: outline in the light theme
    const blue = () => host.querySelector(".xterm-rows span")!;
    await expect.poll(() => blue()?.textContent).toBe("Blue");
    expect(getComputedStyle(blue()).color).toBe("rgb(9, 105, 218)"); // fixed: ANSI blue
    expect(getComputedStyle(blue().nextElementSibling!).color).toBe("rgb(33, 139, 255)"); // fixed: bright ANSI blue
    style.colorScheme = "dark";
    refreshTerminalColors();
    expect(shadow()).not.toContain("rgb(208, 215, 222)"); // fixed: no light outline
  } finally {
    disposeTask(ref.task);
    host.remove();
    style.cssText = original;
  }
});
