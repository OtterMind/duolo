// The database plugin's commands, for its dialog: everything goes to the plugin through the context Duolo
// hands the dialog (`command/run`), as for a third-party plugin's panel (docs/plugin-database.md).
import type { PanelContext } from "../../ui";

export type DatabaseTarget =
  | { kind: "sqlite"; path: string }
  | { kind: "postgres" | "mysql" | "mariadb"; host: string; port: number; database: string; user: string; tls: boolean };
export type DatabaseAccess = "read" | "write" | null;
export interface DatabaseDriver { kind: DatabaseTarget["kind"]; name: string; defaultPort: number | null; parameter: string }
export interface DatabaseFound { file: string; key: string; url: string }
/** `default_access`：项目里的任务默认能怎么用（存的字段名原样）。 */
export interface DatabaseConnection { id: string; name: string; target: DatabaseTarget; default_access?: DatabaseAccess }
/** 一个任务现在能怎么用某个连接；`overridden` 为假时跟着连接的默认权限。 */
export interface DatabaseGrant { task: number; access: DatabaseAccess; overridden: boolean }
export interface DatabaseOperation { action: "schema" | "query" | "execute"; table?: string; schema?: string; sql?: string; params?: unknown[] }
export interface DatabaseResult { columns: string[]; rows: (string | null)[][]; affected: number | null; elapsedMs: number; truncated: boolean }
export interface DatabaseRecord { task: number | null; time: number; sql: string; action: DatabaseOperation["action"]; success: boolean }
export type DatabaseApi = ReturnType<typeof databaseApi>;

export function databaseApi(ctx: PanelContext) {
  return {
  drivers: () => ctx.command<DatabaseDriver[]>("drivers"),
  list: (project: string, task: number | null) => ctx.command<[DatabaseConnection, DatabaseAccess][]>("list", { project, task }),
  add: (project: string, name: string, target: DatabaseTarget, password: string) =>
    ctx.command<string>("add", { project, name, target, password }),
  remove: (project: string, id: string) => ctx.command<void>("remove", { project, id }),
  run: (project: string, id: string, operation: DatabaseOperation) => ctx.command<DatabaseResult>("run", { project, id, operation }),
  grant: (project: string, task: number, id: string, access: DatabaseAccess) =>
    ctx.command<void>("grant", { project, task, id, access }),
  history: (project: string, id: string) => ctx.command<DatabaseRecord[]>("history", { project, id }),
  grants: (project: string, id: string) => ctx.command<DatabaseGrant[]>("grants", { project, id }),
  setDefault: (project: string, id: string, access: DatabaseAccess) => ctx.command<void>("setDefault", { project, id, access }),
  /** The task follows the connection's default again. */
  inherit: (task: number, id: string) => ctx.command<void>("inherit", { task, id }),
  /** Database addresses in the project's `.env` files. */
  detect: (root: string) => ctx.command<DatabaseFound[]>("detect", { root }),
  };
}
