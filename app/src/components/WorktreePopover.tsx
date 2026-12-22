import { useEffect, useRef, useState } from "react";
import { Check, ChevronDown, Copy, Folder, FolderOpen, GitBranch } from "lucide-react";

import { useT } from "../i18n";
import { api, type Diff, type Task } from "../lib/api";
import { composing, isMac } from "../lib/platform";
import { tildify } from "../lib/projects";
import { buildWorktreeDetails } from "../lib/worktreeInfo";
import { Popover } from "./AgentMenu";

/** Clickable topbar pill showing repository/branch summary and opening a worktree details popover. */
export function WorktreeMeta({
  task,
  projectName,
  diff,
  onError,
}: {
  task: Task;
  projectName?: string;
  diff: Diff | null;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const details = buildWorktreeDetails(task, projectName);
  const revealLabel = t(isMac ? "task.reveal" : "task.openFolder");

  useEffect(() => {
    setOpen(false);
  }, [task.id]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !composing(e)) {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open]);

  const title = task.inPlace
    ? task.worktree
    : task.checkouts?.length
      ? task.checkouts.map((c) => t("task.checkoutBasedOn", { repo: c.name, branch: c.branch, base: c.base })).join("\n")
      : t("task.basedOn", { base: task.base });

  const reveal = (path: string) => {
    void api.reveal(path, task.host).catch(onError);
  };

  return (
    <div className="topbar-meta-wrap">
      <div className="dropdown-anchor topbar-meta-anchor">
        <button
          type="button"
          className={`topbar-meta topbar-meta-btn ${open ? "is-open" : ""}`}
          title={title}
          aria-haspopup="dialog"
          aria-expanded={open}
          onClick={() => setOpen((was) => !was)}
        >
          {task.inPlace ? (
            <>
              <Folder size={12} strokeWidth={1.75} />
              <span className="ellipsis">{t("task.inFolder")}</span>
            </>
          ) : (
            <>
              <GitBranch size={12} strokeWidth={1.75} />
              <span className="ellipsis">
                {task.checkouts?.length ? `${task.checkouts[0].name} · ` : task.repo && `${task.repo} · `}
                {task.branch}
              </span>
              {task.checkouts && task.checkouts.length > 1 && (
                <span className="dim">+{task.checkouts.length - 1}</span>
              )}
            </>
          )}
          <ChevronDown size={11} strokeWidth={1.75} className="topbar-meta-caret" />
        </button>
        {open && (
          <Popover className="worktree-popover" onClose={() => setOpen(false)}>
            <div className="wt-head" role="dialog" aria-label={t("worktree.title")}>
              {details.kind === "inPlace" ? t("worktree.folder") : t("worktree.title")}
            </div>
            {details.kind === "inPlace" && (
              <div className="wt-rows">
                <PathRow
                  label={t("worktree.path")}
                  path={details.path}
                  revealLabel={revealLabel}
                  onReveal={() => reveal(details.path)}
                />
              </div>
            )}
            {details.kind === "single" && (
              <div className="wt-rows">
                <div className="wt-row">
                  <span className="wt-label">{t("worktree.repo")}</span>
                  <span className="wt-value ellipsis" title={details.repo}>{details.repo}</span>
                </div>
                <div className="wt-row">
                  <span className="wt-label">{t("worktree.base")}</span>
                  <span className="wt-value mono ellipsis" title={details.base}>{details.base}</span>
                </div>
                <div className="wt-row">
                  <span className="wt-label">{t("worktree.branch")}</span>
                  <span className="wt-value mono ellipsis" title={details.branch}>{details.branch}</span>
                  <CopyValueButton value={details.branch} title={t("worktree.copyBranch")} />
                </div>
                <PathRow
                  label={t("worktree.path")}
                  path={details.path}
                  revealLabel={revealLabel}
                  onReveal={() => reveal(details.path)}
                />
              </div>
            )}
            {details.kind === "multi" && (
              <div className="wt-multi">
                <div className="wt-rows">
                  <PathRow
                    label={t("worktree.root")}
                    path={details.root}
                    revealLabel={revealLabel}
                    onReveal={() => reveal(details.root)}
                  />
                </div>
                <div className="wt-section-label">{t("worktree.repos")}</div>
                <div className="wt-repo-list">
                  {details.checkouts.map((checkout) => (
                    <div key={checkout.name} className="wt-repo-card">
                      <div className="wt-repo-head">
                        <span className="wt-repo-name ellipsis">{checkout.name}</span>
                        <span className="wt-repo-base mono ellipsis" title={t("task.basedOn", { base: checkout.base })}>
                          {checkout.base}
                        </span>
                      </div>
                      <div className="wt-repo-line">
                        <GitBranch size={11} strokeWidth={1.75} className="dim" />
                        <span className="wt-value mono ellipsis" title={checkout.branch}>{checkout.branch}</span>
                        <CopyValueButton value={checkout.branch} title={t("worktree.copyBranch")} />
                      </div>
                      <div className="wt-repo-line">
                        <Folder size={11} strokeWidth={1.75} className="dim" />
                        <span className="wt-value mono ellipsis" title={checkout.path}>{tildify(checkout.path)}</span>
                        <CopyValueButton value={checkout.path} title={t("worktree.copyPath")} />
                        <button
                          type="button"
                          className="icon-btn wt-action"
                          title={revealLabel}
                          aria-label={revealLabel}
                          onClick={() => reveal(checkout.path)}
                        >
                          <FolderOpen size={12} strokeWidth={1.75} />
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </Popover>
        )}
      </div>
      {!task.inPlace && diff && diff.files > 0 && (
        <span className="topbar-diff" data-tauri-drag-region>
          <span className="ins">+{diff.insertions}</span> <span className="del">−{diff.deletions}</span>
        </span>
      )}
    </div>
  );
}

function PathRow({
  label,
  path,
  revealLabel,
  onReveal,
}: {
  label: string;
  path: string;
  revealLabel: string;
  onReveal(): void;
}) {
  const t = useT();
  return (
    <div className="wt-row">
      <span className="wt-label">{label}</span>
      <span className="wt-value mono ellipsis" title={path}>{tildify(path)}</span>
      <div className="wt-actions">
        <CopyValueButton value={path} title={t("worktree.copyPath")} />
        <button
          type="button"
          className="icon-btn wt-action"
          title={revealLabel}
          aria-label={revealLabel}
          onClick={onReveal}
        >
          <FolderOpen size={12} strokeWidth={1.75} />
        </button>
      </div>
    </div>
  );
}

function CopyValueButton({ value, title }: { value: string; title: string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  const timer = useRef<number>();
  useEffect(() => () => window.clearTimeout(timer.current), []);

  const copy = () => {
    void navigator.clipboard.writeText(value).then(() => {
      setCopied(true);
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setCopied(false), 1500);
    }, () => {});
  };

  return (
    <button
      type="button"
      className={`icon-btn wt-action ${copied ? "is-copied" : ""}`}
      title={copied ? t("newTask.copied") : title}
      aria-label={copied ? t("newTask.copied") : title}
      onClick={copy}
    >
      {copied ? <Check size={12} strokeWidth={2} /> : <Copy size={12} strokeWidth={1.75} />}
    </button>
  );
}
