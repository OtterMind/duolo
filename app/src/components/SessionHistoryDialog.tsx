import { useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from "react";
import { AlertCircle, Check, Copy, Ellipsis, FolderPlus, History, Info, RefreshCw, SlidersHorizontal } from "lucide-react";
import { errorMessage, useI18n } from "../i18n";
import { api, type HistoricalSession, type Project, type SessionTurn } from "../lib/api";
import { desktopOnly, folderEntry } from "../lib/folderMenu";
import { hosts, projectOn } from "../lib/hosts";
import { isSsh } from "../lib/remoteLinks";
import { useModalFocus } from "../lib/modal";
import { AgentIcon } from "./AgentIcon";
import { ContextMenu, type MenuEntry } from "./ContextMenu";

interface Props {
  /** The project it opened from; null: every folder. */
  project: string | null;
  projects: Project[];
  onClose(): void;
  /** A task to open: the one just imported, or the one already resuming the session. */
  onImported(task: number): Promise<void>;
}

type Scope = "project" | "all";
type Sort = "updated" | "created";
type Group = "none" | "folder" | "agent";

/** How the list is shown, kept between openings. */
export interface HistoryView {
  /** Agents left out. */
  hidden: string[];
  sort: Sort;
  group: Group;
  hideEmpty: boolean;
}

export const VIEW_KEY = "duolo.sessionHistory.view";
const DEFAULT_VIEW: HistoryView = { hidden: [], sort: "updated", group: "none", hideEmpty: true };

function loadView(): HistoryView {
  try {
    const saved = JSON.parse(localStorage.getItem(VIEW_KEY) ?? "null") as Partial<HistoryView> | null;
    return { ...DEFAULT_VIEW, ...(saved ?? {}) };
  } catch {
    return DEFAULT_VIEW;
  }
}

function saveView(view: HistoryView) {
  try {
    localStorage.setItem(VIEW_KEY, JSON.stringify(view));
  } catch {
    // Not kept: it is only how the list looks.
  }
}

/** One agent's listing: still reading, its sessions, or not readable. */
type Listing = { state: "loading" } | { state: "done"; sessions: HistoricalSession[]; more: boolean } | { state: "failed" };

const PAGE = 50;

/** Unix seconds a date can be made of: unknown (0) and out-of-range ones (which would throw) are not shown. */
const validTime = (at: number) => at > 0 && at <= 8.64e12;

const keyOf = (row: HistoricalSession) => `${row.host ?? ""}\0${row.kind}\0${row.folder}\0${row.id}`;

/**
 * Every agent's sessions, in a project or in every folder, newest first (like Orca's Agent Session History). Pick one
 * to resume it in place in its own folder (adding that folder as a project when none has it), or open the task
 * already resuming it.
 */
export function SessionHistoryDialog(props: Props) {
  const { projects, onClose } = props;
  const { locale, t } = useI18n();
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  useModalFocus(input);
  const known = (id: string | null) => !!id && projects.some((p) => p.id === id);
  const [project, setProject] = useState(known(props.project) ? props.project! : projects[0]?.id ?? "");
  const [scope, setScope] = useState<Scope>(known(props.project) ? "project" : "all");
  const connected = hosts().filter((info) => info.status.state === "connected");
  const [host, setHost] = useState("");
  const [all, setAll] = useState(false);
  const [agents, setAgents] = useState<[string, string][] | null>(null);
  const [listings, setListings] = useState<Record<string, Listing>>({});
  const [error, setError] = useState<unknown>(null);
  const [view, setViewState] = useState(loadView);
  const [viewMenu, setViewMenu] = useState(false);
  const viewAnchor = useRef<HTMLSpanElement>(null);
  const viewToggle = useRef<HTMLButtonElement>(null);
  /** Closes the view options; the focus in them goes back to their button, not to the page behind. */
  const closeViewMenu = () => {
    if (viewAnchor.current?.contains(document.activeElement)) viewToggle.current?.focus();
    setViewMenu(false);
  };
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState("");
  const [limit, setLimit] = useState(PAGE);
  const [busy, setBusy] = useState(false);
  const [revision, setRevision] = useState(0);
  const [menu, setMenu] = useState<{ at: { x: number; y: number }; row: HistoricalSession } | null>(null);
  const [details, setDetails] = useState(false);
  const [turns, setTurns] = useState<SessionTurn[] | "loading" | "failed">("loading");
  const [copied, setCopied] = useState("");
  /** Resume commands fetched when a session is picked: the clipboard is written in the click itself, which a
   * system web view may require (a write after waiting for the backend can be refused). */
  const [commands, setCommands] = useState<Record<string, { text: string } | { error: unknown }>>({});
  const date = useMemo(() => new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }), [locale]);
  const byId = useMemo(() => new Map(projects.map((p) => [p.id, p])), [projects]);
  const setView = (next: HistoryView) => {
    setViewState(next);
    saveView(next);
  };

  // Each agent is read on its own and shown as soon as it answers: a slow one doesn't hold up the others.
  const scopeProject = scope === "project" ? project : null;
  const scopeHost = scope === "project" ? projectOn(project)?.host ?? "" : host;
  useEffect(() => {
    let active = true;
    setAgents(null);
    setListings({});
    setError(null);
    setSelected("");
    setLimit(PAGE);
    api.historyAgents(scopeHost || undefined).then((found) => {
      if (!active) return;
      setAgents(found);
      setListings(Object.fromEntries(found.map(([id]) => [id, { state: "loading" } as Listing])));
      for (const [id] of found) {
        api.sessionHistory(scopeProject, id, all, scopeHost || undefined).then(
          (history) => {
            if (active) setListings((now) => ({ ...now, [id]: { state: "done", ...history } }));
          },
          () => {
            if (active) setListings((now) => ({ ...now, [id]: { state: "failed" } }));
          },
        );
      }
    }, (err) => { if (active) setError(err); });
    return () => { active = false; };
  }, [scopeProject, scopeHost, all, revision]);

  const names = useMemo(() => new Map(agents ?? []), [agents]);
  const sessions = useMemo(
    () => Object.values(listings).flatMap((listing) => (listing.state === "done" ? listing.sessions : [])),
    [listings],
  );
  const loading = !agents || Object.values(listings).some((listing) => listing.state === "loading");
  const done = Object.values(listings).filter((listing) => listing.state !== "loading").length;
  const failed = (agents ?? []).filter(([id]) => listings[id]?.state === "failed").map(([, name]) => name);
  const more = Object.values(listings).some((listing) => listing.state === "done" && listing.more);

  const projectName = (row: HistoricalSession) => (row.project ? byId.get(row.project)?.name ?? "" : "");
  /** The project and the folder inside it; the full folder when it is in none, or in a worktree elsewhere. */
  const where = (row: HistoricalSession) => {
    const name = projectName(row);
    if (!name || row.inside == null) return row.folder;
    const inside = row.inside;
    if (scope === "project") return inside;
    if (inside === row.folder) return `${name} · ${row.folder}`;
    return inside ? `${name} / ${inside}` : name;
  };

  /** When it was last updated or created, as the list is sorted. */
  const at = (row: HistoricalSession) => (view.sort === "created" ? row.created : row.updated);
  const counts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const row of sessions) counts.set(row.kind, (counts.get(row.kind) ?? 0) + 1);
    return counts;
  }, [sessions]);
  const matches = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const rows = sessions.filter((row) => !view.hidden.includes(row.kind)
      && !(view.hideEmpty && row.empty && row.task == null)
      && (!needle || [row.title, row.id, names.get(row.kind) ?? row.kind, row.folder, projectName(row)]
        .some((text) => text.toLowerCase().includes(needle))));
    rows.sort((a, b) => at(b) - at(a) || a.id.localeCompare(b.id));
    if (view.group === "none") return rows;
    // A group stays where its newest session is.
    const groupOf = (row: HistoricalSession) => (view.group === "agent" ? row.kind : row.folder);
    const order = new Map<string, number>();
    rows.forEach((row) => { if (!order.has(groupOf(row))) order.set(groupOf(row), order.size); });
    return rows.sort((a, b) => order.get(groupOf(a))! - order.get(groupOf(b))!);
  }, [sessions, view, query, names, byId]);
  const shown = matches.slice(0, limit);
  const current = matches.find((row) => keyOf(row) === selected) ?? null;
  const groupTitle = (row: HistoricalSession) =>
    view.group === "agent" ? names.get(row.kind) ?? row.kind : view.group === "folder" ? where(row) || row.folder : "";

  const currentKey = current ? keyOf(current) : "";
  useEffect(() => {
    if (!viewMenu) return;
    const outside = (e: Event) => {
      if (!viewAnchor.current?.contains(e.target as Node)) closeViewMenu();
    };
    window.addEventListener("pointerdown", outside);
    window.addEventListener("focusin", outside);
    return () => {
      window.removeEventListener("pointerdown", outside);
      window.removeEventListener("focusin", outside);
    };
  }, [viewMenu]);
  useEffect(() => {
    if (!details || !current) return;
    let active = true;
    setTurns("loading");
    api.sessionPreview(current.folder, current.kind, current.id, current.host).then(
      (found) => { if (active) setTurns(found); },
      () => { if (active) setTurns("failed"); },
    );
    return () => { active = false; };
  }, [details, currentKey]);

  useEffect(() => {
    if (!current || commands[currentKey]) return;
    let active = true;
    const key = currentKey;
    api.resumeCommand(current.folder, current.kind, current.id, current.host).then(
      (text) => { if (active) setCommands((now) => ({ ...now, [key]: { text } })); },
      (error) => { if (active) setCommands((now) => ({ ...now, [key]: { error } })); },
    );
    return () => { active = false; };
  }, [currentKey]);

  const resume = async (row = current) => {
    if (!row || busy) return;
    setBusy(true);
    try {
      await props.onImported(row.task ?? await api.importSession(row.project, row.folder, row.kind, row.id, row.host));
    } catch (err) {
      setError(err);
      setBusy(false);
    }
  };
  const copy = (what: string, text: string) => {
    navigator.clipboard.writeText(text).then(
      () => {
        setCopied(what);
        setTimeout(() => setCopied((now) => (now === what ? "" : now)), 1500);
      },
      (err) => setError(err),
    );
  };
  /** Copies the resume command fetched for `row`; it is fetched when the row is picked, before any click. */
  const copyCommand = (row: HistoricalSession) => {
    const command = commands[keyOf(row)];
    if (command && "text" in command) copy("command", command.text);
    else if (command) setError(command.error);
    // Still being fetched (picked a moment ago): written once it comes, which most web views still allow.
    else void api.resumeCommand(row.folder, row.kind, row.id, row.host).then((text) => copy("command", text), setError);
  };
  const resumeLabel = (row: HistoricalSession | null) =>
    row?.task != null ? "history.openTask" : row && !row.project ? "history.addAndResume" : "history.resume";
  const actions = (row: HistoricalSession): MenuEntry[] => [
    { label: t(resumeLabel(row)), run: () => void resume(row) },
    { sep: true },
    { label: t("history.copyCommand"), run: () => copyCommand(row) },
    { label: t("history.copyId"), run: () => copy("id", row.id) },
    ...(row.log ? [
      { label: t("history.copyLog"), run: () => copy("log", row.log!) },
      ...(__WEB__ || isSsh(row.host) ? [] : [{ label: t("history.revealLog"), run: () => void api.reveal(row.log!, row.host).catch(setError) }]),
    ] : []),
    { sep: true },
    ...desktopOnly<MenuEntry>(
      folderEntry(t, row.folder, row.host, setError),
      { label: t("task.openTerminal"), run: () => void api.openTerminal(row.folder, row.host).catch(setError) },
      { sep: true },
    ),
    { label: t("history.details"), run: () => { setSelected(keyOf(row)); setDetails(true); } },
  ];
  const openMenu = (e: ReactMouseEvent, row: HistoricalSession) => {
    e.preventDefault();
    e.stopPropagation();
    if (busy) return;
    setSelected(keyOf(row));
    setMenu({ at: { x: e.clientX, y: e.clientY }, row });
  };
  const move = (by: number) => {
    if (!shown.length) return;
    const at = shown.findIndex((row) => keyOf(row) === selected);
    const next = at < 0 ? (by > 0 ? 0 : shown.length - 1) : Math.max(0, Math.min(shown.length - 1, at + by));
    setSelected(keyOf(shown[next]));
    list.current?.querySelector(`[data-index="${next}"]`)?.scrollIntoView({ block: "nearest" });
  };
  const close = () => { if (!busy) onClose(); };
  const reset = () => { setLimit(PAGE); setSelected(""); };
  const changeView = (next: HistoryView) => {
    setView(next);
    reset();
  };
  const toggleAgent = (id: string) =>
    changeView({ ...view, hidden: view.hidden.includes(id) ? view.hidden.filter((h) => h !== id) : [...view.hidden, id] });

  return (
    <div className="scrim" onMouseDown={close} onKeyDown={(e) => {
      if (e.nativeEvent.isComposing || busy || menu) return;
      if (e.key === "Escape") {
        if (viewMenu) closeViewMenu();
        else close();
      } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        if (e.target instanceof HTMLSelectElement) return;
        e.preventDefault();
        move(e.key === "ArrowDown" ? 1 : -1);
      } else if (e.key === "Enter" && current && !viewMenu
        && !(e.target instanceof HTMLSelectElement || e.target instanceof HTMLButtonElement)) {
        e.preventDefault();
        void resume();
      }
    }}>
      <div className="dialog session-history" role="dialog" aria-labelledby="history-title" onMouseDown={(e) => e.stopPropagation()}>
        <div className="history-bar">
          <History size={16} />
          <h2 className="grow" id="history-title">{t("history.title")}</h2>
          {projects.length > 0 && (
            <span className="settings-segmented" role="tablist">
              {(["project", "all"] as const).map((s) => (
                <button key={s} role="tab" aria-selected={scope === s} className={scope === s ? "is-on" : undefined}
                  disabled={busy} onClick={() => { setScope(s); setAll(false); }}>
                  {t(s === "project" ? "history.scopeProject" : "history.scopeAll")}
                </button>
              ))}
            </span>
          )}
          <button className="icon-btn" title={t("changes.refresh")} aria-label={t("changes.refresh")}
            disabled={busy || loading} onClick={() => setRevision((r) => r + 1)}>
            <RefreshCw size={14} />
          </button>
        </div>
        <div className="history-bar">
          {scope === "project" ? (
            <select className="text-input" aria-label={t("newTask.project")} disabled={busy} value={project}
              onChange={(e) => { setProject(e.target.value); setAll(false); }}>
              {projects.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
            </select>
          ) : connected.length > 0 && (
            <select className="text-input" aria-label={t("history.computer")} disabled={busy} value={host}
              onChange={(e) => { setHost(e.target.value); setAll(false); }}>
              <option value="">{t("history.thisComputer")}</option>
              {connected.map((info) => <option key={info.id} value={info.id}>{info.name}</option>)}
            </select>
          )}
          <input type="search" className="text-input grow" ref={input} placeholder={t("history.search")} value={query}
            disabled={busy} onChange={(e) => { setQuery(e.target.value); reset(); }} />
          <span className="history-view-anchor" ref={viewAnchor}>
            <button ref={viewToggle} className="icon-btn" title={t("history.view")} aria-label={t("history.view")} aria-expanded={viewMenu}
              aria-pressed={view.hidden.length > 0 || view.group !== "none" || view.sort !== "updated" || !view.hideEmpty}
              onClick={() => (viewMenu ? closeViewMenu() : setViewMenu(true))}>
              <SlidersHorizontal size={14} />
            </button>
            {viewMenu && (
              <div className="menu history-view" role="group" aria-label={t("history.view")}>
                <div className="history-view-head">
                  <b className="grow">{t("history.agents")}</b>
                  <button className="link-btn" onClick={() => changeView({ ...view, hidden: [] })}>
                    {t("history.selectAll")}
                  </button>
                  <button className="link-btn" onClick={() => changeView({ ...view, hidden: (agents ?? []).map(([id]) => id) })}>
                    {t("history.clear")}
                  </button>
                </div>
                {(agents ?? []).map(([id, name]) => (
                  <label key={id} className="history-view-row">
                    <input type="checkbox" checked={!view.hidden.includes(id)} onChange={() => toggleAgent(id)} />
                    <AgentIcon kind={id} size={14} />
                    <span className="grow">{name}</span>
                    <small>{listings[id]?.state === "loading" ? "…" : counts.get(id) ?? 0}</small>
                  </label>
                ))}
                <hr className="menu-sep" />
                <label className="history-view-row">
                  <span className="grow">{t("history.sort")}</span>
                  <select className="text-input" value={view.sort} onChange={(e) => changeView({ ...view, sort: e.target.value as Sort })}>
                    <option value="updated">{t("history.sortUpdated")}</option>
                    <option value="created">{t("history.sortCreated")}</option>
                  </select>
                </label>
                <label className="history-view-row">
                  <span className="grow">{t("history.group")}</span>
                  <select className="text-input" value={view.group} onChange={(e) => changeView({ ...view, group: e.target.value as Group })}>
                    <option value="none">{t("history.groupNone")}</option>
                    <option value="folder">{t("history.groupFolder")}</option>
                    <option value="agent">{t("history.groupAgent")}</option>
                  </select>
                </label>
                <label className="history-view-row">
                  <input type="checkbox" checked={view.hideEmpty} onChange={(e) => changeView({ ...view, hideEmpty: e.target.checked })} />
                  <span className="grow">{t("history.hideEmpty")}</span>
                </label>
                <button className="btn" onClick={() => changeView(DEFAULT_VIEW)}>{t("history.resetView")}</button>
              </div>
            )}
          </span>
        </div>
        <div className="history-list" ref={list}>
          {error != null && !agents ? <p role="alert">{errorMessage(t, error)}</p>
            : !agents ? <p role="status">{t("changes.loading")}</p>
            : !agents.length ? <p>{t("history.noAgents")}</p>
            : !matches.length ? (loading ? null : <p>{t(sessions.length ? "settings.noMatch" : scope === "project" ? "history.empty" : "history.emptyAll")}</p>)
            : shown.map((row, index) => {
              const key = keyOf(row);
              const heading = groupTitle(row);
              const first = view.group !== "none" && (index === 0 || groupTitle(shown[index - 1]) !== heading);
              return (
                <div key={key}>
                  {first && <h3 className="history-group ellipsis" title={heading}>{heading}</h3>}
                  <div className="history-row" role="option" aria-selected={selected === key} data-index={index}
                    title={row.folder} onClick={() => !busy && setSelected(key)} onDoubleClick={() => void resume(row)}
                    onMouseDown={(e) => { e.preventDefault(); input.current?.focus(); }}
                    onContextMenu={(e) => openMenu(e, row)}>
                    <AgentIcon kind={row.kind} size={16} />
                    <span className="grow">
                      <span className="ellipsis">{row.title}</span>
                      <small className="ellipsis">
                        {[names.get(row.kind) ?? row.kind, where(row), row.title !== row.id ? row.id : ""].filter(Boolean).join(" · ")}
                      </small>
                    </span>
                    {row.task != null ? <span className="history-badge">{t("history.imported")}</span>
                      : !row.project && <span className="history-badge">{t("history.newProject")}</span>}
                    {row.empty && <span className="history-badge">{t("history.emptyBadge")}</span>}
                    {validTime(at(row)) && <time>{date.format(at(row) * 1000)}</time>}
                    {selected === key && <Check size={15} />}
                    <button className="icon-btn history-more" title={t("history.actions")} aria-label={t("history.actions")}
                      disabled={busy} onClick={(e) => openMenu(e, row)}>
                      <Ellipsis size={14} />
                    </button>
                  </div>
                </div>
              );
            })}
          {matches.length > limit && (
            <button className="btn" onClick={() => setLimit(limit + PAGE)}>{t("common.more")}</button>
          )}
        </div>
        {loading && !!agents?.length && (
          <p className="history-status" role="status">
            <RefreshCw size={12} className="spin" /> {t("history.scanning", { done, total: agents.length })}
          </p>
        )}
        {!loading && more && (
          <p className="history-status">
            <span className="grow">{t("history.more")}</span>
            <button className="link-btn" disabled={busy} onClick={() => setAll(true)}>{t("history.loadAll")}</button>
          </p>
        )}
        {failed.length > 0 && (
          <p className="history-warn" role="status">
            <AlertCircle size={13} /> {t("history.failed", { names: failed.join(", ") })}
          </p>
        )}
        {error != null && agents && (
          <p className="history-warn" role="alert"><AlertCircle size={13} /> {errorMessage(t, error)}</p>
        )}
        {current && details && (
          <div className="history-details">
            <dl>
              <dt>{t("history.folder")}</dt>
              <dd className="selectable">{current.folder}</dd>
              <dt>{t("history.sessionId")}</dt>
              <dd className="selectable">{current.id}</dd>
              {current.log && (<><dt>{t("history.log")}</dt><dd className="selectable">{current.log}</dd></>)}
            </dl>
            <div className="history-turns">
              {turns === "loading" ? <p role="status">{t("changes.loading")}</p>
                : turns === "failed" || !turns.length ? <p>{t("history.noTurns")}</p>
                : turns.map((turn, i) => (
                  <div key={i} className={`history-turn${turn.user ? " is-user" : ""}`}>
                    <b>{turn.user ? t("history.you") : names.get(current.kind) ?? current.kind}</b>
                    <p className="selectable">{turn.text}</p>
                  </div>
                ))}
            </div>
          </div>
        )}
        {current && current.task == null && (
          <div className="history-note">
            {current.project ? (
              <>
                <p>{t("history.inPlace")}</p>
                <p className="selectable">{current.folder}</p>
              </>
            ) : (
              <p><FolderPlus size={12} /> {t("history.addsProject", { folder: current.folder })}</p>
            )}
          </div>
        )}
        <div className="dialog-actions">
          {current && (
            <>
              <button className="icon-btn" title={t("history.details")} aria-label={t("history.details")} aria-pressed={details}
                onClick={() => setDetails(!details)}>
                <Info size={14} />
              </button>
              <button className="icon-btn" title={t(copied === "command" ? "newTask.copied" : "history.copyCommand")}
                aria-label={t("history.copyCommand")} disabled={!commands[currentKey]}
                onClick={() => copyCommand(current)}>
                {copied === "command" ? <Check size={14} /> : <Copy size={14} />}
              </button>
            </>
          )}
          <span className="grow" />
          <button className="btn" disabled={busy} onClick={close}>{t("common.cancel")}</button>
          <button className="btn primary" disabled={busy || !current} onClick={() => void resume()}>
            {t(busy ? "common.pleaseWait" : resumeLabel(current))}
          </button>
        </div>
        {menu && <ContextMenu at={menu.at} entries={actions(menu.row)} onDismiss={() => setMenu(null)} />}
      </div>
    </div>
  );
}
