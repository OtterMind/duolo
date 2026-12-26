import { useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import {
  FileCode2,
  FileDiff,
  FileSearch,
  Folder,
  Maximize2,
  Minimize2,
  PanelBottom,
  PanelRight,
  Plus,
  SquareTerminal,
  X,
} from "lucide-react";

import { useT } from "../i18n";
import type { Agent, Diff, Task, TaskAction, TaskPanel } from "../lib/api";
import type { AgentOption, EnvStatus } from "../lib/agents";
import { kbd } from "../lib/platform";
import { pluginIcon } from "../lib/pluginIcons";
import {
  isShellTab,
  pluginActionId,
  pluginTabId,
  shellAgentId,
  shellTabId,
  type SidePanelState,
  type SideTabId,
} from "../lib/sidePanel";
import { AgentTerminal } from "./AgentTerminal";
import { Popover } from "./AgentMenu";
import { ChangesPanel } from "./ChangesPanel";
import type { ConfirmSpec } from "./Confirm";
import { FilesPanel } from "./FilesPanel";
import { PluginTaskPanel } from "./PluginTaskPanel";
import { ReviewPanel } from "./ReviewPanel";

interface TabDescriptor {
  id: SideTabId;
  label: string;
  shortcut?: string;
  icon: ReactNode;
  plugin?: boolean;
}

const MAC_MODS = new Set(["⌘", "⌥", "⇧", "⌃"]);

/** Split a formatted shortcut string into per-keycap display tokens. */
export function shortcutParts(shortcut: string): string[] {
  if (!shortcut) return [];
  if (shortcut.includes("+") && shortcut.length > 1 && !MAC_MODS.has(shortcut[0])) {
    return shortcut.split("+").filter(Boolean);
  }
  const parts: string[] = [];
  let i = 0;
  while (i < shortcut.length && MAC_MODS.has(shortcut[i])) {
    parts.push(shortcut[i]);
    i++;
  }
  if (i < shortcut.length) parts.push(shortcut.slice(i));
  return parts;
}

export function SidePanel({
  task,
  project,
  agents,
  envStatus,
  diff,
  localAgent,
  panelActions,
  state,
  width,
  shells,
  onSelectTab,
  onOpenTab,
  onNewShellTab,
  onCloseTab,
  onToggleExpand,
  onCollapse,
  onDockTerminal,
  onPickFile,
  onKeepFile,
  onCloseFiles,
  onRenameFiles,
  onConfirm,
  onCloseTask,
  onSent,
  onNative,
  onError,
}: {
  task: Task;
  project: string;
  agents: AgentOption[];
  envStatus: EnvStatus;
  diff: Diff | null;
  localAgent: boolean;
  panelActions: TaskAction[];
  state: SidePanelState;
  width: string;
  shells: Agent[];
  onSelectTab(tab: SideTabId): void;
  onOpenTab(tab: SideTabId): void;
  onNewShellTab(): void;
  onCloseTab(tab: SideTabId): void;
  onToggleExpand(): void;
  onCollapse(): void;
  onDockTerminal(): void;
  onPickFile?(path: string | null): void;
  onKeepFile?(path: string): void;
  onCloseFiles?(path: string): void;
  onRenameFiles?(from: string, to: string): void;
  onConfirm?(spec: ConfirmSpec): void;
  onCloseTask(): void;
  onSent(): void;
  onNative(view: NonNullable<TaskPanel["native"]>): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [addOpen, setAddOpen] = useState(false);
  const [addMenuStyle, setAddMenuStyle] = useState<CSSProperties | undefined>(undefined);
  const addAnchorRef = useRef<HTMLSpanElement>(null);
  const openFileName = state.file?.path.split(/[\\/]/).pop() || null;

  const descriptors: TabDescriptor[] = [
    ...(!task.inPlace
      ? [
          {
            id: "changes" as const,
            label: t("changes.title"),
            shortcut: kbd("⌘D"),
            icon: <FileDiff size={13} strokeWidth={1.7} />,
          },
        ]
      : []),
    {
      id: "files",
      label: t("files.title"),
      shortcut: kbd("⌘⇧E"),
      icon: <Folder size={13} strokeWidth={1.7} />,
    },
    {
      id: "terminal",
      label: t("sidePanel.terminal"),
      shortcut: kbd("⌃`"),
      icon: <SquareTerminal size={13} strokeWidth={1.7} />,
    },
    ...(!task.inPlace
      ? [
          {
            id: "review" as const,
            label: t("menu.review"),
            shortcut: kbd("⌘⇧R"),
            icon: <FileSearch size={13} strokeWidth={1.7} />,
          },
        ]
      : []),
    ...panelActions.map((a) => {
      const Icon = pluginIcon(a.icon);
      return {
        id: pluginTabId(a.id),
        label: a.panel?.title || a.title,
        shortcut: a.shortcut ? kbd(a.shortcut) : undefined,
        icon: <Icon size={13} strokeWidth={1.7} />,
        plugin: true,
      };
    }),
  ];

  const shellIndexById = new Map(shells.map((s, i) => [s.id, { shell: s, index: i }]));
  const shellDescriptors: TabDescriptor[] = shells.map((shell, i) => ({
    id: shellTabId(shell.id),
    label: shell.setup ? t("shell.setupTab") : shells.length > 1 ? t("shell.tab", { n: i + 1 }) : t("sidePanel.terminal"),
    icon: <SquareTerminal size={13} strokeWidth={1.7} />,
  }));

  const byId = new Map<SideTabId, TabDescriptor>([
    ...descriptors.map((d) => [d.id, d] as const),
    ...shellDescriptors.map((d) => [d.id, d] as const),
  ]);
  if (openFileName) {
    byId.set("files", {
      id: "files",
      label: openFileName,
      shortcut: kbd("⌘⇧E"),
      icon: <FileCode2 size={13} strokeWidth={1.7} />,
    });
  }
  const openTabs = state.tabs.filter((id) => byId.has(id));
  useLayoutEffect(() => {
    if (!addOpen) {
      setAddMenuStyle(undefined);
      return;
    }
    const anchor = addAnchorRef.current;
    if (!anchor) return;
    const rect = anchor.getBoundingClientRect();
    // Flip menu to align with the button's right edge when left-aligned placement would overflow the viewport.
    if (rect.left + 220 > window.innerWidth - 8) {
      setAddMenuStyle({ right: 0, left: "auto" });
    } else {
      setAddMenuStyle(undefined);
    }
  }, [addOpen, openTabs.length]);
  const active = state.active && openTabs.includes(state.active) ? state.active : (openTabs[0] ?? null);
  const stamp = diff ? `${diff.files}:${diff.insertions}:${diff.deletions}` : "";
  const activePlugin = pluginActionId(active);
  const activeShellId = shellAgentId(active);
  const activeShell =
    activeShellId !== null
      ? (shellIndexById.get(activeShellId)?.shell ?? null)
      : active === "terminal"
        ? (shells[shells.length - 1] ?? null)
        : null;

  const builtinChoices = descriptors.filter((d) => !d.plugin);
  const pluginChoices = descriptors.filter((d) => d.plugin);

  return (
    <aside
      className={`side-panel ${state.expanded ? "is-expanded" : ""}`}
      style={state.open ? { width } : undefined}
      hidden={!state.open}
      aria-label={t("sidePanel.title")}
    >
      <header className="sp-header">
        <div className="sp-tabs-wrap">
          <div className="sp-tabs" role="tablist">
            {openTabs.map((id) => {
              const meta = byId.get(id)!;
              const isActive = id === active;
              return (
                <div
                  key={id}
                  role="tab"
                  tabIndex={0}
                  aria-selected={isActive}
                  className={`sp-tab ${isActive ? "is-on" : ""}`}
                  onClick={() => onSelectTab(id)}
                  onKeyDown={(e) => e.key === "Enter" && onSelectTab(id)}
                >
                  <span className="sp-tab-ico">{meta.icon}</span>
                  <span className="sp-tab-label">{meta.label}</span>
                  <button
                    type="button"
                    className="sp-tab-close"
                    title={t("sidePanel.closeTab")}
                    aria-label={t("sidePanel.closeTab")}
                    onClick={(e) => {
                      e.stopPropagation();
                      onCloseTab(id);
                    }}
                  >
                    <X size={11} strokeWidth={1.9} />
                  </button>
                </div>
              );
            })}
          </div>
          {/* Keep the add-tab trigger outside `.sp-tabs` (`overflow-x: auto`) so its dropdown is never clipped. */}
          <span ref={addAnchorRef} className="dropdown-anchor sp-add-anchor">
            <button
              type="button"
              className="icon-btn"
              title={t("sidePanel.addTab")}
              aria-label={t("sidePanel.addTab")}
              aria-expanded={addOpen}
              onClick={() => setAddOpen((o) => !o)}
            >
              <Plus size={14} strokeWidth={1.75} />
            </button>
            {addOpen && (
              <Popover style={addMenuStyle} onClose={() => setAddOpen(false)}>
                <div className="menu-list sp-add-menu">
                  {builtinChoices.map((item) => (
                    <button
                      key={item.id}
                      type="button"
                      className="menu-item"
                      onClick={() => {
                        setAddOpen(false);
                        if (item.id === "terminal") onNewShellTab();
                        else onOpenTab(item.id);
                      }}
                    >
                      <span className="sp-menu-ico">{item.icon}</span>
                      <span className="grow">{item.label}</span>
                      {item.shortcut && <kbd>{item.shortcut}</kbd>}
                    </button>
                  ))}
                  {pluginChoices.length > 0 && <div className="menu-sep" />}
                  {pluginChoices.map((item) => (
                    <button
                      key={item.id}
                      type="button"
                      className="menu-item"
                      onClick={() => {
                        setAddOpen(false);
                        onOpenTab(item.id);
                      }}
                    >
                      <span className="sp-menu-ico">{item.icon}</span>
                      <span className="grow">{item.label}</span>
                      {item.shortcut && <kbd>{item.shortcut}</kbd>}
                    </button>
                  ))}
                </div>
              </Popover>
            )}
          </span>
        </div>
        <div className="sp-head-actions">
          {isShellTab(active) && (
            <button
              type="button"
              className="icon-btn"
              title={t("sidePanel.dockBottom")}
              aria-label={t("sidePanel.dockBottom")}
              onClick={onDockTerminal}
            >
              <PanelBottom size={14} strokeWidth={1.75} />
            </button>
          )}
          {active != null && (
            <button
              type="button"
              className="icon-btn"
              title={t(state.expanded ? "sidePanel.restoreWidth" : "sidePanel.expandWidth")}
              aria-label={t(state.expanded ? "sidePanel.restoreWidth" : "sidePanel.expandWidth")}
              onClick={onToggleExpand}
            >
              {state.expanded ? <Minimize2 size={13} strokeWidth={1.75} /> : <Maximize2 size={13} strokeWidth={1.75} />}
            </button>
          )}
          <button
            type="button"
            className="icon-btn"
            title={`${t("sidePanel.hide")} (${kbd("⌘⌥B")})`}
            aria-label={t("sidePanel.hide")}
            onClick={onCollapse}
          >
            <PanelRight size={14} strokeWidth={1.75} />
          </button>
        </div>
      </header>

      <div className="sp-body">
        {state.open && active == null && (
          <div className="sp-empty">
            <div className="sp-empty-list">
              {descriptors.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  className="sp-empty-item"
                  onClick={() => onOpenTab(item.id)}
                >
                  <span className="sp-empty-ico">{item.icon}</span>
                  <span className="sp-empty-label">{item.label}</span>
                  {item.id === "changes" && diff && diff.files > 0 && (
                    <span className="sp-empty-stat mono">
                      <span className="ins">+{diff.insertions}</span>
                      <span className="del">−{diff.deletions}</span>
                    </span>
                  )}
                  {item.shortcut && (
                    <span className="sp-empty-keys">
                      {shortcutParts(item.shortcut).map((part, i) => (
                        <kbd key={i} className="sp-empty-kbd">
                          {part}
                        </kbd>
                      ))}
                    </span>
                  )}
                </button>
              ))}
            </div>
          </div>
        )}

        {state.open && active === "changes" && !task.inPlace && (
          <ChangesPanel
            task={task}
            stamp={stamp}
            width="100%"
            embedded
            onClose={onCollapse}
            onCloseTask={onCloseTask}
            onSent={onSent}
            onError={onError}
          />
        )}

        {state.open && active === "files" && (
          <FilesPanel
            key={`files:${task.id}`}
            task={task}
            stamp={stamp}
            file={state.file}
            files={state.files}
            passing={state.passing}
            onSelectedChange={onPickFile}
            onKeepFile={onKeepFile}
            onCloseFiles={onCloseFiles}
            onRenameFiles={onRenameFiles}
            onConfirm={onConfirm}
            onError={onError}
          />
        )}

        {state.open && isShellTab(active) && activeShell && (
          <AgentTerminal
            key={`${task.id}:${activeShell.id}`}
            task={task}
            agent={activeShell}
            onError={onError}
          />
        )}

        {state.open && active === "review" && !task.inPlace && (
          <ReviewPanel
            task={task}
            agents={agents}
            envStatus={envStatus}
            embedded
            onError={onError}
            onClose={onCollapse}
          />
        )}

        <PluginTaskPanel
          key={`plugin:${task.id}`}
          project={project}
          enabled={localAgent}
          task={task.id}
          embedded
          activeOverride={state.open ? activePlugin : null}
          onNative={onNative}
        />
      </div>
    </aside>
  );
}
