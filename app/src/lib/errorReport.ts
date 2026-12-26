import { api, type UiError, type UiFrame } from "./api";

/** One line of a stack: WebKit's `name@url:line:column`, or Chromium's `at name (url:line:column)` and `at url:line:column`. */
const WEBKIT = /^(.*?)@(\S+):(\d+):(\d+)$/;
const CHROMIUM = /^at (?:(.*?) \()?(\S+?):(\d+):(\d+)\)?$/;
const MAX_FRAMES = 64;

/**
 * The places in Duolo's own scripts (those served from `origin`) a stack names. Everything else in it is left out: a
 * stack may start with the error's text, which can quote what the user wrote.
 */
export function parseStack(stack: string, origin: string): UiFrame[] {
  const frames: UiFrame[] = [];
  for (const raw of stack.split("\n")) {
    const line = raw.trim();
    const m = CHROMIUM.exec(line) ?? WEBKIT.exec(line);
    if (!m || !m[2].startsWith(`${origin}/`)) continue;
    const file = m[2].split(/[?#]/)[0].split("/").pop();
    if (!file) continue;
    const name = m[1]?.replace(/^async /, "");
    frames.push({ ...(name && isName(name) ? { name } : {}), file, line: Number(m[3]), column: Number(m[4]) });
    if (frames.length === MAX_FRAMES) break;
  }
  return frames;
}

/** A function's or class's name as code spells it, not any text. */
const isName = (text: string) => /^[\w$.<>[\] ]{1,200}$/.test(text);

/** The error's stack without its first lines where those are its text (Chromium puts it there). */
function stackOf(error: Error): string {
  const stack = error.stack ?? "";
  const at = error.message ? stack.indexOf(error.message) : -1;
  return at >= 0 && at <= error.name.length + 2 ? stack.slice(at + error.message.length) : stack;
}

export function describeError(source: UiError["source"], error: unknown, components: string, origin: string): UiError | null {
  // Something else thrown (a string, a command's error object) has no stack, and its text stays in the log.
  if (!(error instanceof Error)) return null;
  return {
    source,
    name: isName(error.name) ? error.name : "Error",
    frames: parseStack(stackOf(error), origin),
    components: parseStack(components, origin),
  };
}

/**
 * Notes an error in the UI: in full in the log (`summary`, then the stacks), and as a record without its text
 * (docs/error-reporting.md).
 */
export function reportError(source: UiError["source"], error: unknown, summary: string, components = "") {
  const stack = error instanceof Error && error.stack ? `\n${error.stack}` : "";
  api.log(`${summary}${stack}${components}`);
  const described = describeError(source, error, components, window.location.origin);
  if (described) api.uiError(described);
}
