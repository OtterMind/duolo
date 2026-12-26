import type { DatabaseConnection, DatabaseResult } from "./api";
import type { Reference } from "../../ui";

import type { Translate } from "../../i18n";

export const SOURCE = "database";
export const version = (c: DatabaseConnection) => JSON.stringify([c.id, c.generation ?? 0]);

// Slice only at valid UTF-16 boundaries so the serialized reference can cross IPC.
export function clip(value: string, limit: number) {
  return value.slice(0, limit).replace(/[\uD800-\uDBFF]$/u, "");
}
export const time = (at: number) => new Date(at * 1000).toLocaleTimeString();

export interface Report {
  selected?: number[];
  id: string;
  sql: string;
  result: DatabaseResult;
  time: number;
  reusable: boolean;
  incompleteSql?: boolean;
  parameterized?: boolean;
  /** Where this page of the rows begins, and the pages before it did. */
  starts?: number[];
  /** The record its first page came from, when this is a later one. */
  record?: string;
}

export function connectionRef(c: DatabaseConnection, table?: { schema: string; table: string }): Reference {
  return {
    source: SOURCE,
    version: version(c),
    id: JSON.stringify([c.id, table?.schema, table?.table]),
    kind: table ? "table" : "connection",
    alias: "db:" + [c.name, table?.table].filter(Boolean).join("."),
    label: [c.name, table?.schema, table?.table].filter(Boolean).join(" · "),
    data: { connection: c.id, dialect: c.target.kind, ...table },
  };
}

/** Keep the user in control of what leaves the panel. Never attach an entire result implicitly. */
export function sample(c: DatabaseConnection, report: Report, selection: number[]) {
  const { columns, rows, truncated } = report.result;
  const indices = selection.length ? selection : rows.map((_, i) => i);
  const data: (string | null)[][] = [];
  const names = columns.slice(0, 24).map((name) => clip(name, 80));
  let clipped = columns.some((name, i) => name !== names[i]);
  for (const i of indices.slice(0, 10)) {
    const cells = rows[i].slice(0, names.length).map((value) => {
      if (value === null || value.length <= 256) return value;
      clipped = true;
      return clip(value, 256) + "…";
    });
    if (JSON.stringify([...data, cells]).length > 6000) {
      if (!data.length) {
        clipped = true;
        while (JSON.stringify(cells).length > 6000) {
          cells.pop();
          names.pop();
        }
        data.push(cells);
      }
      break;
    }
    data.push(cells);
  }
  return {
    connection: c.id,
    dialect: c.target.kind,
    sql: clip(report.sql, 2048),
    columns: names,
    rows: data,
    selected: indices.length,
    affected: report.result.affected,
    parametersOmitted: report.parameterized || undefined,
    truncated: truncated || !!report.result.cut?.length || clipped || report.sql.length > 2048 || indices.length > data.length || !!report.incompleteSql,
  };
}

export function csv(result: DatabaseResult, indices: number[]) {
  const rows = indices.length ? indices.map((i) => result.rows[i]) : result.rows;
  const cell = (value: string | null) => {
    const raw = value ?? "";
    const safe = /^\s*[=+\-@]|^[\t\r\n]/.test(raw) && !/^-?\d+(\.\d+)?$/.test(raw) ? "'" + raw : raw;
    return '"' + safe.replace(/"/g, '""') + '"';
  };
  return "\ufeff" + [result.columns, ...rows].map((row) => row.map(cell).join(",")).join("\r\n");
}

/** Plot numeric measures only. Nulls, identifiers beyond JS precision and mixed values stay in the grid. */
export function measures({ columns, rows }: DatabaseResult) {
  if (!rows.length) return [];
  return columns.flatMap((_, i) => {
    if (!i && columns.length > 1) return [];
    const values = rows.map((row) => {
      const text = row[i]?.trim();
      if (!text || !/^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$/i.test(text)) return NaN;
      return Number(text);
    });
    return values.every((n) => Number.isFinite(n) && Math.abs(n) <= Number.MAX_SAFE_INTEGER) ? [{ i, values }] : [];
  });
}

export function resultRef(t: Translate, c: DatabaseConnection, report: Report): Reference {
  const data = sample(c, report, report.selected ?? []);
  const count = t("db.sample", { n: data.rows.length, total: data.selected });
  return {
    source: SOURCE,
    version: version(c),
    id: JSON.stringify([report.id, report.selected ?? []]),
    kind: "result",
    createdAt: report.time,
    presentation: "table",
    summary: count,
    alias: "result:" + c.name,
    label: `${c.name} · ${time(report.time)} · ${count}${data.truncated ? " · " + t("db.limited") : ""}`,
    data,
  };
}
