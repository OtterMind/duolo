import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal, flushSync } from "react-dom";
import { AtSign, ArrowUpRight, ChevronLeft, ChevronRight, Columns3, Download, KeyRound, ListFilter, Minus, PanelRight, Plus, RefreshCw } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import { composing, kbd, matches } from "../../lib/platform";
import { Popover, type MenuEntry } from "../../ui";
import type { DatabaseConnection, DatabaseResult } from "./api";
import { csv, sample, type Report } from "./analysis";
import type { Catalog } from "./catalog";
import { useDatabase } from "./context";
import type { TableDoc } from "./docs";
import { asTable, Grid, type Cell, type GridRow } from "./Grid";
import { CellValue } from "./Pager";
import { gridRows } from "./ResultView";
import {
  changesSql, countEdits, countSql, editsRows, isBinary, isText, movedRows, NO_EDITS, OPERATORS, pageSql, plainSchema, rowKey, takesValue, without,
  type Column, type Edits, type Filter, type Operator,
} from "./sql";

/** One table: its rows, to sort, filter, page through and change, or its columns. Changes wait in the grid until saved. */
export function TableView({ doc, update, connection, catalog, active, tools, onOpenTable, onReference, exportCsv }: {
  doc: TableDoc;
  update(patch: Partial<TableDoc>): void;
  connection: DatabaseConnection;
  catalog: Catalog;
  active: boolean;
  /** Where its buttons go: at the end of the row of tabs. */
  tools: HTMLElement | null;
  onOpenTable(table: { schema: string; table: string }, filters: Filter[]): void;
  onReference?(report: Report, at: HTMLElement): void;
  exportCsv(data: string): Promise<void>;
}) {
  const db = useDatabase();
  const t = useT();
  const { driver } = catalog;
  const { edits, filters, sort, hidden } = doc;
  const name = useMemo(() => ({ schema: doc.schema, table: doc.table }), [doc.schema, doc.table]);
  const [columns, setColumns] = useState<Column[] | null>(null);
  const [page, setPage] = useState<(Report & { starts: number[] }) | null>(null);
  const [total, setTotal] = useState<number | null>(null);
  const [busy, setBusy] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<number[]>([]);
  const [cursor, setCursor] = useState<Cell | null>(null);
  const [filtering, setFiltering] = useState(filters.length > 0);
  const [choosing, setChoosing] = useState(false);
  const [inspecting, setInspecting] = useState(false);
  const [reviewing, setReviewing] = useState(false);
  const [value, setValue] = useState<{ result: DatabaseResult; cell: Cell } | null>(null);
  const ticket = useRef(0);
  const root = useRef<HTMLDivElement>(null);

  const load = useCallback(
    async (starts: number[], known?: Column[]) => {
      const mine = ++ticket.current;
      setBusy(true);
      setError("");
      try {
        const cols = known ?? (await catalog.columns(name));
        if (mine !== ticket.current) return;
        setColumns(cols);
        const sql = pageSql(driver, { table: name, columns: cols, filters }, sort, starts[starts.length - 1]);
        const result = await db.run(connection.id, { action: "query", sql, offset: 0 });
        if (mine !== ticket.current) return;
        setPage({ id: crypto.randomUUID(), time: Date.now() / 1000, sql, result, starts, reusable: true });
        setSelected([]);
        setCursor(null);
        if (!result.truncated) setTotal(starts[starts.length - 1] + result.rows.length);
      } catch (e) {
        if (mine === ticket.current) setError(errorMessage(t, e));
      } finally {
        if (mine === ticket.current) setBusy(false);
      }
    },
    [catalog, connection.id, db, driver, filters, name, sort, t],
  );
  // Read when it is first shown and whenever what it asks for changes, not on every switch of tabs.
  const read = useRef<unknown>(null);
  useEffect(() => {
    if (!active || read.current === load) return;
    read.current = load;
    setTotal(null);
    void load([0]);
  }, [active, load]);
  useEffect(
    () => () => {
      ticket.current++;
      read.current = null;
    },
    [],
  );
  const refresh = () => {
    catalog.refresh(name);
    setTotal(null);
    void load(starts);
  };

  const keys = useMemo(() => columns?.filter((c) => c.key) ?? [], [columns]);
  const at = (column: string) => page?.result.columns.indexOf(column) ?? -1;
  /** Without a key a row can't be told from another like it. */
  const editable = editsRows(driver.kind) && keys.length > 0 && !keys.some((c) => isBinary(c.type)) && !saving;
  const starts = page?.starts ?? [0];
  const first = starts[starts.length - 1];
  const shown = useMemo(() => (columns && page ? page.result.columns.map((c, index) => ({ index, column: columns.find((x) => x.name === c) ?? { name: c, type: "", nullable: false, key: false } })).filter(({ column }) => !hidden.includes(column.name)) : []), [columns, page, hidden]);
  /** Rows as read, with the changes over them; those added come last. */
  const rows = useMemo(() => {
    if (!page) return [];
    const removed = new Set(edits.removed);
    const places = keys.map((k) => page.result.columns.indexOf(k.name));
    const existing = gridRows(page.result, first).map((row): GridRow & { key: string | null } => {
      const parts = places.map((i) => row.cells[i] ?? null);
      const key = places.length && !parts.includes(null) && !places.some((i) => row.cut?.has(i)) ? rowKey(parts) : null;
      const mine = key === null ? undefined : edits.changed[key];
      const visible = shown.map(({ index, column }) => (mine && column.name in mine ? mine[column.name] : row.cells[index]));
      const changed = mine && new Set(shown.flatMap(({ column }, i) => (column.name in mine ? [i] : [])));
      const cut = row.cut && new Set(shown.flatMap(({ index }, i) => (row.cut!.has(index) ? [i] : [])));
      return { ...row, cells: visible, changed, cut, key, state: key !== null && removed.has(key) ? "removed" : undefined };
    });
    const added = edits.added.map(({ id, values }) => ({
      id: `new:${id}`,
      number: "+",
      cells: shown.map(({ column }) => values[column.name] ?? null),
      changed: new Set(shown.flatMap(({ column }, i) => (column.name in values ? [i] : []))),
      state: "added" as const,
      key: id,
      cut: undefined,
    }));
    return [...existing, ...added];
  }, [page, edits, keys, shown, first]);
  const count = countEdits(edits);

  const change = (next: Edits) => {
    // Removing an unsaved row can move or drop the cells at the selected indices.
    if (next.added.length < edits.added.length) {
      setSelected([]);
      setCursor(null);
    }
    update({ edits: next, passing: false });
  };
  const set = (row: number, column: string, to: string | null) => {
    const { key, state } = rows[row];
    if (key === null || state === "removed") return;
    if (state === "added") return change({ ...edits, added: edits.added.map((r) => (r.id === key ? { ...r, values: { ...r.values, [column]: to } } : r)) });
    const read = page!.result.rows[row][at(column)];
    const mine = { ...edits.changed[key], [column]: to };
    const was = { ...edits.was[key], [column]: read };
    // Back to what it was: nothing to save.
    if (read === to) {
      delete mine[column];
      delete was[column];
    }
    const { [key]: _, ...others } = edits.changed;
    const { [key]: __, ...othersWas } = edits.was;
    change({ ...edits, ...(Object.keys(mine).length ? { changed: { ...others, [key]: mine }, was: { ...othersWas, [key]: was } } : { changed: others, was: othersWas }) });
  };
  const typed = (row: number, column: Column, text: string) => set(row, column.name, text === "" && column.nullable && !isText(column.type) ? null : text);
  const canEdit = ({ row, column }: Cell) => {
    const r = rows[row];
    return editable && !!r && r.key !== null && r.state !== "removed" && !r.cut?.has(column) && !isBinary(shown[column].column.type);
  };
  const remove = (chosen = selected) => {
    if (!editable) return;
    const picked = chosen.map((i) => rows[i]).filter((r) => r && r.key !== null);
    const old = picked.filter((r) => r.state !== "added").map((r) => r.key!);
    const undo = old.length > 0 && old.every((k) => edits.removed.includes(k));
    const fresh = new Set(picked.filter((r) => r.state === "added").map((r) => r.key));
    change({
      ...edits,
      added: edits.added.filter((r) => !fresh.has(r.id)),
      removed: undo ? edits.removed.filter((k) => !old.includes(k)) : [...new Set([...edits.removed, ...old])],
    });
  };
  const add = () => {
    if (!editable) return;
    change({ ...edits, added: [...edits.added, { id: crypto.randomUUID(), values: {} }] });
    setSelected([rows.length]);
    setCursor({ row: rows.length, column: 0 });
    requestAnimationFrame(() => root.current?.querySelector<HTMLElement>(".db-grid")?.focus());
  };
  const statements = useMemo(() => {
    if (!columns || !count) return [];
    try {
      return changesSql(driver, name, columns, edits);
    } catch {
      return [];
    }
  }, [columns, count, driver, name, edits]);
  /** One statement after another: what is saved leaves the grid's changes, and the first that fails stops the rest. A
   *  row somebody else changed since it was read is left out, with its changes still waiting. */
  const save = async () => {
    if (!statements.length || saving) return;
    setSaving(true);
    setError("");
    let left = edits;
    let done = 0;
    try {
      const moved = await movedRows(driver, name, columns!, edits, (sql) => db.run(connection.id, { action: "query", sql, offset: 0 }));
      for (const statement of statements) {
        if (statement.kind === "changed" && moved.has(statement.key)) continue;
        const { affected } = await db.run(connection.id, { action: "execute", sql: statement.sql });
        if (affected === 0) throw t("db.rowGone");
        left = without(left, statement);
        done++;
      }
      if (moved.size) throw t("db.rowGone");
      setReviewing(false);
      await load(starts, columns!);
    } catch (e) {
      const why = typeof e === "string" ? e : errorMessage(t, e);
      if (done) await load(starts, columns!);
      setError(done ? t("db.savedSome", { done, count: statements.length, detail: why }) : why);
    } finally {
      change(left);
      setSaving(false);
    }
  };
  const latestSave = useRef(save);
  latestSave.current = save;
  /** With what is still being typed, in a cell or in the row's details: leaving its box makes it a change. */
  const saveTyped = () => {
    const box = document.activeElement;
    if (box instanceof HTMLElement && box.matches(".db-cell-box, .db-inspector *")) {
      flushSync(() => box.blur());
      root.current?.querySelector<HTMLElement>(".db-grid")?.focus({ preventScroll: true });
    }
    void latestSave.current();
  };
  const countRows = async () => {
    const mine = ticket.current;
    try {
      const r = await db.run(connection.id, { action: "query", sql: countSql(driver, { table: name, columns: columns!, filters }), offset: 0 });
      if (mine === ticket.current) setTotal(Number(r.rows[0]?.[0]));
    } catch (e) {
      if (mine === ticket.current) setError(errorMessage(t, e));
    }
  };
  const follow = ({ row, column }: Cell) => {
    const to = shown[column].column.refers;
    const v = rows[row].cells[column];
    if (!to || v === null) return;
    const open = (target: string) => onOpenTable(to, [{ column: target, operator: "is", value: v }]);
    if (to.column) return open(to.column);
    // SQLite leaves the column out when it is the other table's key.
    void catalog.columns(to).then((all) => open(all.find((c) => c.key)?.name ?? "id"), (e) => setError(errorMessage(t, e)));
  };
  const filter = (next: Filter[]) => {
    update({ filters: next, passing: false });
    setFiltering(next.length > 0 || filtering);
  };
  const menu = (cell: Cell, chosen: number[]): MenuEntry[] => {
    const { column } = shown[cell.column];
    const v = rows[cell.row].cells[cell.column];
    const only = (operator: Operator): Filter => ({ column: column.name, operator: v === null ? (operator === "is" ? "isNull" : "isNotNull") : operator, value: v ?? "" });
    const whole = !rows[cell.row].cut?.has(cell.column);
    return [
      { label: t("menu.copy"), kbd: "⌘C", run: () => void navigator.clipboard.writeText(v ?? "") },
      { label: t("db.copyRows", { count: chosen.length }), run: () => void navigator.clipboard.writeText(asTable([shown.map((s) => s.column.name), ...chosen.map((i) => rows[i].cells)])) },
      ...(rows[cell.row].state === "added" ? [] : [{ label: t("db.viewValue"), run: () => setValue({ result: page!.result, cell }) }]),
      ...(whole
        ? [
            { sep: true as const },
            { label: t("db.onlyThis"), run: () => filter([...filters, only("is")]) },
            { label: t("db.notThis"), run: () => filter([...filters, only("isNot")]) },
          ]
        : []),
      ...(canEdit(cell) && column.nullable ? [{ sep: true as const }, { label: t("db.setNull"), run: () => set(cell.row, column.name, null) }] : []),
      ...(editable
        ? [
            { sep: true as const },
            { label: t(chosen.every((i) => rows[i].state === "removed") ? "db.keepRows" : "db.deleteRows", { count: chosen.length }), danger: true, kbd: "⌫", run: () => remove(chosen) },
          ]
        : []),
    ];
  };
  const picked = selected.filter((i) => rows[i]?.state !== "added" && page?.result.rows[i]);
  /** What the grid shows of it: a hidden column doesn't leave the page. */
  const visible = (): DatabaseResult => ({ ...page!.result, columns: shown.map((s) => s.column.name), rows: page!.result.rows.map((r) => shown.map((s) => r[s.index])) });
  const refer = (el: HTMLElement) => page && onReference?.({ ...page, result: visible(), selected: picked }, el);
  /** How many of those picked a message takes. */
  const taken = page && picked.length ? sample(connection, { ...page, result: visible() }, picked).rows.length : 0;
  const key = (e: React.KeyboardEvent) => {
    if (composing(e.nativeEvent)) return;
    if (matches(e.nativeEvent, "⌘F") && !doc.structure) setFiltering(true);
    else if (matches(e.nativeEvent, "⌘S")) saveTyped();
    else if (matches(e.nativeEvent, "⌘R")) refresh();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  const row = cursor && rows[cursor.row];
  const cell = value && value.result === page?.result ? value.cell : null;
  return (
    <div className="db-doc" ref={root} hidden={!active} onKeyDown={key}>
      {active && tools && createPortal(
        <>
          {!doc.structure && (
            <>
              <button className={`icon-btn${filtering ? " strong is-on" : ""}`} title={`${t("db.filter")} (${kbd("⌘F")})`} aria-label={t("db.filter")} aria-pressed={filtering} onClick={() => setFiltering(!filtering)}>
                <ListFilter size={14} strokeWidth={1.75} />
              </button>
              <span className="db-anchor">
                <button className={`icon-btn${hidden.length ? " strong is-on" : ""}`} title={t("db.columns")} aria-label={t("db.columns")} aria-expanded={choosing} onClick={() => setChoosing(!choosing)}>
                  <Columns3 size={14} strokeWidth={1.75} />
                </button>
                {choosing && (
                  <Popover onClose={() => setChoosing(false)}>
                    <div className="menu-list">
                      {columns?.map((c) => (
                        <label key={c.name} className="menu-item">
                          <input type="checkbox" className="db-check" checked={!hidden.includes(c.name)}
                            onChange={() => update({ hidden: hidden.includes(c.name) ? hidden.filter((h) => h !== c.name) : [...hidden, c.name] })} />
                          <span className="ellipsis mono">{c.name}</span>
                          <span className="meta">{c.type}</span>
                        </label>
                      ))}
                    </div>
                  </Popover>
                )}
              </span>
              <button className={`icon-btn${inspecting ? " strong is-on" : ""}`} title={t("db.inspect")} aria-label={t("db.inspect")} aria-pressed={inspecting} onClick={() => setInspecting(!inspecting)}>
                <PanelRight size={14} strokeWidth={1.75} />
              </button>
            </>
          )}
          <button className="icon-btn" title={`${t("changes.refresh")} (${kbd("⌘R")})`} aria-label={t("changes.refresh")} disabled={busy} onClick={refresh}>
            <RefreshCw size={14} strokeWidth={1.75} />
          </button>
        </>,
        tools,
      )}
      {filtering && !doc.structure && columns && (
        <Filters key={JSON.stringify(filters)} columns={columns} filters={filters} onApply={filter} onClose={() => {
          setFiltering(false);
          if (filters.length) update({ filters: [] });
        }} />
      )}
      {error && <p role="alert" className="db-error db-strip">{error}</p>}
      {doc.structure ? (
        <Structure columns={columns} connection={connection} onOpenTable={(table) => onOpenTable(table, [])} />
      ) : (
        <div className="db-data">
          {page ? (
            <div className={`db-data-main${busy ? " is-busy" : ""}`}>
              <Grid
                label={doc.table}
                columns={shown.map(({ column }) => ({ name: column.name, type: column.type, refers: !!column.refers }))}
                rows={rows}
                selected={selected}
                onSelect={setSelected}
                cursor={cursor}
                onCursor={setCursor}
                sort={sort}
                onSort={(column) => update({ sort: sort?.column !== column ? { column, down: false } : sort.down ? null : { column, down: true }, passing: false })}
                editable={canEdit}
                onEdit={({ row, column }, text) => typed(row, shown[column].column, text)}
                onRemove={editable ? () => remove() : undefined}
                onInspect={() => setInspecting(!inspecting)}
                onOpen={(c) => setValue({ result: page.result, cell: c })}
                onFollow={follow}
                menu={menu}
              />
              {!rows.length && !busy && <div className="db-empty db-over">{t(filters.length ? "db.noMatch" : "db.noRows")}</div>}
            </div>
          ) : (
            <div className="db-empty">{busy && t("common.pleaseWait")}</div>
          )}
          {inspecting && (
            <aside className="db-inspector" aria-label={t("db.inspect")}>
              {!row && <small className="db-hint">{t("db.pickRow")}</small>}
              {row && shown.map(({ column }, i) => {
                const v = row.cells[i];
                const readonly = !canEdit({ row: cursor.row, column: i });
                const box = `${row.id}:${column.name}:${v}`;
                const props = {
                  className: row.changed?.has(i) ? "is-changed" : "",
                  defaultValue: v ?? "",
                  placeholder: v === null ? "NULL" : undefined,
                  readOnly: readonly,
                  spellCheck: false,
                  onBlur: (e: React.FocusEvent<HTMLInputElement | HTMLTextAreaElement>) => {
                    if (!readonly && e.currentTarget.value !== (v ?? "")) typed(cursor.row, column, e.currentTarget.value);
                  },
                };
                return (
                  <label key={column.name}>
                    <span>{column.name}<small>{column.type}</small></span>
                    {(v?.length ?? 0) > 40 || v?.includes("\n") ? <textarea key={box} {...props} /> : <input key={box} {...props} />}
                  </label>
                );
              })}
            </aside>
          )}
        </div>
      )}
      {cell && page && shown[cell.column] && !doc.structure && (
        <CellValue
          key={`${cell.row}/${cell.column}`}
          name={shown[cell.column].column.name}
          beginning={page.result.rows[cell.row]?.[shown[cell.column].index] ?? ""}
          cut={!!rows[cell.row]?.cut?.has(cell.column)}
          source={{ connection: connection.id, sql: page.sql, offset: cell.row, cell: shown[cell.column].index }}
          onClose={() => setValue(null)}
        />
      )}
      {reviewing && count > 0 && <pre className="db-review selectable">{statements.map((s) => s.sql + ";").join("\n")}</pre>}
      <footer className="db-foot">
        <span className="db-seg" role="group">
          <button aria-pressed={!doc.structure} onClick={() => update({ structure: false })}>{t("db.rows")}</button>
          <button aria-pressed={doc.structure} onClick={() => update({ structure: true })}>{t("db.structure")}</button>
        </span>
        {!doc.structure && page && (
          <>
            {editsRows(driver.kind) && (
              <button className="icon-btn" title={t(editable || saving ? "db.addRow" : "db.noKey")} aria-label={t("db.addRow")} disabled={!editable} onClick={add}>
                <Plus size={14} />
              </button>
            )}
            <button className="icon-btn" title={t("db.previousPage")} aria-label={t("db.previousPage")} disabled={busy || starts.length === 1} onClick={() => void load(starts.slice(0, -1), columns!)}>
              <ChevronLeft size={14} />
            </button>
            <span>{t("db.pageRows", { from: page.result.rows.length ? first + 1 : first, to: first + page.result.rows.length })}</span>
            <button className="icon-btn" title={t("db.nextPage")} aria-label={t("db.nextPage")} disabled={busy || !page.result.truncated} onClick={() => void load([...starts, first + page.result.rows.length], columns!)}>
              <ChevronRight size={14} />
            </button>
            {total !== null ? <span className="db-hint">{t("db.ofRows", { count: total })}</span> : <button className="link-btn" onClick={() => void countRows()}>{t("db.countRows")}</button>}
          </>
        )}
        <span className="grow" />
        {count > 0 ? (
          <>
            <span className="db-pending ellipsis">{t("db.unsaved", { count })}</span>
            <button className="btn small" disabled={saving} onClick={() => { change(NO_EDITS); setReviewing(false); setError(""); }}>{t("db.discard")}</button>
            <button className="btn small" aria-pressed={reviewing} onClick={() => setReviewing(!reviewing)}>SQL</button>
            <button className="btn small primary" disabled={saving} onClick={() => void save()}>{t("db.save")} <kbd>{kbd("⌘S")}</kbd></button>
          </>
        ) : (
          !doc.structure && page && page.result.rows.length > 0 && (
            <>
              <button className="icon-btn" title={t("db.csv")} aria-label={t("db.csv")} onClick={() => void exportCsv(csv(visible(), picked)).catch((e) => setError(errorMessage(t, e)))}>
                <Download size={14} strokeWidth={1.75} />
              </button>
              {onReference && taken > 0 && (
                <button className="btn small" onClick={(e) => refer(e.currentTarget)}>
                  <AtSign size={12} />
                  {t("db.referRows", { count: taken })}
                </button>
              )}
            </>
          )
        )}
      </footer>
    </div>
  );
}

const OPERATOR_NAMES = {
  is: "db.op.is", isNot: "db.op.isNot", contains: "db.op.contains", startsWith: "db.op.startsWith", greater: "db.op.greater",
  atLeast: "db.op.atLeast", less: "db.op.less", atMost: "db.op.atMost", isNull: "db.op.isNull", isNotNull: "db.op.isNotNull",
} as const;

function Filters({ columns, filters, onApply, onClose }: { columns: Column[]; filters: Filter[]; onApply(next: Filter[]): void; onClose(): void }) {
  const t = useT();
  const empty = (): Filter => ({ column: columns.find((c) => !c.key && isText(c.type))?.name ?? columns[0]?.name ?? "", operator: "contains", value: "" });
  const [rows, setRows] = useState<Filter[]>(() => (filters.length ? filters : [empty()]));
  const set = (i: number, patch: Partial<Filter>) => setRows((all) => all.map((f, j) => (i === j ? { ...f, ...patch } : f)));
  const box = useRef<HTMLFormElement>(null);
  useEffect(() => {
    if (!filters.length) box.current?.querySelector("input")?.focus();
  }, []);
  return (
    <form
      ref={box}
      className="db-filters"
      onSubmit={(e) => {
        e.preventDefault();
        onApply(rows.filter((f) => !takesValue(f.operator) || f.value !== ""));
      }}
      onKeyDown={(e) => {
        if (e.key !== "Escape" || composing(e.nativeEvent)) return;
        e.stopPropagation();
        onClose();
      }}
    >
      {rows.map((f, i) => (
        <div key={i} className="db-filter-row">
          <select className="db-select mono" aria-label={t("db.columns")} value={f.column} onChange={(e) => set(i, { column: e.target.value })}>
            {columns.map((c) => <option key={c.name}>{c.name}</option>)}
          </select>
          <select className="db-select" aria-label={t("db.filter")} value={f.operator} onChange={(e) => set(i, { operator: e.target.value as Operator })}>
            {OPERATORS.map((o) => <option key={o} value={o}>{t(OPERATOR_NAMES[o])}</option>)}
          </select>
          <input className="text-input mono grow" aria-label={t("db.value")} placeholder={t("db.value")} spellCheck={false} disabled={!takesValue(f.operator)} value={f.value} onChange={(e) => set(i, { value: e.target.value })} />
          <button type="button" className="icon-btn" title={t("db.removeFilter")} aria-label={t("db.removeFilter")}
            onClick={() => {
              const left = rows.filter((_, j) => j !== i);
              if (!left.length) return onClose();
              setRows(left);
            }}>
            <Minus size={13} />
          </button>
          <button type="button" className="icon-btn" title={t("db.addFilter")} aria-label={t("db.addFilter")} onClick={() => setRows([...rows.slice(0, i + 1), empty(), ...rows.slice(i + 1)])}>
            <Plus size={13} />
          </button>
          {i === rows.length - 1 && <button className="btn small">{t("db.apply")}</button>}
        </div>
      ))}
    </form>
  );
}

function Structure({ columns, connection, onOpenTable }: { columns: Column[] | null; connection: DatabaseConnection; onOpenTable(table: { schema: string; table: string }): void }) {
  const t = useT();
  if (!columns) return <div className="db-empty">{t("common.pleaseWait")}</div>;
  return (
    <div className="db-structure selectable">
      <table>
        <thead>
          <tr><th>{t("db.column")}</th><th>{t("db.type")}</th><th>{t("db.canBeNull")}</th><th>{t("db.refersTo")}</th></tr>
        </thead>
        <tbody>
          {columns.map((c) => (
            <tr key={c.name}>
              <td>{c.name}{c.key && <KeyRound size={11} aria-label={t("db.primaryKey")} />}</td>
              <td>{c.type}</td>
              <td>{c.nullable && "NULL"}</td>
              <td>
                {c.refers && (
                  <button className="link-btn" onClick={() => onOpenTable(c.refers!)}>
                    {!plainSchema(c.refers.schema, connection.target) && `${c.refers.schema}.`}{c.refers.table}{c.refers.column && `.${c.refers.column}`}
                    <ArrowUpRight size={11} />
                  </button>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
