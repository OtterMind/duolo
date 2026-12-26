import { useEffect, useRef, useState } from "react";
import { Check, ChevronLeft, ChevronRight, Copy, X } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import type { DatabaseResult } from "./api";
import { useDatabase } from "./DatabaseDialog";

/** The pages of a query's rows. Only the one shown is kept; turning to another runs the query again. A page holds as
 *  many rows as fit, so where each one began is remembered (`starts`), to go back. */
export function Pager({ connection, sql, result, starts, disabled, onPage, onError }: {
  connection: string;
  sql: string;
  result: DatabaseResult;
  starts: number[];
  disabled?: boolean;
  onPage(result: DatabaseResult, starts: number[]): void;
  onError(message: string): void;
}) {
  const db = useDatabase();
  const t = useT();
  const [busy, setBusy] = useState(false);
  // An answer that comes after another result took this one's place is dropped.
  const current = useRef<DatabaseResult | null>(null);
  useEffect(() => {
    current.current = result;
    return () => { current.current = null; };
  }, [result]);
  const first = starts[starts.length - 1];
  if (!result.truncated && starts.length === 1) return null;
  const turn = async (to: number[]) => {
    setBusy(true);
    onError("");
    try {
      const page = await db.run(connection, { action: "query", sql, offset: to[to.length - 1] });
      if (current.current === result) onPage(page, to);
    } catch (e) {
      if (current.current === result) onError(errorMessage(t, e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="db-actions db-pager">
      <button
        className="icon-btn"
        title={t("db.previousPage")}
        aria-label={t("db.previousPage")}
        disabled={busy || disabled || starts.length === 1}
        onClick={() => void turn(starts.slice(0, -1))}
      >
        <ChevronLeft size={14} strokeWidth={2} />
      </button>
      <small>{t("db.pageRows", { from: result.rows.length ? first + 1 : first, to: first + result.rows.length })}</small>
      <button
        className="icon-btn"
        title={t("db.nextPage")}
        aria-label={t("db.nextPage")}
        disabled={busy || disabled || !result.truncated || !result.rows.length}
        onClick={() => void turn([...starts, first + result.rows.length])}
      >
        <ChevronRight size={14} strokeWidth={2} />
      </button>
      {!/\border\s+by\b/i.test(sql) && <small className="db-hint">{t("db.unordered")}</small>}
    </div>
  );
}

/** One value in full, below the grid. A result holds only the beginning of a long one, so the rest is asked for. */
export function CellValue({ name, beginning, cut, source, onClose }: {
  name: string;
  beginning: string;
  cut: boolean;
  /** None when its statement can't be run again (a change): then the beginning is all there is. */
  source?: { connection: string; sql: string; offset: number; cell: number };
  onClose(): void;
}) {
  const db = useDatabase();
  const t = useT();
  const [value, setValue] = useState(beginning);
  const [partial, setPartial] = useState(cut);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const asked = useRef(source);
  useEffect(() => {
    const from = asked.current;
    if (!cut || !from) return;
    let live = true;
    setBusy(true);
    db.run(from.connection, { action: "query", sql: from.sql, offset: from.offset, cell: from.cell })
      .then(
        (r) => {
          if (!live) return;
          const whole = r.rows[0]?.[0];
          // The query ran again: another row may be there now.
          if (!whole?.startsWith(beginning)) return setError(t("db.valueMoved"));
          setValue(whole);
          setPartial(!!r.cut?.length);
        },
        (e) => { if (live) setError(errorMessage(t, e)); },
      )
      .finally(() => { if (live) setBusy(false); });
    return () => { live = false; };
  }, [db, cut, beginning, t]);
  const copy = () =>
    void navigator.clipboard.writeText(value).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    });
  // In characters of the text as it is stored, one byte or more each.
  const size = `${Math.round(new Blob([value]).size / 1024)} KB`;
  return (
    <section className="db-value" aria-label={name}>
      <div className="db-actions">
        <strong className="ellipsis">{name}</strong>
        <small className="db-hint">{busy ? t("common.pleaseWait") : partial && !error ? t("db.valueCut", { size }) : ""}</small>
        <span className="grow" />
        <button className="icon-btn" title={t(copied ? "db.copied" : "menu.copy")} aria-label={t("menu.copy")} onClick={copy}>
          {copied ? <Check size={14} strokeWidth={2} /> : <Copy size={14} strokeWidth={1.75} />}
        </button>
        <button className="icon-btn" title={t("common.collapse")} aria-label={t("common.collapse")} onClick={onClose}>
          <X size={14} />
        </button>
      </div>
      {error && <p role="alert" className="db-error">{error}</p>}
      <pre className="selectable">{value}</pre>
    </section>
  );
}
