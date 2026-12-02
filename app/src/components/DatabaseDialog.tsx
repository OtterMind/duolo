import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Database, Eye, EyeOff, FileSearch, Plus, X } from "lucide-react";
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
  type DatabaseFound,
  type DatabaseTarget,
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
            <button className={`db-new${adding || !entries.length ? " selected" : ""}`} onClick={() => setAdding(true)}>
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
                project={project}
                onCancel={entries.length > 0 ? () => setAdding(false) : null}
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

type Kind = DatabaseDriver["kind"];

/** 连接表单里的各项；从连接地址拆出来的也是这些。 */
interface Fields {
  kind: Kind;
  host: string;
  port: string;
  database: string;
  user: string;
  password: string;
  path: string;
  tls: boolean;
}

const SCHEMES: Record<string, Kind> = {
  postgres: "postgres",
  postgresql: "postgres",
  mysql: "mysql",
  mariadb: "mariadb",
  sqlite: "sqlite",
};

const isLocal = (host: string) => ["localhost", "127.0.0.1", "::1", "[::1]", ""].includes(host.trim().toLowerCase());

/** 把 `postgres://用户:密码@主机:端口/库名?sslmode=disable` 这样的地址拆成表单的各项；认不出时为 null。SQLite 的相对路径按项目目录算。 */
export function parseDatabaseUrl(text: string, root: string, drivers: DatabaseDriver[]): Partial<Fields> | null {
  const url = text.trim();
  const scheme = /^([a-z]+):/i.exec(url)?.[1]?.toLowerCase();
  const kind = scheme ? SCHEMES[scheme] : undefined;
  if (!kind) return null;
  if (kind === "sqlite") {
    let path = decodeURIComponent(url.replace(/^sqlite:(\/\/)?/i, "").replace(/\?.*$/, ""));
    if (!path) return null;
    if (!/^([/\\]|[a-z]:)/i.test(path)) path = `${root.replace(/[/\\]$/, "")}/${path.replace(/^\.[/\\]/, "")}`;
    return { kind, path };
  }
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  const host = parsed.hostname.replace(/^\[(.*)\]$/, "$1");
  if (!host) return null;
  const query = parsed.searchParams;
  const ssl = (query.get("sslmode") ?? query.get("ssl-mode") ?? query.get("ssl") ?? "").toLowerCase();
  const tls = ["disable", "disabled", "false", "0", "off"].includes(ssl) ? false : ssl ? true : !isLocal(host);
  return {
    kind,
    host,
    port: parsed.port || String(drivers.find((d) => d.kind === kind)?.defaultPort ?? ""),
    database: decodeURIComponent(parsed.pathname.replace(/^\//, "")),
    user: decodeURIComponent(parsed.username),
    password: decodeURIComponent(parsed.password),
    tls,
  };
}

/** 去掉地址里的密码再显示。 */
const withoutPassword = (url: string) => url.replace(/(\/\/[^:/@]+):[^@]*@/, "$1:••••@");

function Connect({
  project,
  drivers,
  onSaved,
  onCancel,
}: {
  project: Project;
  drivers: DatabaseDriver[];
  onSaved(id: string): void;
  /** 已经有连接时可以取消，回到之前看的连接。 */
  onCancel: (() => void) | null;
}) {
  const t = useT();
  const [fields, setFields] = useState<Fields>(() => ({
    kind: drivers[0].kind,
    host: "localhost",
    port: String(drivers[0].defaultPort ?? ""),
    database: "",
    user: "",
    password: "",
    path: "",
    tls: false,
  }));
  /** 自己动过 TLS 开关后，改主机不再自动切换。 */
  const [tlsTouched, setTlsTouched] = useState(false);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [urlBad, setUrlBad] = useState(false);
  const [found, setFound] = useState<DatabaseFound[]>([]);
  const [showPassword, setShowPassword] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const first = useRef<HTMLInputElement>(null);
  const set = (patch: Partial<Fields>) => setFields((f) => ({ ...f, ...patch }));
  const sqlite = fields.kind === "sqlite";

  useEffect(() => {
    first.current?.focus();
    let live = true;
    db.detect(project.id).then(
      (list) => live && setFound(list),
      () => {}, // 找不到就不列，照样手填。
    );
    return () => {
      live = false;
    };
  }, [project.id]);

  const fill = (text: string) => {
    const parsed = parseDatabaseUrl(text, project.root, drivers);
    setUrlBad(!!text.trim() && !parsed);
    if (!parsed) return;
    setFields((f) => ({ ...f, ...parsed }));
    setTlsTouched(false);
    setError("");
  };
  const chooseKind = (kind: Kind) => {
    const driver = drivers.find((d) => d.kind === kind);
    if (!driver || kind === fields.kind) return;
    set({ kind, port: String(driver.defaultPort ?? "") });
    setError("");
  };
  const pick = async () => {
    try {
      const file = await open({
        directory: false,
        multiple: false,
        defaultPath: project.root,
        filters: [{ name: t("db.file"), extensions: ["db", "sqlite", "sqlite3", "db3"] }, { name: "*", extensions: ["*"] }],
      });
      if (file) set({ path: file });
    } catch (e) {
      setError(errorMessage(t, e));
    }
  };
  /** 名字空着时用的：库名或文件名，和后端一样。 */
  const autoName = sqlite
    ? (fields.path.split(/[/\\]/).pop() ?? "").replace(/\.[^.]+$/, "")
    : fields.database || fields.host;

  return (
    <form
      className="db-form"
      onSubmit={async (e) => {
        e.preventDefault();
        setBusy(true);
        setError("");
        try {
          const target: DatabaseTarget = sqlite
            ? { kind: "sqlite", path: fields.path.trim() }
            : {
                kind: fields.kind as Exclude<Kind, "sqlite">,
                host: fields.host.trim(),
                port: Number(fields.port),
                database: fields.database.trim(),
                user: fields.user.trim(),
                tls: fields.tls,
              };
          onSaved(await db.add(project.id, name.trim(), target, sqlite ? "" : fields.password));
        } catch (err) {
          setError(errorMessage(t, err));
        } finally {
          setBusy(false);
        }
      }}
    >
      <h3>{t("db.add")}</h3>

      {found.length > 0 && (
        <div className="db-field">
          <span className="db-label">{t("db.found")}</span>
          <div className="db-found">
            {found.map((f) => (
              <button
                type="button"
                key={f.url}
                className="db-found-item"
                onClick={() => {
                  setUrl(f.url);
                  fill(f.url);
                }}
              >
                <code>{f.key}</code>
                <small className="ellipsis">
                  {f.file} · {withoutPassword(f.url)}
                </small>
              </button>
            ))}
          </div>
        </div>
      )}

      <label className="db-field">
        <span className="db-label">{t("db.url")}</span>
        <input
          ref={first}
          className="text-input mono"
          value={url}
          spellCheck={false}
          placeholder="postgres://user:password@localhost:5432/app"
          onChange={(e) => {
            setUrl(e.target.value);
            fill(e.target.value);
          }}
        />
        <span className={urlBad ? "db-hint is-bad" : "db-hint"}>{t(urlBad ? "db.urlInvalid" : "db.urlHint")}</span>
      </label>

      <div className="db-field">
        <span className="db-label">{t("db.driver")}</span>
        <div className="db-kinds" role="radiogroup" aria-label={t("db.driver")}>
          {drivers.map((driver) => (
            <button
              type="button"
              role="radio"
              aria-checked={fields.kind === driver.kind}
              key={driver.kind}
              className={fields.kind === driver.kind ? "is-on" : ""}
              onClick={() => chooseKind(driver.kind)}
            >
              {driver.name}
            </button>
          ))}
        </div>
      </div>

      {sqlite ? (
        <label className="db-field">
          <span className="db-label">{t("db.file")}</span>
          <span className="db-row">
            <input
              required
              className="text-input mono grow"
              value={fields.path}
              spellCheck={false}
              placeholder={`${project.root}/data.db`}
              onChange={(e) => set({ path: e.target.value })}
            />
            <button type="button" className="btn" onClick={pick}>
              <FileSearch size={14} />
              {t("db.pickFile")}
            </button>
          </span>
        </label>
      ) : (
        <>
          <div className="db-row">
            <label className="db-field grow">
              <span className="db-label">{t("db.host")}</span>
              <input
                required
                className="text-input"
                value={fields.host}
                spellCheck={false}
                onChange={(e) => {
                  const host = e.target.value;
                  set(tlsTouched ? { host } : { host, tls: !isLocal(host) });
                }}
              />
            </label>
            <label className="db-field db-port">
              <span className="db-label">{t("db.port")}</span>
              <input
                required
                className="text-input"
                inputMode="numeric"
                pattern="[0-9]{1,5}"
                value={fields.port}
                onChange={(e) => set({ port: e.target.value.replace(/\D/g, "") })}
              />
            </label>
          </div>
          <div className="db-row">
            <label className="db-field grow">
              <span className="db-label">{t("db.database")}</span>
              <input
                required
                className="text-input"
                value={fields.database}
                spellCheck={false}
                onChange={(e) => set({ database: e.target.value })}
              />
            </label>
            <label className="db-field grow">
              <span className="db-label">{t("db.user")}</span>
              <input
                required
                className="text-input"
                value={fields.user}
                spellCheck={false}
                autoComplete="off"
                onChange={(e) => set({ user: e.target.value })}
              />
            </label>
          </div>
          <label className="db-field">
            <span className="db-label">{t("db.password")}</span>
            <span className="db-row">
              <input
                className="text-input grow"
                type={showPassword ? "text" : "password"}
                autoComplete="new-password"
                value={fields.password}
                onChange={(e) => set({ password: e.target.value })}
              />
              <button
                type="button"
                className="icon-btn"
                title={t(showPassword ? "db.hidePassword" : "db.showPassword")}
                aria-label={t(showPassword ? "db.hidePassword" : "db.showPassword")}
                onClick={() => setShowPassword(!showPassword)}
              >
                {showPassword ? <EyeOff size={15} /> : <Eye size={15} />}
              </button>
            </span>
            <span className="db-hint">{t("db.passwordHint")}</span>
          </label>
          <label className="db-switch">
            <span className="grow">
              {t("db.tls")}
              <span className="db-hint">{t("db.tlsHint")}</span>
            </span>
            <input
              type="checkbox"
              className="switch"
              checked={fields.tls}
              onChange={(e) => {
                setTlsTouched(true);
                set({ tls: e.target.checked });
              }}
            />
          </label>
        </>
      )}

      <label className="db-field">
        <span className="db-label">{t("db.name")}</span>
        <input className="text-input" value={name} placeholder={autoName} onChange={(e) => setName(e.target.value)} />
      </label>

      {error && (
        <p role="alert" className="db-error">
          {error}
        </p>
      )}
      <div className="dialog-actions">
        {onCancel && (
          <button type="button" className="btn" onClick={onCancel}>
            {t("common.cancel")}
          </button>
        )}
        <button type="submit" className="btn primary" disabled={busy}>
          {busy ? t("db.connecting") : t("db.connect")}
        </button>
      </div>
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
