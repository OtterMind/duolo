import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Check, ChevronsUpDown, Database, History, Plus, Search, Settings2, Sparkles, SquareTerminal, Star, Table2, X } from "lucide-react";
import { errorMessage, useT } from "../../i18n";
import { composing } from "../../lib/platform";
import { Popover } from "../../ui";
import type { DatabaseLibraryEntry } from "./api";
import type { Catalog } from "./catalog";
import { plainSchema, type TableName } from "./sql";

export function Dot({ ok }: { ok?: boolean | null }) {
  const t = useT();
  return <span className={`db-dot${ok === true ? " is-ok" : ok === false ? " is-bad" : ""}`} title={ok === true ? t("db.statusOk") : ok === false ? t("db.statusFailed") : undefined} />;
}

/** The connection in use, what can be done with it, and what is in it: saved queries and tables. */
export function Tree({ connections, linked, connection, catalog, saved, current, onConnection, onAdd, onTable, onSql, onNew, onHistory, onSettings, onAsk }: {
  connections: DatabaseLibraryEntry[];
  /** Those of the project in view, listed first. */
  linked: string[];
  connection: DatabaseLibraryEntry | null;
  catalog: Catalog | null;
  saved: string[];
  current: TableName | null;
  onConnection(id: string): void;
  onAdd(): void;
  onTable(table: TableName, keep: boolean): void;
  onSql(sql: string): void;
  onNew(): void;
  onHistory(): void;
  onSettings(): void;
  /** Asks an agent about a table. None where no agent could be. */
  onAsk?(table: TableName, at: HTMLElement): void;
}) {
  const t = useT();
  const [choosing, setChoosing] = useState(false);
  const [searching, setSearching] = useState(false);
  const [filter, setFilter] = useState("");
  const [tables, setTables] = useState<TableName[] | null>(null);
  const [more, setMore] = useState(false);
  const [error, setError] = useState("");
  const ticket = useRef(0);
  const search = useRef<number>();
  // Enter can be waiting on the same page as the debounced search.
  const choice = useRef(0);
  const cancelSearch = () => {
    clearTimeout(search.current);
    ticket.current++;
    choice.current++;
  };
  const load = async (search: string, offset: number) => {
    if (!catalog) return;
    const mine = ++ticket.current;
    try {
      const page = await catalog.page(search, offset);
      if (mine !== ticket.current) return;
      setTables((old) => [...(offset ? (old ?? []) : []), ...page.tables]);
      setMore(page.more);
      setError("");
    } catch (e) {
      if (mine === ticket.current) setError(errorMessage(t, e));
    }
  };
  useLayoutEffect(() => {
    setTables(null);
    setMore(false);
    setError("");
    setFilter("");
    setSearching(false);
    void load("", 0);
    return cancelSearch;
  }, [catalog]);
  const again = useRef(() => {});
  again.current = () => {
    cancelSearch();
    void load(filter.trim(), 0);
  };
  useEffect(() => catalog?.watch(() => again.current()), [catalog]);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (searching) input.current?.focus();
  }, [searching]);
  const find = (text: string) => {
    cancelSearch();
    setFilter(text);
    setTables(null);
    setMore(false);
    setError("");
    search.current = window.setTimeout(() => void load(text.trim(), 0), text ? 180 : 0);
  };
  const closeSearch = () => {
    setSearching(false);
    if (filter) find("");
  };
  /** Enter opens the first match, also before the list caught up with what was typed. */
  const openFirst = async () => {
    const mine = ++choice.current;
    const found = await catalog?.page(filter.trim(), 0).catch(() => null);
    if (mine !== choice.current) return;
    if (found?.tables[0]) onTable(found.tables[0], false);
    else if (queries[0]) onSql(queries[0]);
    else return;
    closeSearch();
  };
  const first = connections.filter((c) => linked.includes(c.id));
  const others = connections.filter((c) => !linked.includes(c.id));
  const row = (c: DatabaseLibraryEntry) => (
    <button key={c.id} className="menu-item" aria-current={c.id === connection?.id} onClick={() => { setChoosing(false); onConnection(c.id); }}>
      <Dot ok={c.ok} />
      <span className="ellipsis">{c.name}</span>
      <span className="meta">{c.target.kind}</span>
      {c.id === connection?.id && <Check size={13} />}
    </button>
  );
  const needle = filter.trim().toLowerCase();
  const queries = saved.filter((sql) => sql.toLowerCase().includes(needle));
  const tool = (label: "db.filterTables" | "db.newQuery" | "db.history" | "db.settings", Icon: typeof Search, run: () => void) => (
    <button className="side-tool" disabled={!connection} title={t(label)} aria-label={t(label)} onClick={run}><Icon size={16} strokeWidth={1.75} /></button>
  );
  return (
    <nav className="db-tree" aria-label={t("db.connections")}>
      <div className="db-anchor">
        <button className="db-switch page-top" aria-haspopup="menu" aria-expanded={choosing} title={t("db.connections")} onClick={() => setChoosing(!choosing)}>
          {connection ? <Dot ok={connection.ok} /> : <Database size={13} />}
          <span className="ellipsis grow">{connection?.name ?? t("db.connections")}</span>
          <ChevronsUpDown size={13} />
        </button>
        {choosing && (
          <Popover onClose={() => setChoosing(false)}>
            <div className="menu-list">
              {first.map(row)}
              {first.length > 0 && others.length > 0 && <div className="menu-title">{t("db.otherConnections")}</div>}
              {others.map(row)}
            </div>
            <div className="menu-sep" />
            <button className="menu-item" onClick={() => { setChoosing(false); onAdd(); }}>
              <Plus size={13} />
              {t("db.add")}
            </button>
          </Popover>
        )}
      </div>
      <div className="db-side-tools">
        {searching ? (
          <label className="search-box">
            <Search size={14} strokeWidth={1.75} />
            <input
              ref={input}
              value={filter}
              placeholder={t("db.filterTables")}
              aria-label={t("db.filterTables")}
              spellCheck={false}
              onChange={(e) => find(e.target.value)}
              onBlur={(e) => {
                choice.current++;
                if (!e.currentTarget.value) setSearching(false);
              }}
              onKeyDown={(e) => {
                if (composing(e.nativeEvent)) return;
                if (e.key === "Escape") {
                  e.stopPropagation();
                  closeSearch();
                } else if (e.key === "Enter" && needle) {
                  e.preventDefault();
                  void openFirst();
                }
              }}
            />
            <button type="button" className="icon-btn search-close" title={t("history.clear")} aria-label={t("history.clear")} onMouseDown={(e) => e.preventDefault()} onClick={closeSearch}><X size={13} /></button>
          </label>
        ) : (
          <>
            {tool("db.filterTables", Search, () => setSearching(true))}
            {tool("db.newQuery", SquareTerminal, onNew)}
            {tool("db.history", History, onHistory)}
            {tool("db.settings", Settings2, onSettings)}
          </>
        )}
      </div>
      <div className="db-list">
        {queries.length > 0 && <div className="db-cap">{t("db.savedQueries")}</div>}
        {queries.map((sql) => (
          <div key={sql} className="db-item">
            <button title={sql} onClick={() => {
              // A saved query is available even while Enter is still waiting for the first matching table.
              choice.current++;
              onSql(sql);
            }}>
              <Star size={13} strokeWidth={1.75} />
              <span className="ellipsis">{sql.replace(/\s+/g, " ")}</span>
            </button>
          </div>
        ))}
        {connection && !(needle && tables && !tables.length) && <div className="db-cap">{t("db.tables")}</div>}
        {needle && tables?.length === 0 && !queries.length && <small className="db-hint">{t("db.noTables")}</small>}
        {error && <p role="alert" className="db-hint is-bad">{error}</p>}
        {connection && !tables && !error && <small className="db-hint">{t("common.pleaseWait")}</small>}
        {tables?.map((table) => {
          const on = current?.table === table.table && current.schema === table.schema;
          return (
            <div key={JSON.stringify([table.schema, table.table])} className={`db-item is-table${on ? " is-on" : ""}`}>
              <button title={table.table} aria-current={on} onClick={() => onTable(table, false)} onDoubleClick={() => onTable(table, true)}>
                <Table2 size={13} strokeWidth={1.75} />
                <span className="ellipsis">
                  {!plainSchema(table.schema, connection?.target) && <span className="dim">{table.schema}.</span>}
                  {table.table}
                </span>
              </button>
              {onAsk && (
                <button className="icon-btn" title={t("db.askAgent")} aria-label={t("db.askAgent")} onClick={(e) => onAsk(table, e.currentTarget)}>
                  <Sparkles size={12} />
                </button>
              )}
            </div>
          );
        })}
        {more && <button className="link-btn db-more" onClick={() => void load(filter.trim(), tables?.length ?? 0)}>{t("common.more")}</button>}
      </div>
    </nav>
  );
}
