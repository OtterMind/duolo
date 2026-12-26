import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type MutableRefObject } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronLeft, ChevronRight, Copy, Database, Eye, EyeOff, FileSearch, Link2, Maximize2, Pencil, Play, Plus, Search, SquarePen, TriangleAlert, X } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { errorMessage, useI18n, useT } from "../../i18n";
import type { Project } from "../../lib/api";
import "./database.css";
import {
  databaseApi,
  isFile,
  targetAddress,
  type DatabaseApi,
  type DatabaseAccess,
  type DatabaseCheck,
  type DatabaseConnection,
  type DatabaseDriver,
  type DatabaseFound,
  type DatabaseGrant,
  type DatabaseLibraryEntry,
  type DatabaseRecord,
  type DatabaseResult,
  type DatabaseServer,
  type DatabaseTarget,
} from "./api";
import { useModalFocus } from "../../lib/modal";
import { composing, kbd, matches } from "../../lib/platform";
import type { PanelContext } from "../../ui";
import { AgentOfTask, ClientLibrary } from "./ClientLibrary";
import { CellValue, Pager } from "./Pager";

/** The plugin's commands, called as the plugin drawing this window. */
export const Db = createContext<DatabaseApi | null>(null);

export function useDatabase(): DatabaseApi {
  const db = useContext(Db);
  if (!db) throw new Error("the database window draws its parts");
  return db;
}

/** How long ago, in the user's language: "3 minutes ago". */
function ago(at: number, locale: string) {
  const s = Math.max(0, Date.now() / 1000 - at);
  const format = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  if (s < 60) return format.format(0, "second");
  if (s < 3600) return format.format(-Math.floor(s / 60), "minute");
  if (s < 86400) return format.format(-Math.floor(s / 3600), "hour");
  return format.format(-Math.floor(s / 86400), "day");
}

/** What Esc undoes before it closes the window (a pending deletion, an open list). */
type Back = MutableRefObject<(() => void) | null>;

/** Which connections the app-wide window lists: all, those linked to one project, or those linked to none. */
type Filter = { kind: "all" } | { kind: "none" } | { kind: "project"; id: string };

/** The database window. For a project (from its menu or a task's toolbar): the connections linked to it, on the
 *  right one of them (query with its tables, agent access, history) or the form to add, link or edit one.
 *  Opened from a task (`initialTask`), it starts on access with that task first. For the whole app (from the top
 *  of the sidebar): every saved connection, with which projects each is linked to. Each connection keeps its
 *  SQL, results and tables while the window shows the same scope. */
export function DatabaseDialog({
  ctx,
  project: openedFor,
  projects: known,
  initialTask,
  onDone,
}: {
  ctx: PanelContext;
  project: Project | null;
  /** The user's projects, to link connections to; defaults to the one the window was opened for. */
  projects?: Project[];
  initialTask: number | null;
  onDone(): void;
}) {
  const t = useT();
  const db = useMemo(() => databaseApi(ctx), [ctx]);
  const projects = useMemo(() => known ?? (openedFor ? [openedFor] : []), [known, openedFor]);
  /** Projects a connection can be linked to: Duolo keeps no grants for one on another host (WSL). */
  const targets = useMemo(() => projects.filter((p) => !p.host), [projects]);
  const close = useRef<HTMLButtonElement>(null);
  useModalFocus(close);
  const [drivers, setDrivers] = useState<DatabaseDriver[]>([]);
  /** The project shown, or `null` for every connection. */
  const [scope, setScope] = useState<string | null>(openedFor?.id ?? null);
  /** Where "All connections" goes back to, after opening a project's task access from there. */
  const [cameFrom, setCameFrom] = useState<{ filter: Filter; selected: string } | null>(null);
  const [filter, setFilter] = useState<Filter>({ kind: "all" });
  const project = scope === null ? null : (projects.find((p) => p.id === scope) ?? null);
  const [library, setLibrary] = useState<DatabaseLibraryEntry[] | null>(null);
  /** The project's connections, with its tasks' default; `null` while loading or for the whole app. */
  const [linked, setLinked] = useState<DatabaseConnection[] | null>(null);
  const [selected, setSelected] = useState("");
  /** Connections looked at in this scope: they stay mounted (hidden) so nothing typed is lost. */
  const [opened, setOpened] = useState<string[]>([]);
  const [revision, refresh] = useState(0);
  const [mode, setMode] = useState<"view" | "add" | "edit">("view");
  const [startTab, setStartTab] = useState<Tab | null>(initialTask !== null ? "access" : null);
  const [error, setError] = useState("");
  const back = useRef<(() => void) | null>(null);
  useEffect(() => {
    let live = true;
    Promise.all([db.library(), scope === null ? null : db.list(scope, null)]).then(
      ([all, list]) => {
        if (!live) return;
        setLibrary(all);
        setLinked(list && list.map(([c]) => c));
      },
      (e) => live && setError(errorMessage(t, e)),
    );
    return () => {
      live = false;
    };
  }, [scope, revision, t]);
  /** Every connection of the scope; the filter only picks which are listed, so one filtered out keeps its SQL. */
  const all = scope === null ? library : linked;
  const shown = useMemo((): DatabaseConnection[] | null => {
    if (scope !== null) return linked;
    if (!library) return null;
    if (filter.kind === "none") return library.filter((c) => c.projects.length === 0);
    if (filter.kind === "project") return library.filter((c) => c.projects.includes(filter.id));
    return library;
  }, [scope, linked, library, filter]);
  /** A connection just saved, until the scope's whole list has it: its form can't be sent again meanwhile, and it
   *  is selected then rather than the first. Choosing another filter or connection gives that up. */
  const [pending, setPending] = useState("");
  useEffect(() => {
    if (!shown || !all) return;
    if (pending) {
      if (!all.some((c) => c.id === pending)) return;
      setPending("");
      if (shown.some((c) => c.id === pending)) return setSelected(pending);
    }
    setSelected((id) => (shown.some((c) => c.id === id) ? id : (shown[0]?.id ?? "")));
  }, [shown, all, pending]);
  // A project filtered on went away: list every connection again, as the menu then shows.
  useEffect(() => {
    if (filter.kind === "project" && !projects.some((p) => p.id === filter.id)) setFilter({ kind: "all" });
  }, [filter, projects]);
  // Again on another scope: showing one unmounts the connections of the last, the selection often stays.
  useEffect(() => {
    if (selected) setOpened((ids) => (ids.includes(selected) ? ids : [...ids, selected]));
  }, [selected, scope]);
  const canGoBack = mode !== "view" && !!shown?.length;
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      // Esc while composing with an input method only ends the composition.
      if (e.key !== "Escape" || composing(e)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (back.current) back.current();
      else if (canGoBack) setMode("view");
      else onDone();
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [onDone, canGoBack]);
  useEffect(() => {
    let live = true;
    db.drivers().then(
      (value) => live && setDrivers(value),
      (e) => live && setError(errorMessage(t, e)),
    );
    return () => {
      live = false;
    };
  }, [t]);
  const entry = shown?.find((c) => c.id === selected);
  const libraryEntry = library?.find((c) => c.id === selected);
  /** Saved connections the project could link: those not linked to it yet. */
  const linkable = project && library ? library.filter((c) => !c.projects.includes(project.id)) : [];
  const driverName = (c: DatabaseConnection) => drivers.find((d) => d.kind === c.target.kind)?.name ?? c.target.kind;
  const projectName = (id: string) => projects.find((p) => p.id === id)?.name ?? id;
  const form = mode !== "view" || !entry;
  const changed = () => {
    refresh((v) => v + 1);
    window.dispatchEvent(new CustomEvent("duolo:connections-changed"));
  };
  /** Shows another scope: the connections mounted for this one go, the selection stays when it's there too. */
  const show = (next: string | null, tab: Tab | null) => {
    setScope(next);
    setLinked(null);
    setOpened([]);
    setMode("view");
    setPending("");
    setStartTab(tab);
    setError("");
  };
  // The project went away (removed in another window): back to every connection, never acting on it as if global.
  useEffect(() => {
    if (scope !== null && !project) {
      setScope(null);
      setOpened([]);
      setMode("view");
      setCameFrom(null);
    }
  }, [scope, project]);
  const filterValue = filter.kind === "project" ? `p:${filter.id}` : filter.kind;
  /** The task the window was opened from, by its writer: a command the user can't run here can go to it. */
  const agentOfTask = useMemo(() => {
    if (initialTask === null) return null;
    const writer = openedFor?.tasks.find((task) => task.id === initialTask)?.agents.find((a) => a.role === "writer");
    return writer ? { task: initialTask, agent: writer.id } : null;
  }, [openedFor, initialTask]);
  return createPortal(
    <Db.Provider value={db}>
      <AgentOfTask.Provider value={agentOfTask}>
      <div className="scrim">
        <section role="dialog" aria-modal="true" aria-labelledby="database-title" className="dialog db-dialog">
          <header>
            {project && (cameFrom || openedFor === null) ? (
              <button
                className="db-crumb"
                onClick={() => {
                  show(null, "links");
                  if (cameFrom) {
                    setFilter(cameFrom.filter);
                    setSelected(cameFrom.selected);
                  }
                  setCameFrom(null);
                }}
              >
                <ChevronLeft size={14} />
                {t("db.allConnections")}
              </button>
            ) : (
              <Database size={16} strokeWidth={1.75} />
            )}
            <h2 id="database-title">{t("db.title")}</h2>
            <span className="db-project">{project ? project.name : t("db.allConnections")}</span>
            {project && !cameFrom && openedFor !== null && (
              <button className="db-crumb" onClick={() => show(null, null)}>
                {t("db.allConnections")}
                <ChevronRight size={14} />
              </button>
            )}
            <button className="icon-btn" ref={close} onClick={onDone} aria-label={t("common.collapse")} title={t("common.collapse")}>
              <X size={16} />
            </button>
          </header>
          <div className="db-layout">
            <nav aria-label={t("db.connections")}>
              <div className="db-nav-title">{t("db.connections")}</div>
              {scope === null && (
                <select
                  className="db-nav-filter"
                  aria-label={t("db.filterLabel")}
                  value={filterValue}
                  onChange={(e) => {
                    const v = e.target.value;
                    setPending("");
                    setMode("view");
                    setFilter(v.startsWith("p:") ? { kind: "project", id: v.slice(2) } : { kind: v === "none" ? "none" : "all" });
                  }}
                >
                  <option value="all">{t("db.filterAll")}</option>
                  {projects.map((p) => (
                    <option key={p.id} value={`p:${p.id}`}>
                      {p.name}
                    </option>
                  ))}
                  <option value="none">{t("db.notLinked")}</option>
                </select>
              )}
              {shown?.map((c) => {
                const others = (c.projects ?? []).filter((p) => p !== scope).length;
                return (
                  <button
                    key={c.id}
                    className={`db-conn${mode !== "add" && selected === c.id ? " selected" : ""}`}
                    onClick={() => {
                      setPending("");
                      setMode("view");
                      setSelected(c.id);
                    }}
                  >
                    <span
                      className={`db-dot${c.ok === true ? " is-ok" : c.ok === false ? " is-bad" : ""}`}
                      title={c.ok === true ? t("db.statusOk") : c.ok === false ? t("db.statusFailed") : undefined}
                    />
                    <span className="db-conn-text">
                      <strong className="ellipsis">{c.name}</strong>
                      {scope !== null ? (
                        <small className="ellipsis">
                          {driverName(c)} ·{" "}
                          {t(c.default_access === "write" ? "db.tasksWrite" : c.default_access === "ask" ? "db.ask" : c.default_access === "read" ? "db.tasksRead" : "db.tasksNone")}
                          {others > 0 && ` · ${t("db.alsoIn", { count: others })}`}
                        </small>
                      ) : (
                        <>
                          <small className="ellipsis">{driverName(c)}</small>
                          <span className="db-chips">
                            {c.projects?.length ? (
                              c.projects.map((p) => (
                                <span key={p} className="db-chip">
                                  {projectName(p)}
                                </span>
                              ))
                            ) : (
                              <span className="db-chip is-off">{t("db.notLinked")}</span>
                            )}
                          </span>
                        </>
                      )}
                    </span>
                  </button>
                );
              })}
              <button
                className={`db-conn db-new${mode === "add" || shown?.length === 0 ? " selected" : ""}`}
                onClick={() => {
                  setPending("");
                  setMode("add");
                }}
              >
                <Plus size={14} />
                {t("db.add")}
              </button>
            </nav>
            <main>
              {error && (
                <p role="alert" className="db-error db-main-error">
                  {error}
                </p>
              )}
              {!shown || !drivers.length || (scope !== null && !project) || pending
                ? !error && <small className="db-hint db-wait">{t("common.pleaseWait")}</small>
                : form && (
                    <Connect
                      drivers={drivers}
                      key={`${scope ?? ""}:${mode === "edit" && entry ? entry.id : ""}`}
                      project={project}
                      projects={targets}
                      editing={mode === "edit" ? (entry ?? null) : null}
                      linkable={mode === "edit" ? [] : linkable}
                      back={back}
                      onCancel={shown.length > 0 ? () => setMode("view") : null}
                      onSaved={(id) => {
                        // A new connection may not pass the filter (linked, under "Not linked"): list them all.
                        if (scope === null) setFilter({ kind: "all" });
                        setPending(id);
                        setSelected(id);
                        setMode("view");
                        setStartTab(scope === null ? null : "access");
                        changed();
                      }}
                      onRemoved={() => {
                        setMode("view");
                        changed();
                      }}
                      onChanged={changed}
                    />
                  )}
              {all &&
                drivers.length > 0 &&
                opened.map((id) => {
                  const c = all.find((x) => x.id === id);
                  return (
                    c && (
                      <Workbench
                        key={`${scope ?? ""}:${c.id}`}
                        active={!form && c.id === selected}
                        back={back}
                        project={project}
                        projects={targets}
                        connection={c}
                        links={libraryEntry?.id === c.id ? libraryEntry : null}
                        driver={driverName(c)}
                        revision={revision}
                        initialTask={initialTask}
                        initialTab={c.id === selected ? startTab : null}
                        onEdit={() => setMode("edit")}
                        onChanged={changed}
                        onOpenProject={(id) => {
                          setCameFrom({ filter, selected: c.id });
                          show(id, "access");
                        }}
                      />
                    )
                  );
                })}
            </main>
          </div>
        </section>
      </div>
      </AgentOfTask.Provider>
    </Db.Provider>,
    document.body,
  );
}

type Kind = DatabaseDriver["kind"];

/** The connection form's fields; an address is taken apart into them too. */
interface Fields {
  kind: Kind;
  host: string;
  port: string;
  database: string;
  user: string;
  password: string;
  path: string;
  tls: boolean;
  /** Whether it goes through an SSH server; the rest is kept while this is off. */
  ssh: boolean;
  sshHost: string;
  sshPort: string;
  sshUser: string;
  sshKey: string;
  sshPassword: string;
}

const EMPTY: Omit<Fields, "kind" | "port"> = {
  host: "localhost",
  database: "",
  user: "",
  password: "",
  path: "",
  tls: false,
  ssh: false,
  sshHost: "",
  sshPort: "",
  sshUser: "",
  sshKey: "",
  sshPassword: "",
};

/** The port a database listens on by default; some have another for TLS. */
const usualPort = (driver: DatabaseDriver | undefined, tls: boolean) => String((tls && driver?.tlsPort) || driver?.defaultPort || "");

const isLocal = (host: string) => ["localhost", "127.0.0.1", "::1", "[::1]", ""].includes(host.trim().toLowerCase());

/** Splits an address like `postgres://user:password@host:port/db?sslmode=disable` into the form's fields; `null`
 *  when it can't be read. A relative path of a file (SQLite, DuckDB) is taken from the project's folder (`root`); without one (the
 *  window for every connection) it can't be read, never taken from the file system's root. */
export function parseDatabaseUrl(text: string, root: string, drivers: DatabaseDriver[]): Partial<Fields> | null {
  const url = text.trim().replace(/^jdbc:/i, "");
  // `mssql+pyodbc://…` names a client library too.
  const scheme = /^([a-z][a-z0-9]*)(\+[a-z0-9_]+)?:/i.exec(url)?.[1]?.toLowerCase();
  const driver = scheme ? drivers.find((d) => d.schemes.includes(scheme)) : undefined;
  if (!driver) return null;
  const { kind } = driver;
  if (driver.defaultPort === null) {
    // With a client library named it is SQLAlchemy's form, where the path starts after the third slash.
    const start = /^[a-z0-9]+(\+[a-z0-9_]+:(\/\/\/?)?|:(\/\/)?)/i;
    let path = url.replace(start, "").replace(/\?.*$/, "");
    try {
      path = decodeURIComponent(path);
    } catch {
      // A `%` of the file's own name: as it is written then.
    }
    if (!path) return null;
    if (!/^([/\\]|[a-z]:)/i.test(path)) {
      if (!root) return null;
      path = `${root.replace(/[/\\]$/, "")}/${path.replace(/^\.[/\\]/, "")}`;
    }
    return { kind, path };
  }
  // SQL Server's own form keeps everything after the host in properties: `sqlserver://host:1433;database=shop;user=app`.
  // Db2's puts them after the database: `db2://host:50000/shop:user=app;password=…;`.
  const parts = kind === "db2" ? url.replace(/^(db2:\/\/[^/]+\/[^:;?]+):/i, "$1;") : url;
  const [address, ...properties] = kind === "sqlserver" || kind === "db2" ? (parts.match(/(?:=\s*\{(?:[^}]|\}\})*\}|[^;])+/g) ?? [""]) : [url];
  let parsed: URL;
  let part: (v: string) => string;
  try {
    parsed = new URL(address);
    decodeURIComponent(parsed.pathname + parsed.username + parsed.password);
    part = decodeURIComponent;
  } catch {
    return null;
  }
  const host = parsed.hostname.replace(/^\[(.*)\]$/, "$1");
  if (!host) return null;
  const options = new Map([...parsed.searchParams].map(([k, v]) => [k.toLowerCase(), v]));
  for (const property of properties) {
    const at = property.indexOf("=");
    if (at <= 0) continue;
    const value = property.slice(at + 1).trim();
    // One with a `;` or `}` in it is written in braces, the `}` twice.
    const braced = /^\{(.*)\}$/.exec(value)?.[1].replace(/\}\}/g, "}");
    options.set(property.slice(0, at).trim().toLowerCase(), braced ?? value);
  }
  const option = (...names: string[]) => names.map((n) => options.get(n)).find((v) => v !== undefined) ?? "";
  const ssl = option("sslmode", "ssl-mode", "ssl", "usessl", "encrypt", "secure", "sslconnection").toLowerCase();
  const off = ["disable", "disabled", "false", "0", "off", "no", "optional"].includes(ssl);
  // With TLS on the certificate is always verified: an address that says not to can only mean it off.
  const unverified = option("trustservercertificate").toLowerCase() === "true";
  const tls = off || unverified ? false : ssl ? true : !isLocal(host);
  // ClickHouse's native protocol has ports of its own; Duolo speaks to it over HTTP.
  const port = kind === "clickhouse" && ["9000", "9440"].includes(parsed.port) ? "" : parsed.port;
  return {
    kind,
    host,
    port: port || usualPort(driver, tls),
    database: part(parsed.pathname.replace(/^\//, "")) || option("database", "databasename", "initial catalog", ...(kind === "dameng" ? ["schema"] : [])),
    user: part(parsed.username) || option("user", "username", "uid"),
    password: part(parsed.password) || option("password", "pwd"),
    tls,
  };
}

/** An address as it is shown, without its password. */
export const withoutPassword = (url: string) =>
  url.replace(/(\/\/[^:/@]+):[^@]*@/, "$1:••••@").replace(/([;?&:]\s*(?:password|pwd)\s*=\s*)(\{(?:[^}]|\}\})*\}|[^;&]*)/gi, "$1••••");

/** The form's fields for a saved connection (its password stays saved, not shown). */
function fieldsOf(target: DatabaseTarget, drivers: DatabaseDriver[]): Fields {
  if (isFile(target)) return { ...EMPTY, kind: target.kind, port: "", path: target.path };
  const { ssh, ...server } = target;
  return {
    ...EMPTY,
    ...server,
    port: String(target.port || usualPort(drivers.find((d) => d.kind === target.kind), target.tls)),
    path: "",
    ssh: !!ssh,
    sshHost: ssh?.host ?? "",
    sshPort: String(ssh?.port ?? ""),
    sshUser: ssh?.user ?? "",
    sshKey: ssh?.key ?? "",
  };
}

/** Whether two targets lead elsewhere: a saved connection's grants and passwords are tied to its target. */
const sameTarget = (a: DatabaseTarget, b: DatabaseTarget) => {
  const parts = (t: DatabaseTarget) => {
    if (isFile(t)) return [t.kind, t.path];
    return [t.kind, t.host, t.port, t.database, t.user, t.tls, t.ssh?.host, t.ssh?.port, t.ssh?.user, t.ssh?.key];
  };
  return JSON.stringify(parts(a)) === JSON.stringify(parts(b));
};

/** Adding a connection, or editing a saved one (`editing`): test it, save it, or take it away. In a project, a
 *  new connection is linked to it, a saved one can be linked instead (`linkable`), and editing offers to take it
 *  out of the project; for the whole app, a new one is linked to the projects picked, and editing offers to
 *  delete it everywhere. */
function Connect({
  project,
  projects,
  drivers,
  editing,
  linkable,
  back,
  onSaved,
  onCancel,
  onRemoved,
  onChanged,
}: {
  project: Project | null;
  projects: Project[];
  drivers: DatabaseDriver[];
  editing: DatabaseConnection | null;
  linkable: DatabaseConnection[];
  back: Back;
  onSaved(id: string): void;
  /** With connections already there, going back to the one shown before. */
  onCancel: (() => void) | null;
  onRemoved(): void;
  /** A reply after the form is gone (the window moved on, to another project say): only the lists refresh. */
  onChanged(): void;
}) {
  const db = useDatabase();
  const t = useT();
  const root = project?.root ?? "";
  const shown = useRef(true);
  useEffect(() => {
    shown.current = true;
    return () => {
      shown.current = false;
    };
  }, []);
  const saved = (id: string) => (shown.current ? onSaved(id) : onChanged());
  const removed = () => (shown.current ? onRemoved() : onChanged());
  /** For the whole app: the projects a new connection is linked to. */
  const [links, setLinks] = useState<string[]>([]);
  const [fields, setFields] = useState<Fields>(() =>
    editing
      ? fieldsOf(editing.target, drivers)
      : { ...EMPTY, kind: drivers[0].kind, port: usualPort(drivers[0], false) },
  );
  /** 自己动过 TLS 开关后，改主机不再自动切换。 */
  const [tlsTouched, setTlsTouched] = useState(!!editing);
  const [name, setName] = useState(editing?.name ?? "");
  const [url, setUrl] = useState("");
  const [urlBad, setUrlBad] = useState(false);
  const [found, setFound] = useState<DatabaseFound[]>([]);
  const [picked, setPicked] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [busy, setBusy] = useState<"test" | "save" | null>(null);
  const [checked, setChecked] = useState<DatabaseCheck | null>(null);
  const [removing, setRemoving] = useState(false);
  const [error, setError] = useState("");
  const first = useRef<HTMLInputElement>(null);
  const driver = drivers.find((d) => d.kind === fields.kind);
  const file = driver?.defaultPort === null;
  const driverName = driver?.name ?? fields.kind;
  /** A change makes an earlier test result stale. */
  const set = (patch: Partial<Fields>) => {
    setFields((f) => ({ ...f, ...patch }));
    setChecked(null);
    setError("");
  };

  useEffect(() => {
    first.current?.focus();
    if (editing || !root) return;
    let live = true;
    db.detect(root).then(
      (list) => live && setFound(list),
      () => {}, // 找不到就不列，照样手填。
    );
    return () => {
      live = false;
    };
  }, [root]);
  useEffect(() => {
    back.current = removing ? () => setRemoving(false) : null;
    return () => {
      back.current = null;
    };
  }, [removing, back]);

  const fill = (text: string) => {
    const parsed = parseDatabaseUrl(text, root, drivers);
    setUrlBad(!!text.trim() && !parsed);
    if (!parsed) return;
    set(parsed);
    setTlsTouched(false);
  };
  const chooseKind = (kind: Kind) => {
    const driver = drivers.find((d) => d.kind === kind);
    if (!driver || kind === fields.kind) return;
    set({ kind, port: usualPort(driver, fields.tls) });
  };
  /** Another port for TLS follows the switch, unless the user entered one. */
  const withTls = (tls: boolean): Partial<Fields> =>
    fields.port === usualPort(driver, fields.tls) ? { tls, port: usualPort(driver, tls) } : { tls };
  const pick = async (field: "path" | "sshKey") => {
    const databases = [{ name: t("db.file"), extensions: driver?.extensions ?? [] }, { name: "*", extensions: ["*"] }];
    try {
      const file = await open({
        directory: false,
        multiple: false,
        defaultPath: (field === "path" && root) || undefined,
        // Private keys have no extension to go by.
        filters: field === "path" ? databases : undefined,
      });
      if (file) set({ [field]: file });
    } catch (e) {
      setError(errorMessage(t, e));
    }
  };
  /** 名字空着时用的：库名或文件名，和后端一样。 */
  const autoName = file
    ? (fields.path.split(/[/\\]/).pop() ?? "").replace(/\.[^.]+$/, "")
    : fields.database || fields.host;
  const target = (): DatabaseTarget => {
    if (file) return { kind: fields.kind, path: fields.path.trim() };
    const server: DatabaseServer = {
      kind: fields.kind,
      host: fields.host.trim(),
      port: Number(fields.port),
      database: fields.database.trim(),
      user: fields.user.trim(),
      tls: fields.tls,
    };
    if (fields.ssh) {
      server.ssh = {
        host: fields.sshHost.trim(),
        port: Number(fields.sshPort) || undefined,
        user: fields.sshUser.trim() || undefined,
        key: fields.sshKey.trim() || undefined,
      };
    }
    return server;
  };
  const secrets = () => ({
    password: file ? "" : fields.password,
    ssh_password: !file && fields.ssh ? fields.sshPassword : "",
  });
  /** What taking the connection away does: out of this project, or deleted from every project linked. */
  const removeNote = () => {
    if (project) return t("db.unlinkNote", { project: project.name, count: project.tasks.length });
    const linkedTo = (editing?.projects ?? []).map((id) => projects.find((p) => p.id === id)?.name ?? id);
    return linkedTo.length ? t("db.removeNoteLinked", { projects: linkedTo.join(", ") }) : t("db.removeNote");
  };
  const work = async (kind: "test" | "save") => {
    setBusy(kind);
    setError("");
    try {
      if (kind === "test") setChecked(await db.test(editing?.id ?? null, target(), secrets()));
      else if (editing) saved(await db.update(editing.id, name.trim(), target(), secrets()));
      else saved(await db.add(project ? [project.id] : links, name.trim(), target(), secrets()));
    } catch (err) {
      setChecked(null);
      setError(errorMessage(t, err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <form
      className="db-form"
      onSubmit={(e) => {
        e.preventDefault();
        void work("save");
      }}
    >
      <div className="db-form-body">
        <h3>{editing ? t("db.editTitle", { name: editing.name }) : t("db.add")}</h3>

        {project && linkable.length > 0 && (
          <section className="db-field">
            <span className="db-label">{t("db.linkExisting")}</span>
            <div className="db-pick">
              {linkable.map((c) => (
                <button
                  type="button"
                  key={c.id}
                  disabled={!!busy}
                  title={targetAddress(c.target)}
                  onClick={() => void db.link(project.id, c.id).then(() => saved(c.id), (e) => setError(errorMessage(t, e)))}
                >
                  <Link2 size={12} strokeWidth={1.75} />
                  {c.name}
                </button>
              ))}
            </div>
          </section>
        )}

        {!editing && (
          <section className="db-field">
            {found.length > 0 && (
              <>
                <span className="db-label">{t("db.found")}</span>
                <div className="db-found" role="radiogroup" aria-label={t("db.found")}>
                  {found.map((f) => (
                    <button
                      type="button"
                      role="radio"
                      aria-checked={picked === f.url}
                      key={f.url}
                      className={`db-found-item${picked === f.url ? " is-on" : ""}`}
                      onClick={() => {
                        setPicked(f.url);
                        setUrl("");
                        fill(f.url);
                      }}
                    >
                      <span className="db-radio" />
                      <span className="db-found-text">
                        <span>
                          <code>{f.key}</code>
                          <small>{f.file}</small>
                        </span>
                        <small className="ellipsis mono">{withoutPassword(f.url)}</small>
                      </span>
                    </button>
                  ))}
                </div>
              </>
            )}
            <label className="db-url">
              <Link2 size={13} strokeWidth={1.75} />
              <input
                ref={first}
                className="mono"
                value={url}
                spellCheck={false}
                aria-label={t("db.urlPaste")}
                placeholder={t("db.urlPaste")}
                onChange={(e) => {
                  setUrl(e.target.value);
                  setPicked("");
                  fill(e.target.value);
                }}
              />
            </label>
            {urlBad && <span className="db-hint is-bad">{t("db.urlInvalid")}</span>}
          </section>
        )}

        <section className="db-field db-fields">
          {!editing && <span className="db-label">{t("db.fieldsHint")}</span>}
          <div className="db-kinds" role="radiogroup" aria-label={t("db.driver")}>
            {drivers.map((driver) => (
              <button
                type="button"
                role="radio"
                aria-checked={fields.kind === driver.kind}
                key={driver.kind}
                className={fields.kind === driver.kind ? "is-on" : ""}
                onClick={() => chooseKind(driver.kind)}
              >
                {driver.name}
              </button>
            ))}
          </div>
          {driver?.client && <ClientLibrary key={driver.kind} driver={driver} />}

          {file ? (
            <label className="db-field">
              <span className="db-label">{t("db.file")}</span>
              <span className="db-row">
                <input
                  required
                  ref={editing ? first : undefined}
                  className="text-input mono grow"
                  value={fields.path}
                  spellCheck={false}
                  placeholder={root ? `${root}/data.db` : undefined}
                  onChange={(e) => set({ path: e.target.value })}
                />
                <button type="button" className="btn" onClick={() => void pick("path")}>
                  <FileSearch size={14} />
                  {t("db.pickFile")}
                </button>
              </span>
            </label>
          ) : (
            <>
              <div className="db-grid2 db-host-row">
                <label className="db-field">
                  <span className="db-label">{t("db.host")}</span>
                  <input
                    required
                    ref={editing ? first : undefined}
                    className="text-input"
                    value={fields.host}
                    spellCheck={false}
                    onChange={(e) => {
                      const host = e.target.value;
                      set(tlsTouched ? { host } : { host, ...withTls(!isLocal(host)) });
                    }}
                  />
                </label>
                <label className="db-field">
                  <span className="db-label">{t("db.port")}</span>
                  <input
                    required
                    className="text-input"
                    inputMode="numeric"
                    pattern="[0-9]{1,5}"
                    value={fields.port}
                    onChange={(e) => set({ port: e.target.value.replace(/\D/g, "") })}
                  />
                </label>
              </div>
              <div className="db-grid2">
                <label className="db-field">
                  <span className="db-label">{t(fields.kind === "oracle" ? "db.serviceName" : driver?.databaseOptional ? "db.defaultSchema" : "db.database")}</span>
                  <input
                    required={!driver?.databaseOptional}
                    className="text-input"
                    value={fields.database}
                    spellCheck={false}
                    placeholder={fields.kind === "oracle" ? "ORCLPDB1" : undefined}
                    onChange={(e) => set({ database: e.target.value })}
                  />
                </label>
                <label className="db-field">
                  <span className="db-label">{t("db.user")}</span>
                  <input
                    required
                    className="text-input"
                    value={fields.user}
                    spellCheck={false}
                    autoComplete="off"
                    onChange={(e) => set({ user: e.target.value })}
                  />
                </label>
              </div>
              <label className="db-field">
                <span className="db-label">{t("db.password")}</span>
                <span className="db-password">
                  <input
                    type={showPassword ? "text" : "password"}
                    autoComplete="new-password"
                    value={fields.password}
                    placeholder={editing ? t("db.passwordKeep") : undefined}
                    onChange={(e) => set({ password: e.target.value })}
                  />
                  <button
                    type="button"
                    className="icon-btn"
                    title={t(showPassword ? "db.hidePassword" : "db.showPassword")}
                    aria-label={t(showPassword ? "db.hidePassword" : "db.showPassword")}
                    onClick={() => setShowPassword(!showPassword)}
                  >
                    {showPassword ? <EyeOff size={14} /> : <Eye size={14} />}
                  </button>
                </span>
                <span className="db-hint">{t(editing ? "db.passwordKeepHint" : "db.passwordHint")}</span>
              </label>
              <label className="db-tls">
                <input
                  type="checkbox"
                  className="switch"
                  checked={fields.ssh}
                  onChange={(e) => set({ ssh: e.target.checked })}
                />
                <span>{t("db.ssh.use")}</span>
              </label>
              {fields.ssh && (
                <div className="db-ssh">
                  <span className="db-hint">{t("db.ssh.hint")}</span>
                  <div className="db-grid2 db-host-row">
                    <label className="db-field">
                      <span className="db-label">{t("db.ssh.host")}</span>
                      <input
                        required
                        className="text-input"
                        value={fields.sshHost}
                        spellCheck={false}
                        placeholder="bastion.example.com"
                        onChange={(e) => set({ sshHost: e.target.value })}
                      />
                    </label>
                    <label className="db-field">
                      <span className="db-label">{t("db.ssh.port")}</span>
                      <input
                        className="text-input"
                        inputMode="numeric"
                        pattern="[0-9]{1,5}"
                        value={fields.sshPort}
                        placeholder="22"
                        onChange={(e) => set({ sshPort: e.target.value.replace(/\D/g, "") })}
                      />
                    </label>
                  </div>
                  <div className="db-grid2">
                    <label className="db-field">
                      <span className="db-label">{t("db.ssh.user")}</span>
                      <input
                        className="text-input"
                        value={fields.sshUser}
                        spellCheck={false}
                        autoComplete="off"
                        onChange={(e) => set({ sshUser: e.target.value })}
                      />
                    </label>
                    <label className="db-field">
                      <span className="db-label">{t(fields.sshKey.trim() ? "db.ssh.passphrase" : "db.ssh.password")}</span>
                      <input
                        type="password"
                        className="text-input"
                        autoComplete="new-password"
                        value={fields.sshPassword}
                        placeholder={editing ? t("db.passwordKeep") : undefined}
                        onChange={(e) => set({ sshPassword: e.target.value })}
                      />
                    </label>
                  </div>
                  <label className="db-field">
                    <span className="db-label">{t("db.ssh.key")}</span>
                    <span className="db-row">
                      <input
                        className="text-input mono grow"
                        value={fields.sshKey}
                        spellCheck={false}
                        onChange={(e) => set({ sshKey: e.target.value })}
                      />
                      <button type="button" className="btn" onClick={() => void pick("sshKey")}>
                        <FileSearch size={14} />
                        {t("db.pickFile")}
                      </button>
                    </span>
                  </label>
                </div>
              )}
            </>
          )}

          {editing && !sameTarget(target(), editing.target) && (
            <p className="db-warn">{t("db.retarget")}</p>
          )}
          <div className="db-grid2 db-name-row">
            <label className="db-field">
              <span className="db-label">{t("db.name")}</span>
              <input className="text-input" value={name} placeholder={autoName} onChange={(e) => setName(e.target.value)} />
            </label>
            {!file && (
              <label className="db-tls">
                <input
                  type="checkbox"
                  className="switch"
                  checked={fields.tls}
                  onChange={(e) => {
                    setTlsTouched(true);
                    set(withTls(e.target.checked));
                  }}
                />
                <span>
                  {t("db.tls")}
                  <small> · {t("db.tlsLocal")}</small>
                </span>
              </label>
            )}
          </div>

          {!editing && !project && (
            <div className="db-field">
              <span className="db-label">{t("db.linkProjects")}</span>
              {projects.length > 0 && (
                <div className="db-pick" role="group" aria-label={t("db.linkProjects")}>
                  {projects.map((p) => (
                    <button
                      type="button"
                      key={p.id}
                      aria-pressed={links.includes(p.id)}
                      className={links.includes(p.id) ? "is-on" : ""}
                      onClick={() => setLinks((l) => (l.includes(p.id) ? l.filter((x) => x !== p.id) : [...l, p.id]))}
                    >
                      {p.name}
                    </button>
                  ))}
                </div>
              )}
              <span className="db-hint">{t(links.length ? "db.linkProjectsHint" : "db.linkProjectsNone")}</span>
            </div>
          )}

          {error && (
            <p role="alert" className="db-error">
              {error}
            </p>
          )}
        </section>
      </div>

      <footer className="db-form-foot">
        {editing &&
          (removing ? (
            <span className="db-remove">
              <span>{removeNote()}</span>
              <button type="button" className="btn small" onClick={() => setRemoving(false)}>
                {t("common.cancel")}
              </button>
              <button
                type="button"
                className="btn small primary danger"
                onClick={() =>
                  void (project ? db.unlink(project.id, editing.id) : db.remove(editing.id)).then(removed, (e) => setError(errorMessage(t, e)))
                }
              >
                {t(project ? "db.unlink" : "project.removeAction")}
              </button>
            </span>
          ) : (
            <button type="button" className="link-btn db-danger-link" onClick={() => setRemoving(true)}>
              {t(project ? "db.removeFromProject" : "db.removeConnection")}
            </button>
          ))}
        {!removing && busy && <small className="db-hint">{t("db.connecting")}</small>}
        {!removing && !busy && checked && (
          <small className="db-checked" role="status">
            <Check size={13} strokeWidth={2.4} />
            {t("db.tested", { driver: driverName, version: checked.version, ms: checked.elapsedMs, count: checked.truncated ? checked.tables + "+" : checked.tables })}
          </small>
        )}
        {!removing && !busy && checked?.superuser && <small className="db-hint">{t("db.superuser")}</small>}
        <span className="grow" />
        {onCancel && (
          <button type="button" className="btn" onClick={onCancel}>
            {t("common.cancel")}
          </button>
        )}
        <button
          type="button"
          className="btn"
          disabled={!!busy}
          onClick={(e) => {
            // The browser's own check of the required fields, as for saving.
            if (e.currentTarget.form?.reportValidity()) void work("test");
          }}
        >
          {t("db.test")}
        </button>
        <button type="submit" className="btn primary" disabled={!!busy}>
          {editing ? t("db.save") : t("db.connect")}
        </button>
      </footer>
    </form>
  );
}

type Tab = "query" | "access" | "links" | "history";

/** One connection: name and address, then query (with its tables), history, and in a project its agents'
 *  access, for the whole app the projects it is linked to. Stays mounted while the window shows the same scope,
 *  hidden when another connection is shown. */
function Workbench({
  active,
  back,
  project,
  projects,
  connection: c,
  links,
  driver,
  revision,
  initialTask,
  initialTab,
  onEdit,
  onChanged,
  onOpenProject,
}: {
  active: boolean;
  back: Back;
  project: Project | null;
  projects: Project[];
  connection: DatabaseConnection;
  /** The connection as the library has it, with each linked project's default. */
  links: DatabaseLibraryEntry | null;
  driver: string;
  revision: number;
  initialTask: number | null;
  initialTab: Tab | null;
  onEdit(): void;
  onChanged(): void;
  onOpenProject(id: string): void;
}) {
  const db = useDatabase();
  const t = useT();
  const tabs: Tab[] = project ? ["query", "access", "history"] : ["query", "links", "history"];
  const [tab, setTab] = useState<Tab>(initialTab && tabs.includes(initialTab) ? initialTab : "query");
  const [sql, setSql] = useState("");
  const [grants, setGrants] = useState<DatabaseGrant[] | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!active || !project) return;
    let live = true;
    db.grants(project.id, c.id).then(
      (list) => live && setGrants(list),
      (e) => live && setError(errorMessage(t, e)),
    );
    return () => {
      live = false;
    };
  }, [active, project?.id, c.id, revision, t]);
  const address = targetAddress(c.target);
  const allowed = grants?.filter((g) => g.access !== null).length ?? 0;
  const label: Record<Tab, [string, string | null]> = {
    query: [t("db.tabQuery"), null],
    access: [t("db.tabAccess"), grants ? t("db.tabAccessCount", { count: allowed }) : null],
    links: [t("db.tabLinks"), links ? String(links.projects.length) : null],
    history: [t("db.history"), null],
  };
  const onError = (e: unknown) => setError(errorMessage(t, e));
  return (
    <div className="db-work" hidden={!active}>
      <div className="db-head">
        <div className="grow">
          <h3 className="ellipsis">{c.name}</h3>
          <small className="db-address selectable" title={address}>
            {driver} · {address}
            {!isFile(c.target) && c.target.tls && " · TLS"}
          </small>
        </div>
        <button className="icon-btn" title={t("db.edit")} aria-label={t("db.edit")} onClick={onEdit}>
          <Pencil size={14} strokeWidth={1.75} />
        </button>
      </div>
      <div className="db-tabs" role="tablist">
        {tabs.map((id) => (
          <button key={id} role="tab" aria-selected={tab === id} className={tab === id ? "is-on" : ""} onClick={() => setTab(id)}>
            {label[id][0]}
            {label[id][1] && <small>{label[id][1]}</small>}
          </button>
        ))}
      </div>
      {error && (
        <p role="alert" className="db-error db-main-error">
          {error}
        </p>
      )}
      <QueryPane connection={c} active={active && tab === "query"} sql={sql} setSql={setSql} />
      {active && tab === "access" && project && (
        <Access
          project={project}
          connection={c}
          grants={grants}
          first={initialTask}
          back={back}
          onChanged={() => {
            setError("");
            onChanged();
          }}
          onError={onError}
        />
      )}
      {active && tab === "links" && links && (
        <Links
          connection={links}
          projects={projects}
          back={back}
          onOpenProject={onOpenProject}
          onChanged={() => {
            setError("");
            onChanged();
          }}
          onError={onError}
        />
      )}
      {active && tab === "history" && (
        <HistoryList
          connection={c.id}
          onPick={(text) => {
            setSql(text);
            setTab("query");
          }}
        />
      )}
    </div>
  );
}

/** The projects a connection is linked to, for the whole app: check one to link it (its tasks get nothing until
 *  allowed), pick the default for its tasks, or open its task access. Unchecking asks first: the project's tasks
 *  lose the connection, their own settings too. */
function Links({
  connection: c,
  projects,
  back,
  onOpenProject,
  onChanged,
  onError,
}: {
  connection: DatabaseLibraryEntry;
  projects: Project[];
  back: Back;
  onOpenProject(id: string): void;
  onChanged(): void;
  onError(e: unknown): void;
}) {
  const db = useDatabase();
  const t = useT();
  /** The project whose unlinking waits for a second click. */
  const [unlinking, setUnlinking] = useState<string | null>(null);
  useEffect(() => {
    back.current = unlinking ? () => setUnlinking(null) : null;
    return () => {
      back.current = null;
    };
  }, [unlinking, back]);
  const change = (work: Promise<void>) => void work.then(onChanged, onError);
  const writable = projects.some((p) => c.projects.includes(p.id) && c.defaults[p.id] === "write");
  return (
    <div className="db-pane db-access-pane">
      <p className="db-note">{t("db.linksNote")}</p>
      {projects.length === 0 ? (
        <div className="db-empty">{t("db.noProjects")}</div>
      ) : (
        <div className="db-card">
          {projects.map((p) => {
            const linked = c.projects.includes(p.id);
            return (
              <div key={p.id} className="db-link-group">
                <div className={`db-card-row${linked ? "" : " is-off"}`}>
                  <input
                    type="checkbox"
                    className="db-check"
                    checked={linked}
                    aria-label={t("db.linkTo", { project: p.name })}
                    onChange={() => (linked ? setUnlinking(p.id) : change(db.link(p.id, c.id)))}
                  />
                  <span className="grow db-task">
                    <span className="ellipsis">{p.name}</span>
                    <small className="db-hint">{t("db.tabAccessCount", { count: p.tasks.length })}</small>
                  </span>
                  {linked && (
                    <select
                      className="db-select"
                      aria-label={`${p.name} · ${t("db.defaultAccess")}`}
                      title={t("db.defaultAccess")}
                      value={c.defaults[p.id] ?? ""}
                      onChange={(e) => change(db.setDefault(p.id, c.id, (e.target.value || null) as DatabaseAccess))}
                    >
                      {LEVELS.map(([access, name]) => (
                        <option key={name} value={access ?? ""}>
                          {t(name)}
                        </option>
                      ))}
                    </select>
                  )}
                  {linked && (
                    <button className="link-btn db-open-project" onClick={() => onOpenProject(p.id)}>
                      {t("db.taskAccess")}
                      <ChevronRight size={13} />
                    </button>
                  )}
                </div>
                {unlinking === p.id && (
                  <div className="db-card-row db-unlink">
                    <span className="grow">{t("db.unlinkNote", { project: p.name, count: p.tasks.length })}</span>
                    <button className="btn small" onClick={() => setUnlinking(null)}>
                      {t("common.cancel")}
                    </button>
                    <button
                      className="btn small primary danger"
                      onClick={() => {
                        setUnlinking(null);
                        change(db.unlink(p.id, c.id));
                      }}
                    >
                      {t("db.unlink")}
                    </button>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
      {writable && (
        <p className="db-warn">
          <TriangleAlert size={13} strokeWidth={2} />
          {t("db.writeDefaultWarning")}
        </p>
      )}
      {c.projects.length === 0 && projects.length > 0 && <p className="db-hint">{t("db.notLinkedNote")}</p>}
    </div>
  );
}

/** Agent access levels and their descriptions. */
export const LEVELS: [DatabaseAccess, "db.noAccess" | "db.read" | "db.ask" | "db.write", "db.noneHint" | "db.readHint" | "db.askHint" | "db.writeHint"][] = [
  [null, "db.noAccess", "db.noneHint"],
  ["read", "db.read", "db.readHint"],
  ["ask", "db.ask", "db.askHint"],
  ["write", "db.write", "db.writeHint"],
];

/** Override the project default for one task. */
function AccessPicker({ value, onChange, label }: { value: DatabaseAccess; onChange(a: DatabaseAccess): void; label: string }) {
  const t = useT();
  return (
    <span className="db-access" role="radiogroup" aria-label={label}>
      {LEVELS.map(([access, text]) => (
        <button
          key={text}
          role="radio"
          aria-checked={value === access}
          className={value === access ? `is-on${access === "write" ? " is-write" : ""}` : ""}
          onClick={() => value !== access && onChange(access)}
        >
          {t(text)}
        </button>
      ))}
    </span>
  );
}

/** Agent access: the project's default, then only the tasks set on their own (and the task the window was
 *  opened from); the others fold into one line. */
function Access({
  project,
  connection: c,
  grants,
  first,
  back,
  onChanged,
  onError,
}: {
  project: Project;
  connection: DatabaseConnection;
  grants: DatabaseGrant[] | null;
  first: number | null;
  back: Back;
  onChanged(): void;
  onError(e: unknown): void;
}) {
  const db = useDatabase();
  const { t, locale } = useI18n();
  const [restOpen, setRestOpen] = useState(false);
  useEffect(() => {
    back.current = restOpen ? () => setRestOpen(false) : null;
    return () => {
      back.current = null;
    };
  }, [restOpen, back]);
  const change = (work: Promise<void>) => void work.then(onChanged, onError);
  const fallback = c.default_access ?? null;
  const grantOf = (task: number) => grants?.find((g) => g.task === task);
  // The task the window was opened from first, the others in the sidebar's order.
  const own = project.tasks
    .filter((task) => task.id === first || grantOf(task.id)?.overridden)
    .sort((a, b) => Number(b.id === first) - Number(a.id === first));
  const rest = project.tasks.filter((task) => !own.includes(task));
  const title = (task: Project["tasks"][number]) => (task.untitled ? t("task.untitled") : task.title);
  const levelName = (a: DatabaseAccess) => t(LEVELS.find(([x]) => x === a)![1]);
  return (
    <div className="db-pane db-access-pane">
      <p className="db-note">{t("db.aiNote")}</p>
      <section className="db-section">
        <h4>{t("db.defaultAccess")}</h4>
        <div className="db-card db-default">
          <div className="db-levels" role="radiogroup" aria-label={t("db.defaultAccess")}>
            {LEVELS.map(([access, name, hint]) => (
              <button
                key={name}
                role="radio"
                aria-checked={fallback === access}
                className={fallback === access ? `is-on${access === "write" ? " is-write" : ""}` : ""}
                onClick={() => fallback !== access && change(db.setDefault(project.id, c.id, access))}
              >
                <strong>{t(name)}</strong>
                <small>{t(hint)}</small>
              </button>
            ))}
          </div>
          {fallback === "write" && (
            <p className="db-warn">
              <TriangleAlert size={13} strokeWidth={2} />
              {t("db.writeDefaultWarning")}
            </p>
          )}
        </div>
      </section>
      <section className="db-section">
        <h4>{t("db.ownSettings")}</h4>
        <div className="db-card">
          {project.tasks.length === 0 && <div className="db-card-row db-hint">{t("db.noTasks")}</div>}
          {project.tasks.length > 0 && own.length === 0 && <div className="db-card-row db-hint">{t("db.allDefault")}</div>}
          {own.map((task) => {
            const grant = grantOf(task.id);
            return (
              <div key={task.id} className={`db-card-row${task.id === first ? " is-first" : ""}`}>
                <span className="grow db-task">
                  <span className="db-task-title">
                    <span className="db-task-id">#{task.id}</span>
                    <span className="ellipsis" title={title(task)}>
                      {title(task)}
                    </span>
                    {task.id === first && <span className="db-tag">{t("db.openedFrom")}</span>}
                  </span>
                  <small className="db-hint">
                    {grant && grant.used > 0 && grant.last !== null
                      ? t("db.used", { count: grant.used, time: ago(grant.last, locale) })
                      : t("db.notUsed")}
                  </small>
                </span>
                {grant?.overridden && (
                  <button className="link-btn" onClick={() => change(db.inherit(task.id, c.id))}>
                    {t("db.useDefault")}
                  </button>
                )}
                <AccessPicker
                  label={`#${task.id}`}
                  value={grant?.access ?? null}
                  onChange={(a) => change(db.grant(project.id, task.id, c.id, a))}
                />
              </div>
            );
          })}
          {rest.length > 0 && (
            <button className="db-rest" aria-expanded={restOpen} onClick={() => setRestOpen(!restOpen)}>
              <ChevronRight size={12} strokeWidth={2.2} className={restOpen ? "is-open" : ""} />
              {t("db.restTasks", { count: rest.length, access: levelName(fallback) })}
            </button>
          )}
          {restOpen &&
            rest.map((task) => (
              <div key={task.id} className="db-rest-row">
                <span className="db-task-id">#{task.id}</span>
                <span className="grow ellipsis" title={title(task)}>
                  {title(task)}
                </span>
                <button className="link-btn" onClick={() => change(db.grant(project.id, task.id, c.id, fallback))}>
                  {t("db.setOwn")}
                </button>
              </div>
            ))}
        </div>
      </section>
    </div>
  );
}

/** A table in the list. */
interface TableItem {
  schema: string;
  table: string;
}

/** The query tab: the connection's tables on the left (open one for its columns, double-click for its first
 *  rows), the SQL and its results on the right. ⌘↵ runs read-only, ⌘⇧↵ may write; with text selected only the
 *  selection runs. Stays mounted, so the SQL, results and tables survive switching tabs. */
export function QueryPane({
  dock,
  connection: c,
  active,
  sql,
  setSql,
}: {
  connection: DatabaseConnection;
  active: boolean;
  sql: string;
  setSql(sql: string): void;
  dock?: {
    tables: boolean;
    reference(table: TableItem): void;
    result(sql: string, data: DatabaseResult, reveal: boolean): void;
    error(sql: string, error: string): void;
    editor(): void;
  };
}) {
  const db = useDatabase();
  const t = useT();
  const [result, setResult] = useState<DatabaseResult | null>(null);
  /** What gave the result shown, when it was a query: its other rows can be asked for. */
  const [query, setQuery] = useState<string | null>(null);
  const [starts, setStarts] = useState([0]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [failedSql, setFailedSql] = useState("");
  const [selection, setSelection] = useState(false);
  const [copied, setCopied] = useState(false);
  const [tables, setTables] = useState<TableItem[] | null>(null);
  const [tablesError, setTablesError] = useState("");
  const [filter, setFilter] = useState("");
  const [openTable, setOpenTable] = useState<string | null>(null);
  const [columns, setColumns] = useState<Record<string, [string, string][] | undefined>>({});
  const editor = useRef<HTMLTextAreaElement>(null);
  const colors = useRef<HTMLPreElement>(null);
  const [offset, setOffset] = useState(0);
  const [more, setMore] = useState(false);
  const running = useRef(false);
  const mounted = useRef(false);
  const showEditor = active && !dock?.tables;
  const showTables = active && (!dock || dock.tables);
  const reveal = useRef(showEditor);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  useEffect(() => {
    reveal.current = showEditor;
    if (showEditor) editor.current?.focus();
  }, [showEditor]);

  useEffect(() => {
    if (!showTables) return;
    let live = true;
    setTablesError("");
    setMore(false);
    const timer = window.setTimeout(() => {
      db.run(c.id, { action: "schema", search: filter.trim(), offset }).then(
        (r) => {
          if (!live) return;
          const page = r.rows.map((row) => ({ schema: row[0] ?? "", table: row[1] ?? "" }));
          setTables((old) => [...(old ?? []).slice(0, offset), ...page]);
          setMore(r.truncated && page.length > 0);
        },
        (e) => { if (live) setTablesError(errorMessage(t, e)); },
      );
    }, filter && !offset ? 180 : 0);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [db, showTables, c.id, t, filter, offset]);

  const run = useCallback(
    async (action: "query" | "execute", text: string) => {
      if (!text.trim() || running.current) return;
      running.current = true;
      setBusy(true);
      setError("");
      try {
        const data = await db.run(c.id, { action, sql: text });
        if (!mounted.current) return;
        setResult(data);
        setQuery(action === "query" ? text : null);
        setStarts([0]);
        dock?.result(text, data, reveal.current);
      } catch (e) {
        setResult(null);
        setFailedSql(text);
        setError(errorMessage(t, e));
      } finally {
        running.current = false;
        setBusy(false);
      }
    },
    [db, c.id, t, dock],
  );
  /** The selected text, or all of it. */
  const statement = () => {
    const el = editor.current;
    return el && el.selectionStart !== el.selectionEnd ? sql.slice(el.selectionStart, el.selectionEnd) : sql;
  };
  // Qualify previews to avoid relying on the session search path.
  const plain = (schema: string) => ["main", "public", "dbo", ""].includes(schema);
  const keyOf = (p: TableItem) => JSON.stringify([p.schema, p.table]);
  const toggle = (p: TableItem) => {
    const key = keyOf(p);
    setOpenTable((k) => (k === key ? null : key));
    if (columns[key]) return;
    const describe = async () => {
      const fields: [string, string][] = [];
      while (mounted.current) {
        const page = await db.run(c.id, { action: "schema", schema: p.schema, table: p.table, offset: fields.length });
        for (const row of page.rows) fields.push([row[0] ?? "", row[1] ?? ""]);
        if (!page.truncated || !page.rows.length) break;
      }
      setColumns((all) => ({ ...all, [key]: fields }));
    };
    void describe().catch((e) => setTablesError(errorMessage(t, e)));
  };
  const [driver, setDriver] = useState<DatabaseDriver>();
  useEffect(() => {
    let live = true;
    db.drivers().then(
      (all) => live && setDriver(all.find((d) => d.kind === c.target.kind)),
      (e) => live && setError(errorMessage(t, e)),
    );
    return () => {
      live = false;
    };
  }, [db, c.target.kind, t]);
  const preview = async (p: TableItem) => {
    if (running.current || !driver) return;
    const [start, end] = driver.quote;
    const quote = (name: string) => start + name.split(end).join(end + end) + end;
    const table = p.schema ? `${quote(p.schema)}.${quote(p.table)}` : quote(p.table);
    // Without a limit of its own, for the next pages: only one page of rows is ever read.
    const text = `SELECT * FROM ${table}`;
    setSql(text);
    dock?.editor();
    void run("query", text);
  };
  const copy = () => {
    if (!result) return;
    const cell = (v: string | null) => (v ?? "").replace(/[\t\r\n]+/g, " ");
    const lines = [result.columns.map(cell), ...result.rows.map((r) => r.map(cell))].map((r) => r.join("\t"));
    void navigator.clipboard.writeText(lines.join("\n")).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    });
  };
  return (
    <div className="db-query" hidden={!active}>
      <aside hidden={!!dock && !dock.tables} className="db-tables" aria-label={t("db.tabSchema")}>
        <label className="db-filter">
          <Search size={12} strokeWidth={2} />
          <input value={filter} placeholder={t("db.filterTables")} aria-label={t("db.filterTables")} onChange={(e) => {
            setFilter(e.target.value);
            setTables(null);
            setOffset(0);
            setMore(false);
          }} />
        </label>
        <div className="db-table-list">
          {!tables && !tablesError && <small className="db-hint">{t("common.pleaseWait")}</small>}
          {tablesError && <small className="db-hint is-bad">{tablesError}</small>}
          {tables?.map((p) => {
            const key = keyOf(p);
            const isOpen = openTable === key;
            return (
              <div key={key}>
                <button
                  className={isOpen ? "is-on" : ""}
                  title={t("db.tableHint")}
                  aria-expanded={isOpen}
                  onClick={() => toggle(p)}
                  onDoubleClick={() => void preview(p)}
                >
                  <ChevronRight size={11} strokeWidth={2.4} className={isOpen ? "is-open" : ""} />
                  <span className="ellipsis">
                    {!plain(p.schema) && <span className="dim">{p.schema}.</span>}
                    {p.table}
                  </span>
                </button>
                {isOpen && (
                  <div className="db-columns-list">
                    {dock && <div className="db-actions">
                      <button onClick={() => dock.reference(p)}>{t("context.add")}</button>
                      <button disabled={busy} onClick={() => void preview(p)}>{t("db.preview")}</button>
                    </div>}
                    {!columns[key] && <small className="db-hint">{t("common.pleaseWait")}</small>}
                    {columns[key]?.map(([name, type]) => (
                      <span key={name}>
                        <span>{name}</span>
                        <span className="dim">{type}</span>
                      </span>
                    ))}
                  </div>
                )}
              </div>
            );
          })}
          {more && <button onClick={() => setOffset(tables?.length ?? 0)}>{t("common.more")}</button>}
        </div>
      </aside>
      <section hidden={dock?.tables} className="db-editor">
        {driver?.client && active && <ClientLibrary driver={driver} quiet />}
        <div className="db-sql-box">
        <pre className="db-sql db-sql-colors" aria-hidden="true" ref={colors}>
          {highlight(sql)}
          {"\n"}
        </pre>
        <textarea
          ref={editor}
          aria-label="SQL"
          className="db-sql db-sql-input"
          spellCheck={false}
          onScroll={(e) => {
            // The colored copy underneath follows the text box.
            colors.current?.scrollTo(e.currentTarget.scrollLeft, e.currentTarget.scrollTop);
          }}
          placeholder={t("db.sqlPlaceholder", { keys: kbd("⌘↵") })}
          value={sql}
          onChange={(e) => setSql(e.target.value)}
          onSelect={(e) => setSelection(e.currentTarget.selectionStart !== e.currentTarget.selectionEnd)}
          onKeyDown={(e) => {
            if (composing(e.nativeEvent) || busy) return;
            if (matches(e.nativeEvent, "⌘↵")) {
              e.preventDefault();
              void run("query", statement());
            } else if (!dock && matches(e.nativeEvent, "⌘⇧↵")) {
              e.preventDefault();
              void run("execute", statement());
            }
          }}
        />
        </div>
        <div className="db-actions">
          <button className="btn primary" disabled={busy || !sql.trim()} onClick={() => void run("query", statement())}>
            <Play size={12} strokeWidth={2} />
            {t("db.run")}
            <kbd>{kbd("⌘↵")}</kbd>
          </button>
          {!dock && (<button
            className="btn db-write-btn"
            title={t("db.executeHint")}
            disabled={busy || !sql.trim()}
            onClick={() => void run("execute", statement())}
          >
            <SquarePen size={12} strokeWidth={2} />
            {t("db.executeWrite")}
            <kbd>{kbd("⌘⇧↵")}</kbd>
          </button>)}
          {selection && <small className="db-hint">{t("db.selectionHint")}</small>}
          <span className="grow" />
          {busy ? (
            <small className="db-hint">{t("common.pleaseWait")}</small>
          ) : (
            result && (
              <>
                <small className="db-hint">
                  {t("db.result", { count: result.rows.length, ms: result.elapsedMs })}
                  {result.affected !== null && ` · ${t("db.affected", { count: result.affected })}`}
                  {((result.truncated && query === null) || !!result.cut?.length) && ` · ${t("db.limited")}`}
                </small>
                {result.columns.length > 0 && (
                  <button className="icon-btn" title={t(copied ? "db.copied" : "db.copyTable")} aria-label={t("db.copyTable")} onClick={copy}>
                    {copied ? <Check size={14} strokeWidth={2} /> : <Copy size={14} strokeWidth={1.75} />}
                  </button>
                )}
              </>
            )
          )}
        </div>
        {error && (
          <p role="alert" className="db-error">
            {error}
          </p>
        )}
        {error && dock && <button className="link-btn" onClick={() => dock.error(failedSql, error)}>{t("context.add")}</button>}
        {result ? (
          <>
            <ResultTable result={result} first={starts[starts.length - 1]} source={query === null ? undefined : { connection: c.id, sql: query }} />
            {query !== null && (
              <Pager
                connection={c.id}
                sql={query}
                result={result}
                starts={starts}
                disabled={busy}
                onError={setError}
                onPage={(page, from) => {
                  setResult(page);
                  setStarts(from);
                }}
              />
            )}
          </>
        ) : !error && <div className="db-empty">{t("db.emptyResult")}</div>}
      </section>
    </div>
  );
}

const KEYWORDS = new Set(
  (
    "select from where and or not in is null as order by group having limit offset insert into values update set " +
    "delete create table alter drop index view join left right inner outer full cross on using distinct union all " +
    "case when then else end asc desc between like ilike exists with returning primary key foreign references " +
    "default true false interval begin commit rollback explain analyze show describe pragma add column constraint " +
    "unique check cascade if replace truncate grant revoke"
  ).split(" "),
);

/** SQL colored for the copy under the editor: keywords, strings, numbers and comments. Quoted names stay plain. */
function highlight(sql: string) {
  const parts: React.ReactNode[] = [];
  const token = /(--[^\n]*|\/\*[\s\S]*?(?:\*\/|$))|('(?:[^']|'')*'?)|("(?:[^"]|"")*"?|`[^`]*`?)|(\b\d+(?:\.\d+)?\b)|(\b[A-Za-z_]+\b)/g;
  let at = 0;
  for (const m of sql.matchAll(token)) {
    const [text, comment, string, , number, word] = m;
    const kind = comment ? "cmt" : string ? "str" : number ? "num" : word && KEYWORDS.has(word.toLowerCase()) ? "kw" : null;
    if (!kind) continue;
    if (m.index > at) parts.push(sql.slice(at, m.index));
    parts.push(
      <span key={m.index} className={`db-tok-${kind}`}>
        {text}
      </span>,
    );
    at = m.index + text.length;
  }
  parts.push(sql.slice(at));
  return parts;
}

/** How much of a value the grid draws; the rest opens below it. */
const SHOWN = 500;

/** A result grid with optional row selection in the task workspace. */
export function ResultTable({ result, selected, onPick, first = 0, source }: {
  result: DatabaseResult;
  /** How many rows come before these. */
  first?: number;
  /** The query they came from, to ask it for all of a value that was cut short. */
  source?: { connection: string; sql: string };
  selected?: number[];
  onPick?(row: number, extend: boolean): void;
}) {
  const t = useT();
  const [open, setOpen] = useState<{ result: DatabaseResult; row: number; column: number } | null>(null);
  const cut = useMemo(() => new Set(result.cut?.map(([row, column]) => `${row}/${column}`)), [result]);
  if (result.columns.length === 0) return null;
  const shown = open?.result === result ? open : null;
  return (
    <>
    <div className="db-grid selectable">
      <table>
        <thead>
          <tr>
            <th className="db-rownum" />
            {result.columns.map((v, i) => (
              <th key={i}>{v}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {result.rows.map((r, i) => (
            <tr key={i} className={selected?.includes(i) ? "is-chosen" : ""} onClick={onPick ? e => onPick(i, e.shiftKey) : undefined}>
              <td className="db-rownum">{onPick ? <button aria-pressed={selected?.includes(i)}>{first + i + 1}</button> : first + i + 1}</td>
              {r.map((v, j) => (
                <td key={j} title={v === null ? "NULL" : v.slice(0, SHOWN)}>
                  {v !== null && (v.length > SHOWN || cut.has(`${i}/${j}`)) && (
                    <button
                      className="db-open-value"
                      title={t("db.viewValue")}
                      aria-label={t("db.viewValue")}
                      onClick={(e) => {
                        e.stopPropagation();
                        setOpen({ result, row: i, column: j });
                      }}
                    >
                      <Maximize2 size={11} strokeWidth={2} />
                    </button>
                  )}
                  {v === null ? <em>NULL</em> : v.slice(0, SHOWN)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
    {shown && (
      <CellValue
        key={`${shown.row}/${shown.column}`}
        name={result.columns[shown.column]}
        beginning={result.rows[shown.row][shown.column] ?? ""}
        cut={cut.has(`${shown.row}/${shown.column}`)}
        source={source && { ...source, offset: first + shown.row, cell: shown.column }}
        onClose={() => setOpen(null)}
      />
    )}
    </>
  );
}

/** 执行记录（只在这次打开 Duolo 期间）：谁执行的、成没成功，点一条放回查询页。 */
function HistoryList({ connection, onPick }: { connection: string; onPick(sql: string): void }) {
  const db = useDatabase();
  const t = useT();
  const [history, setHistory] = useState<DatabaseRecord[] | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    db.history(connection).then(
      (records) => { if (live) setHistory(records); },
      (e) => { if (live) setError(errorMessage(t, e)); },
    );
    return () => { live = false; };
  }, [db, connection, t]);
  if (error)
    return (
      <p role="alert" className="db-error db-main-error">
        {error}
      </p>
    );
  if (!history) return <small className="db-hint db-wait">{t("common.pleaseWait")}</small>;
  if (history.length === 0) return <div className="db-empty db-pane">{t("db.noHistory")}</div>;
  return (
    <div className="db-pane db-history">
      {history.map((h, i) => (
        <button key={i} className="db-record" disabled={!h.sql || !h.complete || h.parameterized} onClick={() => onPick(h.sql)}>
          <span className="db-record-meta">
            <span className={h.success ? "ok" : "bad"}>{h.success ? "✓" : "✕"}</span>
            {!h.complete && t("db.limited") + " · "}
            {h.parameterized && t("db.parametersOmitted") + " · "}
            {new Date(h.time * 1000).toLocaleTimeString()} · {h.task ? `#${h.task}` : t("db.fromYou")}
          </span>
          <code>{h.sql || t("db.tabSchema")}</code>
        </button>
      ))}
    </div>
  );
}
