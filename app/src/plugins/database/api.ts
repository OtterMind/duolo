// The database plugin's commands, for its dialog: everything goes to the plugin through the context Duolo
// hands the dialog (`command/run`), as for a third-party plugin's panel (docs/plugin-database.md).
import type { PanelContext } from "../../ui";

export type DatabaseTarget =
  | { kind: "sqlite"; path: string }
  /** Oracle: `database` is the service name. */
  | { kind: "postgres" | "mysql" | "mariadb" | "oracle"; host: string; port: number; database: string; user: string; tls: boolean };

/** For local connection and approval controls only. Never include the target in a reference. */
export function targetAddress(target: DatabaseTarget) {
  if (target.kind === "sqlite") return target.path;
  const host = target.host.includes(":") && !target.host.startsWith("[") ? `[${target.host}]` : target.host;
  return `${target.user}@${host}:${target.port}/${target.database}`;
}

export type DatabaseAccess = "read" | "ask" | "write" | null;
export interface DatabaseDriver { kind: DatabaseTarget["kind"]; name: string; defaultPort: number | null; parameter: string }
export interface DatabaseFound { file: string; key: string; url: string }
/** `default_access`: what the project's tasks may do by default (the stored field name as is). `ok`: whether it
 *  connected the last time it was tried since Duolo started. */
export interface DatabaseConnection {
  /** In-memory UI generation for changes outside the connection editor. */
  generation?: number;
  id: string;
  name: string;
  target: DatabaseTarget;
  default_access?: DatabaseAccess;
  ok?: boolean | null;
  /** The projects it is linked to: only their tasks may be granted it. */
  projects?: string[];
}
/** A connection in the library, for the app-wide window: each linked project's default for its tasks. */
export interface DatabaseLibraryEntry extends DatabaseConnection {
  projects: string[];
  defaults: Record<string, DatabaseAccess>;
}
/** What a task may do with a connection; not `overridden`, it follows the default. `used`: statements its agent
 *  ran since Duolo started, the last one at `last` (Unix seconds). */
export interface DatabaseGrant { task: number; access: DatabaseAccess; overridden: boolean; used: number; last: number | null }
/** What "Test connection" reached. */
export interface DatabaseCheck { version: string; tables: number; elapsedMs: number; truncated?: boolean }
export interface DatabaseOperation { action: "schema" | "query" | "execute"; table?: string; schema?: string; sql?: string; params?: unknown[]; offset?: number; search?: string }
export interface DatabaseResult { columns: string[]; rows: (string | null)[][]; affected: number | null; elapsedMs: number; truncated: boolean }
export interface DatabaseActivity {
  records: { connection: string; record: DatabaseRecord; available: boolean; rows: number | null; elapsedMs: number | null }[];
  expiresInMs?: number | null;
  pending: { id: string; connection: string | null; operation: (DatabaseOperation & {paramsText: string}) | null; reason: string } | null;
}
export interface DatabaseRecord { id: string; complete: boolean; parameterized: boolean; task: number | null; time: number; sql: string; action: DatabaseOperation["action"]; success: boolean }
/** Oracle's client library (Instant Client), which the Oracle driver loads: there (`ready`), being installed, or
 *  `missing` with why. `package`: what "Download" installs on this platform (none where Oracle builds none).
 *  `setup` (Linux): what only the administrator can do, as commands to run; empty when done and Duolo needs a
 *  restart. */
export interface OracleClientStatus {
  state: "ready" | "missing" | "installing";
  version: string | null;
  folder: string | null;
  error: string | null;
  install: { running: boolean; done: number; total: number; error: string | null };
  package: { version: string; size: number; url: string } | null;
  setup: string[] | null;
}
export type OracleClientSource = { from: "download" } | { from: "file" | "folder"; path: string };
export type DatabaseApi = ReturnType<typeof databaseApi>;

export function databaseApi(ctx: PanelContext) {
  return {
  activity: (project: string, task: number) => ctx.command<DatabaseActivity>("activity", { project, task }),
  snapshot: (project: string, task: number, record: string) =>
    ctx.command<DatabaseResult | null>("activity", { project, task, record }),
  resolve: (project: string, task: number, connection: DatabaseConnection, request: string, decision: "once" | "read" | "deny") =>
    ctx.command<DatabaseResult | {status: string}>("resolve", { project, task, id: connection.id, target: connection.target, request, decision }),
  drivers: () => ctx.command<DatabaseDriver[]>("drivers"),
  /** The connections linked to a project, with what `task` may do with each. */
  list: (project: string, task: number | null) => ctx.command<[DatabaseConnection, DatabaseAccess][]>("list", { project, task }),
  /** Every saved connection, linked or not. */
  library: () => ctx.command<DatabaseLibraryEntry[]>("library"),
  /** Saves a connection that works, linked to `projects` (none: kept for the user's own queries). */
  add: (projects: string[], name: string, target: DatabaseTarget, password: string) =>
    ctx.command<string>("add", { projects, name, target, password }),
  /** Changes a saved connection; an empty password keeps the saved one (same server and user only). */
  update: (id: string, name: string, target: DatabaseTarget, password: string) =>
    ctx.command<string>("update", { id, name, target, password }),
  /** Connects without saving; `id` is the connection being edited, for its saved password. */
  test: (id: string | null, target: DatabaseTarget, password: string) =>
    ctx.command<DatabaseCheck>("test", { id, target, password }),
  /** Deletes a connection from the library and every project, its password and saved queries too. */
  remove: (id: string) => ctx.command<void>("remove", { id }),
  /** Lets the project's tasks be granted the connection; they get nothing until then. */
  link: (project: string, id: string) => ctx.command<void>("link", { project, id }),
  /** Takes the connection out of the project, its tasks' grants with it; it stays in the library. */
  unlink: (project: string, id: string) => ctx.command<void>("unlink", { project, id }),
  run: (id: string, operation: DatabaseOperation) => ctx.command<DatabaseResult>("run", { id, operation }),
  grant: (project: string, task: number, id: string, access: DatabaseAccess, request?: string) =>
    ctx.command<void>("grant", { project, task, id, access, request }),
  setSavedQuery: (id: string, sql: string, saved: boolean) => ctx.command<void>("setSavedQuery", { id, sql, saved }),
  history: (id: string) => ctx.command<DatabaseRecord[]>("history", { id }),
  grants: (project: string, id: string) => ctx.command<DatabaseGrant[]>("grants", { project, id }),
  setDefault: (project: string, id: string, access: DatabaseAccess) => ctx.command<void>("setDefault", { project, id, access }),
  /** The task follows the connection's default again. */
  inherit: (task: number, id: string) => ctx.command<void>("inherit", { task, id }),
  /** Database addresses in the project's `.env` files. */
  detect: (root: string) => ctx.command<DatabaseFound[]>("detect", { root }),
  oracleClient: () => ctx.command<OracleClientStatus>("oracleClient"),
  /** Starts installing (it answers at once; follow it with `oracleClient`), or uses a folder with a client in it. */
  installOracleClient: (source: OracleClientSource) => ctx.command<OracleClientStatus>("installOracleClient", source),
  /** A web page in the user's browser (Oracle's license). */
  openUrl: (url: string) => ctx.call<void>("url/open", { url }),
  /** Text to one of a task's agents, as if the user typed it. */
  askAgent: (task: number, agent: number, text: string) => ctx.call<void>("message/send", { task, agent, text }),
  };
}
