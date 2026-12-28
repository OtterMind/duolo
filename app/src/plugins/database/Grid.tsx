import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { ArrowDown, ArrowUp, ArrowUpRight, Maximize2 } from "lucide-react";
import { useT } from "../../i18n";
import { composing, matches, modKey } from "../../lib/platform";
import { ContextMenu, type MenuEntry } from "../../ui";
import { alignsRight, type Sort } from "./sql";

export interface GridColumn {
  name: string;
  type?: string;
  /** Its values are found in another table: they can be followed there. */
  refers?: boolean;
}
export interface GridRow {
  id: string;
  /** What its number column says. */
  number: string;
  cells: (string | null)[];
  state?: "added" | "removed";
  /** The columns changed and not saved yet. */
  changed?: ReadonlySet<number>;
  /** The columns whose value was cut short. */
  cut?: ReadonlySet<number>;
}
export interface Cell { row: number; column: number }

/** How much of a value the grid draws; the rest opens below it. */
const SHOWN = 500;

/** Rows as text for other apps: a value holding a tab or a line break would break up the table. */
export function asTable(rows: (string | null)[][]) {
  const cell = (v: string | null) => (v ?? "").replace(/[\t\r\n]+/g, " ");
  return rows.map((r) => r.map(cell).join("\t")).join("\n");
}

/** Rows and columns with a cursor: arrows move it (⇧ takes more rows), ⌘C copies, and what can be edited is by typing,
 *  Enter or a double click. A click picks a row, ⇧ and ⌘ more of them. */
export function Grid({ label, columns, rows, selected, onSelect, cursor, onCursor, sort, onSort, editable, onEdit, onRemove, onInspect, onOpen, onFollow, menu }: {
  label: string;
  columns: GridColumn[];
  rows: GridRow[];
  selected: number[];
  onSelect(rows: number[]): void;
  cursor: Cell | null;
  onCursor(cell: Cell | null): void;
  sort?: Sort | null;
  onSort?(column: string): void;
  editable?(cell: Cell): boolean;
  onEdit?(cell: Cell, value: string): void;
  onRemove?(): void;
  onInspect?(): void;
  /** Shows all of a value. */
  onOpen?(cell: Cell): void;
  onFollow?(cell: Cell): void;
  menu?(cell: Cell, rows: number[]): MenuEntry[];
}) {
  const t = useT();
  const box = useRef<HTMLDivElement>(null);
  const anchor = useRef(0);
  const [editing, setEditing] = useState<(Cell & { start: string }) | null>(null);
  const [context, setContext] = useState<{ x: number; y: number; entries: MenuEntry[] } | null>(null);
  const picked = useMemo(() => new Set(selected), [selected]);
  const range = (a: number, b: number) => Array.from({ length: Math.abs(b - a) + 1 }, (_, i) => Math.min(a, b) + i);

  useLayoutEffect(() => {
    if (!cursor) {
      // A cleared cursor starts a fresh Shift selection, even when the grid stays mounted.
      anchor.current = 0;
      return;
    }
    const el = box.current?.querySelector<HTMLElement>(`tr[data-row="${cursor.row}"]`)?.children[cursor.column + 1] as HTMLElement | undefined;
    const view = box.current;
    if (!el || !view) return;
    // By hand: the browser's own would put it under the header and the row numbers, which stay in place.
    const [head, number] = [28, (el.parentElement!.children[0] as HTMLElement).offsetWidth];
    if (el.offsetTop - head < view.scrollTop) view.scrollTop = el.offsetTop - head;
    else if (el.offsetTop + el.offsetHeight > view.scrollTop + view.clientHeight) view.scrollTop = el.offsetTop + el.offsetHeight - view.clientHeight;
    if (el.offsetLeft - number < view.scrollLeft) view.scrollLeft = el.offsetLeft - number;
    else if (el.offsetLeft + el.offsetWidth > view.scrollLeft + view.clientWidth) view.scrollLeft = Math.min(el.offsetLeft - number, el.offsetLeft + el.offsetWidth - view.clientWidth);
  }, [cursor]);
  // Another page or fewer rows: the one edited may be gone.
  useEffect(() => {
    if (editing && !rows[editing.row]) setEditing(null);
  }, [rows, editing]);

  const canEdit = (cell: Cell) => !!editable?.(cell);
  const edit = (cell: Cell, start?: string) => {
    if (!canEdit(cell)) return onOpen && rows[cell.row].cut?.has(cell.column) ? onOpen(cell) : undefined;
    // At once: the key that started it is typed into the box, an input method's too.
    flushSync(() => setEditing({ ...cell, start: start ?? rows[cell.row].cells[cell.column] ?? "" }));
  };
  const finish = (value: string | null, move?: number) => {
    if (!editing) return;
    const { row, column } = editing;
    if (value !== null && value !== (rows[row].cells[column] ?? "")) onEdit?.({ row, column }, value);
    setEditing(null);
    box.current?.focus();
    if (move) step(0, move);
  };
  const step = (down: number, right: number, extend = false) => {
    if (!rows.length || !columns.length) return;
    const from = cursor ?? { row: 0, column: 0 };
    let row = from.row + (cursor ? down : 0);
    let column = from.column + (cursor ? right : 0);
    // Tab goes on in the next row.
    if (right && !down && column >= columns.length && row < rows.length - 1) [row, column] = [row + 1, 0];
    row = Math.min(rows.length - 1, Math.max(0, row));
    column = Math.min(columns.length - 1, Math.max(0, column));
    onCursor({ row, column });
    if (!extend) anchor.current = row;
    onSelect(extend ? range(anchor.current, row) : [row]);
  };
  const copy = () => {
    const one = selected.length <= 1 && cursor ? (rows[cursor.row]?.cells[cursor.column] ?? "") : null;
    void navigator.clipboard.writeText(one ?? asTable(selected.map((i) => rows[i].cells)));
  };
  const key = (e: React.KeyboardEvent) => {
    if (e.target !== box.current) return;
    const page = Math.max(1, Math.floor((box.current.clientHeight - 28) / 27) - 1);
    const moves: Record<string, [number, number]> = {
      ArrowDown: [1, 0], ArrowUp: [-1, 0], ArrowRight: [0, 1], ArrowLeft: [0, -1],
      PageDown: [page, 0], PageUp: [-page, 0], Home: [0, -columns.length], End: [0, columns.length - 1 - (cursor?.column ?? 0)],
    };
    const native = e.nativeEvent;
    const plain = !modKey(native) && !e.altKey && !e.ctrlKey && !e.metaKey;
    if (moves[e.key] && plain) step(...moves[e.key], e.shiftKey);
    else if (matches(native, "⌘C")) {
      // Text marked with the mouse is what the user means then.
      if (window.getSelection()?.toString()) return;
      copy();
    } else if (matches(native, "⌘A")) onSelect(range(0, Math.max(0, rows.length - 1)).filter((i) => rows[i]));
    else if (e.key === "Tab" && cursor && plain && !(e.shiftKey && cursor.row === 0 && cursor.column === 0)) step(0, e.shiftKey ? -1 : 1);
    else if (e.key === " " && onInspect && plain) onInspect();
    else if ((e.key === "Enter" || e.key === "F2") && cursor && plain) edit(cursor);
    else if ((e.key === "Backspace" || e.key === "Delete") && onRemove && plain) onRemove();
    else if (e.key === "Escape" && (selected.length || cursor)) {
      onSelect([]);
      onCursor(null);
    } else if (cursor && plain && (e.key.length === 1 || composing(native))) {
      // Not prevented: the character goes into the box that just opened.
      return edit(cursor, "");
    } else return;
    e.preventDefault();
    e.stopPropagation();
  };
  const press = (e: React.MouseEvent, cell: Cell) => {
    if (e.button !== 0) return;
    if (e.shiftKey) {
      e.preventDefault();
      onSelect(range(anchor.current, cell.row));
    } else {
      anchor.current = cell.row;
      onSelect(modKey(e.nativeEvent) ? (picked.has(cell.row) ? selected.filter((i) => i !== cell.row) : [...selected, cell.row].sort((a, b) => a - b)) : [cell.row]);
    }
    onCursor(cell);
    box.current?.focus({ preventScroll: true });
  };
  const at = (e: React.MouseEvent): Cell | null => {
    const td = (e.target as Element).closest("td");
    const row = Number(td?.parentElement?.dataset.row ?? NaN);
    if (!td || Number.isNaN(row)) return null;
    return { row, column: Math.min(columns.length - 1, Math.max(0, td.cellIndex - 1)) };
  };
  const latest = useRef({ onOpen, onFollow, finish });
  latest.current = { onOpen, onFollow, finish };
  const actions = useMemo<RowActions>(() => ({
    open: (cell) => latest.current.onOpen?.(cell),
    follow: (cell) => latest.current.onFollow?.(cell),
    finish: (value, move) => latest.current.finish(value, move),
  }), []);
  return (
    <div
      ref={box}
      className="db-grid"
      role="grid"
      aria-label={label}
      aria-rowcount={rows.length}
      aria-multiselectable
      tabIndex={0}
      onKeyDown={key}
      onMouseDown={(e) => {
        if ((e.target as Element).closest("button, input, th")) return;
        const cell = at(e);
        if (cell) press(e, cell);
      }}
      onDoubleClick={(e) => {
        const cell = (e.target as Element).closest("button, input") ? null : at(e);
        if (cell) edit(cell);
      }}
      onContextMenu={(e) => {
        const cell = at(e);
        if (!cell || !menu) return;
        e.preventDefault();
        const chosen = picked.has(cell.row) ? selected : [cell.row];
        if (!picked.has(cell.row)) onSelect(chosen);
        onCursor(cell);
        setContext({ x: e.clientX, y: e.clientY, entries: menu(cell, chosen) });
      }}
    >
      <table>
        <thead>
          <tr>
            <th className="db-rownum" />
            {columns.map((c, i) => {
              const on = sort?.column === c.name;
              const Arrow = sort?.down ? ArrowDown : ArrowUp;
              return (
                <th key={i} className={on ? "is-sorted" : ""} aria-sort={on ? (sort!.down ? "descending" : "ascending") : undefined}>
                  <button tabIndex={-1} disabled={!onSort} title={c.type ? `${c.name} · ${c.type}` : c.name} onClick={() => onSort?.(c.name)}>
                    {c.name}
                    {on && <Arrow size={11} strokeWidth={2.2} />}
                  </button>
                </th>
              );
            })}
            <th className="db-fill" />
          </tr>
        </thead>
        <tbody>
          {rows.map((row, i) => (
            <Row
              key={row.id}
              row={row}
              index={i}
              columns={columns}
              picked={picked.has(i)}
              cursor={cursor?.row === i ? cursor.column : -1}
              editing={editing?.row === i ? editing.column : -1}
              start={editing?.row === i ? editing.start : ""}
              openLabel={t("db.viewValue")}
              followLabel={t("db.follow")}
              actions={actions}
            />
          ))}
        </tbody>
      </table>
      {context && <ContextMenu at={context} entries={context.entries} onDismiss={() => setContext(null)} />}
    </div>
  );
}

interface RowActions { open(cell: Cell): void; follow(cell: Cell): void; finish(value: string | null, move?: number): void }

/** Drawn again only when something in it changed: a page has thousands of cells, and the cursor moves often. */
const Row = memo(function Row({ row, index, columns, picked, cursor, editing, start, openLabel, followLabel, actions }: {
  row: GridRow;
  index: number;
  columns: GridColumn[];
  picked: boolean;
  cursor: number;
  editing: number;
  start: string;
  openLabel: string;
  followLabel: string;
  actions: RowActions;
}) {
  return (
    <tr data-row={index} aria-selected={picked} className={`${picked ? "is-picked" : ""}${row.state ? ` is-${row.state}` : ""}`}>
      <td className="db-rownum">{row.number}</td>
      {row.cells.map((v, j) => {
        const c = columns[j];
        const long = v !== null && (v.length > SHOWN || row.cut?.has(j));
        const name = `${v === null ? "is-null" : ""}${c?.type && alignsRight(c.type) ? " is-number" : ""}${cursor === j ? " is-cursor" : ""}${row.changed?.has(j) ? " is-changed" : ""}`;
        return (
          <td key={j} className={name.trim() || undefined} title={v === null || editing === j ? undefined : v.slice(0, SHOWN)}>
            {editing === j ? (
              <CellBox start={start} label={c.name} finish={actions.finish} />
            ) : (
              <>
                {v === null ? "NULL" : v.slice(0, SHOWN)}
                {long && (
                  <button className="db-cell-btn" tabIndex={-1} title={openLabel} aria-label={openLabel} onClick={() => actions.open({ row: index, column: j })}>
                    <Maximize2 size={11} strokeWidth={2} />
                  </button>
                )}
                {!long && c?.refers && v !== null && (
                  <button className="db-cell-btn" tabIndex={-1} title={followLabel} aria-label={followLabel} onClick={() => actions.follow({ row: index, column: j })}>
                    <ArrowUpRight size={12} strokeWidth={2} />
                  </button>
                )}
              </>
            )}
          </td>
        );
      })}
      <td className="db-fill" />
    </tr>
  );
});

function CellBox({ start, label, finish }: { start: string; label: string; finish: RowActions["finish"] }) {
  const input = useRef<HTMLInputElement>(null);
  const done = useRef(false);
  const end = (value: string | null, move?: number) => {
    if (done.current) return;
    done.current = true;
    finish(value, move);
  };
  useLayoutEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, []);
  return (
    <input
      ref={input}
      className="db-cell-box"
      aria-label={label}
      defaultValue={start}
      spellCheck={false}
      autoComplete="off"
      onBlur={(e) => end(e.currentTarget.value)}
      onKeyDown={(e) => {
        // The table's: it saves what is in the box too.
        if (matches(e.nativeEvent, "⌘S")) return;
        e.stopPropagation();
        if (composing(e.nativeEvent)) return;
        if (e.key === "Escape") end(null);
        else if (e.key === "Enter") end(e.currentTarget.value);
        else if (e.key === "Tab") end(e.currentTarget.value, e.shiftKey ? -1 : 1);
        else return;
        e.preventDefault();
      }}
    />
  );
}
