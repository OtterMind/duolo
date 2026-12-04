import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Database, Eye, EyeOff, FileSearch, History, Play, Plus, Search, Table2, Trash2, UserRound, X } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { errorMessage, useT } from "../../i18n";
import type { Project } from "../../lib/api";
import {
  databaseApi,
  type DatabaseApi,
  type DatabaseConnection,
  type DatabaseResult,
  type DatabaseOperation,
  type DatabaseAccess,
  type DatabaseDriver,
  type DatabaseFound,
  type DatabaseGrant,
  type DatabaseRecord,
  type DatabaseTarget,
} from "./api";
import { useModalFocus } from "../../lib/modal";
import { kbd, modKey } from "../../lib/platform";
import type { PanelContext } from "../../ui";

/** The plugin's commands, called as the plugin drawing this window. */
const Db = createContext<DatabaseApi | null>(null);

function useDatabase(): DatabaseApi {
  const db = useContext(Db);
  if (!db) throw new Error("the database window draws its parts");
  return db;
}

/** 项目的数据库窗口：左边是连接，右边添加连接或者看一个连接（Agent 权限、查询、表结构、执行记录）。
 *  从任务打开时（`initialTask`）先看权限，这个任务排在最前面。 */
export function DatabaseDialog({
  ctx,
  project,
  initialTask,
  onDone,
}: {
  ctx: PanelContext;
  project: Project;
  initialTask: number | null;
  onDone(): void;
}) {
  const t = useT();
  const db = useMemo(() => databaseApi(ctx), [ctx]);
  const close = useRef<HTMLButtonElement>(null);
  useModalFocus(close);
  const [drivers, setDrivers] = useState<DatabaseDriver[]>([]);
  const [entries, setEntries] = useState<DatabaseConnection[] | null>(null);
  const [selected, setSelected] = useState("");
  const [revision, refresh] = useState(0);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    db.list(project.id, null).then(
      (list) => {
        if (!live) return;
        const connections = list.map(([c]) => c);
        setEntries(connections);
        setSelected((id) => (connections.some((c) => c.id === id) ? id : (connections[0]?.id ?? "")));
      },
      (e) => live && setError(errorMessage(t, e)),
    );
    return () => {
      live = false;
    };
  }, [project.id, revision, t]);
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
      (value) => live && setDrivers(value),
      (e) => live && setError(errorMessage(t, e)),
    );
    return () => {
      live = false;
    };
  }, [t]);
  const entry = entries?.find((c) => c.id === selected);
  const driverName = (c: DatabaseConnection) => drivers.find((d) => d.kind === c.target.kind)?.name ?? c.target.kind;
  return createPortal(
    <Db.Provider value={db}>
      <div className="scrim">
        <section role="dialog" aria-modal="true" aria-labelledby="database-title" className="dialog db-dialog">
          <header>
            <Database size={16} strokeWidth={1.75} />
            <h2 id="database-title">{t("db.title")}</h2>
            <span className="db-project">{project.name}</span>
            <button className="icon-btn" ref={close} onClick={onDone} aria-label={t("common.collapse")} title={t("common.collapse")}>
              <X size={16} />
            </button>
          </header>
          <div className="db-layout">
            <nav aria-label={t("db.connections")}>
              {entries?.map((c) => (
                <button
                  key={c.id}
                  className={`db-conn${!adding && selected === c.id ? " selected" : ""}`}
                  onClick={() => {
                    setAdding(false);
                    setSelected(c.id);
                  }}
                >
                  <strong className="ellipsis">{c.name}</strong>
                  <small className="ellipsis">{driverName(c)}</small>
                </button>
              ))}
              <button className={`db-conn db-new${adding || entries?.length === 0 ? " selected" : ""}`} onClick={() => setAdding(true)}>
                <Plus size={14} />
                {t("db.add")}
              </button>
            </nav>
            <main>
              {error && (
                <p role="alert" className="db-error">
                  {error}
                </p>
              )}
              {!entries || !drivers.length ? (
                !error && <small className="db-hint">{t("common.pleaseWait")}</small>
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
                  key={entry.id}
                  project={project}
                  connection={entry}
                  driver={driverName(entry)}
                  initialTask={initialTask}
                  onChanged={() => refresh((v) => v + 1)}
                />
              )}
            </main>
          </div>
        </section>
      </div>
    </Db.Provider>,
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
  const db = useDatabase();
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
    db.detect(project.root).then(
      (list) => live && setFound(list),
      () => {}, // 找不到就不列，照样手填。
    );
    return () => {
      live = false;
    };
  }, [project.root]);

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

type Tab = "access" | "query" | "schema" | "history";

/** 一个连接：上面是名字和地址，下面分四页。 */
function Workbench({
  project,
  connection: c,
  driver,
  initialTask,
  onChanged,
}: {
  project: Project;
  connection: DatabaseConnection;
  driver: string;
  initialTask: number | null;
  onChanged(): void;
}) {
  const db = useDatabase();
  const t = useT();
  const [tab, setTab] = useState<Tab>(initialTask !== null ? "access" : "query");
  const [sql, setSql] = useState("");
  /** 表结构页点"查看前 100 行"后，到查询页马上运行。 */
  const [autoRun, setAutoRun] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [error, setError] = useState("");
  const address =
    c.target.kind === "sqlite" ? c.target.path : `${c.target.user}@${c.target.host}:${c.target.port}/${c.target.database}`;
  const tabs: [Tab, string, typeof Database][] = [
    ["access", t("db.tabAccess"), UserRound],
    ["query", t("db.tabQuery"), Play],
    ["schema", t("db.tabSchema"), Table2],
    ["history", t("db.history"), History],
  ];
  return (
    <div className="db-work">
      <div className="db-head">
        <div className="grow">
          <h3 className="ellipsis">{c.name}</h3>
          <small className="db-address selectable" title={address}>
            {driver} · {address}
          </small>
        </div>
        {removing ? (
          <span className="db-remove">
            <span>{t("db.removeNote")}</span>
            <button className="btn small" onClick={() => setRemoving(false)}>
              {t("common.cancel")}
            </button>
            <button
              className="btn small primary danger"
              onClick={() =>
                void db.remove(project.id, c.id).then(onChanged, (e) => setError(errorMessage(t, e)))
              }
            >
              {t("project.removeAction")}
            </button>
          </span>
        ) : (
          <button className="icon-btn" title={t("project.removeAction")} aria-label={t("project.removeAction")} onClick={() => setRemoving(true)}>
            <Trash2 size={15} strokeWidth={1.75} />
          </button>
        )}
      </div>
      <div className="db-tabs" role="tablist">
        {tabs.map(([id, label, Icon]) => (
          <button key={id} role="tab" aria-selected={tab === id} className={tab === id ? "is-on" : ""} onClick={() => setTab(id)}>
            <Icon size={13} strokeWidth={1.75} />
            {label}
          </button>
        ))}
      </div>
      {error && (
        <p role="alert" className="db-error">
          {error}
        </p>
      )}
      {tab === "access" && <Access project={project} connection={c} first={initialTask} onChanged={onChanged} />}
      {tab === "query" && (
        <Query project={project.id} connection={c.id} sql={sql} setSql={setSql} autoRun={autoRun} onRan={() => setAutoRun(false)} />
      )}
      {tab === "schema" && (
        <Schema
          project={project.id}
          connection={c}
          onPreview={(text) => {
            setSql(text);
            setAutoRun(true);
            setTab("query");
          }}
        />
      )}
      {tab === "history" && (
        <HistoryList
          project={project.id}
          connection={c.id}
          onPick={(text) => {
            setSql(text);
            setTab("query");
          }}
        />
      )}
    </div>
  );
}

/** 不能用 / 只读 / 可读写，一排三个。 */
function AccessPicker({ value, onChange, label }: { value: DatabaseAccess; onChange(a: DatabaseAccess): void; label: string }) {
  const t = useT();
  const options: [DatabaseAccess, string][] = [
    [null, t("db.noAccess")],
    ["read", t("db.read")],
    ["write", t("db.write")],
  ];
  return (
    <span className="db-access" role="radiogroup" aria-label={label}>
      {options.map(([access, text]) => (
        <button
          key={text}
          role="radio"
          aria-checked={value === access}
          className={value === access ? `is-on${access === "write" ? " is-write" : ""}` : ""}
          onClick={() => value !== access && onChange(access)}
        >
          {text}
        </button>
      ))}
    </span>
  );
}

/** Agent 权限：项目里的任务默认怎样，各个任务单独怎样。 */
function Access({
  project,
  connection: c,
  first,
  onChanged,
}: {
  project: Project;
  connection: DatabaseConnection;
  first: number | null;
  onChanged(): void;
}) {
  const db = useDatabase();
  const t = useT();
  const [grants, setGrants] = useState<DatabaseGrant[] | null>(null);
  const [revision, refresh] = useState(0);
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    db.grants(project.id, c.id).then(
      (list) => live && setGrants(list),
      (e) => live && setError(errorMessage(t, e)),
    );
    return () => {
      live = false;
    };
  }, [project.id, c.id, revision, t]);
  const change = (work: Promise<void>) =>
    work.then(
      () => {
        setError("");
        refresh((v) => v + 1);
        onChanged();
      },
      (e) => setError(errorMessage(t, e)),
    );
  // 从任务打开时那个任务排最前面，其余照侧边栏的顺序。
  const tasks = [...project.tasks].sort((a, b) => Number(b.id === first) - Number(a.id === first));
  return (
    <div className="db-pane">
      <p className="db-note">{t("db.aiNote")}</p>
      <div className="db-card">
        <div className="db-card-row">
          <span className="grow">
            {t("db.defaultAccess")}
            <span className="db-hint">{t("db.defaultAccessHint")}</span>
          </span>
          <AccessPicker
            label={t("db.defaultAccess")}
            value={c.default_access ?? null}
            onChange={(a) => void change(db.setDefault(project.id, c.id, a))}
          />
        </div>
      </div>
      {error && (
        <p role="alert" className="db-error">
          {error}
        </p>
      )}
      <div className="db-card">
        {tasks.length === 0 && <div className="db-card-row db-hint">{t("db.noTasks")}</div>}
        {tasks.map((task) => {
          const grant = grants?.find((g) => g.task === task.id);
          return (
            <div key={task.id} className={`db-card-row${task.id === first ? " is-first" : ""}`}>
              <span className="grow db-task ellipsis" title={task.title}>
                <span className="db-task-id">#{task.id}</span> {task.untitled ? t("task.untitled") : task.title}
              </span>
              {grant && !grant.overridden && <span className="db-tag">{t("db.inherited")}</span>}
              {grant?.overridden && (
                <button className="link-btn" onClick={() => void change(db.inherit(task.id, c.id))}>
                  {t("db.useDefault")}
                </button>
              )}
              <AccessPicker
                label={`#${task.id}`}
                value={grant?.access ?? null}
                onChange={(a) => void change(db.grant(project.id, task.id, c.id, a))}
              />
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** 查询页：SQL 输入框，⌘↵ 运行只读查询；写入要点另一个按钮。 */
function Query({
  project,
  connection,
  sql,
  setSql,
  autoRun,
  onRan,
}: {
  project: string;
  connection: string;
  sql: string;
  setSql(sql: string): void;
  autoRun: boolean;
  onRan(): void;
}) {
  const db = useDatabase();
  const t = useT();
  const [result, setResult] = useState<DatabaseResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const editor = useRef<HTMLTextAreaElement>(null);
  const run = useCallback(
    async (action: "query" | "execute", text: string) => {
      if (!text.trim()) return;
      setBusy(true);
      setError("");
      try {
        setResult(await db.run(project, connection, { action, sql: text }));
      } catch (e) {
        setResult(null);
        setError(errorMessage(t, e));
      } finally {
        setBusy(false);
      }
    },
    [project, connection, t],
  );
  useEffect(() => {
    if (autoRun) {
      onRan();
      void run("query", sql);
    } else editor.current?.focus();
    // 只在切到这一页时看一次。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return (
    <div className="db-pane db-query">
      <textarea
        ref={editor}
        aria-label="SQL"
        className="db-sql"
        spellCheck={false}
        placeholder={t("db.sqlPlaceholder", { keys: kbd("⌘↵") })}
        value={sql}
        onChange={(e) => setSql(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && modKey(e.nativeEvent)) {
            e.preventDefault();
            if (!busy) void run("query", sql);
          }
        }}
      />
      <div className="db-actions">
        <button className="btn primary" disabled={busy || !sql.trim()} onClick={() => void run("query", sql)}>
          <Play size={13} strokeWidth={2} />
          {t("db.query")}
          <kbd>{kbd("⌘↵")}</kbd>
        </button>
        <button className="btn db-write-btn" disabled={busy || !sql.trim()} onClick={() => void run("execute", sql)}>
          {t("db.execute")}
        </button>
        <span className="grow" />
        {busy ? (
          <small className="db-hint">{t("common.pleaseWait")}</small>
        ) : (
          result && (
            <small className="db-hint">
              {t("db.result", { count: result.rows.length, ms: result.elapsedMs })}
              {result.affected !== null && ` · ${t("db.affected", { count: result.affected })}`}
              {result.truncated && ` · ${t("db.limited")}`}
            </small>
          )
        )}
      </div>
      {error && (
        <p role="alert" className="db-error">
          {error}
        </p>
      )}
      {result ? <ResultTable result={result} /> : !error && <div className="db-empty">{t("db.emptyResult")}</div>}
    </div>
  );
}

/** 查询结果：表头固定，带行号，NULL 单独标出，长内容截断（悬停看全文）。 */
function ResultTable({ result }: { result: DatabaseResult }) {
  if (result.columns.length === 0) return null;
  return (
    <div className="db-grid selectable">
      <table>
        <thead>
          <tr>
            <th className="db-rownum" />
            {result.columns.map((v, i) => (
              <th key={i}>{v}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {result.rows.map((r, i) => (
            <tr key={i}>
              <td className="db-rownum">{i + 1}</td>
              {r.map((v, j) => (
                <td key={j} title={v ?? "NULL"}>
                  {v === null ? <em>NULL</em> : v}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

/** 表结构页：左边是表（可以筛选），右边是选中表的列。 */
function Schema({
  project,
  connection: c,
  onPreview,
}: {
  project: string;
  connection: DatabaseConnection;
  onPreview(sql: string): void;
}) {
  const db = useDatabase();
  const t = useT();
  const [tables, setTables] = useState<DatabaseResult | null>(null);
  const [picked, setPicked] = useState<{ schema: string; table: string } | null>(null);
  const [columns, setColumns] = useState<DatabaseResult | null>(null);
  const [filter, setFilter] = useState("");
  const [error, setError] = useState("");
  const run = useCallback((op: DatabaseOperation) => db.run(project, c.id, op), [project, c.id]);
  useEffect(() => {
    run({ action: "schema" }).then(setTables, (e) => setError(errorMessage(t, e)));
  }, [run, t]);
  useEffect(() => {
    if (!picked) return;
    setColumns(null);
    run({ action: "schema", ...picked }).then(setColumns, (e) => setError(errorMessage(t, e)));
  }, [picked, run, t]);
  const needle = filter.trim().toLowerCase();
  const rows = useMemo(
    () => (tables?.rows ?? []).filter((r) => !needle || `${r[0]}.${r[1]}`.toLowerCase().includes(needle)),
    [tables, needle],
  );
  // 各家给名字加引号的写法不同；SQLite 的 main 和 PostgreSQL 的 public 不用写出来。
  const quote = (name: string) =>
    c.target.kind === "mysql" || c.target.kind === "mariadb" ? `\`${name.replace(/`/g, "``")}\`` : `"${name.replace(/"/g, '""')}"`;
  const qualified = (p: { schema: string; table: string }) =>
    ["main", "public", ""].includes(p.schema) ? quote(p.table) : `${quote(p.schema)}.${quote(p.table)}`;
  return (
    <div className="db-pane db-schema">
      <div className="db-tables">
        <label className="db-filter">
          <Search size={13} strokeWidth={1.75} />
          <input value={filter} placeholder={t("db.filterTables")} onChange={(e) => setFilter(e.target.value)} />
        </label>
        <div className="db-table-list">
          {!tables && !error && <small className="db-hint">{t("common.pleaseWait")}</small>}
          {rows.map((r) => {
            const item = { schema: r[0] ?? "", table: r[1] ?? "" };
            const on = picked?.schema === item.schema && picked.table === item.table;
            return (
              <button key={`${item.schema}.${item.table}`} className={on ? "is-on" : ""} onClick={() => setPicked(item)}>
                <Table2 size={13} strokeWidth={1.75} />
                <span className="ellipsis">
                  {!["main", "public", ""].includes(item.schema) && <span className="dim">{item.schema}.</span>}
                  {item.table}
                </span>
              </button>
            );
          })}
        </div>
      </div>
      <div className="db-columns">
        {error && (
          <p role="alert" className="db-error">
            {error}
          </p>
        )}
        {picked ? (
          <>
            <div className="db-actions">
              <strong className="ellipsis grow">{picked.table}</strong>
              <button className="btn small" onClick={() => onPreview(`SELECT * FROM ${qualified(picked)} LIMIT 100`)}>
                <Play size={12} strokeWidth={2} />
                {t("db.previewRows")}
              </button>
            </div>
            {columns ? <ResultTable result={columns} /> : <small className="db-hint">{t("common.pleaseWait")}</small>}
          </>
        ) : (
          <div className="db-empty">{t("db.pickTable")}</div>
        )}
      </div>
    </div>
  );
}

/** 执行记录（只在这次打开 Duolo 期间）：谁执行的、成没成功，点一条放回查询页。 */
function HistoryList({ project, connection, onPick }: { project: string; connection: string; onPick(sql: string): void }) {
  const db = useDatabase();
  const t = useT();
  const [history, setHistory] = useState<DatabaseRecord[] | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    db.history(project, connection).then(setHistory, (e) => setError(errorMessage(t, e)));
  }, [project, connection, t]);
  if (error)
    return (
      <p role="alert" className="db-error">
        {error}
      </p>
    );
  if (!history) return <small className="db-hint">{t("common.pleaseWait")}</small>;
  if (history.length === 0) return <div className="db-empty">{t("db.noHistory")}</div>;
  return (
    <div className="db-pane db-history">
      {history.map((h, i) => (
        <button key={i} className="db-record" disabled={!h.sql} onClick={() => onPick(h.sql)}>
          <span className="db-record-meta">
            <span className={h.success ? "ok" : "bad"}>{h.success ? "✓" : "✕"}</span>
            {new Date(h.time * 1000).toLocaleTimeString()} · {h.task ? `#${h.task}` : t("db.fromYou")}
          </span>
          <code>{h.sql || t("db.tabSchema")}</code>
        </button>
      ))}
    </div>
  );
}
