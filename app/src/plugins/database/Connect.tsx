import { useEffect, useRef, useState } from "react";
import { Check, Eye, EyeOff, FileSearch, Link2 } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { errorMessage, useT } from "../../i18n";
import type { Project } from "../../lib/api";
import { EMPTY, isLocal, parseDatabaseUrl, usualPort, withoutPassword, type Fields, type Kind } from "./address";
import {
  isFile,
  targetAddress,
  type DatabaseCheck,
  type DatabaseConnection,
  type DatabaseDriver,
  type DatabaseFound,
  type DatabaseServer,
  type DatabaseTarget,
} from "./api";
import { ClientLibrary } from "./ClientLibrary";
import { useDatabase } from "./context";

/** Two letters to find a kind by: "PostgreSQL" → "PG", "SQL Server" → "SS". */
function badge(name: string) {
  const capitals = name.replace(/SQL|DB/g, (m) => m[0]).replace(/[^A-Z0-9]/g, "");
  return (capitals.length > 1 ? capitals.slice(0, 2) : name.slice(0, 2)).toUpperCase();
}

/** The kinds shown before the others are asked for; the catalog's order puts the common ones first. */
const COMMON = 8;

/** The form's fields for a saved connection (its password stays saved, not shown). */
function fieldsOf(target: DatabaseTarget, drivers: DatabaseDriver[]): Fields {
  if (isFile(target)) return { ...EMPTY, kind: target.kind, port: "", path: target.path };
  const { ssh, ...server } = target;
  return {
    ...EMPTY,
    ...server,
    port: String(target.port || usualPort(drivers.find((d) => d.kind === target.kind), target.tls)),
    path: "",
    ssh: !!ssh,
    sshHost: ssh?.host ?? "",
    sshPort: String(ssh?.port ?? ""),
    sshUser: ssh?.user ?? "",
    sshKey: ssh?.key ?? "",
  };
}

/** Whether two targets lead elsewhere: a saved connection's grants and passwords are tied to its target. */
const sameTarget = (a: DatabaseTarget, b: DatabaseTarget) => {
  const parts = (t: DatabaseTarget) => {
    if (isFile(t)) return [t.kind, t.path];
    return [t.kind, t.host, t.port, t.database, t.user, t.tls, t.ssh?.host, t.ssh?.port, t.ssh?.user, t.ssh?.key];
  };
  return JSON.stringify(parts(a)) === JSON.stringify(parts(b));
};

/** Adding a connection, or editing a saved one (`editing`): test it, save it, or take it away. In a project, a
 *  new connection is linked to it, a saved one can be linked instead (`linkable`), and editing offers to take it
 *  out of the project; for the whole app, a new one is linked to the projects picked, and editing offers to
 *  delete it everywhere. */
export function Connect({
  project,
  projects,
  drivers,
  editing,
  linkable,
  onSaved,
  onCancel,
  onRemoved,
  onChanged,
}: {
  project: Project | null;
  projects: Project[];
  drivers: DatabaseDriver[];
  editing: DatabaseConnection | null;
  linkable: DatabaseConnection[];
  onSaved(id: string): void;
  /** With connections already there, going back to the one shown before. */
  onCancel: (() => void) | null;
  onRemoved(): void;
  /** A reply after the form is gone (the window moved on, to another project say): only the lists refresh. */
  onChanged(): void;
}) {
  const db = useDatabase();
  const t = useT();
  const root = project?.root ?? "";
  const shown = useRef(true);
  useEffect(() => {
    shown.current = true;
    return () => {
      shown.current = false;
    };
  }, []);
  const saved = (id: string) => (shown.current ? onSaved(id) : onChanged());
  const removed = () => (shown.current ? onRemoved() : onChanged());
  /** For the whole app: the projects a new connection is linked to. */
  const [links, setLinks] = useState<string[]>([]);
  const [fields, setFields] = useState<Fields>(() =>
    editing
      ? fieldsOf(editing.target, drivers)
      : { ...EMPTY, kind: drivers[0].kind, port: usualPort(drivers[0], false) },
  );
  /** Once the user set TLS, another host no longer changes it. */
  const [tlsTouched, setTlsTouched] = useState(!!editing);
  const [name, setName] = useState(editing?.name ?? "");
  const [url, setUrl] = useState("");
  const [urlBad, setUrlBad] = useState(false);
  const [found, setFound] = useState<DatabaseFound[]>([]);
  const [picked, setPicked] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [busy, setBusy] = useState<"test" | "save" | null>(null);
  const [checked, setChecked] = useState<DatabaseCheck | null>(null);
  const [removing, setRemoving] = useState(false);
  const [allKinds, setAllKinds] = useState(false);
  const [error, setError] = useState("");
  const first = useRef<HTMLInputElement>(null);
  const driver = drivers.find((d) => d.kind === fields.kind);
  const file = driver?.defaultPort === null;
  const driverName = driver?.name ?? fields.kind;
  const kinds = allKinds ? drivers : drivers.filter((d, i) => i < COMMON || d.kind === fields.kind);
  /** A change makes an earlier test result stale. */
  const set = (patch: Partial<Fields>) => {
    setFields((f) => ({ ...f, ...patch }));
    setChecked(null);
    setError("");
  };

  useEffect(() => {
    first.current?.focus();
    if (editing || !root) return;
    let live = true;
    db.detect(root).then(
      (list) => live && setFound(list),
      () => {}, // Nothing is listed then: the fields can still be filled in.
    );
    return () => {
      live = false;
    };
  }, [root]);

  const fill = (text: string) => {
    const parsed = parseDatabaseUrl(text, root, drivers);
    setUrlBad(!!text.trim() && !parsed);
    if (!parsed) return;
    set(parsed);
    setTlsTouched(false);
  };
  const chooseKind = (kind: Kind) => {
    const driver = drivers.find((d) => d.kind === kind);
    if (!driver || kind === fields.kind) return;
    set({ kind, port: usualPort(driver, fields.tls) });
  };
  /** Another port for TLS follows the switch, unless the user entered one. */
  const withTls = (tls: boolean): Partial<Fields> =>
    fields.port === usualPort(driver, fields.tls) ? { tls, port: usualPort(driver, tls) } : { tls };
  const pick = async (field: "path" | "sshKey") => {
    const databases = [{ name: t("db.file"), extensions: driver?.extensions ?? [] }, { name: "*", extensions: ["*"] }];
    try {
      const file = await open({
        directory: false,
        multiple: false,
        defaultPath: (field === "path" && root) || undefined,
        // Private keys have no extension to go by.
        filters: field === "path" ? databases : undefined,
      });
      if (file) set({ [field]: file });
    } catch (e) {
      setError(errorMessage(t, e));
    }
  };
  /** What an empty name becomes: the database's or the file's, as the backend does. */
  const autoName = file
    ? (fields.path.split(/[/\\]/).pop() ?? "").replace(/\.[^.]+$/, "")
    : fields.database || fields.host;
  const target = (): DatabaseTarget => {
    if (file) return { kind: fields.kind, path: fields.path.trim() };
    const server: DatabaseServer = {
      kind: fields.kind,
      host: fields.host.trim(),
      port: Number(fields.port),
      database: fields.database.trim(),
      user: fields.user.trim(),
      tls: fields.tls,
    };
    if (fields.ssh) {
      server.ssh = {
        host: fields.sshHost.trim(),
        port: Number(fields.sshPort) || undefined,
        user: fields.sshUser.trim() || undefined,
        key: fields.sshKey.trim() || undefined,
      };
    }
    return server;
  };
  const secrets = () => ({
    password: file ? "" : fields.password,
    ssh_password: !file && fields.ssh ? fields.sshPassword : "",
  });
  /** What taking the connection away does: out of this project, or deleted from every project linked. */
  const removeNote = () => {
    if (project) return t("db.unlinkNote", { project: project.name, count: project.tasks.length });
    const linkedTo = (editing?.projects ?? []).map((id) => projects.find((p) => p.id === id)?.name ?? id);
    return linkedTo.length ? t("db.removeNoteLinked", { projects: linkedTo.join(", ") }) : t("db.removeNote");
  };
  const work = async (kind: "test" | "save") => {
    setBusy(kind);
    setError("");
    try {
      if (kind === "test") setChecked(await db.test(editing?.id ?? null, target(), secrets()));
      else if (editing) saved(await db.update(editing.id, name.trim(), target(), secrets()));
      else saved(await db.add(project ? [project.id] : links, name.trim(), target(), secrets()));
    } catch (err) {
      setChecked(null);
      setError(errorMessage(t, err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <form
      className="db-form"
      onSubmit={(e) => {
        e.preventDefault();
        void work("save");
      }}
    >
      <div className="db-form-body">
        {!editing && <h2>{t("db.add")}</h2>}

        {project && linkable.length > 0 && (
          <section className="db-field">
            <span className="db-label">{t("db.linkExisting")}</span>
            <div className="db-pick">
              {linkable.map((c) => (
                <button
                  type="button"
                  key={c.id}
                  disabled={!!busy}
                  title={targetAddress(c.target)}
                  onClick={() => void db.link(project.id, c.id).then(() => saved(c.id), (e) => setError(errorMessage(t, e)))}
                >
                  <Link2 size={12} strokeWidth={1.75} />
                  {c.name}
                </button>
              ))}
            </div>
          </section>
        )}

        {!editing && (
          <section className="db-field">
            {found.length > 0 && (
              <>
                <span className="db-label">{t("db.found")}</span>
                <div className="db-found" role="radiogroup" aria-label={t("db.found")}>
                  {found.map((f) => (
                    <button
                      type="button"
                      role="radio"
                      aria-checked={picked === f.url}
                      key={f.url}
                      className={`db-found-item${picked === f.url ? " is-on" : ""}`}
                      onClick={() => {
                        setPicked(f.url);
                        setUrl("");
                        fill(f.url);
                      }}
                    >
                      <span className="db-radio" />
                      <span className="db-found-text">
                        <span>
                          <code>{f.key}</code>
                          <small>{f.file}</small>
                        </span>
                        <small className="ellipsis mono">{withoutPassword(f.url)}</small>
                      </span>
                    </button>
                  ))}
                </div>
              </>
            )}
            <label className="db-url">
              <Link2 size={13} strokeWidth={1.75} />
              <input
                ref={first}
                className="mono"
                value={url}
                spellCheck={false}
                aria-label={t("db.urlPaste")}
                placeholder={t("db.urlPaste")}
                onChange={(e) => {
                  setUrl(e.target.value);
                  setPicked("");
                  fill(e.target.value);
                }}
              />
            </label>
            {urlBad && <span className="db-hint is-bad">{t("db.urlInvalid")}</span>}
          </section>
        )}

        <section className="db-field db-fields">
          {!editing && <span className="db-label">{t("db.fieldsHint")}</span>}
          <div className="db-kinds" role="radiogroup" aria-label={t("db.driver")}>
            {kinds.map((driver) => (
              <button
                type="button"
                role="radio"
                aria-checked={fields.kind === driver.kind}
                key={driver.kind}
                className={fields.kind === driver.kind ? "is-on" : ""}
                onClick={() => chooseKind(driver.kind)}
              >
                <span className="db-badge" aria-hidden="true">{badge(driver.name)}</span>
                <span className="ellipsis">{driver.name}</span>
              </button>
            ))}
            {kinds.length < drivers.length && (
              <button type="button" className="db-more-kinds" aria-expanded={false} onClick={() => setAllKinds(true)}>
                {t("db.moreKinds", { count: drivers.length - kinds.length })}
              </button>
            )}
          </div>
          {driver?.client && <ClientLibrary key={driver.kind} driver={driver} />}

          {file ? (
            <label className="db-field">
              <span className="db-label">{t("db.file")}</span>
              <span className="db-row">
                <input
                  required
                  ref={editing ? first : undefined}
                  className="text-input mono grow"
                  value={fields.path}
                  spellCheck={false}
                  placeholder={root ? `${root}/data.db` : undefined}
                  onChange={(e) => set({ path: e.target.value })}
                />
                <button type="button" className="btn" onClick={() => void pick("path")}>
                  <FileSearch size={14} />
                  {t("db.pickFile")}
                </button>
              </span>
            </label>
          ) : (
            <>
              <div className="db-grid2 db-host-row">
                <label className="db-field">
                  <span className="db-label">{t("db.host")}</span>
                  <input
                    required
                    ref={editing ? first : undefined}
                    className="text-input"
                    value={fields.host}
                    spellCheck={false}
                    onChange={(e) => {
                      const host = e.target.value;
                      set(tlsTouched ? { host } : { host, ...withTls(!isLocal(host)) });
                    }}
                  />
                </label>
                <label className="db-field">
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
              <div className="db-grid2">
                <label className="db-field">
                  <span className="db-label">{t(fields.kind === "oracle" ? "db.serviceName" : driver?.databaseOptional ? "db.defaultSchema" : "db.database")}</span>
                  <input
                    required={!driver?.databaseOptional}
                    className="text-input"
                    value={fields.database}
                    spellCheck={false}
                    placeholder={fields.kind === "oracle" ? "ORCLPDB1" : undefined}
                    onChange={(e) => set({ database: e.target.value })}
                  />
                </label>
                <label className="db-field">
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
                <span className="db-password">
                  <input
                    type={showPassword ? "text" : "password"}
                    autoComplete="new-password"
                    value={fields.password}
                    placeholder={editing ? t("db.passwordKeep") : undefined}
                    onChange={(e) => set({ password: e.target.value })}
                  />
                  <button
                    type="button"
                    className="icon-btn"
                    title={t(showPassword ? "db.hidePassword" : "db.showPassword")}
                    aria-label={t(showPassword ? "db.hidePassword" : "db.showPassword")}
                    onClick={() => setShowPassword(!showPassword)}
                  >
                    {showPassword ? <EyeOff size={14} /> : <Eye size={14} />}
                  </button>
                </span>
                <span className="db-hint">{t(editing ? "db.passwordKeepHint" : "db.passwordHint")}</span>
              </label>
              <label className="db-tls">
                <input
                  type="checkbox"
                  className="switch"
                  checked={fields.ssh}
                  onChange={(e) => set({ ssh: e.target.checked })}
                />
                <span>{t("db.ssh.use")}</span>
              </label>
              {fields.ssh && (
                <div className="db-ssh">
                  <span className="db-hint">{t("db.ssh.hint")}</span>
                  <div className="db-grid2 db-host-row">
                    <label className="db-field">
                      <span className="db-label">{t("db.ssh.host")}</span>
                      <input
                        required
                        className="text-input"
                        value={fields.sshHost}
                        spellCheck={false}
                        placeholder="bastion.example.com"
                        onChange={(e) => set({ sshHost: e.target.value })}
                      />
                    </label>
                    <label className="db-field">
                      <span className="db-label">{t("db.ssh.port")}</span>
                      <input
                        className="text-input"
                        inputMode="numeric"
                        pattern="[0-9]{1,5}"
                        value={fields.sshPort}
                        placeholder="22"
                        onChange={(e) => set({ sshPort: e.target.value.replace(/\D/g, "") })}
                      />
                    </label>
                  </div>
                  <div className="db-grid2">
                    <label className="db-field">
                      <span className="db-label">{t("db.ssh.user")}</span>
                      <input
                        className="text-input"
                        value={fields.sshUser}
                        spellCheck={false}
                        autoComplete="off"
                        onChange={(e) => set({ sshUser: e.target.value })}
                      />
                    </label>
                    <label className="db-field">
                      <span className="db-label">{t(fields.sshKey.trim() ? "db.ssh.passphrase" : "db.ssh.password")}</span>
                      <input
                        type="password"
                        className="text-input"
                        autoComplete="new-password"
                        value={fields.sshPassword}
                        placeholder={editing ? t("db.passwordKeep") : undefined}
                        onChange={(e) => set({ sshPassword: e.target.value })}
                      />
                    </label>
                  </div>
                  <label className="db-field">
                    <span className="db-label">{t("db.ssh.key")}</span>
                    <span className="db-row">
                      <input
                        className="text-input mono grow"
                        value={fields.sshKey}
                        spellCheck={false}
                        onChange={(e) => set({ sshKey: e.target.value })}
                      />
                      <button type="button" className="btn" onClick={() => void pick("sshKey")}>
                        <FileSearch size={14} />
                        {t("db.pickFile")}
                      </button>
                    </span>
                  </label>
                </div>
              )}
            </>
          )}

          {editing && !sameTarget(target(), editing.target) && (
            <p className="db-warn">{t("db.retarget")}</p>
          )}
          <div className="db-grid2 db-name-row">
            <label className="db-field">
              <span className="db-label">{t("db.name")}</span>
              <input className="text-input" value={name} placeholder={autoName} onChange={(e) => setName(e.target.value)} />
            </label>
            {!file && (
              <label className="db-tls">
                <input
                  type="checkbox"
                  className="switch"
                  checked={fields.tls}
                  onChange={(e) => {
                    setTlsTouched(true);
                    set(withTls(e.target.checked));
                  }}
                />
                <span>
                  {t("db.tls")}
                  <small> · {t("db.tlsLocal")}</small>
                </span>
              </label>
            )}
          </div>

          {!editing && !project && (
            <div className="db-field">
              <span className="db-label">{t("db.linkProjects")}</span>
              {projects.length > 0 && (
                <div className="db-pick" role="group" aria-label={t("db.linkProjects")}>
                  {projects.map((p) => (
                    <button
                      type="button"
                      key={p.id}
                      aria-pressed={links.includes(p.id)}
                      className={links.includes(p.id) ? "is-on" : ""}
                      onClick={() => setLinks((l) => (l.includes(p.id) ? l.filter((x) => x !== p.id) : [...l, p.id]))}
                    >
                      {p.name}
                    </button>
                  ))}
                </div>
              )}
              <span className="db-hint">{t(links.length ? "db.linkProjectsHint" : "db.linkProjectsNone")}</span>
            </div>
          )}

          {error && (
            <p role="alert" className="db-error">
              {error}
            </p>
          )}
        </section>
      </div>

      <footer className="db-form-foot">
        {editing &&
          (removing ? (
            <span className="db-remove">
              <span>{removeNote()}</span>
              <button type="button" className="btn small" onClick={() => setRemoving(false)}>
                {t("common.cancel")}
              </button>
              <button
                type="button"
                className="btn small primary danger"
                onClick={() =>
                  void (project ? db.unlink(project.id, editing.id) : db.remove(editing.id)).then(removed, (e) => setError(errorMessage(t, e)))
                }
              >
                {t(project ? "db.unlink" : "project.removeAction")}
              </button>
            </span>
          ) : (
            <button type="button" className="link-btn db-danger-link" onClick={() => setRemoving(true)}>
              {t(project ? "db.removeFromProject" : "db.removeConnection")}
            </button>
          ))}
        {!removing && busy && <small className="db-hint">{t("db.connecting")}</small>}
        {!removing && !busy && checked && (
          <small className="db-checked" role="status">
            <Check size={13} strokeWidth={2.4} />
            {checked.tables === null
              ? t("db.testedSlow", { driver: driverName, version: checked.version, ms: checked.elapsedMs })
              : t("db.tested", { driver: driverName, version: checked.version, ms: checked.elapsedMs, count: checked.truncated ? checked.tables + "+" : checked.tables })}
          </small>
        )}
        {!removing && !busy && checked?.superuser && <small className="db-hint db-superuser">{t("db.superuser")}</small>}
        <span className="grow" />
        {onCancel && (
          <button type="button" className="btn" onClick={onCancel}>
            {t("common.cancel")}
          </button>
        )}
        <button
          type="button"
          className="btn"
          disabled={!!busy}
          onClick={(e) => {
            // The browser's own check of the required fields, as for saving.
            if (e.currentTarget.form?.reportValidity()) void work("test");
          }}
        >
          {t("db.test")}
        </button>
        <button type="submit" className="btn primary" disabled={!!busy}>
          {editing ? t("db.save") : t("db.connect")}
        </button>
      </footer>
    </form>
  );
}
