import { act } from "react";
import { createRoot } from "react-dom/client";
import { EditorView } from "@codemirror/view";
import { beforeEach, expect, it, vi } from "vitest";
import type { Project } from "../../lib/api";
import { isMac } from "../../lib/platform";
import type { PageAsk, PanelContext, PluginPageProps } from "../../ui";
import type { DatabaseActivity, DatabaseLibraryEntry, DatabaseOperation, DatabaseRecord } from "./api";
import { forgetDraft } from "./AskBar";
import { tell } from "./desk";
import { forget } from "./docs";
import { Workspace } from "./Workspace";
import "../../styles.css";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
beforeEach(() => {
  forget();
  forgetDraft();
  tell({ failed: {}, wanted: null, chats: [] });
});

const sqlite = (path: string) => ({ kind: "sqlite" as const, path });
const postgres = { kind: "postgres" as const, host: "localhost", port: 5432, database: "shop", user: "app", tls: false };
const driver = (kind: string, defaultPort: number | null = null) => ({ kind, name: kind, defaultPort, tlsPort: null, parameter: "?", quote: ['"', '"'], databaseOptional: false, client: null, extensions: [], schemes: [kind] });
const project = (id: string, name: string) => ({ id, name, root: `/${id}`, tasks: [] }) as unknown as Project;
const shop = project("shop", "Shop");
const blog = project("blog", "Blog");
const entry = (id: string, name: string, more: Partial<DatabaseLibraryEntry> = {}): DatabaseLibraryEntry => ({ id, name, target: sqlite(`/${id}.db`), projects: [], defaults: {}, ...more });
const answer = (columns: string[], rows: (string | null)[][], more = {}) => ({ columns, rows, affected: null, truncated: false, elapsedMs: 1, ...more });

/** The page over a library the test changes, with each command it got. */
async function open(options: { library: DatabaseLibraryEntry[]; project?: Project; history?: Partial<DatabaseRecord>[]; activity?: DatabaseActivity; resolved?: unknown; run?(op: DatabaseOperation): unknown }) {
  const box = document.body.appendChild(document.createElement("div"));
  box.style.cssText = "width: 1100px; height: 700px; display: flex;";
  const root = createRoot(box);
  let library = options.library;
  const calls: [string, Record<string, unknown>][] = [];
  /** Commands whose replies wait. */
  const held = new Map<string, Promise<void>>();
  const queries = new Set<string>();
  const command = vi.fn(async (name: string, args: Record<string, unknown>) => {
    calls.push([name, args]);
    await held.get(name);
    if (name === "library") return library;
    if (name === "drivers") return [driver("sqlite"), driver("postgres", 5432)];
    if (name === "grants" || name === "detect") return [];
    if (name === "history") return options.history ?? [];
    if (name === "list") return library.map((c) => [c, "ask"]);
    if (name === "activity") return options.activity ?? { records: [], pending: null, proposals: [] };
    if (name === "settle") {
      options.activity!.proposals = options.activity!.proposals!.filter((p) => p.id !== args.id);
      return null;
    }
    if (name === "resolve") {
      options.activity!.pending = null;
      if (options.resolved === undefined) throw new Error("refused");
      return options.resolved;
    }
    if (name === "link" || name === "grant") return null;
    if (name === "test") return { version: "16", tables: 1, elapsedMs: 1, superuser: true };
    if (name === "setSavedQuery") return void (args.saved ? queries.add(args.sql as string) : queries.delete(args.sql as string));
    if (name === "add") {
      library = [...library, entry("new", "New", { projects: args.projects as string[] })];
      return "new";
    }
    if (name === "unlink") {
      library = library.map((c) => (c.id === args.id ? { ...c, projects: c.projects.filter((p) => p !== args.project) } : c));
      return null;
    }
    if (name === "run") {
      const op = args.operation as DatabaseOperation;
      const special = options.run?.(op);
      if (special) return special;
      if (op.action === "schema") return op.table ? answer([], [["id", "integer", "0", "1"], ["body", "text", "1", "0"]]) : answer([], [["public", "items"], ["public", "notes"]]);
      return answer([], []);
    }
    throw new Error(name);
  });
  const told: string[] = [];
  const ctx = { command, call: async (method: string, params: { text: string }) => (method === "message/send" ? void told.push(params.text) : { value: [...queries] }) } as unknown as PanelContext;
  const props: PluginPageProps = {
    ctx, project: options.project, projects: [shop, blog], task: null, beside: false, folded: false, activityRevision: 0, opened: 1,
    exportCsv: async () => {}, onReference: () => {}, onAsk: async () => true, onFocusTask: () => {}, onExpand: () => {}, onFold: () => {}, onClose: () => {},
  };
  const settle = (ms = 30) => act(async () => new Promise((done) => setTimeout(done, ms)));
  const render = async (more: Partial<PluginPageProps> = {}) => {
    await act(async () => root.render(<Workspace {...Object.assign(props, more)} />));
    await settle();
  };
  await render();
  const all = <E extends Element = HTMLButtonElement>(selector: string) => [...box.querySelectorAll<E & HTMLElement>(selector)];
  const click = async (el: HTMLElement) => {
    await act(async () => el.click());
    await settle();
  };
  const button = (label: string) => all("button").find((b) => !b.closest("[hidden]") && (b.getAttribute("aria-label") ?? b.textContent) === label)!;
  return {
    box, calls, told, render, settle, all, click, button,
    press: (label: string) => click(button(label)),
    /** Statements run, without those reading what tables there are. */
    ran: () => calls.filter(([name]) => name === "run").map(([, a]) => a.operation as DatabaseOperation).filter((op) => op.action !== "schema"),
    setLibrary: async (next: DatabaseLibraryEntry[]) => {
      library = next;
      await act(async () => void window.dispatchEvent(new Event("duolo:connections-changed")));
      await settle();
    },
    /** Holds a command's replies back until the returned function is called. */
    hold(name: string) {
      let release = (_error?: Error) => {};
      held.set(name, new Promise((done, fail) => (release = (error) => error ? fail(error) : done())));
      return async (error?: Error) => {
        held.delete(name);
        await act(async () => release(error));
        await settle();
      };
    },
    editor: async () => {
      await vi.waitFor(() => expect(box.querySelector(".db-doc:not([hidden]) .cm-editor")).not.toBeNull(), 5000);
      return EditorView.findFromDOM(box.querySelector<HTMLElement>(".db-doc:not([hidden]) .cm-editor")!)!;
    },
    async query(sql: string) {
      await click(button("New query"));
      const editor = await this.editor();
      await act(async () => editor.dispatch({ changes: { from: 0, insert: sql } }));
    },
    close: async () => {
      await act(async () => root.unmount());
      box.remove();
    },
  };
}
type Page = Awaited<ReturnType<typeof open>>;
const run = (w: Page) => w.click(w.box.querySelector<HTMLElement>(".db-doc:not([hidden]) .db-runbar .primary")!);
const field = (w: Page, label: string) => w.all<HTMLLabelElement>(".db-form label").find((l) => l.textContent === label)!.querySelector("input")!;

/** Types into a controlled input as a user would. */
function type(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

it("opens only complete statements without omitted parameters from the history", async () => {
  const w = await open({
    library: [entry("a", "A")],
    history: [
      { sql: "SELECT 1", complete: false, parameterized: false },
      { sql: "SELECT ?1", complete: true, parameterized: true },
      { sql: "SELECT 2", complete: true, parameterized: false },
    ].map((r) => ({ ...r, time: 1 })),
  });
  try {
    await w.press("Recent executions");
    expect(w.all(".db-record").map((b) => b.disabled)).toEqual([true, true, false]);
    await w.click(w.all(".db-record")[2]);
    expect((await w.editor()).state.doc.toString()).toBe("SELECT 2");
  } finally {
    await w.close();
  }
});

it("unlinks a project only after a second click", async () => {
  const w = await open({ library: [entry("a", "A", { projects: ["shop", "blog"], defaults: { shop: "read", blog: null } })] });
  try {
    await w.press("Connection and access");
    const checks = () => w.all<HTMLInputElement>(".db-access-pane .db-check").map((c) => c.checked);
    expect(checks()).toEqual([true, true]);
    await w.click(w.all<HTMLInputElement>(".db-access-pane .db-check")[0]);
    expect(w.calls.some(([name]) => name === "unlink")).toBe(false);
    await w.click(w.box.querySelector<HTMLElement>(".db-unlink .danger")!);
    expect(w.calls).toContainEqual(["unlink", { project: "shop", id: "a" }]);
    expect(checks()).toEqual([false, true]);
  } finally {
    await w.close();
  }
});

it("lists the project's connections first and keeps each one's SQL", async () => {
  const w = await open({ library: [entry("a", "A"), entry("b", "B", { projects: ["shop"] })], project: shop });
  try {
    expect(w.box.querySelector(".db-switch")!.textContent).toBe("B");
    await w.query("SELECT 42");
    await w.click(w.box.querySelector<HTMLElement>(".db-switch")!);
    expect(w.all(".db-tree .menu-list .menu-item > .ellipsis").map((e) => e.textContent)).toEqual(["B", "A"]);
    await w.click(w.all(".db-tree .menu-list .menu-item")[1]);
    expect(w.box.querySelector(".db-switch")!.textContent).toBe("A");
    await w.click(w.all<HTMLElement>(".db-tabbar [role=tab]")[0]);
    expect(w.box.querySelector(".db-switch")!.textContent).toBe("B");
    expect((await w.editor()).state.doc.toString()).toBe("SELECT 42");
  } finally {
    await w.close();
  }
});

async function switchConnection(w: Page, id: string) {
  const select = w.box.querySelector<HTMLSelectElement>(".db-runbar select")!;
  await act(async () => {
    select.value = id;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  return select;
}

function pendingQuery() {
  let finish!: () => void;
  const result = new Promise((done) => { finish = () => done(answer(["name"], [["old"]])); });
  return { result, finish };
}

it("ignores a late query after switching the SQL tab to another connection", async () => {
  const first = pendingQuery();
  let queries = 0;
  const w = await open({
    library: [entry("a", "A"), entry("b", "B")],
    run: (op) => op.action !== "query" ? null : ++queries === 1 ? first.result : answer(["name"], [["new"]]),
  });
  try {
    await w.query("SELECT name FROM items");
    await run(w);
    const select = await switchConnection(w, "b");
    await run(w);
    await act(async () => first.finish());
    const calls = w.calls.filter(([name, args]) => name === "run" && (args.operation as DatabaseOperation).action === "query");
    expect(calls.map(([, args]) => args.id)).toEqual(["a", "b"]);
    expect(select.value).toBe("b");
    expect(w.box.querySelector(".db-grid tbody")?.textContent).toContain("new");
  } finally {
    await w.close();
  }
});

it("keeps a pending write protected after returning to its connection", async () => {
  const w = await open({ library: [entry("a", "A"), entry("b", "B")] });
  try {
    const sql = "UPDATE items SET count = count + 1";
    await w.query(sql);
    const editor = await w.editor();
    const execute = () => act(async () => {
      editor.contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", metaKey: isMac, ctrlKey: !isMac, shiftKey: true, bubbles: true, cancelable: true }));
    });
    const button = w.box.querySelector<HTMLButtonElement>(".db-runbar .primary")!;
    await run(w);
    const release = w.hold("run");
    await w.click(w.box.querySelector<HTMLElement>(".db-message .primary")!);
    expect(w.ran()).toEqual([{ action: "execute", sql }]);

    await switchConnection(w, "b");
    expect(button.disabled).toBe(false);
    await run(w);
    expect(w.box.querySelector(".db-message .primary")).not.toBeNull();
    await switchConnection(w, "a");
    expect(w.box.querySelector(".db-message .primary")).toBeNull();
    await execute();
    expect(w.ran()).toHaveLength(1);
    expect(button.disabled).toBe(true);

    await release();
    expect(button.disabled).toBe(false);
    await execute();
    expect(w.ran()).toEqual([{ action: "execute", sql }, { action: "execute", sql }]);
  } finally {
    await w.close();
  }
});

it("drops a query result that arrives together with a new target for the same connection", async () => {
  const first = pendingQuery();
  const w = await open({ library: [entry("a", "A")], run: (op) => op.action === "query" ? first.result : null });
  try {
    await w.query("SELECT name FROM items");
    await run(w);
    const release = w.hold("library");
    await w.setLibrary([entry("a", "Other", { target: sqlite("/other.db") })]);
    await act(async () => {
      // Deliver the library change first, but let both replies reach React before the next render.
      const updating = release();
      await Promise.resolve();
      first.finish();
      await updating;
    });
    expect(w.box.querySelector(".db-switch")?.textContent).toBe("Other");
    expect(w.box.querySelector(".db-grid")).toBeNull();
  } finally {
    await w.close();
  }
});

it("sends a saved form once and shows the new connection", async () => {
  const w = await open({ library: [], project: shop });
  try {
    // Nothing yet: the form is there at once.
    expect(w.box.querySelector(".db-form")).not.toBeNull();
    await act(async () => type(w.box.querySelector<HTMLInputElement>(".db-row input")!, "/new.db"));
    const release = w.hold("library");
    await w.click(w.box.querySelector<HTMLElement>(".db-form-foot .primary")!);
    // Saved, the list still loading: no form to send again.
    expect(w.box.querySelector(".db-form")).toBeNull();
    await release();
    expect(w.calls.filter(([name]) => name === "add")).toEqual([["add", expect.objectContaining({ projects: ["shop"] })]]);
    expect(w.box.querySelector(".db-switch")!.textContent).toBe("New");
  } finally {
    await w.close();
  }
});

it("adds a connection through an SSH server, leaving out what is empty", async () => {
  const w = await open({ library: [] });
  try {
    await w.click(w.all(".db-kinds button").find((b) => b.textContent!.endsWith("postgres"))!);
    await act(async () => type(field(w, "Database name"), "shop"));
    await act(async () => type(field(w, "Username"), "app"));
    await w.click(w.all<HTMLLabelElement>(".db-tls").find((l) => l.textContent === "Connect through an SSH server")!.querySelector("input")!);
    await act(async () => type(field(w, "SSH server"), "bastion"));
    await act(async () => type(field(w, "SSH password"), "secret"));
    await w.press("Test connection");
    const tested = w.calls.filter(([name]) => name === "test").map(([, args]) => args);
    expect(JSON.parse(JSON.stringify(tested))).toEqual([{ id: null, target: { ...postgres, ssh: { host: "bastion" } }, password: "", ssh_password: "secret" }]);
    expect(w.box.querySelector(".db-form")!.textContent).toContain("This account is a superuser.");
  } finally {
    await w.close();
  }
});

it("ignores a connection test that finishes after the account changed", async () => {
  const w = await open({ library: [] });
  try {
    await w.click(w.all(".db-kinds button").find((b) => b.textContent!.endsWith("postgres"))!);
    await act(async () => type(field(w, "Database name"), "shop"));
    await act(async () => type(field(w, "Username"), "alice"));
    const release = w.hold("test");
    await w.press("Test connection");
    expect(w.calls.some(([name]) => name === "test")).toBe(true);
    await act(async () => type(field(w, "Username"), "bob"));
    await release();
    expect(w.box.querySelector(".db-checked")).toBeNull();
    expect(w.box.querySelector(".db-superuser")).toBeNull();
    const fail = w.hold("test");
    await w.press("Test connection");
    await act(async () => type(field(w, "Username"), "carol"));
    await fail(new Error("Old account failed"));
    expect(w.box.querySelector(".db-form .db-error")).toBeNull();
    await w.press("Test connection");
    expect(w.box.querySelector(".db-superuser")).not.toBeNull();
  } finally {
    await w.close();
  }
});

it("closes what came from a connection that went away or leads elsewhere, and keeps SQL written for it", async () => {
  const w = await open({ library: [entry("a", "A"), entry("b", "B")] });
  try {
    await w.query("SELECT 1");
    await w.click(w.all(".db-item.is-table button")[0]);
    expect(w.all(".db-tabbar [role=tab]")).toHaveLength(2);
    await w.setLibrary([entry("a", "A", { target: sqlite("/other.db") }), entry("b", "B")]);
    expect(w.all(".db-tabbar [role=tab]")).toHaveLength(1);
    expect((await w.editor()).state.doc.toString()).toBe("SELECT 1");
    await w.setLibrary([entry("b", "B")]);
    expect(w.all(".db-tabbar [role=tab]")).toHaveLength(0);
    expect(w.box.querySelector(".db-switch")!.textContent).toBe("B");
  } finally {
    await w.close();
  }
});

it("saves a query for every tab of the connection, and takes it out again", async () => {
  const w = await open({ library: [entry("a", "A")] });
  const saved = () => w.all(".db-item:not(.is-table)").map((e) => e.textContent);
  try {
    await w.query("SELECT 1");
    await w.press("Save SQL locally");
    await w.query("SELECT 2");
    await w.press("Save SQL locally");
    expect(saved()).toEqual(["SELECT 1", "SELECT 2"]);
    await w.press("Remove saved SQL");
    expect(saved()).toEqual(["SELECT 1"]);
  } finally {
    await w.close();
  }
});

/** 450 rows, whose second one holds a long value. */
const many = (op: DatabaseOperation) => {
  if (op.action === "schema") return null;
  const rows = Array.from({ length: 450 }, (_, i) => [String(i + 1), i === 1 ? "long".repeat(300) : "short"]);
  const from = op.offset ?? 0;
  // The second page is a short one: it had room for fewer rows.
  const page = rows.slice(from, from + (from === 200 ? 50 : 200));
  return answer(["id", "body"], page, { truncated: from + page.length < rows.length, cut: from ? undefined : [[1, 1]] });
};

it("uses the available measure when the previous one is not numeric on a new page", async () => {
  const w = await open({
    library: [entry("a", "A")],
    run: (op) => op.action === "query"
      ? answer(["name", "units", "cost"], op.offset ? [["east", "12", null]] : [["west", "3", "9"], ["north", "4", "8"]], { truncated: !op.offset })
      : null,
  });
  try {
    await w.query("SELECT name, units, cost FROM sales ORDER BY name");
    await run(w);
    await w.press("Chart");
    const metric = w.all<HTMLSelectElement>(".db-plot select")[0];
    metric.value = "2";
    await act(async () => void metric.dispatchEvent(new Event("change", { bubbles: true })));
    const plot = () => w.box.querySelector(".db-plot svg")!;
    expect(plot().getAttribute("aria-label")).toBe("cost");
    const release = w.hold("run");
    await w.press("Next page");
    await act(async () => void plot().dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: plot().getBoundingClientRect().right })));
    expect(w.box.querySelector(".db-plot strong")!.textContent).toBe("8");
    await release();
    expect(w.box.querySelector(".db-plot strong")).toBeNull();
    expect(plot().getAttribute("aria-label")).toBe("units");
    await act(async () => void plot().dispatchEvent(new PointerEvent("pointermove", { bubbles: true })));
    expect(w.box.querySelector(".db-plot strong")!.textContent).toBe("12");
  } finally {
    await w.close();
  }
});

it("turns pages that hold different numbers of rows, and starts over with a new run", async () => {
  const w = await open({ library: [entry("a", "A", { target: postgres })], run: many });
  const range = () => w.box.querySelector(".db-pager small")?.textContent;
  const firstRow = () => w.box.querySelector("tbody .db-rownum")!.textContent;
  try {
    await w.query("SELECT * FROM items");
    await run(w);
    expect(range()).toBe("Rows 1–200");
    expect(w.box.querySelector(".db-pager")!.textContent).toContain("Without ORDER BY");
    await w.press("Next page");
    expect([range(), firstRow()]).toEqual(["Rows 201–250", "201"]);
    await w.press("Next page");
    expect(range()).toBe("Rows 251–450");
    expect(w.button("Next page").disabled).toBe(true);
    await w.press("Previous page");
    await w.press("Previous page");
    expect([range(), firstRow()]).toEqual(["Rows 1–200", "1"]);
    expect(w.ran().map((op) => op.offset)).toEqual([undefined, 200, 250, 200, 0]);
    await w.press("Next page");
    await run(w);
    expect(range()).toBe("Rows 1–200");
    expect(w.ran().pop()!.offset).toBeUndefined();
  } finally {
    await w.close();
  }
});

it("starts Shift selection afresh on a shorter page and after running the query again", async () => {
  const w = await open({ library: [entry("a", "A", { target: postgres })], run: many });
  const pick = (row: number, shiftKey = false) =>
    act(async () => void w.box.querySelector(`tr[data-row="${row}"] td`)!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, shiftKey })));
  const selected = () => w.all('tr[aria-selected="true"] .db-rownum').map((el) => el.textContent);
  try {
    await w.query("SELECT * FROM items ORDER BY id");
    await run(w);
    await pick(199);
    await pick(198, true);
    expect(selected()).toEqual(["199", "200"]);
    await w.press("Next page");
    await pick(1, true);
    expect(selected()).toEqual(["201", "202"]);
    await pick(8);
    await run(w);
    await act(async () => void w.box.querySelector(".db-grid")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", shiftKey: true, bubbles: true })));
    expect(selected()).toEqual(["1"]);
  } finally {
    await w.close();
  }
});

it("tabs across grid rows in both directions and lets focus leave at the edges", async () => {
  const { w, cell } = await table(() => 1);
  const tab = async (shiftKey = false) => {
    const key = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true, shiftKey });
    const target = w.box.querySelector(".db-cell-box") ?? w.box.querySelector(".db-grid")!;
    await act(async () => void target.dispatchEvent(key));
    return key.defaultPrevented;
  };
  const cursor = () => w.box.querySelector(".db-grid .is-cursor");
  try {
    await act(async () => void cell(0, 0).dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
    expect(await tab(true)).toBe(false);
    await tab();
    expect(cursor()).toBe(cell(0, 1));
    await tab();
    expect(cursor()).toBe(cell(1, 0));
    await tab(true);
    expect(cursor()).toBe(cell(0, 1));
    await tab();
    await act(async () => void cell(1, 0).dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
    await act(async () => type(w.box.querySelector<HTMLInputElement | HTMLTextAreaElement>(".db-cell-box")!, "4"));
    await tab(true);
    expect(cell(1, 0).textContent).toBe("4");
    expect(cursor()).toBe(cell(0, 1));
    await tab();
    await tab();
    expect(cursor()).toBe(cell(1, 1));
    expect(await tab()).toBe(false);
  } finally {
    await w.close();
  }
});

it("asks for all of a value that was cut short, and says when another one is in its place", async () => {
  const whole = "long".repeat(300) + " and the end";
  let moved = false;
  const w = await open({
    library: [entry("a", "A", { target: postgres })],
    run: (op) => (op.cell === undefined ? many(op) : answer(["body"], [[moved ? "short" : whole]])),
  });
  try {
    await w.query("SELECT * FROM items ORDER BY id");
    await run(w);
    await w.press("Show the whole value");
    expect(w.ran()[1]).toEqual({ action: "query", sql: "SELECT * FROM items ORDER BY id", offset: 1, cell: 1 });
    expect(w.box.querySelector(".db-value pre")!.textContent).toBe(whole);
    await w.click(w.box.querySelector<HTMLElement>('.db-value button[aria-label="Close"]')!);
    expect(w.box.querySelector(".db-value")).toBeNull();
    moved = true;
    await w.press("Show the whole value");
    expect(w.box.querySelector(".db-value [role=alert]")!.textContent).toContain("add ORDER BY");
  } finally {
    await w.close();
  }
});

it("lets a fresh result page independently of a previous run that is still paging", async () => {
  const pages: ((value: unknown) => void)[] = [];
  const w = await open({
    library: [entry("a", "A")],
    run: (op) => {
      if (op.action !== "query") return null;
      if (!op.offset) return answer(["id"], [["first"]], { truncated: true });
      return new Promise((resolve) => pages.push(resolve));
    },
  });
  try {
    await w.query("SELECT id FROM items ORDER BY id");
    await run(w);
    await w.press("Next page");
    expect(w.button("Next page").disabled).toBe(true);
    await run(w);
    expect(w.button("Next page").disabled).toBe(false);
    await w.press("Next page");
    await act(async () => pages[0](answer(["id"], [["outdated"]])));
    expect(w.button("Next page").disabled).toBe(true);
    expect(w.box.querySelector(".db-grid")!.textContent).not.toContain("outdated");
    await act(async () => pages[1](answer(["id"], [["latest"]])));
    expect(w.box.querySelector(".db-grid")!.textContent).toContain("latest");
    expect(w.button("Previous page").disabled).toBe(false);
  } finally {
    await w.close();
  }
});

it("clears an earlier paging error when a query returns a new result", async () => {
  const w = await open({
    library: [entry("a", "A")],
    run: (op) => {
      if (op.action !== "query") return null;
      if (op.offset) throw new Error("Page unavailable");
      return answer(["id"], [["first"]], { truncated: true });
    },
  });
  try {
    await w.query("SELECT id FROM items ORDER BY id");
    await run(w);
    await w.press("Next page");
    expect(w.box.querySelector(".db-result [role=alert]")).not.toBeNull();
    await run(w);
    expect(w.box.querySelector(".db-result [role=alert]")).toBeNull();
  } finally {
    await w.close();
  }
});

it("runs a statement that changes data only after it is confirmed", async () => {
  const w = await open({ library: [entry("a", "A")], run: (op) => (op.action === "execute" ? answer([], [], { affected: 3 }) : null) });
  try {
    await w.query("DELETE FROM items");
    await run(w);
    expect(w.ran()).toEqual([]);
    await w.click(w.box.querySelector<HTMLElement>(".db-message .primary")!);
    expect(w.ran()).toEqual([{ action: "execute", sql: "DELETE FROM items" }]);
  } finally {
    await w.close();
  }
});

/** Opens the table `items` with two rows and returns helpers for its cells. */
async function table(affected: (sql: string) => number, now: (string | null)[][] = [["1", "one"], ["2", null]], page?: (string | null)[][]) {
  const w = await open({
    library: [entry("a", "A", { target: postgres })],
    run: (op) => {
      if (op.action === "execute") return answer([], [], { affected: affected(op.sql!) });
      if (op.action !== "query" || !op.sql!.includes("items")) return null;
      // Read again by key before saving: as the rows are by then.
      return answer(["id", "body"], / WHERE \(/.test(op.sql!) ? now.filter(([id]) => new RegExp(`= '?${id}'?\\)`).test(op.sql!)) : page?.slice() ?? [["1", "one"], ["2", null]]);
    },
  });
  await w.click(w.all(".db-item.is-table button")[0]);
  const cell = (row: number, column: number) => w.box.querySelector<HTMLElement>(`tr[data-row="${row}"] td:nth-child(${column + 2})`)!;
  const edit = async (row: number, column: number, value: string) => {
    await act(async () => cell(row, column).dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
    const input = w.box.querySelector<HTMLInputElement>(".db-cell-box")!;
    await act(async () => type(input, value));
    await act(async () => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })));
  };
  return { w, cell, edit };
}

it("doesn't carry an editor to a different row while turning pages", async () => {
  const w = await open({
    library: [entry("a", "A", { target: postgres })],
    run: (op) => {
      if (op.action !== "query" || !op.sql!.includes("items")) return null;
      return op.sql!.includes("OFFSET 1") || op.sql!.includes("WHERE (")
        ? answer(["id", "body"], [["2", "two"]])
        : answer(["id", "body"], [["1", "one"]], { truncated: true });
    },
  });
  const cell = () => w.box.querySelector<HTMLElement>('tr[data-row="0"] td:nth-child(3)')!;
  const edit = () => act(async () => void cell().dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
  const editor = () => w.box.querySelector<HTMLInputElement>(".db-cell-box");
  try {
    await w.click(w.all(".db-item.is-table button")[0]);
    const release = w.hold("run");
    await w.press("Next page");
    expect(cell().textContent).toBe("one");
    await edit();
    expect.soft(editor()).toBeNull();
    await release();
    expect(editor()).toBeNull();
    expect(cell().textContent).toBe("two");
    expect(w.box.querySelector(".db-pending")).toBeNull();
    await edit();
    expect(editor()!.value).toBe("two");
    // Navigation without a blur must also retire an editor that was open before it began.
    await w.press("Previous page");
    expect(editor()).toBeNull();
    expect(cell().textContent).toBe("one");
    await w.press("Next page");
    await edit();
    await act(async () => type(editor()!, "second"));
    await act(async () => editor()!.blur());
    await w.click(w.box.querySelector<HTMLElement>(".db-foot .primary")!);
    expect(w.ran().filter((op) => op.action === "execute").map((op) => op.sql)).toEqual([
      `UPDATE "public"."items" SET "body" = 'second' WHERE "id" = 2`,
    ]);
  } finally {
    await w.close();
  }
});

it("forgets a selection on a discarded row before extending it again", async () => {
  const { w, cell } = await table(() => 1);
  try {
    await w.press("Add row");
    await act(async () => void cell(2, 0).dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
    await w.press("Discard");
    await act(async () => void cell(0, 0).dispatchEvent(new MouseEvent("mousedown", { bubbles: true, shiftKey: true })));
    expect(w.all('tr[aria-selected="true"] .db-rownum').map((el) => el.textContent)).toEqual(["1"]);
  } finally {
    await w.close();
  }
});

it("keeps the expanded value with its column and closes it when that column is hidden", async () => {
  const w = await open({
    library: [entry("a", "A", { target: postgres })],
    run: (op) => {
      if (op.action === "schema" && op.table) return answer([], [["id", "integer", "0", "1"], ["body", "text", "1", "0"], ["status", "text", "1", "0"]]);
      if (op.cell !== undefined) return answer(["body"], [["the whole text"]]);
      if (op.sql?.startsWith("SELECT *")) return answer(["id", "body", "status"], [["1", "the", "done"]], { cut: [[0, 1]] });
      return null;
    },
  });
  try {
    await w.click(w.all(".db-item.is-table button")[0]);
    const bodyCell = w.box.querySelector('tr[data-row="0"] td:nth-child(3)')!;
    await act(async () => void bodyCell.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
    const release = w.hold("run");
    await w.press("Show the whole value");
    await w.press("Columns");
    const [id, body] = w.all<HTMLInputElement>(".db-check");
    await w.click(id);
    await release();
    expect(w.box.querySelector(".db-value strong")!.textContent).toBe("body");
    expect(w.box.querySelector("td.is-cursor")!.textContent).toBe("the");
    expect(w.box.querySelector(".db-value pre")!.textContent).toBe("the whole text");
    expect(w.ran().filter((op) => op.cell !== undefined).map((op) => op.cell)).toEqual([1]);
    await w.click(body);
    expect(w.box.querySelector("td.is-cursor")).toBeNull();
    expect(w.box.querySelector(".db-value")).toBeNull();
    await w.click(body);
    expect(w.box.querySelector(".db-value")).toBeNull();
  } finally {
    await w.close();
  }
});

it("does not open or edit a nonexistent cell when all columns are hidden", async () => {
  const { w } = await table(() => 1);
  try {
    await w.press("Columns");
    for (const check of w.all<HTMLInputElement>(".db-check")) await w.click(check);
    const number = w.box.querySelector('tr[data-row="0"] .db-rownum')!;
    const menu = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    await act(async () => {
      number.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
      number.dispatchEvent(menu);
    });
    await w.press("Add row");
    await act(async () => void w.box.querySelector(".db-grid")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    expect(menu.defaultPrevented).toBe(false);
    expect(w.box.querySelector(".db-cell-box")).toBeNull();
    expect(w.box.querySelector(".db-value")).toBeNull();
  } finally {
    await w.close();
  }
});

it("keeps changes to a table in the grid until they are saved, by key", async () => {
  const { w, cell, edit } = await table(() => 1);
  try {
    await edit(0, 1, "it's");
    expect(cell(0, 1).className).toContain("is-changed");
    expect(w.ran().some((op) => op.action === "execute")).toBe(false);
    expect(w.box.querySelector(".db-pending")!.textContent).toBe("1 unsaved change");
    await w.click(w.box.querySelector<HTMLElement>(".db-foot .primary")!);
    const [saved, ...others] = w.ran().filter((op) => op.action === "execute");
    expect(others).toEqual([]);
    expect(saved.sql).toMatch(/^UPDATE .*items.* SET .*body.* = 'it''s' WHERE .*id.* = '?1'?$/);
    expect(w.box.querySelector(".db-pending")).toBeNull();
  } finally {
    await w.close();
  }
});

it("keeps the original conflict check when editing a pending cell again after refresh", async () => {
  const page = [["1", "one"]];
  const { w, cell, edit } = await table(() => 1, page, page);
  try {
    await edit(0, 1, "draft");
    page[0] = ["1", "theirs"];
    await w.press("Refresh");
    expect(cell(0, 1).textContent).toBe("draft");
    await edit(0, 1, "revised draft");
    await w.click(w.box.querySelector<HTMLElement>(".db-foot .primary")!);
    expect(w.ran().filter((op) => op.action === "execute")).toEqual([]);
    expect(w.box.querySelector(".db-strip")!.textContent).toContain("changed or deleted elsewhere");
    expect(cell(0, 1).textContent).toBe("revised draft");

    await w.press("Discard");
    expect(cell(0, 1).textContent).toBe("theirs");
    await edit(0, 1, "new edit");
    await w.click(w.box.querySelector<HTMLElement>(".db-foot .primary")!);
    expect(w.ran().filter((op) => op.action === "execute")).toHaveLength(1);
  } finally {
    await w.close();
  }
});

it("doesn't write over what somebody else changed meanwhile, and saves the rest", async () => {
  const { w, edit } = await table(() => 1, [["1", "theirs"], ["2", null]]);
  try {
    await edit(0, 1, "mine");
    await edit(1, 1, "also mine");
    await w.click(w.box.querySelector<HTMLElement>(".db-foot .primary")!);
    const saved = w.ran().filter((op) => op.action === "execute").map((op) => op.sql);
    expect(saved).toHaveLength(1);
    expect(saved[0]).toContain("'also mine'");
    expect(w.box.querySelector(".db-strip")!.textContent).toContain("changed or deleted elsewhere");
    expect(w.box.querySelector(".db-pending")!.textContent).toBe("1 unsaved change");
  } finally {
    await w.close();
  }
});

async function saveTyped(w: Page, el: HTMLElement) {
  const e = new KeyboardEvent("keydown", { key: "s", code: "KeyS", bubbles: true, cancelable: true, ...(isMac ? { metaKey: true } : { ctrlKey: true }) });
  await act(async () => void el.dispatchEvent(e));
  await w.settle();
  return e.defaultPrevented;
}

it("saves what is still being typed, in a cell and in the row's details", async () => {
  const { w, cell } = await table(() => 1);
  const saved = () => w.ran().filter((op) => op.action === "execute").map((op) => op.sql).slice(-1)[0];
  try {
    await act(async () => cell(0, 1).dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
    const box = w.box.querySelector<HTMLInputElement>(".db-cell-box")!;
    await act(async () => type(box, "in the cell"));
    expect(await saveTyped(w, box)).toBe(true);
    expect(saved()).toContain("'in the cell'");
    await act(async () => cell(0, 1).dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
    await w.press("Row details");
    const field = w.all<HTMLInputElement>(".db-inspector input")[1];
    field.focus();
    await act(async () => type(field, "in the details"));
    expect(await saveTyped(w, field)).toBe(true);
    expect(saved()).toContain("'in the details'");
    expect(w.box.querySelector(".db-pending")).toBeNull();
  } finally {
    await w.close();
  }
});

it.each([
  ["one\ntwo", "one\nthree"],
  ["one\r\ntwo", "one\r\nthree"],
  ["one\rtwo", "one\rthree"],
  ["one\rtwo\nthree", "one\n\nthree"],
])("preserves line breaks in %j in a cell and in the row's details", async (value, changed) => {
  const w = await open({
    library: [entry("a", "A", { target: postgres })],
    run: (op) => op.action === "query" && op.sql!.includes("items") ? answer(["id", "body"], [["1", value]]) : null,
  });
  const writes = () => w.ran().filter((op) => op.action === "execute").map((op) => op.sql);
  try {
    await w.click(w.all(".db-item.is-table button")[0]);
    const cell = () => w.box.querySelector<HTMLElement>('tr[data-row="0"] td:nth-child(3)')!;
    await act(async () => void cell().dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
    const box = w.box.querySelector<HTMLTextAreaElement>(".db-cell-box")!;
    expect(box.value).toBe(value.replace(/\r\n?/g, "\n"));
    await saveTyped(w, box);
    expect(writes()).toEqual([]);
    await act(async () => void cell().dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
    await w.press("Row details");
    const field = w.box.querySelector<HTMLTextAreaElement>(".db-inspector textarea")!;
    field.focus();
    await saveTyped(w, field);
    expect(writes()).toEqual([]);
    field.focus();
    await act(async () => type(field, changed.replace(/\r\n?/g, "\n")));
    await saveTyped(w, field);
    expect(writes()).toEqual([`UPDATE "public"."items" SET "body" = '${changed}' WHERE "id" = 1`]);
  } finally {
    await w.close();
  }
});

it("keeps the change and says so when its row is gone, and asks before closing it away", async () => {
  const { w, edit } = await table(() => 0);
  try {
    await edit(0, 1, "new");
    await w.click(w.box.querySelector<HTMLElement>(".db-foot .primary")!);
    expect(w.box.querySelector(".db-strip")!.textContent).toContain("changed or deleted elsewhere");
    expect(w.box.querySelector(".db-pending")).not.toBeNull();
    await w.click(w.box.querySelector<HTMLElement>(".sp-tab-close")!);
    expect(w.box.querySelector(".db-message")!.textContent).toContain("discards 1 unsaved change");
    await w.click(w.box.querySelector<HTMLElement>(".db-message .danger")!);
    expect(w.all(".db-tabbar [role=tab]")).toHaveLength(0);
  } finally {
    await w.close();
  }
});

it("keeps the first match selectable when ArrowDown precedes a table search reply", async () => {
  const w = await open({
    library: [entry("a", "A")],
    run: (op) => op.action === "schema" && !op.table
      ? answer([], [["main", op.search ? "orders" : "items"]], { truncated: !op.search })
      : null,
  });
  try {
    await w.click(w.box.querySelector<HTMLElement>(".db-address")!);
    const input = w.box.querySelector<HTMLInputElement>(".db-quick input")!;
    const press = (key: string) => act(async () => void input.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true })));
    const release = w.hold("run");
    await act(async () => type(input, "orders"));
    await press("ArrowDown");
    await w.settle(180);
    expect(w.all(".db-quick [role=option]")).toHaveLength(0);
    await release();
    expect(w.all(".db-quick .is-on")).toHaveLength(1);
    await press("Enter");
    expect(w.box.querySelector('.db-tabbar [aria-selected="true"]')?.textContent).toBe("orders");
  } finally {
    await w.close();
  }
});

it("goes to a table by name", async () => {
  const w = await open({ library: [entry("a", "A")] });
  try {
    await w.click(w.box.querySelector<HTMLElement>(".db-address")!);
    await act(async () => type(w.box.querySelector<HTMLInputElement>(".db-quick input")!, "note"));
    await w.settle(180);
    expect(w.box.querySelector(".db-quick .is-on")!.textContent).toContain("notes");
    await act(async () => w.box.querySelector(".db-quick input")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })));
    await w.settle();
    expect(w.box.querySelector('.db-tabbar [aria-selected="true"]')!.textContent).toBe("notes");
  } finally {
    await w.close();
  }
});

it("offers a statement's tables and columns while it is typed", async () => {
  const w = await open({ library: [entry("a", "A")] });
  try {
    await w.query("");
    const editor = await w.editor();
    const offered = async (text: string, wanted: string) => {
      await act(async () => editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: text }, selection: { anchor: text.length }, userEvent: "input.type" }));
      await vi.waitFor(() => expect(w.all(".cm-completionLabel").map((o) => o.textContent)).toContain(wanted), 3000);
    };
    await offered("SELECT * FROM no", "notes");
    await offered("SELECT * FROM notes n WHERE n.b", "body");
  } finally {
    await w.close();
  }
});

it("lists a table made by a statement at once", async () => {
  let made = false;
  const w = await open({
    library: [entry("a", "A")],
    run: (op) => {
      if (op.action === "execute") made = true;
      return op.action === "schema" && !op.table && made ? answer([], [["public", "items"], ["public", "fresh"]]) : undefined;
    },
  });
  try {
    await w.query("CREATE TABLE fresh (id int)");
    await run(w);
    await w.click(w.box.querySelector<HTMLElement>(".db-message .primary")!);
    expect(w.box.querySelector('.db-item button[title="fresh"]')).not.toBeNull();
  } finally {
    await w.close();
  }
});

it("scrolls to the last of many projects", async () => {
  const w = await open({ library: [entry("a", "A")] });
  try {
    await w.render({ projects: Array.from({ length: 30 }, (_, i) => project(`p${i}`, `Project ${i}`)) });
    await w.press("Connection and access");
    const card = w.box.querySelector<HTMLElement>(".db-access-pane .db-card")!;
    expect(card.scrollHeight).toBeLessThanOrEqual(card.clientHeight + 1);
  } finally {
    await w.close();
  }
});

it("asks a new conversation from the start, allowing only what the question shows and only once it is sent", async () => {
  const w = await open({ library: [entry("a", "A", { projects: ["shop"] })] });
  const asked: PageAsk[] = [];
  await w.render({ onAsk: async (message) => { asked.push(message); return true; } });
  expect(w.box.querySelector(".db-hero h2")!.textContent).toBe("What do you want to know from A?");
  await w.click(w.box.querySelector<HTMLElement>(".db-ask-more .db-chip")!);
  await w.click(w.all(".db-hero .db-level")[1]);
  await w.click(w.all(".db-tries button")[0]);
  expect(asked, "a suggestion is written for the user to send").toEqual([]);
  await w.press("Send");
  expect(asked[0]).toMatchObject({ text: "What data is in here? Give me an overview", to: { project: null }, refs: [{ kind: "connection", data: { connection: "a" } }] });
  expect(w.calls.some(([name]) => name === "grant" || name === "link")).toBe(false);
  await asked[0].prepare!("home", 3);
  expect(w.calls.filter(([name]) => name === "grant" || name === "link").map(([, a]) => a)).toEqual([{ project: "home", id: "a" }, { project: "home", task: 3, id: "a", access: "ask" }]);
  await w.close();
});

it("keeps a database question in flight when the form moves into a table", async () => {
  const w = await open({ library: [entry("a", "A")] });
  const replies: ((sent: boolean) => void)[] = [];
  const input = () => w.box.querySelector<HTMLTextAreaElement>("textarea")!;
  try {
    await w.render({ onAsk: () => new Promise<boolean>((done) => replies.push(done)) });
    await act(async () => type(input(), "Please summarize"));
    await w.press("Send");
    await w.click(w.all(".db-item.is-table button")[0]);
    expect(input().readOnly).toBe(true);
    await w.press("Send");
    expect(replies).toHaveLength(1);
    await act(async () => replies[0](false));
    expect(input().value).toBe("Please summarize");
    expect(input().readOnly).toBe(false);
    await w.press("Send");
    await w.click(w.box.querySelector<HTMLElement>(".sp-tab-close")!);
    expect(input().readOnly).toBe(true);
    expect(w.all(".db-tries button")[0].disabled).toBe(true);
    await act(async () => replies[1](true));
    expect(input().value).toBe("");
    expect(input().readOnly).toBe(false);
  } finally {
    await w.close();
  }
});

it("asks about the table in view, unless it is taken out", async () => {
  const w = await open({ library: [entry("a", "A")] });
  const asked: PageAsk[] = [];
  await w.render({ onAsk: async (message) => { asked.push(message); return true; } });
  await w.click(w.all(".db-item.is-table button")[0]);
  const line = w.box.querySelector<HTMLTextAreaElement>(".db-ask textarea")!;
  const send = async (text: string) => {
    await act(async () => type(line, text));
    await act(async () => void line.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    await w.settle();
  };
  await send("Why?");
  expect(asked[0].refs).toMatchObject([{ kind: "table", data: { table: "items" } }]);
  expect(line.value).toBe("");
  await act(async () => line.focus());
  await w.click(w.box.querySelector<HTMLElement>(".db-ask .db-chip:not(.is-button) button")!);
  await send("And now?");
  expect(asked[1].refs).toMatchObject([{ kind: "connection" }]);
  await send("Once more");
  expect(asked[2].refs, "taken out of one question only").toMatchObject([{ kind: "table", data: { table: "items" } }]);
  await w.close();
});

it("cancels a pending table choice when search closes or the connection changes", async () => {
  const w = await open({ library: [entry("a", "A"), entry("b", "B")] });
  const search = async (term: string) => {
    await w.press("Filter tables");
    const input = w.box.querySelector<HTMLInputElement>(".db-side-tools input")!;
    await act(async () => type(input, term));
    const key = (key: string) => act(async () => void input.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true })));
    await key("Enter");
    return key;
  };
  try {
    const first = w.hold("run");
    const key = await search("items");
    await key("Escape");
    await first();
    expect(w.all(".db-tabbar [role=tab]")).toHaveLength(0);

    const second = w.hold("run");
    await search("notes");
    await w.click(w.box.querySelector<HTMLElement>(".db-switch")!);
    await w.click(w.all(".db-tree .menu-list .menu-item")[1]);
    await second();
    expect(w.box.querySelector(".db-switch")!.textContent).toBe("B");
    expect(w.all(".db-tabbar [role=tab]")).toHaveLength(0);
  } finally {
    await w.close();
  }
});

it("keeps the selected SQL tab when an earlier Enter returns after leaving the filter", async () => {
  const w = await open({ library: [entry("a", "A")] });
  try {
    await w.query("SELECT 1");
    await w.query("SELECT 2");
    const release = w.hold("run");
    await w.press("Filter tables");
    const input = w.box.querySelector<HTMLInputElement>(".db-side-tools input")!;
    await act(async () => type(input, "items"));
    await act(async () => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    const first = w.all(".db-tabbar [role=tab]")[0];
    await act(async () => input.blur());
    await w.click(first);
    expect(first.getAttribute("aria-selected")).toBe("true");
    await release();
    expect(first.getAttribute("aria-selected")).toBe("true");
    expect(w.all(".db-tabbar [role=tab]")).toHaveLength(2);
  } finally {
    await w.close();
  }
});

it("keeps a saved query selected over an earlier Enter still waiting for tables", async () => {
  const w = await open({ library: [entry("a", "A")] });
  try {
    await w.query("SELECT * FROM items");
    await w.press("Save SQL locally");
    const release = w.hold("run");
    await w.press("Filter tables");
    const input = w.box.querySelector<HTMLInputElement>(".db-side-tools input")!;
    await act(async () => type(input, "items"));
    await act(async () => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    await w.click(w.all(".db-item:not(.is-table) button")[0]);
    expect(w.all(".db-tabbar [role=tab]")).toHaveLength(2);
    await release();
    expect(w.all(".db-tabbar [role=tab]")).toHaveLength(2);
  } finally {
    await w.close();
  }
});

it("drops a delayed table filter when the catalog changes", async () => {
  const w = await open({
    library: [entry("a", "A"), entry("b", "B")],
    run: (op) => op.action === "schema" && op.search ? answer([], [["public", "old"]]) : null,
  });
  try {
    await w.press("Filter tables");
    await act(async () => type(w.box.querySelector<HTMLInputElement>(".db-side-tools input")!, "old"));
    await act(async () => w.box.querySelector<HTMLElement>(".db-switch")!.click());
    await w.click(w.all(".db-tree .menu-list .menu-item")[1]);
    await w.settle(300);
    expect(w.box.querySelector(".db-switch")!.textContent).toBe("B");
    expect(w.all(".db-item.is-table").map((x) => x.textContent)).toEqual(["items", "notes"]);
  } finally {
    await w.close();
  }
});

it("searches the tables from the row of tools, as the sidebar does", async () => {
  const w = await open({ library: [entry("a", "A")], run: (op) => (op.action === "schema" && !op.table ? answer([], [["public", "items"], ["public", "notes"]].filter(([, n]) => n.includes(op.search ?? ""))) : null) });
  expect(w.box.querySelector(".db-side-tools input")).toBeNull();
  await w.press("Filter tables");
  const input = w.box.querySelector<HTMLInputElement>(".db-side-tools input")!;
  expect(document.activeElement).toBe(input);
  await act(async () => type(input, "not"));
  await w.settle(320);
  expect(w.all(".db-item.is-table").map((x) => x.textContent)).toEqual(["notes"]);
  await act(async () => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
  await w.settle();
  expect(w.box.querySelector(".db-tabbar [role=tab]")!.textContent).toContain("notes");
  expect(w.box.querySelector(".db-side-tools input"), "done with once a table is open").toBeNull();
  await w.press("Filter tables");
  await act(async () => type(w.box.querySelector<HTMLInputElement>(".db-side-tools input")!, "not"));
  await act(async () => void w.box.querySelector(".db-side-tools input")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  await w.settle(320);
  expect(w.box.querySelector(".db-side-tools input")).toBeNull();
  expect(w.all(".db-item.is-table")).toHaveLength(2);
  await w.close();
});

const busy = { ...shop, tasks: [{ id: 7, title: "Refunds", agents: [{ id: 1, role: "writer" }] }] } as unknown as Project;
const beside = (w: Page) => w.render({ project: busy, projects: [busy, blog], task: 7, beside: true });

it("shows a suggested query as a change to the one it is for, and takes it only when told to", async () => {
  const w = await open({
    library: [entry("a", "A", { projects: ["shop"] })],
    activity: { records: [], pending: null, proposals: [{ id: "o", connection: "a", query: 1, sql: "SELECT 1\nWHERE x", note: "Only x", at: 1 }] },
  });
  await w.query("SELECT 1\nWHERE y");
  await beside(w);
  const lines = () => w.all(".db-diff span").map((x) => `${x.className}:${x.textContent!.trimEnd()}`);
  expect(lines()).toEqual([":SELECT 1", "is-out:WHERE y", "is-in:WHERE x"]);
  // The key that runs a write must not run the query out of sight behind the suggestion.
  const offer = w.box.querySelector(".db-offer")!;
  await act(async () => void offer.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", metaKey: isMac, ctrlKey: !isMac, shiftKey: true, bubbles: true, cancelable: true })));
  await w.settle();
  expect(w.ran()).toEqual([]);
  await w.press("Discard");
  expect(w.calls.filter(([name]) => name === "settle").map(([, a]) => a)).toEqual([{ task: 7, id: "o" }]);
  expect(lines()).toEqual([]);
  expect((await w.editor()).state.doc.toString()).toBe("SELECT 1\nWHERE y");
  await w.close();
});

it("shows the rows a waiting write would change without writing", async () => {
  const w = await open({
    library: [entry("a", "A", { projects: ["shop"] })],
    activity: { records: [], proposals: [], pending: { id: "p", connection: "a", reason: "Close them", operation: { action: "execute", sql: "UPDATE items SET body = 'done' WHERE id < 3", paramsText: "[]" } } },
    run: (op) => (op.action === "query" ? answer(["id", "state", "body"], [["1", "s", "open"], ["2", "s", "done"]]) : null),
  });
  await beside(w);
  await w.press("See what changes");
  expect(w.ran()).toMatchObject([{ action: "query", sql: "SELECT * FROM items WHERE id < 3" }]);
  expect(w.box.querySelector(".db-previewing")!.textContent).toContain("Nothing is written yet.");
  expect(w.all("td.is-changed").map((x) => x.textContent), "a row that is that way already isn't marked").toEqual(["open done"]);
  expect(w.calls.some(([name]) => name === "resolve")).toBe(false);
  await w.close();
});

it("shows a later change to a query that was itself suggested", async () => {
  const activity: DatabaseActivity = { records: [], pending: null, proposals: [{ id: "new", connection: "a", query: null, sql: "SELECT 1", note: "", at: 1 }] };
  const w = await open({ library: [entry("a", "A", { projects: ["shop"] })], activity });
  await beside(w);
  await w.click(w.box.querySelector<HTMLElement>(".db-latest")!);
  await w.press("Accept and run ⌘↵".replace("⌘↵", isMac ? "⌘↵" : "Ctrl+Enter"));
  expect(w.ran()).toMatchObject([{ action: "query", sql: "SELECT 1" }]);
  activity.proposals = [{ id: "change", connection: "a", query: 1, sql: "SELECT 2", note: "", at: 2 }];
  await w.render({ activityRevision: 1 });
  expect(w.all(".db-diff span").map((x) => x.textContent!.trimEnd())).toEqual(["SELECT 1", "SELECT 2"]);
  expect(w.all(".db-tabbar [role=tab]")).toHaveLength(1);
  await w.close();
});

it("keeps a failed write in view once its request is gone, until it is dismissed", async () => {
  const activity: DatabaseActivity = { records: [], proposals: [], pending: { id: "p", connection: "a", reason: "Close them", operation: { action: "execute", sql: "UPDATE items SET id = 1 WHERE id = 2", paramsText: "[]" } } };
  const w = await open({ library: [entry("a", "A", { projects: ["shop"] })], activity });
  await beside(w);
  await w.press("Execute write");
  await w.settle();
  expect(w.box.querySelector(".db-approval:not(.is-failed)")).toBeNull();
  expect(w.box.querySelector(".is-failed")!.textContent).toContain("UPDATE items SET id = 1");
  await w.press("Dismiss");
  expect(w.box.querySelector(".is-failed")).toBeNull();
  await w.close();
});

it("leaves a request to the chat that shows it, also with another task's chat beside", async () => {
  const activity: DatabaseActivity = { records: [], proposals: [], pending: { id: "p", connection: "a", reason: "Why", operation: null } };
  const w = await open({ library: [entry("a", "A", { projects: ["shop"] })], activity });
  await beside(w);
  expect(w.all(".db-approval")).toHaveLength(1);
  await act(async () => tell({ chats: [7, 8] }));
  expect(w.all(".db-approval")).toHaveLength(0);
  await w.close();
});

it("doesn't lower what a task may do when it goes on before that was loaded", async () => {
  const w = await open({ library: [entry("a", "A", { projects: ["shop"] })] });
  const asked: PageAsk[] = [];
  const onAsk = async (message: PageAsk) => { asked.push(message); return true; };
  await beside(w);
  const loaded = w.hold("list");
  await w.render({ beside: false, onAsk });
  const line = w.box.querySelector<HTMLTextAreaElement>(".db-ask-line textarea")!;
  await act(async () => type(line, "Go on"));
  await w.press("Send");
  expect(asked[0].to).toEqual({ task: 7 });
  await loaded();
  await asked[0].prepare!("shop", 7);
  expect(w.calls.some(([name]) => name === "grant"), "it may confirm each write already").toBe(false);
  await w.close();
});

it.each(["page", "failure", "re-add", "unchanged"])("applies a late refresh only to the original analysis block (%s)", async (outcome) => {
  let finish!: () => void;
  const wait = new Promise<void>((resolve) => { finish = resolve; });
  let first = true;
  const w = await open({
    library: [entry("a", "A", { projects: ["shop"] })],
    run(op) {
      if (op.action !== "query") return null;
      if (op.offset) return answer(["name"], [["next page"]]);
      if (first) {
        first = false;
        return answer(["name"], [["first page"]], { truncated: true });
      }
      return wait.then(() => {
        if (outcome === "failure") throw new Error("late failure");
        return answer(["name"], [["refreshed"]]);
      });
    },
  });
  try {
    await beside(w);
    await w.query("SELECT name FROM items ORDER BY name");
    await run(w);
    await w.press("Add to analysis");
    await w.press("All rows");
    await w.press("Run all again");
    if (outcome === "re-add") {
      await w.press("Take out of the analysis");
      await w.click(w.all(".db-tabbar [role=tab]").find((x) => x.textContent!.includes("Query 1"))!);
      await w.press("Add to analysis");
    } else if (outcome !== "unchanged") {
      await w.press("Next page");
    }
    const analysis = w.box.querySelector(".db-analysis")!;
    const before = outcome === "re-add" || outcome === "unchanged" ? "first page" : "next page";
    expect(analysis.textContent).toContain(before);
    await act(async () => finish());
    expect(analysis.textContent).toContain(outcome === "unchanged" ? "refreshed" : before);
    expect(analysis.querySelector('[role="alert"]')).toBeNull();
  } finally {
    finish();
    await w.close();
  }
});

it("keeps a result added while the others are read again", async () => {
  const w = await open({ library: [entry("a", "A", { projects: ["shop"] })], run: (op) => (op.action === "query" ? answer(["n", "v"], [["x", "1"], ["y", "2"]]) : null) });
  await beside(w);
  await w.query("SELECT 1");
  await run(w);
  await w.press("Add to analysis");
  await w.query("SELECT 2");
  await run(w);
  const again = w.hold("run");
  await w.click(w.all(".db-tabbar [role=tab]").find((x) => x.textContent!.includes("Analysis"))!);
  await w.press("Run all again");
  await w.click(w.all(".db-tabbar [role=tab]").find((x) => x.textContent!.includes("Query 2"))!);
  await w.press("Add to analysis");
  await again();
  expect(w.all(".db-analysis [data-db-block]")).toHaveLength(2);
  await w.close();
});

const write = (sql: string): DatabaseActivity => ({ records: [], proposals: [], pending: { id: "p", connection: "a", reason: "Fix", operation: { action: "execute", sql, paramsText: "[]" } } });

it("says what a write approved on the page did, and shows the rows it returned", async () => {
  const library = [entry("a", "A", { projects: ["shop"] })];
  const plain = await open({ library, activity: write("UPDATE items SET id = 1 WHERE id = 2"), resolved: answer([], [], { affected: 3 }) });
  await beside(plain);
  await plain.press("Execute write");
  expect(plain.box.querySelector('.db-message[role="status"]')!.textContent).toBe("3 affected");
  await plain.close();
  forget();
  const rows = await open({ library, activity: write("UPDATE items SET id = 1 WHERE id = 2 RETURNING id"), resolved: answer(["id"], [["1"]], { affected: 1 }) });
  await beside(rows);
  await rows.press("Execute write");
  await rows.settle(80);
  expect(rows.box.querySelector('[data-db-block="p"]')!.textContent).toContain("RETURNING");
  await rows.close();
});

it("tells the agent to go on when its request is answered by setting the access", async () => {
  const activity: DatabaseActivity = { records: [], proposals: [], pending: { id: "p", connection: null, reason: "Why", operation: null } };
  const w = await open({ library: [entry("a", "A", { projects: ["shop"] })], activity });
  await beside(w);
  await w.click(w.box.querySelector<HTMLElement>(".db-pill")!);
  await w.click(w.all(".db-level")[1]);
  expect(w.calls.filter(([name]) => name === "grant").map(([, a]) => a)).toMatchObject([{ access: "read", request: "p" }]);
  expect(w.told).toEqual(["Approved. Please go on."]);
  await w.close();
});

it("keeps the preview of a waiting write across the page's sizes", async () => {
  const w = await open({
    library: [entry("a", "A", { projects: ["shop"] })],
    activity: write("UPDATE items SET body = 'x' WHERE id = 1"),
    run: (op) => (op.action === "query" ? answer(["id", "body"], [["1", "y"]]) : null),
  });
  await beside(w);
  await w.press("See what changes");
  const says = () => w.box.querySelector(".db-previewing")?.textContent;
  const before = says();
  expect(before).toContain("Nothing is written yet.");
  await w.render({ beside: false });
  expect(says()).toBe(before);
  // Drawn again before what waits is known.
  await w.click(w.all(".db-tabbar [role=tab]")[0]);
  await w.render({ beside: true });
  await w.settle(60);
  expect(says()).toBe(before);
  await w.close();
});

it("shows only the strip when folded, whatever task is in view", async () => {
  const w = await open({ library: [entry("a", "A")] });
  await w.click(w.all(".db-item.is-table button")[0]);
  await w.render({ folded: true });
  expect(w.box.querySelector(".db-rail")).not.toBeNull();
  expect(w.box.querySelector(".db-ask")).toBeNull();
  await w.close();
});
