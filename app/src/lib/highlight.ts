// Lightweight, zero-dependency, line-aware syntax highlighter for the read-only workspace Files viewer.
// Token classes map to theme CSS variables (--term-*, --dim) in styles.css so light and dark themes stay consistent.

export type TokenKind = "cmt" | "kw" | "str" | "num" | "type" | "fn" | "tag" | "attr";

export interface Token {
  kind: TokenKind | null;
  text: string;
}

type Lang = "code" | "py" | "sh" | "json" | "css" | "markup" | "config" | "md" | "sql" | "plain";

const CODE_KEYWORDS: Record<string, true> = {
  abstract: true, as: true, async: true, await: true, break: true, case: true, catch: true, class: true,
  const: true, continue: true, crate: true, default: true, defer: true, delete: true, do: true, dyn: true,
  else: true, enum: true, export: true, extends: true, extern: true, finally: true, fn: true, for: true,
  from: true, func: true, function: true, go: true, goto: true, guard: true, if: true, impl: true,
  implements: true, import: true, in: true, instanceof: true, interface: true, keyof: true, let: true,
  loop: true, match: true, mod: true, move: true, mut: true, namespace: true, new: true, of: true,
  override: true, package: true, private: true, protected: true, pub: true, public: true, range: true,
  readonly: true, ref: true, return: true, satisfies: true, select: true, static: true, struct: true,
  super: true, switch: true, throw: true, trait: true, try: true, type: true, typeof: true, unsafe: true,
  use: true, var: true, virtual: true, where: true, while: true, yield: true,
};

const PY_KEYWORDS: Record<string, true> = {
  and: true, as: true, assert: true, async: true, await: true, break: true, class: true, continue: true,
  def: true, del: true, elif: true, else: true, except: true, finally: true, for: true, from: true,
  global: true, if: true, import: true, in: true, is: true, lambda: true, match: true, nonlocal: true,
  not: true, or: true, pass: true, raise: true, return: true, try: true, while: true, with: true, yield: true,
};

const SH_KEYWORDS: Record<string, true> = {
  case: true, do: true, done: true, elif: true, else: true, esac: true, export: true, fi: true, for: true,
  function: true, if: true, in: true, local: true, readonly: true, return: true, set: true, then: true,
  unset: true, until: true, while: true,
};

const SQL_KEYWORDS: Record<string, true> = {
  alter: true, and: true, as: true, asc: true, by: true, case: true, create: true, delete: true, desc: true,
  distinct: true, drop: true, else: true, end: true, exists: true, from: true, group: true, having: true,
  in: true, index: true, inner: true, insert: true, into: true, is: true, join: true, left: true, limit: true,
  not: true, null: true, offset: true, on: true, or: true, order: true, outer: true, primary: true,
  references: true, right: true, select: true, set: true, table: true, then: true, union: true, unique: true,
  update: true, values: true, when: true, where: true, with: true,
};

const LITERAL_WORDS: Record<string, true> = {
  true: true, false: true, null: true, undefined: true, NaN: true, Infinity: true,
  True: true, False: true, None: true, self: true, Self: true, this: true,
};

const PRIMITIVE_TYPES: Record<string, true> = {
  any: true, bool: true, boolean: true, byte: true, char: true, f32: true, f64: true, i8: true, i16: true,
  i32: true, i64: true, i128: true, int: true, isize: true, never: true, number: true, object: true,
  rune: true, str: true, string: true, symbol: true, u8: true, u16: true, u32: true, u64: true, u128: true,
  unknown: true, usize: true, void: true,
};

const EXT_LANG: Record<string, Lang> = {
  ts: "code", tsx: "code", js: "code", jsx: "code", mjs: "code", cjs: "code", mts: "code", cts: "code",
  rs: "code", go: "code", swift: "code", kt: "code", kts: "code", java: "code",
  c: "code", h: "code", cc: "code", cpp: "code", hpp: "code", cs: "code", dart: "code", zig: "code",
  py: "py", pyi: "py",
  sh: "sh", bash: "sh", zsh: "sh", fish: "sh",
  json: "json", jsonc: "json",
  css: "css", scss: "css", less: "css",
  html: "markup", htm: "markup", xml: "markup", svg: "markup",
  toml: "config", yaml: "config", yml: "config", ini: "config", env: "config", conf: "config",
  md: "md", mdx: "md", markdown: "md",
  sql: "sql",
};

export function languageForPath(path: string): Lang {
  const base = path.split("/").pop() ?? path;
  const lower = base.toLowerCase();
  if (lower === "dockerfile" || lower === "makefile") return "sh";
  if (lower.startsWith(".env")) return "config";
  const dot = lower.lastIndexOf(".");
  if (dot < 0) return "plain";
  return EXT_LANG[lower.slice(dot + 1)] ?? "plain";
}

function push(out: Token[], kind: TokenKind | null, text: string) {
  if (!text) return;
  const prev = out[out.length - 1];
  if (prev && prev.kind === kind) prev.text += text;
  else out.push({ kind, text });
}

function tokenizeLineByRegex(
  line: string,
  re: RegExp,
  classify: (m: RegExpExecArray, line: string) => TokenKind | null,
): Token[] {
  const out: Token[] = [];
  let at = 0;
  re.lastIndex = 0;
  let m: RegExpExecArray | null;
  while ((m = re.exec(line)) !== null) {
    if (m.index > at) push(out, null, line.slice(at, m.index));
    push(out, classify(m, line), m[0]);
    at = m.index + m[0].length;
    if (m[0].length === 0) re.lastIndex++;
  }
  if (at < line.length) push(out, null, line.slice(at));
  return out;
}

const CODE_RE =
  /(\/\/.*$)|(\/\*[\s\S]*?(?:\*\/|$))|(`(?:\\.|[^`\\])*`?)|("(?:\\.|[^"\\])*"?)|('(?:\\.|[^'\\])*'?)|(@[A-Za-z_]\w*)|(#\[[^\]]*\])|(\b0x[0-9a-fA-F_]+\b|\b\d[\d_]*(?:\.[\d_]+)?(?:[eE][+-]?\d+)?\b)|(\b[A-Za-z_$][\w$]*\b)/g;

const PY_RE =
  /(#.*$)|("""[\s\S]*?(?:"""|$)|'''[\s\S]*?(?:'''|$))|("(?:\\.|[^"\\])*"?)|('(?:\\.|[^'\\])*'?)|(@[A-Za-z_]\w*)|(\b0x[0-9a-fA-F_]+\b|\b\d[\d_]*(?:\.[\d_]+)?\b)|(\b[A-Za-z_]\w*\b)/g;

const SH_RE =
  /(#.*$)|("(?:\\.|[^"\\])*"?)|('[^']*'?)|(\$\{[^}]*\}|\$[A-Za-z_]\w*|\$[0-9?#@*!])|(\b\d+\b)|(\b[A-Za-z_]\w*\b)/g;

const JSON_RE =
  /(\/\/.*$)|("(?:\\.|[^"\\])*"(?=\s*:))|("(?:\\.|[^"\\])*")|(-?\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b)|(\b(?:true|false|null)\b)/g;

const CSS_RE =
  /(\/\*[\s\S]*?(?:\*\/|$))|("(?:\\.|[^"\\])*"?|'(?:\\.|[^'\\])*'?)|(@[a-zA-Z-]+)|(--[a-zA-Z0-9_-]+)|([a-zA-Z-]+(?=\s*:))|(#[0-9a-fA-F]{3,8}\b|\b\d+(?:\.\d+)?(?:px|rem|em|vh|vw|%|ms|s|deg|fr)?\b)/g;

const MARKUP_RE =
  /(<!--[\s\S]*?(?:-->|$))|(<\/?[A-Za-z][\w:-]*)|(\/?>)|("(?:\\.|[^"\\])*"?|'(?:\\.|[^'\\])*'?)|(\b[A-Za-z_:][\w:.-]*(?=\s*=))/g;

const SQL_RE =
  /(--.*$|\/\*[\s\S]*?(?:\*\/|$))|('(?:''|[^'])*'?|"(?:""|[^"])*"?)|(\b\d+(?:\.\d+)?\b)|(\b[A-Za-z_]\w*\b)/g;

const CONFIG_RE =
  /(#.*$)|(\[[^\]]+\])|("(?:\\.|[^"\\])*"?|'[^']*'?)|(^[\s-]*[A-Za-z0-9_.-]+(?=\s*[:=]))|(\b(?:true|false|null)\b|\b\d+(?:\.\d+)?\b)/g;

const MD_INLINE_RE = /(`[^`]+`)|(\*\*[^*]+\*\*)|(\[[^\]]+\]\([^)]+\))/g;

function highlightCodeLine(line: string, inBlockComment: boolean): { tokens: Token[]; inBlockComment: boolean } {
  const out: Token[] = [];
  let rest = line;
  let block = inBlockComment;
  if (block) {
    const end = rest.indexOf("*/");
    if (end < 0) return { tokens: [{ kind: "cmt", text: rest }], inBlockComment: true };
    push(out, "cmt", rest.slice(0, end + 2));
    rest = rest.slice(end + 2);
    block = false;
  }
  const seg = tokenizeLineByRegex(rest, CODE_RE, (m, src) => {
    if (m[1]) return "cmt";
    if (m[2]) {
      if (!m[2].endsWith("*/")) block = true;
      return "cmt";
    }
    if (m[3] || m[4] || m[5]) return "str";
    if (m[6] || m[7]) return "attr";
    if (m[8]) return "num";
    const word = m[9];
    if (!word) return null;
    if (CODE_KEYWORDS[word]) return "kw";
    if (LITERAL_WORDS[word]) return "num";
    if (PRIMITIVE_TYPES[word]) return "type";
    const nextChar = src[m.index + word.length];
    if (/^[A-Z]/.test(word)) return "type";
    if (nextChar === "(") return "fn";
    return null;
  });
  for (const tok of seg) push(out, tok.kind, tok.text);
  return { tokens: out, inBlockComment: block };
}

function highlightCssLine(line: string, inBlockComment: boolean): { tokens: Token[]; inBlockComment: boolean } {
  const out: Token[] = [];
  let rest = line;
  let block = inBlockComment;
  if (block) {
    const end = rest.indexOf("*/");
    if (end < 0) return { tokens: [{ kind: "cmt", text: rest }], inBlockComment: true };
    push(out, "cmt", rest.slice(0, end + 2));
    rest = rest.slice(end + 2);
    block = false;
  }
  const seg = tokenizeLineByRegex(rest, CSS_RE, (m) => {
    if (m[1]) {
      if (!m[1].endsWith("*/")) block = true;
      return "cmt";
    }
    if (m[2]) return "str";
    if (m[3]) return "kw";
    if (m[4]) return "attr";
    if (m[5]) return "fn";
    if (m[6]) return "num";
    return null;
  });
  for (const tok of seg) push(out, tok.kind, tok.text);
  return { tokens: out, inBlockComment: block };
}

/** Splits `content` into per-line syntax tokens based on the file path extension. */
export function highlightLines(content: string, path: string): Token[][] {
  const lines = content.split("\n");
  const lang = languageForPath(path);
  if (lang === "plain") return lines.map((text) => (text ? [{ kind: null, text }] : []));

  let inBlock = false;
  let inFence = false;
  return lines.map((line) => {
    if (!line) return [];
    if (lang === "code") {
      const res = highlightCodeLine(line, inBlock);
      inBlock = res.inBlockComment;
      return res.tokens;
    }
    if (lang === "css") {
      const res = highlightCssLine(line, inBlock);
      inBlock = res.inBlockComment;
      return res.tokens;
    }
    if (lang === "py") {
      return tokenizeLineByRegex(line, PY_RE, (m, src) => {
        if (m[1]) return "cmt";
        if (m[2] || m[3] || m[4]) return "str";
        if (m[5]) return "attr";
        if (m[6]) return "num";
        const word = m[7];
        if (!word) return null;
        if (PY_KEYWORDS[word]) return "kw";
        if (LITERAL_WORDS[word]) return "num";
        if (/^[A-Z]/.test(word)) return "type";
        if (src[m.index + word.length] === "(") return "fn";
        return null;
      });
    }
    if (lang === "sh") {
      return tokenizeLineByRegex(line, SH_RE, (m) => {
        if (m[1]) return "cmt";
        if (m[2] || m[3]) return "str";
        if (m[4]) return "attr";
        if (m[5]) return "num";
        return m[6] && SH_KEYWORDS[m[6]] ? "kw" : null;
      });
    }
    if (lang === "json") {
      return tokenizeLineByRegex(line, JSON_RE, (m) => {
        if (m[1]) return "cmt";
        if (m[2]) return "tag";
        if (m[3]) return "str";
        if (m[4] || m[5]) return "num";
        return null;
      });
    }
    if (lang === "markup") {
      return tokenizeLineByRegex(line, MARKUP_RE, (m) => {
        if (m[1]) return "cmt";
        if (m[2] || m[3]) return "tag";
        if (m[4]) return "str";
        if (m[5]) return "attr";
        return null;
      });
    }
    if (lang === "sql") {
      return tokenizeLineByRegex(line, SQL_RE, (m) => {
        if (m[1]) return "cmt";
        if (m[2]) return "str";
        if (m[3]) return "num";
        return m[4] && SQL_KEYWORDS[m[4].toLowerCase()] ? "kw" : null;
      });
    }
    if (lang === "config") {
      return tokenizeLineByRegex(line, CONFIG_RE, (m) => {
        if (m[1]) return "cmt";
        if (m[2]) return "kw";
        if (m[3]) return "str";
        if (m[4]) return "tag";
        if (m[5]) return "num";
        return null;
      });
    }
    if (lang === "md") {
      if (/^\s*```/.test(line)) {
        inFence = !inFence;
        return [{ kind: "cmt", text: line }];
      }
      if (inFence) return [{ kind: "str", text: line }];
      if (/^\s*#{1,6}\s/.test(line)) return [{ kind: "kw", text: line }];
      return tokenizeLineByRegex(line, MD_INLINE_RE, (m) => {
        if (m[1]) return "str";
        if (m[2]) return "type";
        if (m[3]) return "fn";
        return null;
      });
    }
    return [{ kind: null, text: line }];
  });
}
