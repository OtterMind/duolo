// The database plugin's commands, for its page: everything goes to the plugin through the context Duolo
// hands the page (`command/run`), as for a third-party plugin's panel (docs/plugin-database.md).
import type { PanelContext } from "../../ui";

/** An SSH server (jump host) on the way; what is left out comes from the user's `~/.ssh/config`. */
export interface DatabaseSsh { host: string; port?: number; user?: string; key?: string }
export interface DatabaseServer { kind: string; host: string; port: number; database: string; user: string; tls: boolean; ssh?: DatabaseSsh }
/** `kind` is a driver's, from the catalog (`drivers`). For Oracle `database` is the service name, for
 *  Dameng the default schema, if any. SQLite and DuckDB are files. */
export type DatabaseTarget = { kind: string; path: string } | (DatabaseServer & { path?: undefined });
export const isFile = (target: DatabaseTarget): target is { kind: string; path: string } => target.path !== undefined;

/** For local connection and approval controls only. Never include the target in a reference. */
export function targetAddress(target: DatabaseTarget) {
  if (isFile(target)) return target.path;
  const host = target.host.includes(":") && !target.host.startsWith("[") ? `[${target.host}]` : target.host;
  const address = `${target.user}@${host}:${target.port}${target.database ? `/${target.database}` : ""}`;
  return target.ssh ? `${address} · SSH ${target.ssh.host}` : address;
}

/** `ssh_password`: the SSH server's, or the passphrase of the key. */
export interface DatabaseSecrets { password: string; ssh_password: string }
export type DatabaseAccess = "read" | "ask" | "write" | null;
/** `quote`: what goes around an identifier. `schemes`: its URLs'. */
export interface DatabaseDriver {
  kind: string;
  name: string;
  defaultPort: number | null;
  /** Where it listens for TLS, when that is another port. */
  tlsPort: number | null;
  parameter: string;
  quote: [string, string];
  /** Whether an account finds its way without the name of a database. */
  databaseOptional: boolean;
  /** The client library it is reached through, which the user may have to install (`client`). */
  client: string | null;
  /** The endings of its files, for one that is a file (no `defaultPort`). */
  extensions: string[];
  schemes: string[];
}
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
export interface DatabaseCheck { version: string; /** Null: listing them took too long. */ tables: number | null; elapsedMs: number; truncated?: boolean; superuser?: boolean }
export interface DatabaseOperation { action: "schema" | "query" | "execute"; table?: string; schema?: string; sql?: string; params?: unknown[]; offset?: number; cell?: number; search?: string }
/** `truncated`: there are more rows. `cut`: the values cut short, as [row, column]. */
export interface DatabaseResult { columns: string[]; rows: (string | null)[][]; affected: number | null; elapsedMs: number; truncated: boolean; cut?: [number, number][] }
export interface DatabaseActivity {
  records: { connection: string; record: DatabaseRecord; available: boolean; rows: number | null; elapsedMs: number | null }[];
  expiresInMs?: number | null;
  /** What an agent suggests for the queries the user has open, by their number (none: a new query). */
  proposals?: DatabaseProposal[];
  /** `write`: it asks to be allowed to propose writes. */
  pending: { id: string; connection: string | null; write?: boolean; operation: (DatabaseOperation & {paramsText: string}) | null; reason: string } | null;
}
export interface DatabaseProposal { id: string; connection: string; query: number | null; sql: string; note: string; at: number }
/** `at`: `time` in milliseconds. `title`, `measure`: what the agent said its query is about, and the column to chart. */
export interface DatabaseRecord { id: string; complete: boolean; parameterized: boolean; task: number | null; time: number; at?: number; title?: string; measure?: string; sql: string; action: DatabaseOperation["action"]; success: boolean }
/** The client library a database's driver loads (its `client`): there (`ready`), being installed, or
 *  `missing` with why. `package`: what "Download" installs on this platform (none where its maker builds none).
 *  `setup` (Linux): what only the administrator can do, as commands to run; empty when done and Duolo needs a
 *  restart. */
export interface ClientStatus {
  state: "ready" | "missing" | "installing";
  version: string | null;
  folder: string | null;
  error: string | null;
  install: { running: boolean; done: number; total: number; error: string | null };
  package: { version: string; size: number; url: string } | null;
  setup: string[] | null;
  /** The web page with its license. */
  license: string;
}
export type ClientSource = { from: "download" } | { from: "file" | "folder"; path: string };
export type Decision = "once" | "read" | "ask" | "deny";
export type DatabaseApi = ReturnType<typeof databaseApi>;

export function databaseApi(ctx: PanelContext) {
  return {
  activity: (project: string, task: number) => ctx.command<DatabaseActivity>("activity", { project, task }),
  snapshot: (project: string, task: number, record: string) =>
    ctx.command<DatabaseResult | null>("activity", { project, task, record }),
  resolve: (project: string, task: number, connection: DatabaseConnection, request: string, decision: Decision) =>
    ctx.command<DatabaseResult | {status: string}>("resolve", { project, task, id: connection.id, target: connection.target, request, decision }),
  /** The user took or discarded an agent's suggestion. */
  settle: (task: number, id: string) => ctx.command<void>("settle", { task, id }),
  drivers: () => ctx.command<DatabaseDriver[]>("drivers"),
  /** The connections linked to a project, with what `task` may do with each. */
  list: (project: string, task: number | null) => ctx.command<[DatabaseConnection, DatabaseAccess][]>("list", { project, task }),
  /** Every saved connection, linked or not. */
  library: () => ctx.command<DatabaseLibraryEntry[]>("library"),
  /** Saves a connection that works, linked to `projects` (none: kept for the user's own queries). */
  add: (projects: string[], name: string, target: DatabaseTarget, secrets: DatabaseSecrets) =>
    ctx.command<string>("add", { projects, name, target, ...secrets }),
  /** Changes a saved connection; an empty password keeps the saved one (same server and user only). */
  update: (id: string, name: string, target: DatabaseTarget, secrets: DatabaseSecrets) =>
    ctx.command<string>("update", { id, name, target, ...secrets }),
  /** Connects without saving; `id` is the connection being edited, for its saved password. */
  test: (id: string | null, target: DatabaseTarget, secrets: DatabaseSecrets) =>
    ctx.command<DatabaseCheck>("test", { id, target, ...secrets }),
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
  client: (kind: string) => ctx.command<ClientStatus>("client", { kind }),
  /** Starts installing (it answers at once; follow it with `client`), or uses a folder with a client in it. */
  installClient: (kind: string, source: ClientSource) => ctx.command<ClientStatus>("installClient", { kind, ...source }),
  /** A web page in the user's browser (a client's license). */
  openUrl: (url: string) => ctx.call<void>("url/open", { url }),
  /** Text to one of a task's agents, as if the user typed it. */
  askAgent: (task: number, agent: number, text: string) => ctx.call<void>("message/send", { task, agent, text }),
  };
}
