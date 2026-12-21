import { useCallback, useEffect, useRef, useState } from "react";
import { Download, FolderGit2, FolderPlus, Plus, X } from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

import { useT } from "../i18n";
import { api, type Repo } from "../lib/api";
import { projectOn } from "../lib/hosts";
import { useModalFocus } from "../lib/modal";
import { composing } from "../lib/platform";
import { BranchName, RepoBranchMenu } from "./BranchMenu";

const ICON = { size: 14, strokeWidth: 1.75 } as const;

/**
 * A project's repositories, in its settings: the branch new tasks start from in each, taking one added from elsewhere
 * off, and adding more (a new one, one cloned into the project, or one already on this computer). Opened from the
 * project's menu and from Manage repositories in the new task panel.
 */
export function ProjectReposDialog({
  project,
  // The project folder's own repository has no path in it: it goes by the project's name.
  label = (r) => r.name || project.name,
  locked = [],
  onAdded,
  onDone,
  onError,
}: {
  project: { id: string; name: string };
  /** How a repository is named in the list (the new task panel names them by their path in the project). */
  label?(r: Repo): string;
  /** Repositories that can't be taken off right now (chosen for the task being written). */
  locked?: string[];
  /** A repository was added to the project. */
  onAdded?(path: string): void;
  onDone(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const here = !projectOn(project.id);
  const [repos, setRepos] = useState<Repo[] | null>(null);
  const [branchOf, setBranchOf] = useState<string | null>(null);
  const [adding, setAdding] = useState<"name" | "clone" | null>(null);
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const dialog = useRef<HTMLDivElement>(null);
  useModalFocus(dialog);
  // Closed (or its project left) before an addition finished: the panel beneath has moved on, so it isn't told.
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => { live.current = false; };
  }, []);

  const reload = useCallback(
    () => api.projectRepos(project.id).then(setRepos, (err) => {
      setRepos((had) => had ?? []);
      onError(err);
    }),
    [project.id, onError],
  );
  useEffect(() => {
    void reload();
  }, [reload]);
  // Escape closes what is open in it first; it never reaches the panel or window beneath.
  const layer = useRef({ branchOf, adding, onDone });
  layer.current = { branchOf, adding, onDone };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || composing(e)) return;
      e.preventDefault();
      e.stopPropagation();
      const now = layer.current;
      if (now.branchOf) setBranchOf(null);
      else if (now.adding) setAdding(null);
      else now.onDone();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  const added = async (request: Promise<string>) => {
    setBusy(true);
    try {
      const path = await request;
      if (!live.current) return;
      setAdding(null);
      setValue("");
      await reload();
      if (live.current) onAdded?.(path);
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  };
  const setBase = (repo: string, base: string | null) => {
    setBranchOf(null);
    setRepos((had) => had?.map((r) => (r.path === repo ? { ...r, base: base ?? undefined } : r)) ?? had);
    api.setRepoBase(project.id, repo, base).catch((err) => {
      onError(err);
      void reload();
    });
  };

  return (
    <div className="scrim" onMouseDown={onDone}>
      <div
        ref={dialog}
        tabIndex={-1}
        className="dialog project-repos"
        role="dialog"
        aria-labelledby="project-repos-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <h2 id="project-repos-title">{t("projectRepos.title", { project: project.name })}</h2>
        <p className="meta">{t("projectRepos.note")}</p>

        <div className="project-repos-list">
          {repos === null && <div className="meta">…</div>}
          {repos?.length === 0 && <div className="meta">{t("newTask.noRepoHint")}</div>}
          {repos?.map((r) => (
            <div key={r.path} className="project-repo">
              <FolderGit2 {...ICON} className="dim" />
              <span className="project-repo-name" title={r.path}>
                <span className="ellipsis">{label(r)}</span>
                {r.extra && <span className="meta">{t("projectRepos.fromElsewhere")}</span>}
              </span>
              <span className="grow" />
              <span className="dropdown-anchor">
                <button
                  className={`chip mono ${r.base ? "" : "dim"} ${branchOf === r.path ? "is-open" : ""}`}
                  title={t("projectRepos.baseHint", { repo: label(r) })}
                  onClick={() => setBranchOf(branchOf === r.path ? null : r.path)}
                >
                  <BranchName repo={r.path} project={project.id} base={r.base ?? null} />
                </button>
                {branchOf === r.path && (
                  <RepoBranchMenu
                    repo={r.path}
                    project={project.id}
                    selected={r.base ?? null}
                    onPick={(b) => setBase(r.path, b)}
                    onClose={() => setBranchOf(null)}
                  />
                )}
              </span>
              {r.base ? (
                <button className="icon-btn" title={t("projectRepos.resetBase")} onClick={() => setBase(r.path, null)}>
                  <X {...ICON} />
                </button>
              ) : (
                <span className="icon-btn-space" />
              )}
              <span className="project-repo-end">
                {r.extra && !locked.includes(r.path) && (
                  <button
                    className="btn ghost small"
                    title={t("newTask.removeRepo")}
                    onClick={() => api.removeProjectRepo(project.id, r.path).then(reload, onError)}
                  >
                    {t("projectRepos.remove")}
                  </button>
                )}
              </span>
            </div>
          ))}
        </div>

        {adding ? (
          <form
            className="menu-search project-repos-add"
            onSubmit={(e) => {
              e.preventDefault();
              if (!value.trim() || busy) return;
              void added(
                adding === "name"
                  ? api.addRepo(project.id, value.trim())
                  : api.cloneRepo(project.id, value.trim(), () => {}),
              );
            }}
          >
            {adding === "name" ? <Plus {...ICON} /> : <Download {...ICON} />}
            <input
              autoFocus
              value={value}
              placeholder={t(adding === "name" ? "newTask.repoName" : "newTask.cloneRepoUrl")}
              aria-label={t(adding === "name" ? "newTask.repoName" : "newTask.cloneRepoUrl")}
              onChange={(e) => setValue(e.target.value)}
            />
            {busy && <span className="status status-running" />}
          </form>
        ) : (
          <div className="project-repos-actions">
            <button className="btn small" disabled={busy} onClick={() => setAdding("name")}>
              <Plus {...ICON} />
              {t("newTask.newRepo")}
            </button>
            {repos?.length === 0 && (
              <button className="btn small" disabled={busy} onClick={() => void added(api.addRepo(project.id, null))}>
                <FolderGit2 {...ICON} />
                {t("newTask.initFolder")}
              </button>
            )}
            {/* Cloning shows its progress, and the folder picker its folders, on this computer only. */}
            {here && (
              <button className="btn small" disabled={busy} onClick={() => setAdding("clone")}>
                <Download {...ICON} />
                {t("newTask.cloneRepo")}
              </button>
            )}
            {here && (
              <button
                className="btn small"
                disabled={busy}
                onClick={async () => {
                  const picked = await openDialog({ directory: true });
                  if (typeof picked === "string") void added(api.addExistingRepo(project.id, picked));
                }}
              >
                <FolderPlus {...ICON} />
                {t("newTask.addExistingRepo")}
              </button>
            )}
          </div>
        )}

        <div className="dialog-actions">
          <button className="btn primary" onClick={onDone}>
            {t("projectRepos.done")}
          </button>
        </div>
      </div>
    </div>
  );
}
