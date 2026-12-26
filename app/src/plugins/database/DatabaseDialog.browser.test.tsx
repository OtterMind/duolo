import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { Project } from "../../lib/api";
import type { PanelContext } from "../../ui";
import { Saved } from "./ResultPanel";
import { DatabaseDialog, Db, parseDatabaseUrl, QueryPane, withoutPassword } from "./DatabaseDialog";
import { DatabaseTask } from "./DatabaseTask";
import { databaseApi, type DatabaseDriver, type DatabaseLibraryEntry, type DatabaseOperation } from "./api";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("only restores complete SQL without omitted parameters to the project editor", async () => {
  const box = document.body.appendChild(document.createElement("div"));
  const root = createRoot(box);
  const command = vi.fn(async (name: string) => {
    if (name === "list") return [[{ id: "local", name: "Test", target: { kind: "sqlite", path: "test.sqlite" } }, null]];
    if (name === "library") return [];
    if (name === "drivers") return [{ kind: "sqlite", name: "SQLite", defaultPort: null }];
    if (name === "grants") return [];
    if (name === "run") return { rows: [] };
    if (name === "history")
      return [
        { sql: "SELECT 1", complete: false, parameterized: false },
        { sql: "SELECT ?1", complete: true, parameterized: true },
        { sql: "SELECT 2", complete: true, parameterized: false },
      ];
    throw new Error(name);
  });
  try {
    await act(async () =>
      root.render(
        <DatabaseDialog
          project={{ id: "example" } as Project}
          ctx={{ command } as unknown as PanelContext}
          initialTask={null}
          onDone={() => {}}
        />,
      ),
    );
    await act(async () => document.querySelector<HTMLButtonElement>(".db-tabs button:last-child")!.click());
    const buttons = document.querySelectorAll<HTMLButtonElement>(".db-record");
    expect(Array.from(buttons, (b) => b.disabled)).toEqual([true, true, false]);
    await act(async () => buttons[2].click());
    expect(document.querySelector<HTMLTextAreaElement>(".db-sql-input")!.value).toBe("SELECT 2");
  } finally {
    await act(async () => root.unmount());
    box.remove();
  }
});

it("lists every connection with its projects, and unlinks a project only after a second click", async () => {
  const box = document.body.appendChild(document.createElement("div"));
  const root = createRoot(box);
  const sqlite = { kind: "sqlite" as const, path: "test.sqlite" };
  let library: DatabaseLibraryEntry[] = [
    { id: "shared", name: "Shared", target: sqlite, projects: ["shop", "blog"], defaults: { shop: "read", blog: null } },
    { id: "loose", name: "Loose", target: sqlite, projects: [], defaults: {} },
  ];
  const calls: [string, unknown][] = [];
  const command = vi.fn(async (name: string, args: { project: string; id: string }) => {
    calls.push([name, args]);
    if (name === "library") return library;
    if (name === "list") return library.filter((c) => c.projects.includes(args.project)).map((c) => [c, null]);
    if (name === "grants") return [];
    if (name === "drivers") return [{ kind: "sqlite", name: "SQLite", defaultPort: null }];
    if (name === "run") return { rows: [], columns: [], truncated: false };
    if (name === "unlink") {
      library = library.map((c) => (c.id === args.id ? { ...c, projects: c.projects.filter((p) => p !== args.project) } : c));
      return null;
    }
    throw new Error(name);
  });
  const projects = [
    { id: "shop", name: "Shop", root: "/shop", tasks: [] },
    { id: "blog", name: "Blog", root: "/blog", tasks: [] },
  ] as unknown as Project[];
  const text = (selector: string) => Array.from(document.querySelectorAll(selector), (e) => e.textContent?.trim());
  try {
    await act(async () =>
      root.render(
        <DatabaseDialog project={null} projects={projects} ctx={{ command } as unknown as PanelContext} initialTask={null} onDone={() => {}} />,
      ),
    );
    expect(text(".db-conn strong")).toEqual(["Shared", "Loose"]);
    // Each connection's projects; the one linked to none says so.
    expect(text(".db-conn .db-chip")).toEqual(["Shop", "Blog", expect.any(String)]);
    expect(document.querySelectorAll(".db-chip.is-off")).toHaveLength(1);
    const filter = document.querySelector<HTMLSelectElement>(".db-nav-filter")!;
    await act(async () => {
      filter.value = "none";
      filter.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(text(".db-conn strong")).toEqual(["Loose"]);
    await act(async () => {
      filter.value = "all";
      filter.dispatchEvent(new Event("change", { bubbles: true }));
    });
    // The filter kept "Loose" selected; back to the shared one.
    await act(async () => document.querySelector<HTMLButtonElement>(".db-conn")!.click());
    const tabs = () => Array.from(document.querySelectorAll<HTMLButtonElement>(".db-work:not([hidden]) .db-tabs button"));
    expect(tabs()).toHaveLength(3);
    await act(async () => tabs()[1].click());
    const checks = () => Array.from(document.querySelectorAll<HTMLInputElement>(".db-check"));
    expect(checks().map((c) => c.checked)).toEqual([true, true]);
    await act(async () => checks()[0].click());
    expect(calls.some(([name]) => name === "unlink")).toBe(false);
    await act(async () => document.querySelector<HTMLButtonElement>(".db-unlink .danger")!.click());
    expect(calls).toContainEqual(["unlink", { project: "shop", id: "shared" }]);
    expect(checks().map((c) => c.checked)).toEqual([false, true]);

    // Into a project's task access and back: the same connection shows both times.
    await act(async () => document.querySelector<HTMLButtonElement>(".db-open-project")!.click());
    expect(document.querySelector(".db-project")!.textContent).toBe("Blog");
    expect(document.querySelector(".db-work:not([hidden]) h3")?.textContent).toBe("Shared");
    expect(document.querySelector(".db-work:not([hidden]) .db-access-pane")).not.toBeNull();
    await act(async () => document.querySelector<HTMLButtonElement>(".db-crumb")!.click());
    expect(document.querySelector(".db-work:not([hidden]) h3")?.textContent).toBe("Shared");
    expect(document.querySelectorAll(".db-check")).toHaveLength(2);
  } finally {
    await act(async () => root.unmount());
    box.remove();
  }
});

/** Types into a controlled input as a user would. */
function type(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

/** The window for every connection over a library the test changes, with each command it got. */
async function libraryWindow(projects: Project[], start: DatabaseLibraryEntry[], project: Project | null = null) {
  const box = document.body.appendChild(document.createElement("div"));
  const root = createRoot(box);
  let library = start;
  const calls: [string, Record<string, unknown>][] = [];
  /** Commands whose replies wait. */
  const held = new Map<string, Promise<void>>();
  const command = vi.fn(async (name: string, args: Record<string, unknown>) => {
    calls.push([name, args]);
    await held.get(name);
    if (name === "library") return library;
    if (name === "list") return library.filter((c) => c.projects.includes(args.project as string)).map((c) => [c, null]);
    if (name === "grants") return [];
    if (name === "drivers") return [{ kind: "sqlite", name: "SQLite", defaultPort: null }];
    if (name === "run") return { rows: [], columns: [], truncated: false };
    if (name === "detect") return [];
    if (name === "add") {
      const added = { id: "new", name: "New", target: args.target as DatabaseLibraryEntry["target"], projects: args.projects as string[], defaults: {} };
      library = [...library, added];
      return "new";
    }
    throw new Error(name);
  });
  const ctx = { command } as unknown as PanelContext;
  const render = (list: Project[]) =>
    act(async () =>
      root.render(<DatabaseDialog project={project} projects={list} ctx={ctx} initialTask={null} onDone={() => {}} />),
    );
  await render(projects);
  const unmount = async () => {
    await act(async () => root.unmount());
    box.remove();
  };
  /** Holds a command's replies back until the returned function is called. */
  const hold = (name = "library") => {
    let release = () => {};
    held.set(name, new Promise((done) => (release = done)));
    return () =>
      act(async () => {
        held.delete(name);
        release();
      });
  };
  return { calls, render, unmount, hold };
}

const sqliteAt = (path: string) => ({ kind: "sqlite" as const, path });
const shop = { id: "shop", name: "Shop", root: "/shop", tasks: [] } as unknown as Project;
const pick = (filter: string) =>
  act(async () => {
    const select = document.querySelector<HTMLSelectElement>(".db-nav-filter")!;
    select.value = filter;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
const shownName = () => document.querySelector(".db-work:not([hidden]) h3")?.textContent;

it("keeps a filtered-out connection's SQL, and shows a new connection the filter would hide", async () => {
  const w = await libraryWindow(
    [shop],
    [
      { id: "shared", name: "Shared", target: sqliteAt("/a.db"), projects: ["shop"], defaults: { shop: null } },
      { id: "loose", name: "Loose", target: sqliteAt("/b.db"), projects: [], defaults: {} },
    ],
  );
  try {
    await act(async () => document.querySelectorAll<HTMLButtonElement>(".db-conn")[1].click());
    await act(async () => type(document.querySelector<HTMLTextAreaElement>(".db-work:not([hidden]) .db-sql-input")!, "SELECT 42"));
    await pick("p:shop");
    await pick("all");
    await act(async () => document.querySelectorAll<HTMLButtonElement>(".db-conn")[1].click());
    expect(document.querySelector<HTMLTextAreaElement>(".db-work:not([hidden]) .db-sql-input")!.value).toBe("SELECT 42");

    // Under "Not linked", a new connection linked to Shop: shown and selected all the same.
    await pick("none");
    await act(async () => document.querySelector<HTMLButtonElement>(".db-new")!.click());
    await act(async () => type(document.querySelector<HTMLInputElement>(".db-row input")!, "/new.db"));
    await act(async () => document.querySelector<HTMLButtonElement>(".db-pick button")!.click());
    await act(async () => document.querySelector<HTMLButtonElement>(".db-form-foot .primary")!.click());
    expect(w.calls).toContainEqual(["add", expect.objectContaining({ projects: ["shop"] })]);
    expect(document.querySelector<HTMLSelectElement>(".db-nav-filter")!.value).toBe("all");
    expect(document.querySelector(".db-form")).toBeNull();
    expect(shownName()).toBe("New");
  } finally {
    await w.unmount();
  }
});

it("sends a saved form once, and gives up selecting it when another filter is chosen", async () => {
  const w = await libraryWindow([shop], [{ id: "loose", name: "Loose", target: sqliteAt("/b.db"), projects: [], defaults: {} }]);
  try {
    await act(async () => document.querySelector<HTMLButtonElement>(".db-new")!.click());
    await act(async () => type(document.querySelector<HTMLInputElement>(".db-row input")!, "/new.db"));
    await act(async () => document.querySelector<HTMLButtonElement>(".db-pick button")!.click());
    const release = w.hold();
    await act(async () => document.querySelector<HTMLButtonElement>(".db-form-foot .primary")!.click());
    // Saved, the list still loading: no form to send again.
    expect(document.querySelector(".db-form")).toBeNull();
    await pick("none");
    await release();
    expect(w.calls.filter(([name]) => name === "add")).toHaveLength(1);
    expect(document.querySelector(".db-form")).toBeNull();
    expect(shownName()).toBe("Loose");
  } finally {
    await w.unmount();
  }
});

it("only refreshes when a connection is saved after the window moved to a project", async () => {
  const w = await libraryWindow([shop], [{ id: "a", name: "A", target: sqliteAt("/a.db"), projects: ["shop"], defaults: {} }]);
  try {
    await act(async () => document.querySelector<HTMLButtonElement>(".db-new")!.click());
    await act(async () => type(document.querySelector<HTMLInputElement>(".db-row input")!, "/new.db"));
    const release = w.hold("add");
    await act(async () => document.querySelector<HTMLButtonElement>(".db-form-foot .primary")!.click());
    // Into Shop's task access for A while the connection is still being saved.
    await act(async () => document.querySelector<HTMLButtonElement>(".db-conn")!.click());
    await act(async () => document.querySelectorAll<HTMLButtonElement>(".db-work:not([hidden]) .db-tabs button")[1].click());
    await act(async () => document.querySelector<HTMLButtonElement>(".db-open-project")!.click());
    await release();
    expect(w.calls.filter(([name]) => name === "add")).toHaveLength(1);
    expect(document.querySelector(".db-project")!.textContent).toBe("Shop");
    expect(document.querySelector(".db-wait")).toBeNull();
    expect(shownName()).toBe("A");
  } finally {
    await w.unmount();
  }
});

it("lists every connection again when the project filtered on goes away", async () => {
  const blog = { id: "blog", name: "Blog", root: "/blog", tasks: [] } as unknown as Project;
  const w = await libraryWindow(
    [shop, blog],
    [
      { id: "a", name: "A", target: sqliteAt("/a.db"), projects: ["shop"], defaults: {} },
      { id: "b", name: "B", target: sqliteAt("/b.db"), projects: ["blog"], defaults: {} },
    ],
  );
  try {
    await pick("p:shop");
    expect(Array.from(document.querySelectorAll(".db-conn strong"), (e) => e.textContent)).toEqual(["A"]);
    await w.render([blog]);
    expect(document.querySelector<HTMLSelectElement>(".db-nav-filter")!.value).toBe("all");
    expect(Array.from(document.querySelectorAll(".db-conn strong"), (e) => e.textContent)).toEqual(["A", "B"]);
  } finally {
    await w.unmount();
  }
});

it("never deletes everywhere when the project being edited goes away", async () => {
  const w = await libraryWindow(
    [shop],
    [{ id: "a", name: "A", target: sqliteAt("/a.db"), projects: ["shop", "blog"], defaults: {} }],
    shop,
  );
  try {
    await act(async () => document.querySelector<HTMLButtonElement>(".db-work:not([hidden]) .db-head .icon-btn")!.click());
    await act(async () => document.querySelector<HTMLButtonElement>(".db-danger-link")!.click());
    expect(document.querySelector(".db-remove")).not.toBeNull();
    await w.render([]);
    expect(document.querySelector(".db-remove")).toBeNull();
    expect(document.querySelector(".db-project")!.textContent).not.toBe("Shop");
    expect(w.calls.some(([name]) => name === "remove" || name === "unlink")).toBe(false);
  } finally {
    await w.unmount();
  }
});

it("scrolls to the last of many projects", async () => {
  const many = Array.from({ length: 30 }, (_, i) => ({ id: `p${i}`, name: `Project ${i}`, root: `/p${i}`, tasks: [] })) as unknown as Project[];
  const w = await libraryWindow(many, [{ id: "a", name: "A", target: sqliteAt("/a.db"), projects: [], defaults: {} }]);
  try {
    await act(async () => document.querySelectorAll<HTMLButtonElement>(".db-work:not([hidden]) .db-tabs button")[1].click());
    const card = document.querySelector<HTMLElement>(".db-access-pane .db-card")!;
    expect(card.scrollHeight).toBeLessThanOrEqual(card.clientHeight + 1);
  } finally {
    await w.unmount();
  }
});

const driver = (kind: string, defaultPort: number | null, more: Partial<DatabaseDriver> = {}): DatabaseDriver => ({
  kind,
  name: kind,
  defaultPort,
  tlsPort: null,
  parameter: "?",
  quote: ['"', '"'],
  databaseOptional: false,
  client: null,
  extensions: [],
  schemes: [kind],
  ...more,
});

it("takes a relative SQLite path from the project's folder, and never from the file system's root", () => {
  const drivers = [driver("sqlite", null)];
  expect(parseDatabaseUrl("sqlite:./data.db", "/shop", drivers)).toEqual({ kind: "sqlite", path: "/shop/data.db" });
  expect(parseDatabaseUrl("sqlite:./data.db", "", drivers)).toBeNull();
  expect(parseDatabaseUrl("sqlite:/abs/data.db", "", drivers)).toEqual({ kind: "sqlite", path: "/abs/data.db" });
  expect(parseDatabaseUrl("sqlite:/abs/50%_off.db", "", drivers)).toEqual({ kind: "sqlite", path: "/abs/50%_off.db" });
  expect(parseDatabaseUrl("sqlite+aiosqlite:////abs/data.db", "/shop", drivers)).toEqual({ kind: "sqlite", path: "/abs/data.db" });
  expect(parseDatabaseUrl("sqlite+aiosqlite:///data.db", "/shop", drivers)).toEqual({ kind: "sqlite", path: "/shop/data.db" });
});

it("shows an address without its password", () => {
  for (const url of [
    "jdbc:db2://db:50000/SHOP:password=s3cret;user=app;",
    "jdbc:sqlserver://db;user=app; password = s3cret;encrypt=true",
    "jdbc:mysql://db/shop?user=app&password=s3cret",
    "postgres://app:s3cret@db/shop",
  ])
    expect(withoutPassword(url)).not.toContain("s3cret");
});

it("follows a MySQL address that turns TLS off", () => {
  const drivers = [driver("mysql", 3306)];
  expect(parseDatabaseUrl("jdbc:mysql://db.example/shop?useSSL=false", "", drivers)).toMatchObject({ tls: false });
  expect(parseDatabaseUrl("jdbc:mysql://db.example/shop", "", drivers)).toMatchObject({ tls: true });
});

it("reads an Oracle URL's path as the service name, on the default port when it has none", () => {
  const drivers = [driver("oracle", 1521)];
  expect(parseDatabaseUrl("oracle://app:secret@db.example/ORCLPDB1", "", drivers)).toEqual({
    kind: "oracle",
    host: "db.example",
    port: "1521",
    database: "ORCLPDB1",
    user: "app",
    password: "secret",
    tls: true,
  });
});

it("reads the ways a SQL Server address is written", () => {
  const drivers = [driver("sqlserver", 1433, { schemes: ["sqlserver", "mssql"] })];
  const shop = { kind: "sqlserver", host: "db.example", port: "1433", database: "shop", user: "app", password: "p;w" };
  const read = (url: string) => parseDatabaseUrl(url, "", drivers);
  expect(read("mssql://app:p%3Bw@db.example/shop")).toEqual({ ...shop, tls: true });
  expect(read("mssql+pyodbc://app:p%3Bw@db.example/shop?driver=ODBC+Driver+18&TrustServerCertificate=true")).toEqual({ ...shop, tls: false });
  expect(read("jdbc:sqlserver://db.example:1433;databaseName=shop;user=app;password=pw;encrypt=true")).toEqual({ ...shop, password: "pw", tls: true });
  expect(read("sqlserver://db.example;database=shop;user=app;password=pw;encrypt=false")).toEqual({ ...shop, password: "pw", tls: false });
  expect(read("sqlserver://db.example;database=shop;user=app;password={p;w};encrypt=false")).toEqual({ ...shop, tls: false });
  expect(read("sqlserver://db.example;password={a}};b=c};database=shop;user=app")).toEqual({ ...shop, password: "a};b=c", tls: true });
  expect(read("sqlserver://db.example;password={open;database=shop;user=app")).toEqual({ ...shop, password: "{open", tls: true });
  expect(withoutPassword("sqlserver://db.example;password={a}};b};user=app")).toBe("sqlserver://db.example;password=••••;user=app");
  expect(read("postgres://app@db.example/shop")).toBeNull();
});

it("reads the addresses Chinese databases, Db2 and DuckDB write", () => {
  const drivers = [
    driver("dameng", 5236, { schemes: ["dm", "dameng"], databaseOptional: true }),
    driver("kingbase", 54321, { schemes: ["kingbase8", "kingbase"] }),
    driver("db2", 50000),
    driver("duckdb", null),
  ];
  const read = (url: string) => parseDatabaseUrl(url, "/shop", drivers);
  expect(read("jdbc:dm://10.0.0.5:5236?schema=ERP&user=SYSDBA&password=pw")).toMatchObject({ kind: "dameng", host: "10.0.0.5", database: "ERP", user: "SYSDBA", password: "pw" });
  expect(read("dm://SYSDBA:pw@localhost")).toMatchObject({ kind: "dameng", port: "5236", database: "", tls: false });
  expect(read("jdbc:kingbase8://db.example/shop?user=system")).toMatchObject({ kind: "kingbase", port: "54321", database: "shop", user: "system" });
  expect(read("jdbc:db2://db.example:50001/SHOP:user=app;password=pw;sslConnection=false;")).toEqual({
    kind: "db2",
    host: "db.example",
    port: "50001",
    database: "SHOP",
    user: "app",
    password: "pw",
    tls: false,
  });
  expect(read("db2://app:pw@db.example/SHOP")).toMatchObject({ database: "SHOP", user: "app", port: "50000" });
  expect(read("jdbc:duckdb:./shop.duckdb")).toEqual({ kind: "duckdb", path: "/shop/shop.duckdb" });
});

it("takes the HTTP port for a ClickHouse address, whichever port it names", () => {
  const drivers = [driver("clickhouse", 8123, { tlsPort: 8443 })];
  expect(parseDatabaseUrl("clickhouse://app@localhost:9000/logs", "", drivers)).toMatchObject({ port: "8123", tls: false });
  expect(parseDatabaseUrl("clickhouse://app@db.example/logs", "", drivers)).toMatchObject({ port: "8443", tls: true });
});

it("adds a connection through an SSH server, leaving out what is empty", async () => {
  const box = document.body.appendChild(document.createElement("div"));
  const root = createRoot(box);
  const tested: unknown[] = [];
  const command = vi.fn(async (name: string, args: unknown) => {
    if (name === "drivers") return [driver("postgres", 5432)];
    if (name === "library" || name === "detect") return [];
    if (name === "test") {
      tested.push(args);
      return { version: "16", tables: 1, elapsedMs: 1, superuser: true };
    }
    throw new Error(name);
  });
  const type = async (label: string, value: string) => {
    const input = Array.from(document.querySelectorAll<HTMLLabelElement>(".db-form label")).find((l) => l.textContent === label)!.querySelector("input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };
  try {
    await act(async () =>
      root.render(<DatabaseDialog project={null} ctx={{ command } as unknown as PanelContext} initialTask={null} onDone={() => {}} />),
    );
    if (!document.querySelector(".db-form")) await act(async () => document.querySelector<HTMLButtonElement>(".db-add")!.click());
    await type("Database name", "shop");
    await type("Username", "app");
    const ssh = Array.from(document.querySelectorAll<HTMLLabelElement>(".db-tls")).find((l) => l.textContent === "Connect through an SSH server")!;
    await act(async () => ssh.querySelector("input")!.click());
    await type("SSH server", "bastion");
    await type("SSH password", "secret");
    const button = Array.from(document.querySelectorAll<HTMLButtonElement>(".db-form button")).find((b) => b.textContent === "Test connection")!;
    await act(async () => button.click());
    expect(JSON.parse(JSON.stringify(tested))).toEqual([
      {
        id: null,
        target: { kind: "postgres", host: "localhost", port: 5432, database: "shop", user: "app", tls: false, ssh: { host: "bastion" } },
        password: "",
        ssh_password: "secret",
      },
    ]);
    expect(document.querySelector(".db-form")!.textContent).toContain("This account is a superuser.");
  } finally {
    await act(async () => root.unmount());
    box.remove();
  }
});

it("synchronizes pins in split panes and restores both queries after reopening", async () => {
  const queries = new Set<string>();
  const ctx = {
    call: async () => ({ value: [...queries] }),
    command: async (command: string, args: { saved: boolean; sql: string }) => {
      expect(command).toBe("setSavedQuery");
      if (args.saved) queries.add(args.sql);
      else queries.delete(args.sql);
    },
  } as unknown as PanelContext;
  const connection = { id: "sample", name: "Sample", target: { kind: "sqlite" as const, path: "test.sqlite" } };
  const panes = [document.createElement("div"), document.createElement("div")];
  const roots = panes.map((pane) => createRoot(pane));
  const show = () =>
    act(async () => {
      roots.forEach((pane, i) =>
        pane.render(
          <Saved
            ctx={ctx}
            connection={connection}
            edit={() => {}}
            report={{
              id: String(i),
              sql: "SELECT " + (i + 1),
              time: 0,
              reusable: true,
              result: { columns: [], rows: [], affected: null, truncated: false, elapsedMs: 1 },
            }}
          />,
        ),
      );
    });
  try {
    await show();
    for (const pane of panes) await act(async () => pane.querySelector<HTMLButtonElement>(".btn")!.click());
    const pins = () => panes.map((pane) => Array.from(pane.querySelectorAll(".db-saved"), (b) => b.textContent?.trim()).sort());
    const both = ["SELECT 1", "SELECT 2"];
    expect(pins()).toEqual([both, both]);
    await act(async () => roots.forEach((pane) => pane.render(null)));
    await show();
    expect(pins()).toEqual([both, both]);
    await act(async () => panes[0].querySelector<HTMLButtonElement>(".btn")!.click());
    expect(pins()).toEqual([["SELECT 2"], ["SELECT 2"]]);
  } finally {
    await act(async () => roots.forEach((pane) => pane.unmount()));
  }
});

/** The query pane over a table of 450 rows, whose second row holds a long value. */
async function openQuery(sql: string, answer?: (op: DatabaseOperation) => unknown) {
  const box = document.body.appendChild(document.createElement("div"));
  const root = createRoot(box);
  const asked: DatabaseOperation[] = [];
  const rows = Array.from({ length: 450 }, (_, i) => [String(i + 1), i === 1 ? "long".repeat(300) : "short"]);
  const command = async (name: string, args: { operation: DatabaseOperation }) => {
    if (name === "drivers") return [driver("postgres", 5432)];
    if (name !== "run") throw new Error(name);
    const op = args.operation;
    if (op.action === "schema") return { columns: [], rows: [["public", "items"]], affected: null, truncated: false, elapsedMs: 1 };
    asked.push(op);
    const special = answer?.(op);
    if (special) return special;
    const from = op.offset ?? 0;
    // The second page is a short one: it had room for fewer rows.
    const page = rows.slice(from, from + (from === 200 ? 50 : 200));
    return { columns: ["id", "body"], rows: page, affected: null, truncated: from + page.length < rows.length, elapsedMs: 1, cut: from ? undefined : [[1, 1]] };
  };
  const db = databaseApi({ command } as unknown as PanelContext);
  const connection = { id: "c", name: "Shop", target: { kind: "postgres", host: "h", port: 5432, database: "shop", user: "app", tls: false } };
  const Pane = () => {
    const [text, setText] = useState(sql);
    return <Db.Provider value={db}><QueryPane connection={connection} active sql={text} setSql={setText} /></Db.Provider>;
  };
  await act(async () => root.render(<Pane />));
  const click = (label: string) =>
    act(async () => box.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!.click());
  const run = () => act(async () => box.querySelector<HTMLButtonElement>(".btn.primary")!.click());
  const close = async () => {
    await act(async () => root.unmount());
    box.remove();
  };
  return { box, asked, click, run, close };
}

it("turns pages that hold different numbers of rows, and starts over with a new run", async () => {
  const { box, asked, click, run, close } = await openQuery("SELECT * FROM items");
  const range = () => box.querySelector(".db-pager small")?.textContent;
  const firstRow = () => box.querySelector("tbody .db-rownum")!.textContent;
  try {
    await run();
    expect(range()).toBe("Rows 1–200");
    expect(box.querySelector(".db-pager")!.textContent).toContain("Without ORDER BY");
    await click("Next page");
    expect([range(), firstRow()]).toEqual(["Rows 201–250", "201"]);
    await click("Next page");
    expect(range()).toBe("Rows 251–450");
    expect(box.querySelector<HTMLButtonElement>('button[aria-label="Next page"]')!.disabled).toBe(true);
    await click("Previous page");
    await click("Previous page");
    expect([range(), firstRow()]).toEqual(["Rows 1–200", "1"]);
    expect(asked.map((op) => op.offset)).toEqual([undefined, 200, 250, 200, 0]);
    await click("Next page");
    await run();
    expect(range()).toBe("Rows 1–200");
    expect(asked[asked.length - 1].offset).toBeUndefined();
  } finally {
    await close();
  }
});

it("takes a later page of the latest result for that result, not for another one", async () => {
  const box = document.body.appendChild(document.createElement("div"));
  const root = createRoot(box);
  const rows = Array.from({ length: 250 }, (_, i) => [String(i + 1)]);
  const page = (from: number) => ({ columns: ["id"], rows: rows.slice(from, from + 200), affected: null, truncated: !from, elapsedMs: 1 });
  const record = { id: "r1", complete: true, parameterized: false, task: 1, time: 1, sql: "SELECT id FROM items ORDER BY id", action: "query", success: true };
  const target = { kind: "postgres", host: "h", port: 5432, database: "shop", user: "app", tls: false };
  const command = async (name: string, args: { operation: DatabaseOperation; record?: string }) => {
    if (name === "list") return [[{ id: "c", name: "Shop", target }, "read"]];
    if (name === "activity" && args.record) return page(0);
    if (name === "activity") return { pending: null, records: [{ connection: "c", record, available: true, rows: 200, elapsedMs: 1 }] };
    if (name === "drivers") return [driver("postgres", 5432)];
    if (name === "history") return [];
    if (name === "run") return page(args.operation.offset ?? 0);
    throw new Error(name);
  };
  const sources = vi.fn();
  const props = { ctx: { command, call: async () => ({ value: null }) }, project: "shop", task: 1, open: true, activityRevision: 0, onSource: sources, onManage() {}, onClose() {}, onReference() {} };
  const settle = () => act(async () => new Promise((done) => setTimeout(done, 20)));
  try {
    await act(async () => root.render(<DatabaseTask {...(props as unknown as Parameters<typeof DatabaseTask>[0])} />));
    await settle();
    const range = () => box.querySelector(".db-pager small")?.textContent;
    const choices = () => sources.mock.lastCall![0].suggestions.length;
    const before = choices();
    expect(range()).toBe("Rows 1–200");
    await act(async () => box.querySelector<HTMLButtonElement>('button[aria-label="Next page"]')!.click());
    await settle();
    expect(range()).toBe("Rows 201–250");
    expect(box.querySelector(".db-latest")).toBeNull();
    expect(choices()).toBe(before);
  } finally {
    await act(async () => root.unmount());
    box.remove();
  }
});

it("asks for all of a value that was cut short, and says when another one is in its place", async () => {
  const whole = "long".repeat(300) + " and the end";
  let moved = false;
  const { box, asked, click, run, close } = await openQuery("SELECT * FROM items ORDER BY id", (op) =>
    op.cell === undefined ? null : { columns: ["body"], rows: [[moved ? "short" : whole]], affected: null, truncated: false, elapsedMs: 1 });
  try {
    await run();
    expect(box.querySelector(".db-pager")!.textContent).not.toContain("Without ORDER BY");
    expect(box.querySelectorAll("td")[5].textContent!.length).toBeLessThan(600);
    await click("Show the whole value");
    expect(asked[1]).toEqual({ action: "query", sql: "SELECT * FROM items ORDER BY id", offset: 1, cell: 1 });
    expect(box.querySelector(".db-value pre")!.textContent).toBe(whole);
    await click("Close");
    expect(box.querySelector(".db-value")).toBeNull();
    moved = true;
    await click("Show the whole value");
    expect(box.querySelector(".db-value [role=alert]")!.textContent).toContain("add ORDER BY");
  } finally {
    await close();
  }
});

it("previews a table without a limit, so that its next rows can be reached", async () => {
  const { box, asked, close } = await openQuery("");
  try {
    await act(async () => {
      await new Promise((done) => setTimeout(done, 20));
    });
    await act(async () => box.querySelector(".db-table-list button")!.dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
    expect(asked).toEqual([{ action: "query", sql: 'SELECT * FROM "public"."items"' }]);
    expect(box.querySelector(".db-pager")).not.toBeNull();
  } finally {
    await close();
  }
});
