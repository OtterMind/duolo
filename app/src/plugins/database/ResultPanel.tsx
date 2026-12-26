import { useEffect, useMemo, useRef, useState } from "react";
import { AtSign, Download, SquarePen, Star, X } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import type { PluginTaskProps } from "../../ui";
import { databaseApi, type DatabaseConnection, type DatabaseResult } from "./api";
import { ResultTable } from "./DatabaseDialog";
import { Pager } from "./Pager";
import { resultRef, csv, measures, time, type Report } from "./analysis";

type ReportProps = PluginTaskProps & { connection: DatabaseConnection; edit(sql: string): void };

export function Saved({
  connection,
  ctx,
  report,
  edit,
}: Pick<ReportProps, "connection" | "ctx" | "edit"> & { report?: Report }) {
  const t = useT();
  const key = "saved/" + connection.id;
  const [saved, setSaved] = useState<string[]>([]);
  const [revision, refresh] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [loaded, setLoaded] = useState(false);
  useEffect(() => {
    const changed = (event: Event) => {
      if (event instanceof CustomEvent && event.detail === key) refresh((v) => v + 1);
    };
    window.addEventListener("duolo:saved-queries-changed", changed);
    return () => window.removeEventListener("duolo:saved-queries-changed", changed);
  }, [key]);
  useEffect(() => {
    let live = true;
    ctx.call<{ value: unknown }>("storage/get", { key }).then(
      ({ value }) => {
        if (!live) return;
        setSaved(Array.isArray(value) ? value.filter((x) => typeof x === "string") : []);
        setLoaded(true);
        setError("");
      },
      (e) => {
        if (live) setError(errorMessage(t, e));
      },
    );
    return () => {
      live = false;
    };
  }, [ctx, key, t, revision]);
  const toggle = async (sql: string) => {
    setBusy(true);
    try {
      await databaseApi(ctx).setSavedQuery(connection.id, sql, !saved.includes(sql));
      window.dispatchEvent(new CustomEvent("duolo:saved-queries-changed", { detail: key }));
    } catch (e) {
      setError(errorMessage(t, e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      {report?.reusable && (
        <div className="db-actions">
          <button className="btn small" disabled={busy || !loaded} onClick={() => void toggle(report.sql)}>
            <Star size={13} fill={saved.includes(report.sql) ? "currentColor" : "none"} />
            {t(saved.includes(report.sql) ? "db.unpin" : "db.pin")}
          </button>
        </div>
      )}
      {saved.map((sql) => (
        <div className="db-actions" key={sql}>
          <button className="db-saved grow ellipsis" title={sql} onClick={() => edit(sql)}>
            <Star size={12} /> {sql}
          </button>
          <button className="icon-btn" title={t("db.unpin")} disabled={busy} onClick={() => void toggle(sql)}>
            <X size={13} />
          </button>
        </div>
      ))}
      {error && <p className="db-error">{error}</p>}
    </>
  );
}

export function Analysis({
  report,
  setSelected,
  connection,
  edit,
  onReference,
  exportCsv,
  onPage,
}: ReportProps & { report: Report; setSelected(next: number[]): void; onPage(result: DatabaseResult, starts: number[]): void }) {
  const t = useT();
  const { result, sql } = report;
  const { columns, rows } = result;
  const metrics = useMemo(() => measures(result), [result]);
  const [metric, setMetric] = useState(metrics[0]?.i ?? -1);
  const values = metrics.find((m) => m.i === metric)?.values;
  const selected = report.selected ?? [];
  const [error, setError] = useState("");
  const anchor = useRef(selected[0] ?? 0);
  const [hover, setHover] = useState<number | null>(null);
  const range = (a: number, b: number) => Array.from({ length: Math.abs(b - a) + 1 }, (_, i) => Math.min(a, b) + i);
  const pick = (i: number, extend: boolean) => {
    if (extend) return setSelected(range(anchor.current, i));
    anchor.current = i;
    setSelected(selected.includes(i) ? selected.filter((v) => v !== i) : [...selected, i].sort((a, b) => a - b));
  };
  const subset = values && (selected.length ? selected.map((i) => values[i]) : values);
  const format = useMemo(() => new Intl.NumberFormat(undefined, { maximumSignificantDigits: 10 }), []);
  const max = values ? Math.max(...values, 0) : 0;
  const min = values ? Math.min(...values, 0) : 0;
  const y = (v: number) => 122 - ((v - min) / (max - min || 1)) * 112;
  const x = (i: number) => ((i + 0.5) * 400) / rows.length;
  const indexAt = (e: React.PointerEvent<SVGSVGElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    return Math.max(0, Math.min(rows.length - 1, Math.floor(((e.clientX - rect.left) * rows.length) / rect.width)));
  };
  const starts = report.starts ?? [0];
  const first = starts[starts.length - 1];
  const label = (i: number) => (columns.length === 1 ? String(first + i + 1) : (rows[i][0] ?? "NULL"));
  const ref = resultRef(t, connection, report);
  return (
    <>
      <div className="db-actions">
        <strong>{t("db.result", { count: rows.length, ms: result.elapsedMs })}</strong>
        <small className="dim">{time(report.time)}</small>
        {result.affected != null && <small>{t("db.affected", { count: result.affected })}</small>}
        {((result.truncated && !report.reusable) || !!result.cut?.length) && <small className="db-warn">{t("db.limited")}</small>}
        <span className="grow" />
        {report.reusable && (
          <button className="icon-btn" title={t("db.tabQuery")} onClick={() => edit(sql)}>
            <SquarePen size={14} />
          </button>
        )}
        {!!columns.length && (
          <button
            className="icon-btn"
            title={t("db.csv")}
            onClick={() => void exportCsv(csv(result, selected)).catch((e) => setError(errorMessage(t, e)))}
          >
            <Download size={15} />
          </button>
        )}
      </div>
      {error && <p className="db-error">{error}</p>}
      {values && (
        <section className="db-plot">
          <div className="db-actions">
            <select value={metric} onChange={(e) => setMetric(+e.target.value)} aria-label={t("db.measure")}>
              {metrics.map(({ i }) => (
                <option key={i} value={i}>
                  {columns[i]}
                </option>
              ))}
            </select>
            <span className="grow" />
            <small className="dim">{hover === null ? t("db.drag") : label(hover)}</small>
            {hover !== null && <strong>{rows[hover][metric]}</strong>}
          </div>
          {subset && (
            <div className="db-actions dim">
              <small className="db-stats">
                {t("db.stats", {
                  min: format.format(Math.min(...subset)),
                  max: format.format(Math.max(...subset)),
                  avg: format.format(subset.reduce((sum, v) => sum + v, 0) / subset.length),
                })}
              </small>
            </div>
          )}
          <svg
            viewBox="0 0 400 132"
            aria-label={columns[metric]}
            onPointerDown={(e) => {
              e.currentTarget.setPointerCapture(e.pointerId);
              anchor.current = indexAt(e);
              setSelected([anchor.current]);
            }}
            onPointerMove={(e) => {
              const i = indexAt(e);
              setHover(i);
              if (e.currentTarget.hasPointerCapture(e.pointerId)) setSelected(range(anchor.current, i));
            }}
            onPointerLeave={() => setHover(null)}
          >
            {[min, (min + max) / 2, max].map((v, i) => (
              <line key={i} x1="0" x2="400" y1={y(v)} y2={y(v)} stroke="var(--border)" strokeDasharray="4 4" />
            ))}
            {values.map((v, i) => (
              <rect
                key={i}
                x={x(i) - 155 / rows.length}
                y={Math.min(y(v), y(0))}
                width={310 / rows.length}
                height={Math.max(1, Math.abs(y(v) - y(0)))}
                rx="1.5"
                fill={selected.includes(i) || hover === i ? "var(--link)" : "var(--brand)"}
                opacity={selected.length && !selected.includes(i) ? 0.45 : 0.9}
              >
                <title>
                  {label(i)} · {v}
                </title>
              </rect>
            ))}
          </svg>
          <div className="db-actions dim">
            <small className="ellipsis">{label(0)}</small>
            <span className="grow" />
            {rows.length > 1 && <small className="ellipsis">{label(rows.length - 1)}</small>}
          </div>
        </section>
      )}
      <ResultTable
        result={result}
        selected={selected}
        onPick={pick}
        first={first}
        source={report.reusable ? { connection: connection.id, sql } : undefined}
      />
      {report.reusable && <Pager connection={connection.id} sql={sql} result={result} starts={starts} onPage={onPage} onError={setError} />}
      <div className="db-actions">
        <button className="btn small" title={ref.label} onClick={() => onReference(ref)}>
          <AtSign size={13} />
          {t("context.add")}
        </button>
        <small className="db-hint">{ref.label}</small>
        {!!selected.length && (
          <button className="icon-btn" title={t("common.cancel")} onClick={() => setSelected([])}>
            <X size={13} />
          </button>
        )}
      </div>
      <details className="db-source">
        <summary>SQL · {connection.name}</summary>
        <pre className="selectable">{sql}</pre>
      </details>
    </>
  );
}
