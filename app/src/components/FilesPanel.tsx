import { useEffect, useMemo, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  ExternalLink,
  FileCode2,
  FilePlus2,
  FileText,
  Folder,
  FolderOpen,
  ListCollapse,
  ListTree,
  MoreHorizontal,
  Search,
  X,
} from "lucide-react";

import { errorMessage, useT } from "../i18n";
import { api, type Task, type TaskFileEntry } from "../lib/api";
import { isUnder, mention, nameOf, parentOf } from "../lib/filePaths";
import {
  clampTreeWidth,
  DEFAULT_TREE_WIDTH,
  loadTreeWidth,
  MAX_TREE_WIDTH,
  MIN_TREE_WIDTH,
  resizeTreeWidth,
  saveTreeWidth,
} from "../lib/filesTree";
import { writerOf } from "../lib/format";
import { folderEntry } from "../lib/folderMenu";
import { isSsh } from "../lib/remoteLinks";
import { composing } from "../lib/platform";
import type { OpenFile } from "../lib/sidePanel";
import { terminalFor } from "../lib/terminals";
import { dropAllUnsaved, dropUnsaved, moveUnsaved, unsavedIn, unsavedOf, useUnsaved } from "../lib/unsaved";
import { saveDocument, savingOf, useDocument } from "../lib/useDocument";
import { useSaveKey } from "../lib/useSaveKey";
import { useViewerPrefs } from "../lib/viewerPrefs";
import { Popover } from "./AgentMenu";
import type { ConfirmSpec } from "./Confirm";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { DocumentPane, DocumentTools } from "./DocumentPane";
import { useOptionalTaskContext } from "./TaskContext";

const PREFS_KEY = "duolo.filesPanel.prefs";
function joinWorktreePath(root: string, rel: string): string {
  const isWin = /^[A-Za-z]:[/\\]/.test(root) || root.includes("\\");
  const sep = isWin ? "\\" : "/";
  const normRoot = isWin ? root.replaceAll("/", "\\") : root;
  const isDriveRoot = isWin && /^[A-Za-z]:\\$/.test(normRoot);
  const base = normRoot === "/" || isDriveRoot ? normRoot : normRoot.replace(/[\\/]+$/, "");
  const cleanRel = rel.replace(/^[\\/]+/, "");
  const tail = isWin ? cleanRel.replaceAll("/", "\\") : cleanRel;
  if (!tail) return base;
  return base.endsWith(sep) ? `${base}${tail}` : `${base}${sep}${tail}`;
}

type GitStatus = "added" | "modified";

interface TreeNode {
  name: string;
  path: string;
  dir: boolean;
  children: TreeNode[];
  status: GitStatus | null;
}

const CODE_EXT: Record<string, true> = {
  ts: true, tsx: true, js: true, jsx: true, mjs: true, cjs: true, rs: true, py: true, go: true,
  java: true, kt: true, swift: true, c: true, cc: true, cpp: true, h: true, hpp: true, cs: true,
  rb: true, php: true, sh: true, zsh: true, bash: true, sql: true, json: true, toml: true,
  yaml: true, yml: true, css: true, scss: true, html: true, xml: true, svelte: true, vue: true,
};

function isCodeFile(name: string): boolean {
  const dot = name.lastIndexOf(".");
  return dot > 0 && CODE_EXT[name.slice(dot + 1).toLowerCase()] === true;
}

function buildTree(entries: TaskFileEntry[], statusMap: Map<string, GitStatus>): TreeNode[] {
  const root: TreeNode[] = [];
  const byPath = new Map<string, TreeNode>();

  for (const entry of entries) {
    const slash = entry.path.lastIndexOf("/");
    const parentPath = slash >= 0 ? entry.path.slice(0, slash) : "";
    const name = slash >= 0 ? entry.path.slice(slash + 1) : entry.path;
    const node: TreeNode = {
      name,
      path: entry.path,
      dir: entry.dir,
      children: [],
      status: entry.dir ? null : (statusMap.get(entry.path) ?? null),
    };
    byPath.set(entry.path, node);
    const parent = parentPath ? byPath.get(parentPath) : null;
    if (parent) parent.children.push(node);
    else root.push(node);
  }

  // Propagate child git status upward so parent directories display status dots like Claude Desktop.
  const propagate = (nodes: TreeNode[]): GitStatus | null => {
    let agg: GitStatus | null = null;
    for (const node of nodes) {
      const s = node.dir ? propagate(node.children) : node.status;
      if (node.dir) node.status = s;
      if (s === "modified") agg = "modified";
      else if (s === "added" && agg !== "modified") agg = "added";
    }
    return agg;
  };
  propagate(root);
  return root;
}

function filterTree(nodes: TreeNode[], query: string): TreeNode[] {
  const out: TreeNode[] = [];
  for (const node of nodes) {
    if (node.dir) {
      const matchedChildren = filterTree(node.children, query);
      if (node.name.toLowerCase().includes(query) || matchedChildren.length > 0) {
        out.push({ ...node, children: matchedChildren });
      }
    } else if (node.path.toLowerCase().includes(query)) {
      out.push(node);
    }
  }
  return out;
}

export function FilesPanel({
  task,
  stamp,
  file: opened,
  files = [],
  passing,
  onSelectedChange,
  onKeepFile,
  onCloseFiles,
  onRenameFiles,
  onConfirm,
  onError,
}: {
  task: Task;
  stamp: string;
  /** The file to show: one opened from a link, or picked here before the tab was hidden. */
  file?: OpenFile | null;
  /** The files with a tab, and the one of them the next file opened replaces (see `SidePanelState`). */
  files?: string[];
  passing?: string | null;
  onSelectedChange?(path: string | null): void;
  onKeepFile?(path: string): void;
  /** Closes a file's tab, or those of a folder's files. */
  onCloseFiles?(path: string): void;
  onRenameFiles?(from: string, to: string): void;
  onConfirm?(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [entries, setEntries] = useState<TaskFileEntry[] | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [loading, setLoading] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [statusMap, setStatusMap] = useState<Map<string, GitStatus>>(() => new Map());
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(opened?.path ?? null);
  const [line, setLine] = useState(opened?.line);
  // A file opened from a link gets the room; the tree is one click away.
  const [showTree, setShowTree] = useState(!opened || !!opened.picked);
  const [prefs, updatePrefs] = useViewerPrefs(PREFS_KEY);
  const [moreOpen, setMoreOpen] = useState(false);
  const [contextMenu, setContextMenu] = useState<{ at: { x: number; y: number }; node: TreeNode } | null>(null);
  /** The name being typed in the tree: of something new in the folder `at`, or a new one for `at`. */
  const [naming, setNaming] = useState<Naming | null>(null);
  const [copied, setCopied] = useState(false);
  const [treeWidth, setTreeWidth] = useState<number>(loadTreeWidth);
  const [splitWidth, setSplitWidth] = useState(0);
  const [dragging, setDragging] = useState(false);
  const filterRef = useRef<HTMLInputElement>(null);
  const splitRef = useRef<HTMLDivElement>(null);
  const treeWidthRef = useRef(treeWidth);
  treeWidthRef.current = treeWidth;
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const copyTimer = useRef<number | null>(null);
  const latest = useRef(0);
  const taskCtx = useOptionalTaskContext();

  const pickFile = (path: string | null) => {
    setSelected(path);
    setLine(undefined);
    onSelectedChange?.(path);
  };

  useEffect(() => {
    if (!opened) return;
    setSelected(opened.path);
    setLine(opened.line);
  }, [opened?.opened, opened?.path]);

  const load = () => {
    const call = ++latest.current;
    setLoading(true);
    api
      .taskFiles(task.id)
      .then((res) => {
        if (call !== latest.current) return;
        setFailure(null);
        setEntries(res.entries);
        setTruncated(res.truncated);
      })
      .catch((err) => {
        if (call === latest.current) setFailure(errorMessage(t, err));
      })
      .finally(() => {
        if (call === latest.current) setLoading(false);
      });

    if (task.inPlace) {
      setStatusMap(new Map());
      return;
    }
    api
      .taskChanges(task.id)
      .then((changes) => {
        if (call !== latest.current) return;
        const map = new Map<string, GitStatus>();
        for (const f of changes.files) {
          if (f.kind === "added") map.set(f.path, "added");
          else if (f.kind === "modified" || f.kind === "renamed") map.set(f.path, "modified");
        }
        setStatusMap(map);
      })
      .catch(() => {
        // Status dots are optional metadata; file browsing still works without git diff.
      });
  };

  useEffect(() => {
    latest.current++;
    setEntries(null);
    setTruncated(false);
    setLoading(false);
    setFailure(null);
    setStatusMap(new Map());
    setExpanded(new Set());
    setQuery("");
    setContextMenu(null);
  }, [task.id]);

  useEffect(() => {
    return () => {
      latest.current++;
        if (copyTimer.current != null) window.clearTimeout(copyTimer.current);
      dragCleanupRef.current?.();
    };
  }, []);

  useEffect(() => {
    const el = splitRef.current;
    if (!el) return;
    const measure = () => setSplitWidth(el.getBoundingClientRect().width);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(load, [task.id, stamp]);

  /** A file just made here: its editor takes the keyboard. */
  const fresh = useRef<string | null>(null);
  useEffect(() => {
    // Returning to it later should respect the user's chosen preview mode.
    if (selected !== fresh.current) fresh.current = null;
  }, [selected]);
  const doc = useDocument({
    place: task,
    path: selected,
    line,
    opened: opened?.opened,
    fresh: selected !== null && fresh.current === selected,
    stamp,
    prefs,
    setPrefs: updatePrefs,
    onEdited: onKeepFile,
    onSaved: load,
    onError,
  });
  useUnsaved();
  const panelRef = useRef<HTMLDivElement>(null);
  useSaveKey(panelRef, () => void doc.save());
  // Also those with changes from before a restart, so nothing unsaved is out of sight.
  const tabs = [...files, ...unsavedIn(task).filter((path) => !files.includes(path))];

  const tree = useMemo(() => buildTree(entries ?? [], statusMap), [entries, statusMap]);
  const needle = query.trim().toLowerCase();
  const shownTree = useMemo(() => (needle ? filterTree(tree, needle) : tree), [tree, needle]);

  const toggleDir = (path: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  const nameRow = (depth: number) =>
    naming && (
      <div key="naming" className="files-tree-row files-tree-naming" style={{ paddingLeft: `${22 + depth * 12}px` }}>
        {naming.kind === "folder" ? <Folder size={13} strokeWidth={1.6} /> : <FileText size={13} strokeWidth={1.6} />}
        <NameInput
          initial={naming.kind === "rename" ? nameOf(naming.at) : ""}
          label={t(naming.kind === "folder" ? "files.newFolder" : naming.kind === "rename" ? "files.rename" : "files.newFile")}
          onDone={(name) => void giveName(name)}
        />
      </div>
    );

  const renderNodes = (nodes: TreeNode[], depth: number): ReactNode =>
    nodes.map((node) => {
      if (naming?.kind === "rename" && naming.at === node.path) return nameRow(depth);
      const namedHere = naming && naming.kind !== "rename" && naming.at === node.path;
      const isOpen = needle.length > 0 || expanded.has(node.path);
      const statusCls = node.status === "added" ? "is-added" : node.status === "modified" ? "is-modified" : "";
      if (node.dir) {
        return (
          <div key={node.path}>
            <button
              type="button"
              className={`files-tree-row ${statusCls}`}
              style={{ paddingLeft: `${8 + depth * 12}px` }}
              onClick={() => toggleDir(node.path)}
              onContextMenu={(e) => {
                e.preventDefault();
                setContextMenu({ at: { x: e.clientX, y: e.clientY }, node });
              }}
              title={node.path}
              data-context={contextMenu?.node.path === node.path ? "true" : undefined}
            >
              <span className="files-tree-chev">
                {isOpen ? <ChevronDown size={12} strokeWidth={1.75} /> : <ChevronRight size={12} strokeWidth={1.75} />}
              </span>
              {isOpen ? <FolderOpen size={13} strokeWidth={1.6} /> : <Folder size={13} strokeWidth={1.6} />}
              <span className="files-tree-name ellipsis">{node.name}</span>
              {node.status && <span className={`files-status-dot is-${node.status}`} />}
            </button>
            {namedHere && nameRow(depth + 1)}
            {isOpen && node.children.length > 0 && renderNodes(node.children, depth + 1)}
          </div>
        );
      }
      return (
        <button
          key={node.path}
          type="button"
          className={`files-tree-row ${statusCls} ${selected === node.path ? "is-on" : ""}`}
          style={{ paddingLeft: `${22 + depth * 12}px` }}
          onClick={() => pickFile(node.path)}
          onDoubleClick={() => onKeepFile?.(node.path)}
          onContextMenu={(e) => {
            e.preventDefault();
            setContextMenu({ at: { x: e.clientX, y: e.clientY }, node });
          }}
          title={node.path}
          data-context={contextMenu?.node.path === node.path ? "true" : undefined}
        >
          {isCodeFile(node.name) ? <FileCode2 size={13} strokeWidth={1.6} /> : <FileText size={13} strokeWidth={1.6} />}
          <span className="files-tree-name ellipsis">{node.name}</span>
          {node.status && (
            <span className={`files-status-letter is-${node.status}`}>{node.status === "added" ? "A" : "M"}</span>
          )}
        </button>
      );
    });

  const segments = selected ? selected.split(/[\\/]/).filter(Boolean) : [];
  const openOutside = (path: string) => void api.openDocument(path, task).catch(onError);
  const copyPath = () => {
    if (!selected) return;
    void navigator.clipboard
      .writeText(selected)
      .then(() => {
        if (copyTimer.current != null) window.clearTimeout(copyTimer.current);
        setCopied(true);
        copyTimer.current = window.setTimeout(() => {
          copyTimer.current = null;
          setCopied(false);
        }, 1200);
      })
      .catch(() => {});
  };

  const focusFilter = () => {
    setShowTree(true);
    window.requestAnimationFrame(() => filterRef.current?.focus());
  };

  const writer = writerOf(task) ?? task.agents[0];
  const attachToAgent = (relPath: string) => {
    if (!writer) return;
    if (writer.surface === "chat") {
      taskCtx?.appendText(mention(relPath));
      return;
    }
    const key = { task: task.id, agent: writer.id };
    void api
      .sendText(key, mention(relPath), false)
      .then(() => terminalFor(key)?.term.focus())
      .catch(onError);
  };

  const startNaming = (next: Naming) => {
    setShowTree(true);
    // Filtering temporarily opens matching paths. Keep the name input visible when the filter clears.
    setQuery("");
    const folder = next.kind === "rename" ? parentOf(next.at) : next.at;
    if (folder) {
      const folders = folder.split("/").map((_, i, all) => all.slice(0, i + 1).join("/"));
      setExpanded((prev) => new Set([...prev, ...folders]));
    }
    setNaming(next);
  };
  const giveName = async (name: string | null) => {
    const asked = naming;
    setNaming(null);
    if (!asked || !name) return;
    try {
      if (asked.kind === "rename") {
        const folder = parentOf(asked.at);
        const to = folder ? `${folder}/${name}` : name;
        if (to === asked.at) return;
        // What is still being written goes to the name it has now.
        await Promise.all(unsavedIn(task, asked.at).map((path) => savingOf(task, path)));
        await api.renameDocument(asked.at, to, task);
        moveUnsaved(task, asked.at, to);
        onRenameFiles?.(asked.at, to);
        setSelected((path) => (path && isUnder(path, asked.at) ? to + path.slice(asked.at.length) : path));
      } else {
        const path = asked.at ? `${asked.at}/${name}` : name;
        await api.createDocument(path, task, asked.kind === "folder");
        if (asked.kind === "file") {
          fresh.current = path;
          pickFile(path);
          onKeepFile?.(path);
        }
      }
      load();
    } catch (err) {
      onError(err);
    }
  };
  const remove = (node: TreeNode) => {
    onConfirm?.({
      title: t("files.trashTitle", { name: node.name }),
      body: t(node.dir ? "files.trashFolder" : "files.trashFile"),
      action: t("files.trash"),
      danger: true,
      run: async () => {
        await api.trashDocument(node.path, task);
        dropAllUnsaved(task, node.path);
        closed(node.path);
        load();
      },
    });
  };
  const closed = (path: string) => {
    onCloseFiles?.(path);
    if (!selected || !isUnder(selected, path)) return;
    const left = tabs.filter((tab) => !isUnder(tab, path));
    const at = tabs.slice(0, tabs.indexOf(selected)).filter((tab) => left.includes(tab)).length;
    pickFile(left[Math.min(at, left.length - 1)] ?? null);
  };
  const closeTab = (path: string) => {
    if (!unsavedOf(task, path) || !onConfirm) return closed(path);
    onConfirm({
      title: t("editor.closeTitle", { name: nameOf(path) }),
      body: t("editor.closeBody"),
      action: t("editor.save"),
      other: {
        label: t("editor.dontSave"),
        run: async () => {
          dropUnsaved(task, path);
          closed(path);
        },
      },
      run: async () => {
        await saveDocument(task, path);
        closed(path);
      },
    });
  };

  // A browser only looks at files (docs/design/web-client.md), and so does the desktop at a server's.
  const canChange = !__WEB__ && !isSsh(task.host);

  const contextEntries = (node: TreeNode): MenuEntry[] => {
    const fullPath = joinWorktreePath(task.worktree, node.path);
    const dirFullPath = node.dir ? fullPath : joinWorktreePath(task.worktree, parentOf(node.path));
    const items: MenuEntry[] = [];
    if (writer) {
      items.push({ label: t("files.attachContext"), kbd: "@", run: () => attachToAgent(node.path) }, { sep: true });
    }
    const folder = node.dir ? node.path : parentOf(node.path);
    if (canChange) {
      items.push(
        { label: t("files.newFile"), run: () => startNaming({ kind: "file", at: folder }) },
        { label: t("files.newFolder"), run: () => startNaming({ kind: "folder", at: folder }) },
        { label: t("files.rename"), run: () => startNaming({ kind: "rename", at: node.path }) },
        { sep: true },
      );
    }
    items.push(
      { label: t("files.copyRelativePath"), run: () => void navigator.clipboard.writeText(node.path).catch(() => {}) },
      { label: t("files.copyFullPath"), run: () => void navigator.clipboard.writeText(fullPath).catch(() => {}) },
    );
    if (__WEB__) return items;
    items.push({ sep: true }, folderEntry(t, isSsh(task.host) ? dirFullPath : fullPath, task.host, onError));
    if (!node.dir) {
      items.push({
        label: t("files.openDefault"),
        run: () => openOutside(node.path),
      });
    }
    items.push({
      label: t("task.openTerminal"),
      run: () => void api.openTerminal(dirFullPath, task.host).catch(onError),
    });
    // Another host's files have no trash to get them back from.
    if (onConfirm && !task.host) items.push({ sep: true }, { label: t("files.trash"), danger: true, run: () => remove(node) });
    return items;
  };

  const effectiveTreeWidth = clampTreeWidth(treeWidth, splitWidth);
  const startTreeResize = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    dragCleanupRef.current?.();
    const startX = e.clientX;
    const containerW = splitRef.current?.getBoundingClientRect().width ?? splitWidth;
    const startW = clampTreeWidth(treeWidthRef.current, containerW);
    let latestW = startW;
    const prevCursor = document.body.style.cursor;
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
    setDragging(true);

    const stop = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      window.removeEventListener("mouseup", stop);
      window.removeEventListener("blur", stop);
      document.body.style.cursor = prevCursor;
      document.body.style.userSelect = prevUserSelect;
      setDragging(false);
      saveTreeWidth(latestW);
      dragCleanupRef.current = null;
    };
    const onMove = (ev: PointerEvent) => {
      if ((ev.buttons & 1) === 0) {
        stop();
        return;
      }
      const next = resizeTreeWidth(startW, ev.clientX - startX, prefs.treePosition, containerW);
      latestW = next;
      setTreeWidth(next);
    };

    dragCleanupRef.current = stop;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
    window.addEventListener("mouseup", stop);
    window.addEventListener("blur", stop);
  };
  const resetTreeWidth = () => {
    const containerW = splitRef.current?.getBoundingClientRect().width ?? splitWidth;
    const reset = clampTreeWidth(DEFAULT_TREE_WIDTH, containerW);
    setTreeWidth(reset);
    saveTreeWidth(reset);
  };

  const treeHiddenCls = showTree ? (prefs.treePosition === "left" ? "is-tree-left" : "") : "is-tree-hidden";
  return (
    <div className="files-panel" ref={panelRef}>
      {tabs.length > 1 || (tabs.length === 1 && unsavedOf(task, tabs[0])) ? (
        <div className="files-tabs" role="tablist">
          {tabs.map((path) => (
            <div
              key={path}
              role="tab"
              tabIndex={0}
              aria-selected={path === selected}
              className={`files-tab ${path === selected ? "is-on" : ""} ${path === passing ? "is-passing" : ""} ${unsavedOf(task, path) ? "is-unsaved" : ""}`}
              title={unsavedOf(task, path) ? `${path} · ${t("editor.unsaved")}` : path}
              onClick={() => pickFile(path)}
              onDoubleClick={() => onKeepFile?.(path)}
              onKeyDown={(e) => e.target === e.currentTarget && e.key === "Enter" && pickFile(path)}
              onAuxClick={(e) => e.button === 1 && closeTab(path)}
            >
              <span className="ellipsis">{nameOf(path)}</span>
              <button
                type="button"
                className="files-tab-close"
                title={t("sidePanel.closeTab")}
                aria-label={t("sidePanel.closeTab")}
                onClick={(e) => {
                  e.stopPropagation();
                  closeTab(path);
                }}
              >
                <X size={11} strokeWidth={1.9} />
              </button>
            </div>
          ))}
        </div>
      ) : null}
      <div className="sp-subbar">
        <span className="grow ellipsis files-crumb" title={selected ?? undefined}>
          {segments.map((seg, i) => (
            <span key={i}>
              {i > 0 && <span className="files-crumb-sep"> / </span>}
              <span className={i === segments.length - 1 ? "files-crumb-name" : "meta"}>{seg}</span>
            </span>
          ))}
        </span>
        <DocumentTools doc={doc} />
        {selected && (
          <>
            {!__WEB__ && (
              <button type="button" className="icon-btn" title={t("files.openDefault")} onClick={() => openOutside(selected)}>
                <ExternalLink size={13} strokeWidth={1.75} />
              </button>
            )}
            <button type="button" className="icon-btn" title={t("files.copyPath")} onClick={copyPath}>
              {copied ? <Check size={13} strokeWidth={1.75} /> : <Copy size={13} strokeWidth={1.75} />}
            </button>
          </>
        )}
        <button
          type="button"
          className="icon-btn"
          title={t("files.collapseAll")}
          disabled={expanded.size === 0}
          onClick={() => setExpanded(new Set())}
        >
          <ListCollapse size={13} strokeWidth={1.75} />
        </button>
        <button
          type="button"
          className={`icon-btn ${showTree ? "is-on" : ""}`}
          title={t("files.showTree")}
          aria-pressed={showTree}
          onClick={() => setShowTree((s) => !s)}
        >
          <ListTree size={13} strokeWidth={1.75} />
        </button>
        <span className="dropdown-anchor">
          <button
            type="button"
            className={`icon-btn ${moreOpen ? "is-on" : ""}`}
            title={t("files.moreOptions")}
            aria-label={t("files.moreOptions")}
            aria-expanded={moreOpen}
            onClick={() => setMoreOpen((o) => !o)}
          >
            <MoreHorizontal size={14} strokeWidth={1.75} />
          </button>
          {moreOpen && (
            <Popover style={{ right: 0, left: "auto" }} onClose={() => setMoreOpen(false)}>
              <div className="menu-list files-more-menu">
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => {
                    setMoreOpen(false);
                    focusFilter();
                  }}
                >
                  <span className="grow">{t("files.goToFile")}</span>
                </button>
                <div className="menu-sep" />
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => setShowTree((s) => !s)}
                >
                  <span className="grow">{t("files.showTree")}</span>
                  <span className="files-menu-check">{showTree && <Check size={13} strokeWidth={2} />}</span>
                </button>
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => updatePrefs({ treePosition: prefs.treePosition === "right" ? "left" : "right" })}
                >
                  <span className="grow">{t("files.treePosition")}</span>
                  <span className="files-menu-val">
                    {t(prefs.treePosition === "right" ? "files.treeRight" : "files.treeLeft")}
                  </span>
                </button>
                <button
                  type="button"
                  className="menu-item"
                  disabled={expanded.size === 0}
                  onClick={() => {
                    setExpanded(new Set());
                    setMoreOpen(false);
                  }}
                >
                  <span className="grow">{t("files.collapseAll")}</span>
                </button>
                <div className="menu-sep" />
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => updatePrefs({ wordWrap: !prefs.wordWrap })}
                >
                  <span className="grow">{t("files.wordWrap")}</span>
                  <span className="files-menu-check">{prefs.wordWrap && <Check size={13} strokeWidth={2} />}</span>
                </button>
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => updatePrefs({ showWhitespace: !prefs.showWhitespace })}
                >
                  <span className="grow">{t("files.showWhitespace")}</span>
                  <span className="files-menu-check">
                    {prefs.showWhitespace && <Check size={13} strokeWidth={2} />}
                  </span>
                </button>
                <button
                  type="button"
                  className="menu-item"
                  onClick={() => updatePrefs({ scrollPastEnd: !prefs.scrollPastEnd })}
                >
                  <span className="grow">{t("files.scrollPastEnd")}</span>
                  <span className="files-menu-check">
                    {prefs.scrollPastEnd && <Check size={13} strokeWidth={2} />}
                  </span>
                </button>
                <div className="menu-sep" />
                <button
                  type="button"
                  className="menu-item"
                  disabled={loading}
                  onClick={() => {
                    setMoreOpen(false);
                    doc.refresh();
                    load();
                  }}
                >
                  <span className="grow">{t("changes.refresh")}</span>
                </button>
              </div>
            </Popover>
          )}
        </span>
      </div>
      <div
        ref={splitRef}
        className={`files-split ${treeHiddenCls} ${dragging ? "is-resizing" : ""}`}
        style={{ "--files-tree-width": `${effectiveTreeWidth}px` } as CSSProperties}
      >
        <div className="files-viewer">
          {!selected ? (
            <div className="files-empty">
              <Folder size={22} strokeWidth={1.5} className="dim" />
              <div className="files-empty-title">{t("files.emptyTitle")}</div>
              <div className="files-empty-hint">{t("files.emptyHint")}</div>
            </div>
          ) : (
            <DocumentPane doc={doc} prefs={prefs} focus={fresh.current === selected} onOpenOutside={openOutside} />
          )}
        </div>
        {showTree && (
          <div
            className={`files-resizer ${dragging ? "is-dragging" : ""}`}
            role="separator"
            aria-orientation="vertical"
            aria-label={t("files.showTree")}
            aria-valuenow={effectiveTreeWidth}
            aria-valuemin={MIN_TREE_WIDTH}
            aria-valuemax={MAX_TREE_WIDTH}
            onPointerDown={startTreeResize}
            onDoubleClick={resetTreeWidth}
          />
        )}
        {showTree && (
          <div className="files-tree-col">
            <div className="files-filter-wrap">
              <Search size={12} strokeWidth={1.75} className="files-filter-ico" />
              <input
                ref={filterRef}
                type="text"
                className="files-filter"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("files.filterPlaceholder")}
                aria-label={t("files.filterPlaceholder")}
              />
              {canChange && (
                <button
                  type="button"
                  className="icon-btn"
                  title={t("files.newFile")}
                  aria-label={t("files.newFile")}
                  onClick={() => startNaming({ kind: "file", at: selected && entries?.some((e) => e.path === selected) ? parentOf(selected) : "" })}
                >
                  <FilePlus2 size={14} strokeWidth={1.75} />
                </button>
              )}
            </div>
            <div className="files-tree">
              {entries == null && failure ? (
                <p className="review-note changes-empty changes-error selectable">{failure}</p>
              ) : entries == null ? (
                <p className="review-note changes-empty">{t("changes.loading")}</p>
              ) : shownTree.length === 0 && !naming ? (
                <p className="review-note changes-empty">{t("files.noMatch")}</p>
              ) : (
                <>
                  {naming && naming.kind !== "rename" && !naming.at && nameRow(0)}
                  {renderNodes(shownTree, 0)}
                  {truncated && <p className="files-tree-more meta">{t("files.truncated")}</p>}
                </>
              )}
            </div>
          </div>
        )}
      </div>
      {contextMenu && (
        <ContextMenu
          at={contextMenu.at}
          entries={contextEntries(contextMenu.node)}
          onDismiss={() => setContextMenu(null)}
        />
      )}
    </div>
  );
}

interface Naming {
  kind: "file" | "folder" | "rename";
  at: string;
}

/** A name typed in place: ↵ or leaving takes it, Esc doesn't. */
export function NameInput({ initial, label, onDone }: { initial: string; label: string; onDone(name: string | null): void }) {
  const input = useRef<HTMLInputElement>(null);
  const done = useRef(false);
  useEffect(() => {
    const el = input.current!;
    el.focus();
    // The name without its extension, which usually stays.
    const dot = initial.lastIndexOf(".");
    el.setSelectionRange(0, dot > 0 ? dot : initial.length);
    el.scrollIntoView({ block: "nearest" });
  }, []);
  const finish = (name: string | null) => {
    if (done.current) return;
    done.current = true;
    onDone(name);
  };
  return (
    <input
      ref={input}
      type="text"
      className="files-name-input"
      defaultValue={initial}
      aria-label={label}
      placeholder={label}
      spellCheck={false}
      onClick={(e) => e.stopPropagation()}
      onBlur={(e) => finish(e.currentTarget.value.trim())}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (composing(e.nativeEvent)) return;
        if (e.key === "Enter") finish(e.currentTarget.value.trim());
        else if (e.key === "Escape") finish(null);
      }}
    />
  );
}
