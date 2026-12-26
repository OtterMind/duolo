import { useEffect, useMemo, useState } from "react";
import { AtSign, Database, RefreshCw, Settings2, X } from "lucide-react";
import { errorMessage, useT, type Translate } from "../../i18n";
import type { ContextChoice, PluginTaskProps } from "../../ui";
import { databaseApi, targetAddress, type DatabaseAccess, type DatabaseActivity } from "./api";
import { Db, LEVELS, QueryPane } from "./DatabaseDialog";
import { connectionRef, SOURCE, time, resultRef, version, clip, type Report } from "./analysis";
import { useDatabaseActivity } from "./useDatabaseActivity";
import { useReports } from "./useReports";
import { ApprovalCard } from "./ApprovalCard";
import { Analysis, Saved } from "./ResultPanel";

type Tab = "report" | "tables" | "sql";
type Item = DatabaseActivity["records"][number];
const name = (t: Translate, level: DatabaseAccess) => t(LEVELS.find(([v]) => v === level)![1]);

/** The record a result belongs to, whichever of its pages is shown. */
const recordOf = (report?: Report) => report?.record ?? report?.id;

export function DatabaseTask(props: PluginTaskProps) {
  const { ctx, project, task, open, onSource, onManage, onClose, onReference } = props;
  const t = useT();
  const db = useMemo(() => databaseApi(ctx), [ctx]);
  const [connection, setConnection] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [schemaVersion, setSchemaVersion] = useState(0);
  const [tab, setTab] = useState<Tab>("report");
  const { selectRows, pruneSelections, reports, setReports, editors, setEditors, loading, pane, load, show, invalidate } =
    useReports(db, project, task, setError);
  const { entries, listError, activity, setActivity, refresh, targets } = useDatabaseActivity(db, props, invalidate, setError);
  const { pending, records } = activity;
  useEffect(() => pruneSelections(records), [pruneSelections, records]);
  const [c, level] = entries.find(([v]) => v.id === connection) ?? entries[0] ?? [];
  const id = c?.id;
  const address = c && targetAddress(c.target);
  const duplicateName = c && entries.some(([other]) => other.id !== id && other.name === c.name);
  const report = reports[id];
  const latest = records.find((item) => item.available);
  const pendingId = pending?.connection ?? id;
  const target = entries.find(([v]) => v.id === pendingId);

  const latestName = entries.find(([entry]) => entry.id === latest?.connection)?.[0].name;
  useEffect(() => {
    if (!open || listError || !id || report || tab !== "report") return;
    const item = records.find((r) => r.connection === id && r.available);
    if (item) void show(item);
  }, [open, listError, records, id, report, tab, show]);

  useEffect(() => {
    if (!open || entries.some(([v]) => v.id === connection)) return;
    const start = pending?.connection ?? latest?.connection ?? id;
    if (start) setConnection(start);
  }, [open, entries, connection, pending, latest, id]);

  useEffect(() => {
    const resources = { source: SOURCE, versions: entries.map(([c]) => version(c)) };
    if (listError) return onSource({ ...resources, unavailable: listError, activity: t("setup.retry") });
    if (!entries.length) return onSource(null);
    const choices: ContextChoice[] = [];
    for (const [conn, access] of entries) {
      const ref = connectionRef(conn);
      choices.push({ ...ref, label: `${conn.name} · ${conn.target.kind} · ${name(t, access)}` });
      const page = async (search: string, offset = 0): Promise<ContextChoice[]> => {
        const result = await db.run(conn.id, { action: "schema", search, offset });
        const items: ContextChoice[] = result.rows.map(([schema, table]) =>
          connectionRef(conn, { schema: schema ?? "", table: table ?? "" }),
        );
        if (result.truncated && result.rows.length)
          items.push({
            label: t("common.more"),
            load: () => page(search, offset + result.rows.length),
            search: (term) => page(term),
            more: true,
          });
        return items;
      };
      choices.push({
        label: `${conn.name} · ${t("db.tabSchema")}`,
        load: () => page(""),
        search: (term) => page(term),
      });
      const current = reports[conn.id];
      if (current) choices.push(resultRef(t, conn, current));
      for (const item of records
        .filter((r) => r.connection === conn.id && r.available && r.record.id !== recordOf(current))
        .slice(0, 5)) {
        choices.push({
          label: `${conn.name} · ${time(item.record.time)} · ${item.record.sql.slice(0, 60)}`,
          load: async () => [resultRef(t, conn, await load(item))],
        });
      }
    }
    onSource({
      ...resources,
      suggestions: choices,
      activity: pending
        ? t("status.needs_input")
        : records[0]?.available && latestName
          ? [latestName, t("db.result", { count: records[0].rows ?? 0, ms: records[0].elapsedMs ?? 0 })].join(" · ")
          : records.length
            ? t("db.activity", { n: records.length })
            : undefined,
      attention: !!pending,
      choices: async () => choices,
    });
  }, [entries, listError, db, project, pending, records, reports, load, onSource, latestName, t]);

  const work = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError("");
    try {
      await fn();
    } catch (e) {
      setError(errorMessage(t, e));
    } finally {
      refresh();
      setBusy(false);
    }
  };
  const resolve = (decision: "read" | "once" | "deny") => {
    if (!pending || !target) return;
    void work(async () => {
      const output = await db.resolve(project, task, target[0], pending.id, decision);
      if (targets.current.get(target[0].id) !== JSON.stringify(target[0].target)) return;
      setActivity((old) => (old.pending?.id === pending.id ? { ...old, pending: null } : old));
      if ("columns" in output && pending.operation) {
        ++loading.current;
        const operation = pending.operation;
        setConnection(target[0].id);
        setTab("report");
        setReports((old) => ({
          ...old,
          [target[0].id]: {
            id: pending.id,
            time: Date.now() / 1000,
            sql: operation.sql ?? "",
            result: output,
            reusable: operation.action === "query" && operation.paramsText === "[]",
            parameterized: operation.paramsText !== "[]",
          },
        }));
        pane.current?.scrollTo(0, 0);
      }
    });
  };
  const edit = (sql: string) => {
    setEditors((old) => ({ ...old, [id]: sql }));
    setTab("sql");
  };
  const currentItems = records.filter((r) => r.connection === id);
  const select = (item: Item) => {
    if (item.available) void show(item);
    else if (item.record.action === "schema") setTab("tables");
    else if (item.record.complete && !item.record.parameterized) edit(item.record.sql);
  };

  if (!open) return null;
  return (
    <Db.Provider value={db}>
      <div className="db-dock db-dialog">
        <div className="db-head">
          <Database size={15} />
          <select
            className="grow"
            aria-label={t("db.connections")}
            title={address}
            disabled={busy || !!listError}
            value={id ?? ""}
            onChange={(e) => {
              loading.current++;
              setConnection(e.target.value);
              setError("");
            }}
          >
            {entries.map(([conn, a]) => (
              <option key={conn.id} value={conn.id}>
                {conn.name} · {conn.target.kind} · {targetAddress(conn.target)}
                {conn.id !== id && " · " + name(t, a)}
              </option>
            ))}
          </select>
          {c && (
            <select
              title={t("db.tabAccess") + " · " + address}
              aria-label={t("db.tabAccess") + " · " + address}
              disabled={busy || !!listError}
              value={level ?? ""}
              onChange={(e) => {
                const value = (e.target.value || null) as DatabaseAccess;
                void work(() =>
                  db.grant(project, task, id, value, value && pending && !pending.connection ? pending.id : undefined),
                );
              }}
            >
              {LEVELS.map(([value, label]) => (
                <option key={label} value={value ?? ""}>
                  {t(label)}
                </option>
              ))}
            </select>
          )}
          <button className="icon-btn" title={t("db.connections")} onClick={onManage}>
            <Settings2 size={15} />
          </button>
          <button className="icon-btn" title={t("common.collapse")} onClick={onClose}>
            <X size={15} />
          </button>
        </div>
        {duplicateName && <small className="db-target selectable">{address}</small>}
        {listError && (
          <div className="db-error" role="alert">
            {listError}
            <button className="btn small" onClick={refresh}>
              {t("setup.retry")}
            </button>
          </div>
        )}
        {!listError && error && (
          <div className="db-error" role="alert">
            {error}
          </div>
        )}
        {!listError && pending && target && <ApprovalCard pending={pending} target={target} busy={busy} resolve={resolve} />}
        {!listError && c && (
          <>
            <div className="db-tabs">
              {(["report", "tables", "sql"] as const).map((v) => (
                <button key={v} className={tab === v ? "is-on" : ""} onClick={() => setTab(v)}>
                  {v === "report" ? t("db.analysis") : v === "tables" ? t("db.tabSchema") : "SQL"}
                </button>
              ))}
              <span className="grow" />
              <button title={t("context.add")} onClick={() => onReference(connectionRef(c))}>
                <AtSign size={14} />
              </button>
              <button
                title={t("changes.refresh")}
                onClick={() => {
                  setError("");
                  refresh();
                  if (tab === "tables") setSchemaVersion((v) => v + 1);
                }}
              >
                <RefreshCw size={14} />
              </button>
            </div>
            {latest && latestName && latest.record.id !== recordOf(report) && (
              <button
                className="db-latest"
                onClick={() => {
                  setTab("report");
                  setConnection(latest.connection);
                  void show(latest);
                }}
              >
                <span className="ellipsis">
                  {latestName} · {time(latest.record.time)} ·{" "}
                  {t("db.result", { count: latest.rows ?? 0, ms: latest.elapsedMs ?? 0 })}
                </span>
                <span>↗</span>
              </button>
            )}
            <QueryPane
              key={JSON.stringify([id, c.target, schemaVersion])}
              connection={c}
              active={tab !== "report"}
              sql={editors[id] ?? ""}
              setSql={(sql) => setEditors((old) => ({ ...old, [id]: sql }))}
              dock={{
                tables: tab === "tables",
                editor: () => setTab("sql"),
                reference: (table) => onReference(connectionRef(c, table)),
                error: (sql, message) =>
                  onReference({
                    source: SOURCE,
                    version: version(c),
                    kind: "error",
                    presentation: "code",
                    alias: "sql:" + c.name,
                    label: c.name + " · SQL",
                    data: {
                      connection: id,
                      sql: clip(sql, 2048),
                      error: clip(message, 1000),
                      truncated: sql.length > 2048 || message.length > 1000,
                    },
                  }),
                result: (sql, result, reveal) => {
                  if (targets.current.get(id) !== JSON.stringify(c.target)) return;
                  ++loading.current;
                  const now = Date.now();
                  setReports((old) => ({
                    ...old,
                    [id]: { id: crypto.randomUUID(), time: now / 1000, sql, result, reusable: true },
                  }));
                  if (reveal) setTab("report");
                },
              }}
            />
            {tab === "report" && (
              <div className="db-pane" ref={pane}>
                {report && (
                  <Analysis
                    key={id + report.id}
                    report={report}
                    setSelected={(selected) => selectRows(id, report, selected)}
                    connection={c}
                    edit={edit}
                    onPage={(result, starts) => {
                      if (targets.current.get(id) !== JSON.stringify(c.target)) return;
                      ++loading.current;
                      setReports((old) =>
                        old[id]?.id === report.id
                          ? { ...old, [id]: { ...report, record: recordOf(report), id: crypto.randomUUID(), time: Date.now() / 1000, selected: undefined, result, starts } }
                          : old,
                      );
                    }}
                    {...props}
                  />
                )}
                {!report && !pending && <p className="db-note">{t("db.aiNote")}</p>}
                <Saved key={id} {...props} connection={c} edit={edit} report={report} />
                <div className="db-actions">
                  <strong>{t("db.history")}</strong>
                  <small className="dim">#{task}</small>
                </div>
                {!currentItems.length && <small className="db-hint">{t("db.agentEmpty")}</small>}
                {currentItems.map((item) => (
                  <button
                    className="db-record"
                    key={item.record.id}
                    disabled={(!item.record.complete || item.record.parameterized) && !item.available}
                    onClick={() => select(item)}
                  >
                    <span className="db-record-meta">
                      <span className={item.record.success ? "ok" : "bad"}>{item.record.success ? "✓" : "×"}</span>
                      {time(item.record.time)} ·{" "}
                      {item.record.action === "schema"
                        ? t("db.tabSchema")
                        : item.record.action === "execute"
                          ? t("db.executeWrite")
                          : t("db.tabQuery")}
                      {item.available && " · " + t("db.result", { count: item.rows ?? 0, ms: item.elapsedMs ?? 0 })}
                      {item.record.parameterized && " · " + t("db.parametersOmitted")}
                      {!item.record.complete && " · " + t("db.limited")}
                    </span>
                    <code>{item.record.sql}</code>
                  </button>
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </Db.Provider>
  );
}
