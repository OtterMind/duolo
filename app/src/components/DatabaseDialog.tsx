import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Database, FileSearch, Plus, X } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { errorMessage, useT } from "../i18n";
import {
  databaseApi as db,
  type DatabaseConnection,
  type DatabaseResult,
  type DatabaseOperation,
  type DatabaseAccess,
  type DatabaseDriver,
  type DatabaseRecord,
  type Project,
} from "../lib/api";
import { useModalFocus } from "../lib/modal";

type Entry = [DatabaseConnection, DatabaseAccess];

export function DatabaseDialog({
  project,
  initialTask,
  onDone,
}: {
  project: Project;
  initialTask: number | null;
  onDone(): void;
}) {
  const t = useT();
  const close = useRef<HTMLButtonElement>(null);
  useModalFocus(close);
  const [task, setTask] = useState(initialTask);
  const [drivers, setDrivers] = useState<DatabaseDriver[]>([]);
  const [loaded, setLoaded] = useState<{ task: number | null; revision: number } | null>(null);
  const [entries, setEntries] = useState<Entry[]>([]);
  const [selected, setSelected] = useState("");
  const [revision, refresh] = useState(0);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    db.list(project.id, task).then(
      (list) => {
        if (!live) return;
        setEntries(list);
        setLoaded({ task, revision });
        setSelected((id) => (list.some(([c]) => c.id === id) ? id : (list[0]?.[0].id ?? "")));
      },
      (e) => {
        if (live) setError(errorMessage(t, e));
      },
    );
    return () => {
      live = false;
    };
  }, [project.id, task, revision, t]);
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopImmediatePropagation();
        onDone();
      }
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [onDone]);
  useEffect(() => {
    let live = true;
    db.drivers().then(
      (value) => {
        if (live) setDrivers(value);
      },
      (e) => {
        if (live) setError(errorMessage(t, e));
      },
    );
    return () => {
      live = false;
    };
  }, [t]);
  const entry = entries.find(([c]) => c.id === selected);
  return createPortal(
    <div className="scrim">
      <section role="dialog" aria-modal="true" aria-labelledby="database-title" className="dialog db-dialog">
        <header>
          <Database size={18} />
          <h2 id="database-title">{t("db.title")}</h2>
          <span>{project.name}</span>
          <button
            className="icon-btn"
            ref={close}
            onClick={onDone}
            aria-label={t("common.collapse")}
            title={t("common.collapse")}
          >
            <X size={16} />
          </button>
        </header>
        <div className="db-layout">
          <nav aria-label={t("db.connections")}>
            <button className="db-new" onClick={() => setAdding(true)}>
              <Plus size={14} />
              {t("db.add")}
            </button>
            {entries.map(([c]) => (
              <button
                key={c.id}
                className={!adding && selected === c.id ? "selected" : ""}
                onClick={() => {
                  setAdding(false);
                  setSelected(c.id);
                }}
              >
                <strong>{c.name}</strong>
                <small>{drivers.find((driver) => driver.kind === c.target.kind)?.name}</small>
              </button>
            ))}
          </nav>
          <main>
            {error && <p role="alert">{error}</p>}
            {!loaded || !drivers.length ? (
              !error && <small>{t("common.pleaseWait")}</small>
            ) : adding || !entry ? (
              <Connect
                drivers={drivers}
                key={project.id}
                project={project.id}
                onSaved={(id) => {
                  setSelected(id);
                  setAdding(false);
                  refresh((v) => v + 1);
                }}
              />
            ) : (
              <Workbench
                key={entry[0].id}
                project={project}
                entry={entry}
                grantsReady={loaded.task === task && loaded.revision === revision}
                task={task}
                setTask={setTask}
                refresh={() => refresh((v) => v + 1)}
              />
            )}
          </main>
        </div>
      </section>
    </div>,
    document.body,
  );
}

function Connect({
  project,
  drivers,
  onSaved,
}: {
  project: string;
  drivers: DatabaseDriver[];
  onSaved(id: string): void;
}) {
  const t = useT();
  const [kind, setKind] = useState(drivers[0].kind);
  const [name, setName] = useState("");
  const [host, setHost] = useState("localhost");
  const [port, setPort] = useState(String(drivers[0].defaultPort ?? ""));
  const [database, setDatabase] = useState("");
  const [user, setUser] = useState("");
  const [password, setPassword] = useState("");
  const [path, setPath] = useState("");
  const [tls, setTls] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const pick = async () => {
    try {
      const file = await open({ directory: false, multiple: false });
      if (file) setPath(file);
    } catch (e) {
      setError(errorMessage(t, e));
    }
  };
  return (
    <form
      className="db-form"
      onSubmit={async (e) => {
        e.preventDefault();
        setBusy(true);
        setError("");
        try {
          const target =
            kind === "sqlite"
              ? { kind: "sqlite" as const, path }
              : { kind, host, port: Number(port), database, user, tls };
          onSaved(await db.add(project, name, target, kind === "sqlite" ? "" : password));
        } catch (err) {
          setError(errorMessage(t, err));
        } finally {
          setBusy(false);
        }
      }}
    >
      <h3>{t("db.add")}</h3>
      <label>
        {t("db.driver")}
        <select
          value={kind}
          onChange={(e) => {
            const driver = drivers.find((d) => d.kind === e.target.value);
            if (driver) {
              setKind(driver.kind);
              setPort(String(driver.defaultPort ?? ""));
            }
          }}
        >
          {drivers.map((driver) => (
            <option key={driver.kind} value={driver.kind}>
              {driver.name}
            </option>
          ))}
        </select>
      </label>
      <label>
        {t("automation.name")}
        <input required value={name} onChange={(e) => setName(e.target.value)} />
      </label>
      {kind === "sqlite" ? (
        <label>
          {t("db.file")}
          <span className="db-line">
            <input required value={path} onChange={(e) => setPath(e.target.value)} />
            <button type="button" onClick={pick} title={t("db.file")} aria-label={t("db.file")}>
              <FileSearch size={16} />
            </button>
          </span>
        </label>
      ) : (
        <>
          <label>
            {t("db.host")}
            <input required value={host} onChange={(e) => setHost(e.target.value)} />
          </label>
          <label>
            {t("db.port")}
            <input
              required
              type="number"
              min="1"
              max="65535"
              value={port}
              onChange={(e) => setPort(e.target.value)}
            />
          </label>
          <label>
            {t("db.database")}
            <input required value={database} onChange={(e) => setDatabase(e.target.value)} />
          </label>
          <label>
            {t("db.user")}
            <input required value={user} onChange={(e) => setUser(e.target.value)} />
          </label>
          <label>
            {t("db.password")}
            <input
              type="password"
              autoComplete="new-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </label>
          <label className="db-check">
            <input type="checkbox" checked={tls} onChange={(e) => setTls(e.target.checked)} /> TLS
          </label>
        </>
      )}
      <button type="submit" disabled={busy}>
        {busy ? t("common.pleaseWait") : t("db.connect")}
      </button>
      {error && <p role="alert">{error}</p>}
    </form>
  );
}

function Workbench({
  project,
  entry: [c, access],
  grantsReady,
  task,
  setTask,
  refresh,
}: {
  project: Project;
  entry: Entry;
  grantsReady: boolean;
  task: number | null;
  setTask(id: number | null): void;
  refresh(): void;
}) {
  const t = useT();
  const [sql, setSql] = useState("");
  const [result, setResult] = useState<DatabaseResult | null>(null);
  const [tables, setTables] = useState<DatabaseResult | null>(null);
  const [history, setHistory] = useState<DatabaseRecord[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [removing, setRemoving] = useState(false);
  const perform = async (fn: () => Promise<void>) => {
    setBusy(true);
    setError("");
    try {
      await fn();
    } catch (e) {
      setError(errorMessage(t, e));
    } finally {
      setBusy(false);
    }
  };
  const run = (op: DatabaseOperation) =>
    perform(async () => {
      const data = await db.run(project.id, c.id, op);
      setHistory(null);
      setResult(data);
      if (op.action === "schema" && !op.table) setTables(data);
    });
  return (
    <div className="db-work">
      <div className="db-line">
        <h3>{c.name}</h3>
        <button disabled={busy} onClick={() => setRemoving(!removing)}>
          {t("project.removeAction")}
        </button>
      </div>
      {removing && (
        <div className="db-line">
          <span>{t("db.removeNote")}</span>
          <button
            disabled={busy}
            onClick={() =>
              perform(async () => {
                await db.remove(project.id, c.id);
                refresh();
              })
            }
          >
            {t("project.removeAction")}
          </button>
          <button onClick={() => setRemoving(false)}>{t("common.cancel")}</button>
        </div>
      )}
      <small className="selectable">
        {c.target.kind === "sqlite"
          ? c.target.path
          : `${c.target.user}@${c.target.host}:${c.target.port}/${c.target.database}`}
      </small>
      <div className="db-line">
        <label>
          {t("db.task")}{" "}
          <select value={task ?? ""} disabled={busy} onChange={(e) => setTask(Number(e.target.value) || null)}>
            <option value="">—</option>
            {project.tasks.map((v) => (
              <option key={v.id} value={v.id}>
                #{v.id} {v.title}
              </option>
            ))}
          </select>
        </label>
        {task !== null && (
          <select
            aria-label={t("db.task")}
            value={grantsReady ? (access ?? "") : ""}
            disabled={busy || !grantsReady}
            onChange={(e) => {
              const next = (e.target.value || null) as DatabaseAccess;
              void perform(async () => {
                await db.grant(project.id, task, c.id, next);
                refresh();
              });
            }}
          >
            <option value="">{t("db.noAccess")}</option>
            <option value="read">{t("db.read")}</option>
            <option value="write">{t("db.write")}</option>
          </select>
        )}
      </div>
      <div className="db-line">
        <button disabled={busy} onClick={() => run({ action: "schema" })}>
          {t("db.schema")}
        </button>
        {tables && (
          <select
            aria-label={t("db.schema")}
            value=""
            disabled={busy}
            onChange={(e) => {
              const row = tables.rows[Number(e.target.value)];
              if (row) void run({ action: "schema", schema: row[0]!, table: row[1]! });
            }}
          >
            <option value="" disabled>
              {t("db.table")}
            </option>
            {tables.rows.map((r, i) => (
              <option key={i} value={i}>
                {r[0]}.{r[1]}
              </option>
            ))}
          </select>
        )}
        <button
          disabled={busy}
          onClick={() => perform(async () => setHistory(await db.history(project.id, c.id)))}
        >
          {t("db.history")}
        </button>
      </div>
      <textarea
        aria-label="SQL"
        className="db-sql"
        spellCheck={false}
        placeholder="SELECT …"
        value={sql}
        onChange={(e) => setSql(e.target.value)}
      />
      <div className="db-line">
        <button disabled={busy || !sql.trim()} onClick={() => run({ action: "query", sql })}>
          {t("db.query")}
        </button>
        <button disabled={busy || !sql.trim()} onClick={() => run({ action: "execute", sql })}>
          {t("db.execute")}
        </button>
        {busy && <small>{t("common.pleaseWait")}</small>}
      </div>
      {error && <p role="alert">{error}</p>}
      {history ? (
        <div className="db-grid">
          {history.length === 0 && <small>0</small>}
          {history.map((h, i) => (
            <div key={i} className="db-record">
              <small>
                {new Date(h.time * 1000).toLocaleTimeString()} · {h.task ? `#${h.task}` : "Duolo"} ·{" "}
                {h.success ? "✓" : "×"}
              </small>
              <code>{h.sql || t("db.schema")}</code>
            </div>
          ))}
        </div>
      ) : (
        result && (
          <>
            <small>
              {t("db.result", { count: result.rows.length, ms: result.elapsedMs })}
              {result.affected !== null && ` · ${t("db.affected", { count: result.affected })}`}
              {result.truncated && ` · ${t("db.limited")}`}
            </small>
            <div className="db-grid selectable">
              <table>
                <thead>
                  <tr>
                    {result.columns.map((v, i) => (
                      <th key={i}>{v}</th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {result.rows.map((r, i) => (
                    <tr key={i}>
                      {r.map((v, j) => (
                        <td key={j}>{v === null ? <em>NULL</em> : v}</td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        )
      )}
    </div>
  );
}
