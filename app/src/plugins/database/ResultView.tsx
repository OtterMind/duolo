import { useLayoutEffect, useMemo, useState } from "react";
import { AtSign, BarChart3, Copy, Download, Rows4, Table2 } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import type { DatabaseConnection, DatabaseResult } from "./api";
import { csv, measures, sample, time, type Report } from "./analysis";
import { asTable, Grid, type Cell, type GridRow } from "./Grid";
import { CellValue, Pager } from "./Pager";

/** The rows of a result as the grid draws them. */
export function gridRows(result: DatabaseResult, first: number): GridRow[] {
  const cut = new Map<number, Set<number>>();
  for (const [row, column] of result.cut ?? []) cut.set(row, (cut.get(row) ?? new Set()).add(column));
  return result.rows.map((cells, i) => ({ id: String(first + i), number: String(first + i + 1), cells, cut: cut.get(i) }));
}

/** What a statement returned: a table, or bars when it has a number in every row, with what can be done with them. */
export function ResultView({ connection, report, onChange, onReference, onKeep, exportCsv, live }: {
  connection: DatabaseConnection;
  report: Report;
  onChange(report: Report): void;
  /** Hands the chosen rows, or all, to an agent. None when no agent can take them. */
  onReference?(report: Report, at: HTMLElement): void;
  /** Puts it on the conversation's analysis page. */
  onKeep?(report: Report): void;
  exportCsv(data: string): Promise<void>;
  /** An agent's: says when it was read. */
  live?: boolean;
}) {
  const t = useT();
  const { result, sql } = report;
  const starts = report.starts ?? [0];
  const first = starts[starts.length - 1];
  const [cursor, setCursor] = useState<Cell | null>(null);
  // Both turning a page and running a query again replace the rows.
  useLayoutEffect(() => setCursor(null), [result]);
  const [chart, setChart] = useState(false);
  const [error, setError] = useState("");
  const [open, setOpen] = useState<{ result: DatabaseResult; cell: Cell } | null>(null);
  const rows = useMemo(() => gridRows(result, first), [result, first]);
  const columns = useMemo(() => result.columns.map((name) => ({ name })), [result]);
  const metrics = useMemo(() => measures(result), [result]);
  const selected = report.selected ?? [];
  const select = (next: number[]) => onChange({ ...report, selected: next });
  const source = report.reusable ? { connection: connection.id, sql } : undefined;
  const value = open?.result === result ? open.cell : null;
  /** How many of them a message takes. */
  const some = useMemo(() => (onReference ? sample(connection, report, report.selected ?? []).rows.length : 0), [connection, report, !onReference]);
  return (
    <div className="db-result">
      {error && <p role="alert" className="db-error db-strip">{error}</p>}
      {result.columns.length === 0 ? (
        <div className="db-empty">{result.affected !== null ? t("db.affected", { count: result.affected }) : t("db.done")}</div>
      ) : chart && metrics.length > 0 ? (
        <Chart key={sql} result={result} first={first} selected={selected} onSelect={select} />
      ) : (
        <Grid
          label={connection.name}
          columns={columns}
          rows={rows}
          selected={selected}
          onSelect={select}
          cursor={cursor}
          onCursor={setCursor}
          onOpen={(cell) => setOpen({ result, cell })}
          menu={({ row, column }, chosen) => [
            { label: t("menu.copy"), kbd: "⌘C", run: () => void navigator.clipboard.writeText(result.rows[row][column] ?? "") },
            { label: t("db.copyRows", { count: chosen.length }), run: () => void navigator.clipboard.writeText(asTable([result.columns, ...chosen.map((i) => result.rows[i])])) },
            { label: t("db.viewValue"), run: () => setOpen({ result, cell: { row, column } }) },
          ]}
        />
      )}
      {value && (
        <CellValue
          key={`${value.row}/${value.column}`}
          name={result.columns[value.column]}
          beginning={result.rows[value.row][value.column] ?? ""}
          cut={!!rows[value.row].cut?.has(value.column)}
          source={source && { ...source, offset: first + value.row, cell: value.column }}
          onClose={() => setOpen(null)}
        />
      )}
      <footer className="db-foot">
        {metrics.length > 0 && (
          <span className="db-seg" role="group">
            <button aria-pressed={!chart} title={t("db.asTable")} aria-label={t("db.asTable")} onClick={() => setChart(false)}><Table2 size={13} /></button>
            <button aria-pressed={chart} title={t("db.asChart")} aria-label={t("db.asChart")} onClick={() => setChart(true)}><BarChart3 size={13} /></button>
          </span>
        )}
        <span className="ellipsis">
          {t("db.result", { count: result.rows.length, ms: result.elapsedMs })}
          {live && ` · ${time(report.time)}`}
          {result.affected !== null && result.columns.length > 0 && ` · ${t("db.affected", { count: result.affected })}`}
          {((result.truncated && !report.reusable) || !!result.cut?.length) && ` · ${t("db.limited")}`}
        </span>
        {report.reusable && (
          <Pager
            connection={connection.id}
            sql={sql}
            result={result}
            starts={starts}
            onError={setError}
            onPage={(page, from) => {
              onChange({ ...report, id: crypto.randomUUID(), time: Date.now() / 1000, selected: undefined, result: page, starts: from });
            }}
          />
        )}
        <span className="grow" />
        {result.columns.length > 0 && (
          <>
            <button className="icon-btn" title={t("db.copyTable")} aria-label={t("db.copyTable")}
              onClick={() => void navigator.clipboard.writeText(asTable([result.columns, ...(selected.length ? selected.map((i) => result.rows[i]) : result.rows)]))}>
              <Copy size={14} strokeWidth={1.75} />
            </button>
            <button className="icon-btn" title={t("db.csv")} aria-label={t("db.csv")}
              onClick={() => void exportCsv(csv(result, selected)).catch((e) => setError(errorMessage(t, e)))}>
              <Download size={14} strokeWidth={1.75} />
            </button>
            {onKeep && (
              <button className="icon-btn" title={t("db.addToAnalysis")} aria-label={t("db.addToAnalysis")} onClick={() => onKeep(report)}>
                <Rows4 size={14} strokeWidth={1.75} />
              </button>
            )}
            {onReference && some > 0 && (
              <button className="btn small" onClick={(e) => onReference(report, e.currentTarget)}>
                <AtSign size={12} />
                {t("db.referRows", { count: some })}
              </button>
            )}
          </>
        )}
      </footer>
    </div>
  );
}

/** The rows as bars, one for each. Dragging over them selects their rows. */
function Chart({ result, first, selected, onSelect }: { result: DatabaseResult; first: number; selected: number[]; onSelect(rows: number[]): void }) {
  const t = useT();
  const { columns, rows } = result;
  const metrics = useMemo(() => measures(result), [result]);
  const [metric, setMetric] = useState(metrics[0].i);
  const [hover, setHover] = useState<number | null>(null);
  const [from, setFrom] = useState(0);
  const format = useMemo(() => new Intl.NumberFormat(undefined, { maximumSignificantDigits: 10 }), []);
  const values = (metrics.find((m) => m.i === metric) ?? metrics[0]).values;
  const range = (a: number, b: number) => Array.from({ length: Math.abs(b - a) + 1 }, (_, i) => Math.min(a, b) + i);
  const subset = selected.length ? selected.map((i) => values[i]) : values;
  const max = Math.max(...values, 0);
  const min = Math.min(...values, 0);
  const y = (v: number) => 122 - ((v - min) / (max - min || 1)) * 112;
  const x = (i: number) => ((i + 0.5) * 400) / rows.length;
  const indexAt = (e: React.PointerEvent<SVGSVGElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    return Math.max(0, Math.min(rows.length - 1, Math.floor(((e.clientX - rect.left) * rows.length) / rect.width)));
  };
  const label = (i: number) => (columns.length === 1 ? String(first + i + 1) : (rows[i][0] ?? "NULL"));
  return (
    <section className="db-plot">
      <div className="db-actions">
        <select className="db-select" value={metric} onChange={(e) => setMetric(+e.target.value)} aria-label={t("db.measure")}>
          {metrics.map(({ i }) => (
            <option key={i} value={i}>
              {columns[i]}
            </option>
          ))}
        </select>
        <small className="db-hint db-stats">
          {t("db.stats", {
            min: format.format(Math.min(...subset)),
            max: format.format(Math.max(...subset)),
            avg: format.format(subset.reduce((sum, v) => sum + v, 0) / subset.length),
          })}
        </small>
        <span className="grow" />
        <small className="db-hint ellipsis">{hover === null ? t("db.drag") : label(hover)}</small>
        {hover !== null && <strong>{rows[hover][metric]}</strong>}
      </div>
      <svg
        viewBox="0 0 400 132"
        preserveAspectRatio="none"
        role="img"
        aria-label={columns[metric]}
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          const i = indexAt(e);
          setFrom(i);
          onSelect([i]);
        }}
        onPointerMove={(e) => {
          const i = indexAt(e);
          setHover(i);
          if (e.currentTarget.hasPointerCapture(e.pointerId)) onSelect(range(from, i));
        }}
        onPointerLeave={() => setHover(null)}
      >
        {[min, (min + max) / 2, max].map((v, i) => (
          <line key={i} x1="0" x2="400" y1={y(v)} y2={y(v)} stroke="var(--border)" vectorEffect="non-scaling-stroke" />
        ))}
        {values.map((v, i) => (
          <rect
            key={i}
            x={x(i) - 155 / rows.length}
            y={Math.min(y(v), y(0))}
            width={310 / rows.length}
            height={Math.max(1, Math.abs(y(v) - y(0)))}
            fill={selected.includes(i) || hover === i ? "var(--link)" : "var(--focus)"}
            opacity={selected.length && !selected.includes(i) ? 0.4 : 0.9}
          />
        ))}
      </svg>
      <div className="db-actions">
        <small className="db-hint ellipsis">{label(0)}</small>
        <span className="grow" />
        {rows.length > 1 && <small className="db-hint ellipsis">{label(rows.length - 1)}</small>}
      </div>
    </section>
  );
}
