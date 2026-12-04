// `when` expressions: when a toolbar button is shown, e.g. `!task.inPlace && task.databases > 0`.
//
// The same language as crates/duolo-plugin-api/src/when.rs, which plugin manifests are checked with: fields,
// literals, `== != > < >= <=`, `&& || !` and parentheses, no function calls. Both run
// crates/duolo-plugin-api/fixtures/when.json, so they cannot drift apart.

export type WhenValue = boolean | number | string;

/** The values of the fields for one task. A field that is missing is `false`. */
export type WhenContext = Partial<Record<WhenField, WhenValue>>;

/** The fields an expression may use (`FIELDS` in when.rs). Additive-only. */
export const FIELDS = {
  "task.inPlace": "bool",
  "task.isBot": "bool",
  // The older name of `task.grants`.
  "task.databases": "number",
  // How many of the button's plugin's resources the task may use (`grants`).
  "task.grants": "number",
  "task.state": "text",
  "agent.kind": "text",
  "agent.surface": "text",
  "agent.role": "text",
  "agent.chat": "bool",
  "agent.isShell": "bool",
  "view.inPane": "bool",
  "view.canSplit": "bool",
} as const;

export type WhenField = keyof typeof FIELDS;

type Op = "==" | "!=" | ">" | "<" | ">=" | "<=";

type Expr =
  | { kind: "field"; name: WhenField }
  | { kind: "literal"; value: WhenValue }
  | { kind: "not"; inner: Expr }
  | { kind: "and" | "or"; left: Expr; right: Expr }
  | { kind: "compare"; left: Expr; op: Op; right: Expr };

/** Why an expression could not be parsed. `at` is a character offset; the message is English (for authors). */
export class WhenError extends Error {
  constructor(
    readonly at: number,
    message: string,
  ) {
    super(`${message} at character ${at + 1}`);
  }
}

/** Longer expressions are almost certainly a mistake, and a bound keeps parsing cheap. */
const MAX_LEN = 512;

type Token =
  | { kind: "ident"; text: string }
  | { kind: "number"; value: number }
  | { kind: "text"; value: string }
  | { kind: "op"; op: string }
  | { kind: "open" }
  | { kind: "close" };

const isDigit = (c: string) => c >= "0" && c <= "9";
const isAlpha = (c: string) => (c >= "a" && c <= "z") || (c >= "A" && c <= "Z");
const isSpace = (c: string) => /\p{White_Space}/u.test(c);

function tokenize(chars: string[]): [number, Token][] {
  const out: [number, Token][] = [];
  let i = 0;
  while (i < chars.length) {
    const c = chars[i];
    const start = i;
    if (isSpace(c)) {
      i += 1;
      continue;
    }
    if (c === "(" || c === ")") {
      out.push([start, c === "(" ? { kind: "open" } : { kind: "close" }]);
      i += 1;
    } else if (c === '"' || c === "'") {
      const end = chars.indexOf(c, i + 1);
      if (end < 0) throw new WhenError(start, "unterminated string");
      out.push([start, { kind: "text", value: chars.slice(i + 1, end).join("") }]);
      i = end + 1;
    } else if (isDigit(c)) {
      while (i < chars.length && (isDigit(chars[i]) || chars[i] === ".")) i += 1;
      const text = chars.slice(start, i).join("");
      // Same rule as Rust's f64 parsing for digit-and-dot strings: `1.` is fine, `1.2.3` is not.
      if (!/^\d+(\.\d*)?$/.test(text)) throw new WhenError(start, "bad number");
      out.push([start, { kind: "number", value: Number(text) }]);
    } else if (isAlpha(c)) {
      while (i < chars.length && (isAlpha(chars[i]) || isDigit(chars[i]) || chars[i] === "." || chars[i] === "_")) i += 1;
      out.push([start, { kind: "ident", text: chars.slice(start, i).join("") }]);
    } else {
      const two = chars.slice(i, i + 2).join("");
      const op = ["&&", "||", "==", "!=", ">=", "<="].find((o) => o === two) ?? ["!", ">", "<"].find((o) => o === c);
      if (!op) throw new WhenError(start, `unexpected ${JSON.stringify(c)}`);
      i += op.length;
      out.push([start, { kind: "op", op }]);
    }
  }
  return out;
}

/** What an expression evaluates to: a field's declared kind, a literal's, `bool` for logic. */
function kindOf(expr: Expr): "bool" | "number" | "text" {
  switch (expr.kind) {
    case "field":
      return FIELDS[expr.name];
    case "literal":
      return typeof expr.value === "boolean" ? "bool" : typeof expr.value === "number" ? "number" : "text";
    default:
      return "bool";
  }
}

class Parser {
  pos = 0;

  constructor(
    private tokens: [number, Token][],
    private end: number,
  ) {}

  private peek(): Token | undefined {
    return this.tokens[this.pos]?.[1];
  }

  private at(): number {
    return this.tokens[this.pos]?.[0] ?? this.end;
  }

  fail(message: string): never {
    throw new WhenError(this.at(), message);
  }

  private eat(op: string): boolean {
    const token = this.peek();
    const found = token?.kind === "op" && token.op === op;
    if (found) this.pos += 1;
    return found;
  }

  or(): Expr {
    let left = this.and();
    while (this.eat("||")) left = { kind: "or", left, right: this.and() };
    return left;
  }

  private and(): Expr {
    let left = this.unary();
    while (this.eat("&&")) left = { kind: "and", left, right: this.unary() };
    return left;
  }

  private unary(): Expr {
    if (this.eat("!")) return { kind: "not", inner: this.unary() };
    return this.compare();
  }

  private compare(): Expr {
    const left = this.primary();
    const token = this.peek();
    const at = this.at();
    const ops: string[] = ["==", "!=", ">", "<", ">=", "<="];
    if (token?.kind !== "op" || !ops.includes(token.op)) return left;
    this.pos += 1;
    const right = this.primary();
    // As in when.rs: a comparison that can never be true is an error for the plugin's author.
    const [a, b] = [kindOf(left), kindOf(right)];
    if (a !== b) throw new WhenError(at, `cannot compare ${a} with ${b}`);
    if (token.op !== "==" && token.op !== "!=" && a !== "number") throw new WhenError(at, "only numbers can be ordered");
    return { kind: "compare", left, op: token.op as Op, right };
  }

  private primary(): Expr {
    const token = this.peek();
    if (!token) return this.fail("expected a value");
    let expr: Expr;
    switch (token.kind) {
      case "open": {
        this.pos += 1;
        const inner = this.or();
        if (this.peek()?.kind !== "close") return this.fail("expected )");
        expr = inner;
        break;
      }
      case "number":
        expr = { kind: "literal", value: token.value };
        break;
      case "text":
        expr = { kind: "literal", value: token.value };
        break;
      case "ident":
        if (token.text === "true" || token.text === "false") expr = { kind: "literal", value: token.text === "true" };
        else if (Object.prototype.hasOwnProperty.call(FIELDS, token.text)) expr = { kind: "field", name: token.text as WhenField };
        else return this.fail(`unknown field ${token.text}`);
        break;
      default:
        return this.fail("expected a value");
    }
    this.pos += 1;
    return expr;
  }

  done(): boolean {
    return this.pos >= this.tokens.length;
  }
}

/** `false`, `0` and `""` are false; everything else is true. */
const truthy = (v: WhenValue) => (typeof v === "string" ? v.length > 0 : Boolean(v));

function evaluate(expr: Expr, context: WhenContext): WhenValue {
  switch (expr.kind) {
    case "field":
      return context[expr.name] ?? false;
    case "literal":
      return expr.value;
    case "not":
      return !truthy(evaluate(expr.inner, context));
    case "and":
      return truthy(evaluate(expr.left, context)) && truthy(evaluate(expr.right, context));
    case "or":
      return truthy(evaluate(expr.left, context)) || truthy(evaluate(expr.right, context));
    case "compare": {
      const a = evaluate(expr.left, context);
      const b = evaluate(expr.right, context);
      // Values of different types are never equal; ordering needs two numbers.
      if (expr.op === "==") return a === b;
      if (expr.op === "!=") return a !== b;
      if (typeof a !== "number" || typeof b !== "number") return false;
      if (expr.op === ">") return a > b;
      if (expr.op === "<") return a < b;
      if (expr.op === ">=") return a >= b;
      return a <= b;
    }
  }
}

/** A parsed expression. */
export class When {
  private constructor(private expr: Expr) {}

  /** Parses `text`; throws a [`WhenError`] when it is not valid. */
  static parse(text: string): When {
    // Offsets count characters (code points), like the Rust side.
    const chars = Array.from(text);
    if (chars.length > MAX_LEN) throw new WhenError(MAX_LEN, `longer than ${MAX_LEN} characters`);
    const parser = new Parser(tokenize(chars), chars.length);
    const expr = parser.or();
    if (!parser.done()) parser.fail("unexpected text after the expression");
    return new When(expr);
  }

  eval(context: WhenContext): boolean {
    return truthy(evaluate(this.expr, context));
  }
}
