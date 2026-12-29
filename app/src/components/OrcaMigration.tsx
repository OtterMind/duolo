import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AlertCircle, CircleCheck, Folder, RefreshCw } from "lucide-react";

import { errorMessage, useI18n } from "../i18n";
import { api, type OrcaImported, type OrcaProject, type OrcaScan, type OrcaSession } from "../lib/api";
import { listOf } from "../lib/format";
import { useModalFocus } from "../lib/modal";
import { composing } from "../lib/platform";
import { tildify } from "../lib/projects";
import { AgentIcon } from "./AgentIcon";

/** Whether Orca was used on this computer: moving over is offered only then. */
export function useOrcaFound(): boolean {
  const [found, setFound] = useState(false);
  useEffect(() => {
    let active = true;
    // Not worth an error: it is only not offered.
    api.orcaFound().then((yes) => { if (active) setFound(yes); }, () => {});
    return () => { active = false; };
  }, []);
  return found;
}

const sessionKey = (s: OrcaSession) => `${s.kind}\0${s.folder}\0${s.id}`;

/**
 * Moves over from Orca in one go: its projects and the last conversation in each of their checkouts, all chosen to
 * begin with, and the accounts signed in to there. Nothing is copied, and what Duolo already has is only shown.
 */
export function OrcaMigration({ onClose }: { onClose(): void }) {
  const { locale, t } = useI18n();
  const dialog = useRef<HTMLDivElement>(null);
  useModalFocus(dialog);
  const [scan, setScan] = useState<OrcaScan | null>(null);
  const [error, setError] = useState<unknown>(null);
  /** Taken off the list by the user: projects by path, sessions by key. */
  const [left, setLeft] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<OrcaImported | null>(null);
  useEffect(() => {
    let active = true;
    api.orcaScan().then((found) => { if (active) setScan(found); }, (err) => { if (active) setError(err); });
    return () => { active = false; };
  }, []);

  const toggle = (key: string) => setLeft((had) => {
    const next = new Set(had);
    if (!next.delete(key)) next.add(key);
    return next;
  });
  const projects = scan?.projects ?? [];
  /** Already in Duolo, or to be added. */
  const kept = (p: OrcaProject) => !p.problem && (p.project !== null || !left.has(p.path));
  const added = projects.filter((p) => p.project === null && kept(p));
  const resumed = projects.filter(kept).flatMap((p) =>
    p.sessions.filter((s) => s.task === null && !left.has(sessionKey(s))).map((s) => ({ project: p.root, ...s })));
  const accounts = scan?.accounts ?? [];
  const ready = !!scan && !busy && (added.length + resumed.length > 0 || scan.switches);

  const move = async () => {
    if (!ready) return;
    // Before the button is disabled: that drops the focus to the page, and Esc would then reach the window behind.
    dialog.current?.focus();
    setBusy(true);
    setError(null);
    try {
      const picks = resumed.map((s) => ({ project: s.project, folder: s.folder, kind: s.kind, session: s.id }));
      setDone(await api.orcaImport(added.map((p) => ({ path: p.path, root: p.root, setup: p.setup })), picks));
    } catch (err) {
      setError(err);
    }
    setBusy(false);
  };
  const close = () => { if (!busy) onClose(); };
  /** The words for a project that can't be added; the usual ones speak of a session or a task. */
  const problem = (p: OrcaProject) =>
    p.problem?.code === "projectTooBroad" ? t("orca.tooBroad")
      : p.problem?.code === "folderGone" ? t("orca.gone")
      : errorMessage(t, p.problem);
  const date = new Intl.DateTimeFormat(locale, { dateStyle: "medium" });
  const failure = (err: unknown) => (
    <p className="orca-warn" role="alert"><AlertCircle size={13} /> <span>{errorMessage(t, err)}</span></p>
  );

  return createPortal(
    <div className="scrim" onKeyDown={(e) => {
      if (e.key !== "Escape" || composing(e.nativeEvent)) return;
      e.stopPropagation();
      close();
    }}>
      <div ref={dialog} tabIndex={-1} className="dialog orca-move" role="dialog" aria-modal="true" aria-labelledby="orca-title">
        <h2 id="orca-title">{t("orca.title")}</h2>
        {done ? (
          <>
            <p className="orca-done" role="status">
              <CircleCheck size={16} /> <span>{t("orca.done", { projects: done.projects, tasks: done.tasks })}</span>
            </p>
            <p>{t("orca.keepData")}</p>
            {done.failed.length > 0 && (
              <div className="orca-list">
                <p className="orca-warn"><AlertCircle size={13} /> <span>{t("orca.failed", { count: done.failed.length })}</span></p>
                {done.failed.map(([path, err], i) => (
                  <div key={i} className="orca-failed">
                    <span className="meta">{tildify(path)}</span>
                    <span>{errorMessage(t, err)}</span>
                  </div>
                ))}
              </div>
            )}
            <div className="dialog-actions">
              <button className="btn primary" onClick={onClose}>{t("common.done")}</button>
            </div>
          </>
        ) : (
          <>
            <p>{t("orca.lead")}</p>
            {error != null && failure(error)}
            {!scan && error == null && (
              <p className="orca-status" role="status"><RefreshCw size={12} className="spin" /> {t("orca.scanning")}</p>
            )}
            {scan && (
              <div className="orca-list">
                {projects.length === 0 && <p>{t("orca.empty")}</p>}
                {projects.map((p) => (
                  <div key={p.path} className="orca-project">
                    <label className="orca-row" title={p.root}>
                      <input type="checkbox" checked={kept(p)} disabled={busy || p.project !== null || !!p.problem}
                        onChange={() => toggle(p.path)} />
                      <Folder size={14} strokeWidth={1.75} />
                      <span className="grow">
                        <span className="ellipsis">{p.name}</span>
                        <small className="ellipsis">{tildify(p.root)}</small>
                        {p.problem && <small className="orca-problem">{problem(p)}</small>}
                        {/* It runs in every new task: seen before it is taken over. */}
                        {p.project === null && !p.problem && p.setup && (
                          <small className="ellipsis" title={p.setup}>{t("orca.setup", { command: p.setup })}</small>
                        )}
                        {p.project === null && !p.problem && p.setup_left && (
                          <small className="ellipsis" title={p.setup_left}>{t("orca.setupLeft", { command: p.setup_left })}</small>
                        )}
                      </span>
                      {p.project !== null && <span className="history-badge">{t("orca.added")}</span>}
                    </label>
                    {!p.problem && p.sessions.map((s) => (
                      <label key={sessionKey(s)} className="orca-row is-session" title={s.folder}>
                        <input type="checkbox" checked={kept(p) && (s.task !== null || !left.has(sessionKey(s)))}
                          disabled={busy || !kept(p) || s.task !== null} onChange={() => toggle(sessionKey(s))} />
                        <AgentIcon kind={s.kind} size={14} />
                        <span className="grow ellipsis">{s.title}</span>
                        {s.task !== null && <span className="history-badge">{t("history.imported")}</span>}
                        {s.updated > 0 && <time>{date.format(s.updated * 1000)}</time>}
                      </label>
                    ))}
                  </div>
                ))}
              </div>
            )}
            {scan && (
              <ul className="orca-notes">
                {accounts.length > 0 && (
                  <li>{t("orca.accounts", { list: listOf(locale, accounts.map(([name, count]) => t("orca.accountCount", { name, count }))) })}</li>
                )}
                <li>{t("orca.memory")}</li>
                <li>{t("orca.older", { menu: t("history.title") })}</li>
                {scan.remote > 0 && <li>{t("orca.remote", { count: scan.remote })}</li>}
                {scan.failed.length > 0 && <li>{t("history.failed", { names: listOf(locale, scan.failed) })}</li>}
                <li>{t("orca.quitFirst")}</li>
              </ul>
            )}
            <div className="dialog-actions">
              <button className="btn" disabled={busy} onClick={close}>{t("common.cancel")}</button>
              <button className="btn primary" disabled={!ready} onClick={() => void move()}>
                {busy ? t("common.pleaseWait") : t("orca.move")}
              </button>
            </div>
          </>
        )}
      </div>
    </div>,
    document.body,
  );
}
