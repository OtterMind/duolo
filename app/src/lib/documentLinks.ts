import type { IMarker, Terminal } from "@xterm/xterm";
import { listen } from "@tauri-apps/api/event";
import { fromMarkdown } from "mdast-util-from-markdown";
import { visit } from "unist-util-visit";
import { api, type AgentRef, type Task, type TaskEvent } from "./api";
import { canRevealLocally } from "./hosts";

/** Decode a local link once. Never turn a protocol or a network share into a worktree path. */
export function documentPath(uri: string): string | null {
  let path = uri.split(/[?#]/, 1)[0];
  if (/^file:/i.test(path)) {
    const local = /^file:(?:\/\/(?:localhost)?)?(\/[^/].*)$/i.exec(path);
    if (!local) return null;
    path = local[1];
  }
  try {
    path = decodeURIComponent(path);
  } catch {
    return null;
  }
  return localPath(path.replace(/^\/(?=[a-z]:[\\/])/i, ""));
}

const DRIVE_ROOT = /^[a-z]:[\\/]/i;

function localPath(input: string): string | null {
  let path = input;
  if (/[\\/.]/.test(path)) path = path.replace(/:\d+(?::\d+)?$/, "");
  if (!path || /[\x00-\x1f\x7f]/.test(path) || /^(?:\\|\/[\\/])/.test(path)) return null;
  if (path.replace(DRIVE_ROOT, "").includes(":")) return null;
  return path;
}

// Persistent terminals are moved between DOM parents. Resolve relative paths in the
// task that currently displays the link, without retaining an old task in the terminal.
const OPEN_DOCUMENT = "duolo:open-document";

type Position = { x: number; y: number };
interface DocumentRequest { paths: string[]; cwd?: string; terminal?: AgentRef; at?: Position }
export interface DocumentChoice { paths: string[]; at: Position; open(path: string): void }

export function requestDocument(element: HTMLElement, request: string | DocumentRequest) {
  const detail = typeof request === "string" ? { paths: [request] } : request;
  element.dispatchEvent(new CustomEvent<DocumentRequest>(OPEN_DOCUMENT, { bubbles: true, detail }));
}

export function bindDocuments(
  element: HTMLElement,
  task: Pick<Task, "worktree" | "host">,
  onError: (err: unknown) => void,
  choose?: (choice: DocumentChoice) => void,
) {
  if (!canRevealLocally(task.host)) return () => {};
  const handle = (event: Event) => {
    const { paths, cwd, terminal, at } = (event as CustomEvent<DocumentRequest>).detail;
    const open = (path: string) => {
      const relative = !/^(?:[a-z]:[\\/]|\/|~\/)/i.test(path);
      const base = relative && cwd ? { ...task, worktree: cwd } : task;
      const ref = relative && !cwd && terminal && !task.host ? terminal : undefined;
      void (ref ? api.openDocument(path, base, ref) : api.openDocument(path, base)).catch(onError);
    };
    if (paths.length === 1) open(paths[0]);
    else if (paths.length && at) choose?.({ paths, at, open });
  };
  element.addEventListener(OPEN_DOCUMENT, handle);
  return () => element.removeEventListener(OPEN_DOCUMENT, handle);
}

// Preserve quoted names, shell escapes and parentheses. A plain filename is not a URI.
// Match the whole label and title for hit testing, capturing just the destination.
const DESTINATION = /!?\[[^\]\n]*\]\([ \t]*(?![ \t])(?<markdown><[^>\n]+>|(?:[^()\n]|\([^()\n]*\))+?)/;
const TITLE_AND_CLOSE = /(?:[ \t]+(?:"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|\((?:\\.|[^()\\\n])*\)))?[ \t]*\)/;
const QUOTED = /(?<quote>["'\x60])(?<filename>[^\n]*?)\k<quote>/;
const UNQUOTED = /(?:\\[ ()#]|[^\s"'\x60<>[\]\u3001\u3002\u3010\u3011\uff08\uff09\uff0c\uff1a\uff1b])+/;
const TOKEN = new RegExp([DESTINATION.source + TITLE_AND_CLOSE.source, QUOTED.source, UNQUOTED.source].join("|"), "g");
const BARE_DOCUMENT = /^[^/\\:]+\.(?:png|jpe?g|gif|webp|svg|pdf|html?|md|markdown|txt|mp4|mov|webm|mkv|mp3|m4a|wav|flac)$/i;

function looksLikePath(uri: string) {
  if (/^file:\//i.test(uri) || BARE_DOCUMENT.test(uri)) return true;
  return /[\\/]/.test(uri) && /\.[\w-]+(?::\d+){0,2}(?:[?#].*)?$/.test(uri);
}

function unquotedPath(text: string) {
  return DRIVE_ROOT.test(text) ? text : text.replace(/\\([ ()#])/g, "$1");
}

export function printedDocuments(text: string) {
  const links: { start: number; end: number; path: string }[] = [];
  let prefix: number | undefined;
  let previousEnd = 0;
  for (const match of text.matchAll(TOKEN)) {
    const { markdown, quote: quoted, filename } = match.groups!;
    const index = match.index!;
    const token = markdown || quoted ? match[0] : match[0].replace(/[.,;!]+$/, "");
    const end = index + token.length;
    // Keep an unquoted path prefix until its extension. Opening a trailing
    // basename by itself could select an unrelated file from the worktree.
    if (markdown || quoted || /^(?:[a-z]:[\\/]|\/|~\/|\.\.?\/)/i.test(token)
        || text.slice(previousEnd, index) !== " ") prefix = undefined;
    previousEnd = end;
    const start = prefix ?? index;
    const raw = markdown ? markdown.replace(/^<(.+)>$/, "$1")
      : quoted ? filename : unquotedPath(text.slice(start, end));
    if (!markdown && !looksLikePath(raw)) {
      if (!quoted && /^(?:[a-z]:[\\/]|\/|~\/|\.\.?\/)/i.test(token)) prefix = index;
      continue;
    }
    prefix = undefined;
    const path = markdown || /^file:/i.test(raw) ? documentPath(raw) : localPath(raw);
    if (!path) continue;
    links.push({ start, end: end - 1, path });
  }
  return links;
}

/** Shells report cwd via OSC 7 or OSC 9;9. Preserve the directory of each scrollback line. */
export function trackDirectories(term: Terminal) {
  const markers = new Map<IMarker, string>();
  let latest: IMarker | undefined;
  function record(path: string | null) {
    if (!path || !/^(?:[a-z]:[\\/]|\/)/i.test(path) || term.buffer.active.type !== "normal") return false;
    if (latest && latest.line === term.buffer.active.baseY + term.buffer.active.cursorY) {
      markers.set(latest, path);
      return true;
    }
    const marker = term.registerMarker();
    latest = marker;
    markers.set(marker, path);
    marker.onDispose(() => markers.delete(marker));
    return true;
  }
  term.parser.registerOscHandler(7, (data) => {
    // The hostname identifies the shell. Never resolve it as a network share.
    const uri = data.replace(/^file:\/\/[\w.-]+\//i, "file:///");
    return /^file:/i.test(uri) && record(documentPath(uri));
  });
  term.parser.registerOscHandler(9, (data) => data.startsWith("9;") && record(localPath(data.slice(2).replace(/^"(.*)"$/, "$1"))));
  return {
    at(row: number) {
      // Alternate screen rows have no relationship to normal scrollback.
      if (term.buffer.active.type === "alternate") return latest && markers.get(latest);
      let path: string | undefined;
      for (const [marker, directory] of markers) if (marker.line < row) path = directory;
      return path;
    },
    reset() {
      latest = undefined;
      for (const marker of markers.keys()) marker.dispose();
      markers.clear();
    },
  };
}

/** xterm uses one-based cell positions. A wide glyph and a UTF-16 code unit can differ in width. */
export function registerDocuments(term: Terminal, hover: (path: string, row: number) => void, leave: () => void) {
  term.registerLinkProvider({
    provideLinks(y, callback) {
      const buffer = term.buffer.active;
      let row = y - 1;
      const limit = Math.ceil(4096 / term.cols);
      while (row > 0 && buffer.getLine(row)?.isWrapped && y - row <= limit) row--;
      const cells: { x: number; y: number; width: number }[] = [];
      let text = "";
      do {
        const line = buffer.getLine(row);
        if (!line) break;
        for (let i = 0; i < line.length; i++) {
          const cell = line.getCell(i);
          if (!cell || !cell.getWidth()) continue;
          const chars = cell.getChars() || " ";
          text += chars;
          for (let j = 0; j < chars.length; j++) cells.push({ x: i + 1, y: row + 1, width: cell.getWidth() });
        }
        row++;
      } while (buffer.getLine(row)?.isWrapped && row - y < limit);
      callback(printedDocuments(text).map(({ start, end, path }) => {
        const a = cells[start];
        const b = cells[end];
        const range = { start: { x: a.x, y: a.y }, end: { x: b.x + b.width - 1, y: b.y } };
        return { text: path, range, activate() {}, hover: () => hover(path, a.y), leave };
      }));
    },
  });
}

// Some full-screen programs style a Markdown link but omit its OSC 8 target. Only the
// same agent's recorded links can supply a destination. Mixed web/file labels stay native.
export function registerDocumentLabels(
  term: Terminal,
  ref: AgentRef,
  hover: (paths: Set<string>, row: number, valid: () => boolean) => void,
  leave: () => void,
) {
  const targets = new Map<string, Set<string> | null>();
  let last = 0;
  let loaded = false;
  let loading: Promise<void> | undefined;
  let unlisten: (() => void) | undefined;
  let disposed = false;
  const keep = (events: TaskEvent[]) => {
    for (const e of events) {
      if (e.task !== ref.task || e.seq <= last) continue;
      last = e.seq;
      if (e.type === "conversation_started") targets.clear();
      if (e.type !== "message" || e.speaker !== "agent" || e.agent !== ref.agent || !e.text.includes("](")) continue;
      visit(fromMarkdown(e.text), "link", (node) => {
        const [child] = node.children;
        if (node.children.length !== 1 || (child.type !== "text" && child.type !== "inlineCode")) return;
        const label = child.value;
        const path = documentPath(node.url);
        const file = path?.split(/[\\/]/).pop();
        const paths = targets.get(label);
        if (!path || !file || !BARE_DOCUMENT.test(file)) targets.set(label, null);
        else if (paths === undefined) targets.set(label, new Set([path]));
        else paths?.add(path);
      });
    }
  };

  // Subscribe only on demand, then keep just the label index, not the conversation.
  const load = async () => {
    const pending: TaskEvent[] = [];
    const stop = await listen<TaskEvent[]>("task-events", ({ payload }) => loaded ? keep(payload) : pending.push(...payload));
    if (disposed) return stop();
    unlisten = stop;
    try {
      const history = await api.taskEvents(ref.task, 0);
      if (disposed) return;
      keep(history);
      keep(pending);
      pending.length = 0;
      loaded = true;
    } catch (error) {
      stop();
      unlisten = undefined;
      throw error;
    }
  };

  let generation = 0;
  const provider = term.registerLinkProvider({
    provideLinks(y, callback) {
      const query = ++generation;
      const buffer = term.buffer.active;
      const row = buffer.getLine(y - 1);
      if (!row || buffer.type !== "alternate" || term.modes.mouseTrackingMode === "none") return callback(undefined);
      const spans: { label: string; start: number; end: number }[] = [];
      for (let x = 0; x < row.length;) {
        const start = x;
        while (x < row.length && row.getCell(x)?.isUnderline()) x++;
        if (x === start) { x++; continue; }
        const label = row.translateToString(false, start, x);
        if (label.trim()) spans.push({ label, start, end: x });
      }
      if (!spans.length) return callback(undefined);
      const provide = () => callback(spans.flatMap(({ label, start, end }) => {
        const paths = targets.get(label);
        if (!paths) return [];
        const valid = () => {
          const line = buffer.getLine(y - 1);
          return !disposed && term.buffer.active === buffer && term.modes.mouseTrackingMode !== "none"
            && targets.get(label) === paths && !!line?.getCell(start)?.isUnderline()
            && (!start || !line.getCell(start - 1)?.isUnderline()) && !line.getCell(end)?.isUnderline()
            && line.translateToString(false, start, end) === label;
        };
        const range = { start: { x: start + 1, y }, end: { x: end, y } };
        return valid() ? [{ text: label, range, activate() {}, hover: () => hover(paths, y, valid), leave }] : [];
      }));
      if (loaded) return provide();
      loading ??= load().finally(() => { loading = undefined; });
      const current = () => !disposed && query === generation;
      void loading.then(() => { if (current()) provide(); }, () => { if (current()) callback(undefined); });
    },
  });
  return () => {
    disposed = true;
    provider.dispose();
    unlisten?.();
  };
}
