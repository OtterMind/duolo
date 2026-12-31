import { useAccountPlugins } from "../lib/accountPlugins";
import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  ChartColumn,
  Clock,
  Command as CommandIcon,
  Ellipsis,
  Folder,
  FolderOpen,
  FolderPlus,
  LayoutGrid,
  PanelLeft,
  Plus,
  Search,
  Server,
  Settings,
  SquareTerminal,
  TriangleAlert,
  Users,
  X,
  NotebookPen,
} from "lucide-react";

import { useI18n, useT } from "../i18n";
import { useDiff } from "../lib/useDiff";
import { closeShell } from "../lib/terminals";
import { api, type AppUpdate, type LanSnapshot, type NativeView, type PluginEntry, type Snapshot, type Task } from "../lib/api";
import { lanPendingCount } from "../lib/lan";
import { allTasks, findTask, isLive, listOf, reviewState, userProjects, writerOf } from "../lib/format";
import type { AgentUpdate } from "../lib/agentUpdates";
import { LogsDialog } from "./ErrorReports";
import { RenameInput } from "./RenameInput";
import { UpdatesButton } from "./UpdatesButton";
import type { ConfirmSpec } from "./Confirm";
import type { View } from "../App";
import { AgentIcon } from "./AgentIcon";
import { RunningIcon, StateIcon, StatusIcon, stateTone, useStateLabel } from "./StatusIcon";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { PAGES, WINDOWS } from "../plugins/views";
import { SideTools, TOOL_ICON, type SideTool } from "./SideTools";
import { SidebarWidgets, WidgetLauncher } from "./Widgets";
import { useEntries, useViews } from "../lib/bundledPlugins";
import { pluginIcon } from "../lib/pluginIcons";
import { toggleDock, useDockOpen } from "../lib/dock";
import { panelContext } from "../lib/pluginContext";
import { ProjectReposDialog } from "./ProjectReposDialog";
import { ProjectSetupDialog } from "./ProjectSetupDialog";
import { rememberSettingsTab } from "./SettingsDialog";
import { ProviderUsageRows, UsageMeter } from "./UsageMeter";
import { usePhoneEntry } from "./PhoneEntry";
import { decideCount } from "./Bot";
import { DuoloMark } from "./DuoloMark";
import { composing, isMac, kbd, macWindow, modKey } from "../lib/platform";
import { beginPaneDrag } from "../lib/paneDrag";
import { startEdgeResize } from "../lib/paneResize";
import { onViewRequest } from "../lib/viewRequests";
import { WallpaperLayer } from "./WallpaperLayer";
import { onWindowsDrive, useHosts } from "../lib/hosts";
import { useStatusText } from "./WslSettings";
import { isSsh } from "../lib/remoteLinks";
import { desktopOnly, folderEntry } from "../lib/folderMenu";

/** A project still being cloned (Add Project, finished before the clone): shown above the projects until added. */
export interface CloningProjectView {
  name: string;
  percent: number;
}

/** A task being made: shown under its project until it is in the snapshot. */
export interface PreparingTask {
  key: number;
  project: string;
  /** The request's first line; empty for a blank task. */
  title: string;
  /** The repositories it is made in, when more than one. */
  repos: string[];
}

interface Props {
  collapsed?: boolean;
  onToggleCollapse?(): void;
  snap: Snapshot | null;
  lan?: LanSnapshot | null;
  preparing: PreparingTask[];
  cloning: CloningProjectView | null;
  /** Asks the user first (changing a running task's account now). */
  onConfirm(spec: ConfirmSpec): void;
  /** 打开设置。 */
  onOpenSettings(): void;
  /** 能直接安装的 Duolo 新版本：齿轮旁边多一个"更新并重启"的小图标。 */
  appUpdate: AppUpdate | null;
  /** 正在下载、安装新版本。 */
  updating: boolean;
  onInstallUpdate(): void;
  /** Installed agents with a newer release: counted on the same button. */
  agentUpdates: AgentUpdate[];
  onDismissAgentUpdate(agent: string, version: string): void;
  onRefreshEnv(): void;
  view: View;
  /** 每次变化时把焦点放到搜索框（⌘K）。 */
  focusSearch: number;
  onNewTask(project?: string): void;
  /** Search found no task: a new one with what was typed (a quick task with ⌥). */
  onNewTaskWith(text: string, quick: boolean): void;
  onHistory(project: string): void;
  onOpenTask(task: number): void;
  /** 并排在右侧的任务（不并排时为空）。 */
  panes: number[];
  /** 并排看这个项目的全部任务。 */
  onShowProject(project: string): void;
  /** 从 Duolo 移除项目（会先确认）。 */
  onRemoveProject(project: string): void;
  /** 打开定时任务页面；`project` 不为空时只看这个项目的。 */
  onAutomations(project: string | null): void;
  /** Opens the token usage page. */
  onTokens(): void;
  /** Opens the notes page. */
  onNotes(): void;
  /** Opens the LAN peers page. */
  onPeers?(): void;
  /** The plugin page shown for the whole app, by view name. */
  page: NativeView | null;
  /** Opens a plugin's page: for a project, beside a task, or for the whole app. Without a view, closes it; so does
   *  asking for the one beside the task already, unless it is to be kept. */
  onPage(view: NativeView | null, project: string | null, task: number | null, keep?: boolean): void;
  /** 把任务从并排的格子里拿掉（任务不关）。 */
  onClosePane(task: number): void;
  /** 打开任务，在它下方开一个终端。 */
  onOpenShell(task: number): void;
  /** 打开任务，选中它下方的某个终端。 */
  onOpenShellTab(task: number, agent: number): void;
  /** 放在旁边一格（⌘ 点任务）。 */
  onOpenBeside(task: number): void;
  onOpenReview(task: number): void;
  /** 打开调度 bot（第一次打开时新建）。 */
  onOpenBot(): void;
  /** 交给另一个 Agent：审阅、接力或分出新任务。 */
  onHandoff(task: number): void;
  onCloseTask(task: number): void;
  onAddProject(): void;
  onJumpToWaiting(): void;
  /** ⌘K 搜索框里也能搜到的命令。 */
  commands: SearchCommand[];
  onError(err: unknown): void;
}

/** 搜索框里能搜到的一条命令：名字、快捷键（macOS 写法）和执行。 */
export interface SearchCommand {
  id: string;
  label: string;
  keys?: string;
  run(): void;
}

const MIN_WIDTH = 220;
const MAX_WIDTH = 440;
const WIDTH_KEY = "duolo.sidebarWidth";
const FOLD_KEY = "duolo.projectFold";
const ICON = { size: 14, strokeWidth: 1.75 } as const;

export function Sidebar(props: Props) {
  const accountPlugins = useAccountPlugins();
  const { snap, view, onNewTask, onAddProject, onJumpToWaiting } = props;
  const t = useT();
  const [width, startResize] = useResizableWidth(props.collapsed);
  const [query, setQuery] = useState("");
  // The search box is folded into a button until it's used (clicked, ⌘K): the top row has room for the entries.
  const [searching, setSearching] = useState(false);
  const [foldOverrides, setFold] = useFoldOverrides();
  /** 项目右键（或 ⋯）菜单：哪个项目、在哪里弹出。 */
  const [projectMenu, setProjectMenu] = useState<{ id: string; x: number; y: number } | null>(null);
  /** 正在设置"新任务的准备"的项目。 */
  const [setupOf, setSetupOf] = useState<string | null>(null);
  // The project whose repositories are being managed (project settings).
  const [reposOf, setReposOf] = useState<string | null>(null);
  // A plugin's window over the app: for a project and maybe one of its tasks, or for the whole app (no project).
  const views = useViews();
  const [opened, setOpened] = useState<{ view: NativeView; project: string | null; task: number | null } | null>(null);
  /** Logs a plugin window asked for: told the number once they are sent. */
  const [logs, setLogs] = useState<((id: string | null) => void) | null>(null);
  // What plugins put in the project and task menus, at the top and at the bottom: the entries opening a window this
  // app draws.
  const drawn = (entry: PluginEntry) => !!entry.panel.native && (WINDOWS.has(entry.panel.native) || PAGES.has(entry.panel.native));
  const windowActions = useEntries("project.menu").filter(drawn);
  const topEntries = useEntries("sidebar.top").filter(drawn);
  const footerEntries = useEntries("sidebar.footer").filter(drawn);
  // Buttons showing a window docked at the right of the main window, beside the tasks (components/Dock.tsx).
  const dockEntries = useEntries("app.dock").filter(drawn);
  const docked = useDockOpen();
  const openWindow = (entry: PluginEntry, project: string | null, task: number | null) => {
    const view = entry.panel.native!;
    if (PAGES.has(view)) props.onPage(view, project, task);
    else setOpened({ view, project, task });
  };
  const projectEntries = (project: { id: string; name: string; root: string; tasks: Task[]; host?: string }): MenuEntry[] => [
    { label: t("sidebar.newTaskIn", { project: project.name }), kbd: "⌘N", run: () => onNewTask(project.id) },
    { label: t("history.title"), run: () => props.onHistory(project.id) },
    ...(project.tasks.length >= 2 ? [{ label: t("sidebar.showProject"), run: () => props.onShowProject(project.id) }] : []),
    { label: t("automation.menu"), run: () => props.onAutomations(project.id) },
    ...windowActions.map((action) => ({ label: action.title, run: () => openWindow(action, project.id, null) })),
    { label: t("projectRepos.menu"), run: () => setReposOf(project.id) },
    { label: t("projectSetup.menu"), run: () => setSetupOf(project.id) },
    ...desktopOnly(folderEntry(t, project.root, project.host, props.onError)),
    { sep: true },
    { label: t("project.remove"), danger: true, run: () => props.onRemoveProject(project.id) },
  ];
  const sidebarRef = useRef<HTMLElement>(null);
  const search = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (
      props.collapsed &&
      document.activeElement instanceof HTMLElement &&
      sidebarRef.current?.contains(document.activeElement)
    ) {
      document.activeElement.blur();
    }
  }, [props.collapsed]);
  // 后端排好了项目和任务（任务按你最近动过的排，项目按你拖好的顺序或最近动过的）。鼠标停在侧边栏上或正在拖时
  // 先保持原来的顺序，免得正要点的那一行换了位置；拖好的顺序只有你自己改，不用等。
  const [hovering, setHovering] = useState(false);
  const [drag, setDrag] = useState<{ id: string; before: string | null } | null>(null);
  const dragged = useRef(false);
  const byRecent = snap?.projectsByRecent ?? false;
  const steady = hovering || drag !== null;
  const mine = useMemo(() => userProjects(snap), [snap]);
  const projects = useSteadyOrder(
    mine,
    byRecent && steady,
    steady,
    view.kind === "task" ? view.task : null,
  );
  /** 按住项目名拖动，松开时放到指针所在的项目前面（按最近排时不能拖）。 */
  const startProjectDrag = (e: React.MouseEvent, id: string) => {
    if (e.button !== 0 || byRecent) return;
    const [sx, sy] = [e.clientX, e.clientY];
    let moving = false;
    let before: string | null = null;
    const move = (ev: MouseEvent) => {
      if (!moving && Math.hypot(ev.clientX - sx, ev.clientY - sy) < 6) return;
      moving = true;
      // 放到第一个标题中线在指针下面的项目前面，都在上面时放到最后。
      const heads = [...document.querySelectorAll<HTMLElement>("[data-project-head]")];
      before =
        heads.find((head) => {
          const r = head.getBoundingClientRect();
          return ev.clientY < r.top + r.height / 2;
        })?.dataset.projectHead ?? null;
      setDrag({ id, before });
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      setDrag(null);
      if (!moving) return;
      // 松开后浏览器还会补一次点击，别当成收起 / 展开。
      dragged.current = true;
      window.setTimeout(() => (dragged.current = false));
      if (before !== id) api.moveProject(id, before).catch(props.onError);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };
  /** 项目里开着的定时任务有几个。 */
  const automations = (project: string) => snap?.automations.filter((a) => a.project === project && a.enabled).length ?? 0;
  const waiting = projects.flatMap((p) => p.tasks).filter((task) => writerOf(task)?.status === "needs_input").length;

  useEffect(() => {
    if (props.focusSearch) setSearching(true);
    search.current?.focus();
  }, [props.focusSearch]);
  useEffect(() => {
    if (searching) search.current?.focus();
  }, [searching]);
  const onPage = useRef(props.onPage);
  onPage.current = props.onPage;
  const allProjects = snap?.projects;
  useEffect(
    () =>
      onViewRequest((view, task, keep) => {
        const project = allProjects?.find((p) => p.tasks.some((t) => t.id === task));
        if (project && PAGES.has(view)) onPage.current(view, project.id, task, keep);
        else if (project && WINDOWS.has(view)) setOpened({ view, project: project.id, task });
      }),
    [allProjects],
  );

  const needle = query.trim().toLowerCase();
  const matches = (task: Task) =>
    !needle || task.title.toLowerCase().includes(needle) || task.branch.toLowerCase().includes(needle);
  const commands = needle ? props.commands.filter((c) => c.label.toLowerCase().includes(needle)) : [];
  const runCommand = (command: SearchCommand) => {
    setQuery("");
    setSearching(false);
    search.current?.blur();
    command.run();
  };

  // Nothing found: the last row starts a task with what was typed (as Orca's "Create worktree" row does).
  const noTask = !!needle && !projects.some((p) => p.tasks.some(matches));
  const newTaskWith = (quick: boolean) => {
    const text = query.trim();
    setQuery("");
    setSearching(false);
    search.current?.blur();
    props.onNewTaskWith(text, quick);
  };

  const phone = usePhoneEntry({ onOpenSettings: props.onOpenSettings, onError: props.onError });
  const statusText = useStatusText();
  const openHosts = () => {
    rememberSettingsTab("hosts");
    props.onOpenSettings();
  };
  // Their projects aren't known until they are connected once: without a word they would look gone.
  const away = useHosts().filter(
    ({ id, status }) =>
      status.state !== "connected" && status.state !== "stopped" && !snap?.projects.some((p) => p.host === id),
  );

  // The quota at the bottom is for the task on screen; on the other pages it stays on the last one, until that is closed.
  const taskOnScreen = view.kind === "task" ? view.task : null;
  const [lastTask, setLastTask] = useState(taskOnScreen);
  if (taskOnScreen !== null && taskOnScreen !== lastTask) setLastTask(taskOnScreen);
  const quotaTask = findTask(snap, taskOnScreen ?? lastTask)?.task;

  // The places to go, in the row at the top. Adding a project is an action, so it sits apart, at the right.
  const tools: SideTool[] = [
    {
      id: "search",
      title: `${t("sidebar.search")} (${kbd("⌘K")})`,
      icon: Search,
      on: null,
      run: () => setSearching(true),
    },
    ...(accountPlugins.tokens
      ? [{ id: "tokens", title: t("tokens.title"), icon: ChartColumn, on: view.kind === "tokens", run: props.onTokens }]
      : []),
    ...desktopOnly({
      id: "notes",
      title: `${t("notes.title")} (${kbd("⌘⇧M")})`,
      icon: NotebookPen,
      on: view.kind === "notes",
      run: props.onNotes,
    }),
    {
      id: "automations",
      title: t("automation.title"),
      icon: Clock,
      on: view.kind === "automations",
      run: () => props.onAutomations(null),
    },
    ...(props.onPeers
      ? [
          {
            id: "peers",
            title: t("peers.title"),
            icon: Users,
            on: view.kind === "peers",
            badge: lanPendingCount(props.lan),
            run: props.onPeers,
          },
        ]
      : []),
    ...topEntries.map((entry) => {
      const page = !!entry.panel.native && PAGES.has(entry.panel.native);
      const on = page
        ? props.page === entry.panel.native
        : !!opened && opened.view === entry.panel.native && opened.project === null;
      return {
        id: entry.id,
        title: entry.title,
        icon: pluginIcon(entry.icon),
        on,
        run: () => (!on ? openWindow(entry, null, null) : page ? props.onPage(null, null, null) : setOpened(null)),
      };
    }),
    ...dockEntries.map((entry) => ({
      id: entry.id,
      title: entry.title,
      icon: pluginIcon(entry.icon),
      on: docked === entry.id,
      run: () => toggleDock(entry.id),
    })),
  ];

  return (
    <aside
      ref={sidebarRef}
      className={`sidebar ${props.collapsed ? "is-collapsed" : ""}`} data-part="sidebar"
      style={{ width }}
      aria-hidden={props.collapsed || undefined}
      onMouseEnter={() => setHovering(true)}
      onMouseLeave={() => setHovering(false)}
    >
      {!props.collapsed && <WallpaperLayer region="sidebar" />}
      <div className="sidebar-top" data-tauri-drag-region>
        {macWindow && props.onToggleCollapse && (
          <button
            className="icon-btn sidebar-collapse"
            title={`${t("sidebar.hide")} (${kbd("⌘B")})`}
            aria-label={t("sidebar.hide")}
            aria-expanded={!props.collapsed}
            onMouseDown={(e) => e.preventDefault()}
            onClick={props.onToggleCollapse}
          >
            <PanelLeft size={15} strokeWidth={1.75} />
          </button>
        )}
      </div>
      <div className="side-top">
        {searching && <label className="search-box" title={`${t("sidebar.search")} (${kbd("⌘K")})`}>
          <Search {...ICON} />
          <input
            ref={search}
            value={query}
            placeholder={t("sidebar.search")}
            aria-label={t("sidebar.search")}
            onChange={(e) => setQuery(e.target.value)}
            onBlur={(e) => !e.currentTarget.value && setSearching(false)}
            onKeyDown={(e) => {
              if (composing(e.nativeEvent)) return;
              if (e.key === "Escape") {
                setQuery("");
                setSearching(false);
                e.currentTarget.blur();
              } else if (e.key === "Enter" && needle) {
                // Enter: opens the first task found, else runs the first command, else starts a task with the text.
                // Taken here: the new task's request box, focused by then, would get the line break too.
                e.preventDefault();
                const task = projects.flatMap((p) => p.tasks).find(matches);
                if (task) {
                  setQuery("");
                  setSearching(false);
                  e.currentTarget.blur();
                  props.onOpenTask(task.id);
                } else if (commands[0]) runCommand(commands[0]);
                else newTaskWith(e.altKey);
              }
            }}
          />
          {query ? (
            <button
              type="button"
              className="icon-btn search-close"
              title={t("history.clear")}
              aria-label={t("history.clear")}
              onClick={() => {
                setQuery("");
                setSearching(false);
              }}
            >
              <X size={13} strokeWidth={1.75} />
            </button>
          ) : (
            <kbd className={isMac ? undefined : "long"}>{kbd("⌘K")}</kbd>
          )}
        </label>}
        {!searching && <SideTools tools={tools} />}
        {!searching && (
          <button
            className="side-tool"
            title={t("sidebar.addProjectShortcut")}
            aria-label={t("sidebar.addProjectShortcut")}
            onClick={onAddProject}
          >
            <FolderPlus {...TOOL_ICON} />
          </button>
        )}
        {!macWindow && props.onToggleCollapse && (
          <button
            className="side-tool sidebar-collapse"
            title={`${t("sidebar.hide")} (${kbd("⌘B")})`}
            aria-label={t("sidebar.hide")}
            aria-expanded={!props.collapsed}
            onMouseDown={(e) => e.preventDefault()}
            onClick={props.onToggleCollapse}
          >
            <PanelLeft {...TOOL_ICON} />
          </button>
        )}
      </div>

      <div className="side-scroll">
        {!__WEB__ && snap?.dispatch && !needle && (
          <BotRow
            snap={snap}
            lan={props.lan}
            active={view.kind === "task" && view.task === snap.bot}
            onOpen={props.onOpenBot}
          />
        )}
        {waiting > 0 && !needle && (
          <button className="attention" onClick={onJumpToWaiting} title={kbd("⌥↓")}>
            <span className="attention-dot" />
            <span className="grow">{t("sidebar.waiting", { count: waiting })}</span>
            <kbd>{kbd("⌥↓")}</kbd>
          </button>
        )}
        {(commands.length > 0 || noTask) && (
          <section className="side-commands">
            {commands.map((command) => (
              <button key={command.id} className="side-command" onClick={() => runCommand(command)}>
                <CommandIcon size={13} strokeWidth={1.75} className="dim" />
                <span className="grow ellipsis">{command.label}</span>
                {command.keys && <kbd>{kbd(command.keys)}</kbd>}
              </button>
            ))}
            {noTask && (
              <button
                className="side-command"
                title={t("sidebar.newTaskWithHint")}
                onClick={(e) => newTaskWith(e.altKey)}
              >
                <Plus size={13} strokeWidth={1.75} className="dim" />
                <span className="grow ellipsis">{t("sidebar.newTaskWith", { text: query.trim() })}</span>
                {commands.length === 0 && <kbd>{kbd("↵")}</kbd>}
              </button>
            )}
          </section>
        )}
        {props.cloning && !needle && <CloningProject project={props.cloning} />}
        {projects.map((project) => {
          const tasks = project.tasks.filter(matches);
          if (needle && tasks.length === 0) return null;
          // 没有任务在做、也没有在等你的项目自动收起；你点过的以你的为准，直到它忙起来或闲下来。
          const busy =
            project.tasks.some((task) => ACTIVE_STATES.has(task.state)) ||
            (view.kind === "task" && project.tasks.some((task) => task.id === view.task));
          const override = foldOverrides[project.id];
          const folded = !needle && (override && override.busy === busy ? override.folded : !busy);
          const dropHere = drag && drag.before === project.id && drag.id !== project.id;
          return (
            <section
              key={project.id}
              className={`side-project${drag?.id === project.id ? " is-dragging" : ""}${dropHere ? " is-drop-before" : ""}`}
            >
              <div
                className="side-project-head"
                data-project-head={project.id}
                onMouseDown={(e) => {
                  if ((e.target as HTMLElement).closest(".project-toggle")) startProjectDrag(e, project.id);
                }}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setProjectMenu({ id: project.id, x: e.clientX, y: e.clientY });
                }}
              >
                {/* 项目是分组标题：文件夹图标（合上 / 打开就是收起 / 展开）加上比任务名醒目的名字。 */}
                <button
                  className="project-toggle"
                  onClick={() => !dragged.current && setFold(project.id, { folded: !folded, busy })}
                  title={byRecent ? project.root : `${project.root}\n${t("sidebar.dragToReorder")}`}
                >
                  {folded ? <Folder {...ICON} className="project-icon" /> : <FolderOpen {...ICON} className="project-icon" />}
                  <span className="ellipsis">{project.name}</span>
                </button>
                {project.host && (
                  <HostBadge
                    host={project.host}
                    root={project.root}
                    onOpen={openHosts}
                  />
                )}
                {folded && project.tasks.length > 0 && <FoldedCounts tasks={project.tasks} />}
                {automations(project.id) > 0 && (
                  <button
                    className="icon-btn project-automations"
                    title={t("automation.ofProject", { count: automations(project.id) })}
                    onClick={() => props.onAutomations(project.id)}
                  >
                    <Clock size={13} strokeWidth={1.75} />
                    {automations(project.id)}
                  </button>
                )}
                {project.tasks.length >= 2 && (
                  <button
                    className="icon-btn project-grid"
                    title={t("sidebar.showProject")}
                    onClick={() => props.onShowProject(project.id)}
                  >
                    <LayoutGrid {...ICON} />
                  </button>
                )}
                <button
                  className="icon-btn project-grid"
                  title={t("common.more")}
                  onClick={(e) => {
                    const r = e.currentTarget.getBoundingClientRect();
                    setProjectMenu({ id: project.id, x: r.left, y: r.bottom + 4 });
                  }}
                >
                  <Ellipsis {...ICON} />
                </button>
                <button
                  className="icon-btn project-add"
                  title={t("sidebar.newTaskIn", { project: project.name })}
                  onClick={() => onNewTask(project.id)}
                >
                  <Plus {...ICON} />
                </button>
                {projectMenu?.id === project.id && (
                  <ContextMenu at={projectMenu} entries={projectEntries(project)} onDismiss={() => setProjectMenu(null)} />
                )}
              </div>
              {props.preparing
                  .filter((p) => p.project === project.id)
                  .map((p) => <PreparingRow key={`preparing-${p.key}`} task={p} />)}
              {!folded &&
                tasks.map((task) => (
                  <TaskRow
                    pluginMenu={windowActions.map((action) => ({
                      label: action.title,
                      run: () => openWindow(action, project.id, task.id),
                    }))}
                    key={task.id}
                    task={task}
                    current={view.kind === "task" && view.task === task.id}
                    {...props}
                  />
                ))}
            </section>
          );
        })}
        {drag && drag.before === null && <div className="side-drop-end" />}
        {snap && away.map((info) => {
          const failed = info.status.state === "failed";
          const name = info.id.replace(/^(wsl|ssh):/, "");
          return (
            <button
              key={info.id}
              className={`side-host${failed ? " is-failed" : ""}`}
              title={failed ? t("host.unreachable", { name }) : undefined}
              onClick={openHosts}
            >
              {failed ? <TriangleAlert {...ICON} /> : <Server {...ICON} />}
              <span className="side-host-text">
                <span className="ellipsis">{name}</span>
                <small>{statusText(info.status)}</small>
              </span>
            </button>
          );
        })}
        {snap && projects.length === 0 && away.length === 0 && <div className="side-empty">{t("sidebar.noProjects")}</div>}
      </div>

      <SidebarWidgets />
      {!__WEB__ && phone.card}
      {accountPlugins.meter && <ProviderUsageRows />}
      <footer className="sidebar-foot">
        {accountPlugins.meter && (
          <UsageMeter
            key={accountPlugins.revision}
            task={quotaTask?.id ?? null}
            onScreen={taskOnScreen !== null && props.page === null}
            taskAccount={quotaTask?.account ?? null}
            running={(() => {
              const status = quotaTask && writerOf(quotaTask)?.status;
              return status === "running" || status === "needs_input" || status === "idle";
            })()}
            onConfirm={props.onConfirm}
            onManage={() => {
              rememberSettingsTab("accounts");
              props.onOpenSettings();
            }}
          />
        )}
        <span className="foot-stats">
          {snap && snap.running > 0 && (
            <span title={t("sidebar.running", { count: snap.running })}>
              <RunningIcon label={t("sidebar.running", { count: snap.running })} />
              {snap.running}
            </span>
          )}
        </span>
        <span className="grow" />
        <WidgetLauncher />
        <UpdatesButton
          appUpdate={props.appUpdate}
          updating={props.updating}
          onInstallUpdate={props.onInstallUpdate}
          agents={props.agentUpdates}
          onDismiss={props.onDismissAgentUpdate}
          onRefreshEnv={props.onRefreshEnv}
          liveUsing={(agent) =>
            allTasks(snap).filter((task) => task.agents.some((a) => a.kind === agent && isLive(a.status))).length
          }
          onOpenAbout={() => {
            rememberSettingsTab("about");
            props.onOpenSettings();
          }}
        />
        {/* Plugins can add any number of these: past the footer's width they scroll, and Settings stays in view. */}
        <div className="foot-icons">
          {!__WEB__ && phone.button}
          {footerEntries.map((entry) => {
            // Only built-in plugins open windows from here, and they have no folder for an icon of their own.
            const Icon = pluginIcon(entry.icon);
            return (
              <button
                key={entry.id}
                className="icon-btn"
                title={entry.title}
                aria-label={entry.title}
                onClick={() => openWindow(entry, null, null)}
              >
                <Icon {...ICON} />
              </button>
            );
          })}
        </div>
        <button className="icon-btn" title={`${t("settings.title")} (${kbd("⌘,")})`} onClick={props.onOpenSettings}>
          <Settings {...ICON} />
        </button>
      </footer>
      <div className="sidebar-resizer" onMouseDown={startResize} onDoubleClick={() => startResize(null)} />
      {opened && views.has(opened.view) && (() => {
        const Window = WINDOWS.get(opened.view);
        const project = opened.project === null ? undefined : projects.find((p) => p.id === opened.project);
        if (!Window || (opened.project !== null && !project)) return null;
        const ctx = panelContext(views.get(opened.view)!);
        // A new window for another view, project or task: the database's starts on the task it was opened for.
        const key = `${opened.view}:${opened.project ?? ""}:${opened.task ?? ""}`;
        return (
          <Window key={key} ctx={ctx} project={project} projects={projects} task={opened.task} onDone={() => setOpened(null)}
            sendLogs={() => new Promise((done) => setLogs(() => done))} />
        );
      })()}
      {logs && <LogsDialog onClose={(id) => { setLogs(null); logs(id); }} />}
      {/* On the page, not in the sidebar: its stacking context (for the wallpaper) would keep them under the rest. */}
      {(() => {
        const project = projects.find((p) => p.id === setupOf);
        return (
          project && createPortal(
            <ProjectSetupDialog project={project} onDone={() => setSetupOf(null)} onError={props.onError} />,
            document.body,
          )
        );
      })()}
      {(() => {
        const project = projects.find((p) => p.id === reposOf);
        return (
          project && createPortal(
            <ProjectReposDialog project={project} onDone={() => setReposOf(null)} onError={props.onError} />,
            document.body,
          )
        );
      })()}
    </aside>
  );
}

/** A project being cloned: its name, how far the clone is, and a spinner. It becomes the project once cloned. */
function CloningProject({ project }: { project: CloningProjectView }) {
  const t = useT();
  return (
    <section className="side-project is-preparing" role="status">
      <div className="side-project-head">
        <span className="project-toggle">
          <Folder size={14} strokeWidth={1.75} className="project-icon" />
          <span className="ellipsis">{project.name}</span>
        </span>
        <span className="meta">{t("sidebar.cloning", { percent: project.percent })}</span>
        <span className="status status-running" />
      </div>
    </section>
  );
}

/** A task being made: its request and what is being prepared, with a spinner where its state goes. */
function PreparingRow({ task }: { task: PreparingTask }) {
  const t = useT();
  const { locale } = useI18n();
  const what = task.repos.length > 1
    ? t("newTask.preparingRepos", { repos: listOf(locale, task.repos) })
    : t("newTask.preparing");
  return (
    <div className="task-row is-preparing" role="status" title={what}>
      <div className="task-text">
        <div className="task-line">
          <span className={`grow ellipsis task-title ${task.title ? "" : "untitled"}`}>{task.title || t("task.untitled")}</span>
        </div>
        <div className="task-meta">
          <span className="ellipsis">{what}</span>
        </div>
      </div>
      <span className="task-end">
        <span className="status status-running" />
      </span>
    </div>
  );
}

/** 一个任务一行：左边写代码的模型图标，中间两行（名字；分支和改了多少），右边状态。手机端的列表也是这样。 */
function TaskRow({
  pluginMenu,
  task,
  current,
  panes,
  onOpenTask,
  onOpenBeside,
  onOpenReview,
  onHandoff,
  onClosePane,
  onOpenShell,
  onOpenShellTab,
  onCloseTask,
  onError,
  snap,
}: Props & { task: Task; current: boolean; pluginMenu: MenuEntry[] }) {
  const t = useT();
  const writer = writerOf(task);
  const status = writer?.status ?? "not_started";
  const stateLabel = useStateLabel()(task);
  const untitled = task.untitled;
  const title = untitled ? t("task.untitled") : task.title;
  const [renaming, setRenaming] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const live = useDiff(current && !task.inPlace ? task.id : null);
  const stat = (current && live) || task.diff;

  const entries: MenuEntry[] = [
    panes.includes(task.id)
      ? { label: t("task.unsplit"), run: () => onClosePane(task.id) }
      : { label: t("sidebar.openBeside"), kbd: "⌘\\", run: () => onOpenBeside(task.id) },
    { label: t("sidebar.rename"), run: () => setRenaming(true) },
    // A quick task whose work is worth keeping: its folder becomes a project of its own.
    ...(task.inPlace && snap?.scratchProject && snap.projects.some((p) => p.id === snap.scratchProject && p.tasks.some((x) => x.id === task.id))
      ? [{ label: t("quick.keepAsProject"), run: () => void api.keepAsProject(task.id, null).catch(onError) }]
      : []),
    ...(task.inPlace ? [] : [{ label: t("menu.review"), run: () => onOpenReview(task.id) }]),
    { label: t("sidebar.handoff"), run: () => onHandoff(task.id) },
    { sep: true },
    ...desktopOnly(folderEntry(t, task.worktree, task.host, onError)),
    ...pluginMenu,
    { label: t("shell.openHere"), run: () => onOpenShell(task.id) },
    ...desktopOnly({ label: t("task.openTerminal"), run: () => void api.openTerminal(task.worktree, task.host) }),
    // 直接在项目文件夹里运行的没有分支。
    ...(task.inPlace ? [] : [{ label: t("sidebar.copyBranch"), run: () => void navigator.clipboard.writeText(task.branch) }]),
    { sep: true },
    { label: t("task.close"), kbd: "⌘⇧W", danger: true, run: () => onCloseTask(task.id) },
  ];

  const shells = task.agents.filter((a) => a.role === "shell");
  return (
    <>
    <div
      data-part="task-row" className={`task-row ${current ? "is-current" : ""} ${panes.includes(task.id) && !current ? "is-beside" : ""} ${status === "needs_input" ? "is-waiting" : ""}`}
      role="button"
      tabIndex={0}
      // ⌘ 点：放在旁边一格，两个任务并排看。
      onClick={(e) => (modKey(e.nativeEvent) ? onOpenBeside(task.id) : onOpenTask(task.id))}
      // 按住拖到右侧：并排看（见 lib/paneDrag.ts）。
      onPointerDown={(e) => {
        if (!renaming && !(e.target as Element).closest("button, input")) beginPaneDrag(e, task.id, title);
      }}
      onDoubleClick={() => setRenaming(true)}
      onKeyDown={(e) => e.currentTarget === e.target && e.key === "Enter" && !renaming && onOpenTask(task.id)}
      onContextMenu={(e) => {
        e.preventDefault();
        setMenu({ x: e.clientX, y: e.clientY });
      }}
      title={writer ? `${title}\n${writer.name} · ${stateLabel}` : title}
    >
      <div className="task-text">
        {/* 第一行：写代码的模型图标和名字，两行文字都顶到左边。 */}
        <div className="task-line">
          <span className={`task-agent ${untitled ? "is-faded" : ""}`}>
            <AgentIcon kind={writer?.kind ?? ""} size={12} title={writer?.name} />
          </span>
          {renaming ? (
            <RenameInput
              initial={untitled ? "" : task.title}
              onDone={(next) => {
                setRenaming(false);
                if (next && next !== task.title) api.renameTask(task.id, next).catch(onError);
              }}
            />
          ) : (
            <span className={`grow ellipsis task-title ${untitled ? "untitled" : ""}`}>{title}</span>
          )}
          {task.repo && <span className="repo-tag">{task.repo}</span>}
          {task.automation != null && (
            <span className="automation-tag" title={t("automation.taskTag")}>
              <Clock size={12} strokeWidth={1.75} />
            </span>
          )}
        </div>
        {/* 第二行：分支和改了多少（选中的任务用现算的，其余用最近记下的）；直接在项目文件夹里运行的没有分支，写状态。 */}
        <div className={`task-meta ${untitled && task.state !== "needs_you" ? "is-faded" : ""}`}>
          {task.inPlace ? (
            <span className={`task-state tone-${stateTone(task.state)}`}>{stateLabel}</span>
          ) : (
            <span className="ellipsis">
              {task.branch.replace(/^duolo\//, "")}
              {task.checkouts && task.checkouts.length > 1 && ` +${task.checkouts.length - 1}`}
            </span>
          )}
          {stat && stat.files > 0 && (
            <span className="task-diff">
              <span className="ins">+{stat.insertions}</span> <span className="del">−{stat.deletions}</span>
            </span>
          )}
          <ReviewMeta task={task} />
        </div>
      </div>
      {/* 右边：状态；有审阅时点它看审阅。指上去换成更多和关闭。 */}
      <span className="task-end">
        <ReviewableState task={task} onOpen={() => onOpenReview(task.id)} />
        <span className="row-actions">
            <button
              className="icon-btn"
              title={t("common.more")}
              onClick={(e) => {
                e.stopPropagation();
                const r = e.currentTarget.getBoundingClientRect();
                setMenu({ x: r.left, y: r.bottom + 4 });
              }}
            >
              <Ellipsis {...ICON} />
            </button>
            <button
              className="icon-btn"
              title={t("sidebar.closeTask")}
              onClick={(e) => {
                e.stopPropagation();
                onCloseTask(task.id);
              }}
            >
              <X {...ICON} />
            </button>
        </span>
      </span>
      {menu && <ContextMenu at={menu} entries={entries} onDismiss={() => setMenu(null)} />}
    </div>
    {/* 任务里另开的终端：挂在任务下面，点了打开任务并选中它。 */}
    {shells.map((shell, i) => (
      <div
        key={shell.id}
        className="task-row shell-row"
        role="button"
        tabIndex={0}
        title={shell.setup ? t("shell.setupTab") : t("shell.tab", { n: i + 1 })}
        onClick={() => onOpenShellTab(task.id, shell.id)}
        onKeyDown={(e) => e.currentTarget === e.target && e.key === "Enter" && onOpenShellTab(task.id, shell.id)}
      >
        <div className="task-line">
          <SquareTerminal {...ICON} className="dim" />
          <span className="grow ellipsis">{shell.setup ? t("shell.setupTab") : t("shell.tab", { n: i + 1 })}</span>
          <span className="row-actions">
            <button
              className="icon-btn"
              title={t("shell.close")}
              onClick={(e) => {
                e.stopPropagation();
                closeShell(task.id, shell.id).catch(onError);
              }}
            >
              <X {...ICON} />
            </button>
          </span>
          <span className="row-status">
            <StatusIcon status={shell.status} size={12} />
          </span>
        </div>
      </div>
    ))}
    </>
  );
}

/**
 * 置顶的 Duolo Bot：头像是 Duolo 的标志；第二行先是等你拍板的件数（等批准的方案、在等你的任务、
 * 审阅里等你决定的），后面是它最后说的话。右边有要你拍板的事时显示个数，否则是 bot 自己的状态。
 */
function BotRow({ snap, lan, active, onOpen }: { snap: Snapshot; lan?: LanSnapshot | null; active: boolean; onOpen(): void }) {
  const t = useT();
  const tasks = userProjects(snap).flatMap((p) => p.tasks);
  const decide = decideCount(snap.plans, tasks, snap.botAsk, lan);
  const bot = snap.bot != null ? taskById(snap, snap.bot) : undefined;
  const last = firstLine(bot?.last ?? "");
  return (
    <div className={`task-row bot-row ${active ? "is-current" : ""}`} onClick={onOpen}>
      <DuoloMark size={22} dot />
      <div className="task-text">
        <div className="task-line">
          <span className="task-title grow ellipsis">{t("bot.name")}</span>
        </div>
        <div className="task-meta">
          <span className="ellipsis">
            {decide > 0 && <span className="bot-decide">{t("bot.rowDecide", { n: decide })} </span>}
            {last || (decide > 0 ? "" : t("bot.metaIdle"))}
          </span>
        </div>
      </div>
      <span className="task-end">
        {decide > 0 ? (
          <span className="bot-badge">{decide}</span>
        ) : (
          bot && writerOf(bot) && <StatusIcon status={writerOf(bot)!.status} />
        )}
      </span>
    </div>
  );
}

/** 一段话的第一行，去掉 Markdown 的记号，放在列表第二行。 */
function firstLine(text: string): string {
  const line = text.split("\n").map((l) => l.trim()).find((l) => l !== "") ?? "";
  return line.replace(/^#+\s*|^[-*]\s+|^\d+\.\s+/, "").replace(/[*_`]/g, "");
}

/** 编号对应的任务（包括 bot 所在项目里的）。 */
function taskById(snap: Snapshot, id: number): Task | undefined {
  return snap.projects.flatMap((p) => p.tasks).find((t) => t.id === id);
}

/** 第二行末尾的审阅：谁审的（小图标）和到了哪一步。 */
function ReviewMeta({ task }: { task: Task }) {
  const t = useT();
  const state = reviewState(task);
  if (!state) return null;
  const reviewer = task.reviewingSince != null ? task.reviewer : task.review?.reviewer;
  return (
    <span className={`task-review tone-${state.tone}`} title={t("sidebar.reviewTitle", { agent: reviewer?.name ?? task.reviewer.name })}>
      {reviewer && <AgentIcon kind={reviewer.kind} size={11} />}
      <span className="ellipsis">{t(state.key, { n: state.n })}</span>
    </span>
  );
}

/** 任务的状态图标；审阅过或正在审阅时是个按钮，点了看审阅。 */
function ReviewableState({ task, onOpen }: { task: Task; onOpen(): void }) {
  const t = useT();
  const running = task.reviewingSince != null;
  if (!running && !task.review) return <StateIcon task={task} />;
  const label = running
    ? t("sidebar.reviewRunning")
    : task.review?.staleBase != null
      ? t("review.metaStale")
      : task.review?.ok
        ? task.review.summary
        : t("sidebar.reviewFailed");
  return (
    <button
      className="state-button"
      title={`${t("sidebar.reviewTitle", { agent: running ? task.reviewer.name : task.review?.reviewer?.name ?? task.reviewer.name })} · ${label}`}
      onClick={(e) => {
        e.stopPropagation();
        onOpen();
      }}
    >
      <StateIcon task={task} />
    </button>
  );
}

/** 有任务在做或在等你的项目是忙的，自动展开。 */
const ACTIVE_STATES = new Set<Task["state"]>(["needs_you", "writing", "reviewing"]);

/** 你自己收起 / 展开过的项目，连同当时忙不忙，记在本机：忙闲变了就重新按自动的来。 */
type FoldOverride = { folded: boolean; busy: boolean };

function useFoldOverrides(): [Record<string, FoldOverride>, (id: string, fold: FoldOverride) => void] {
  const [map, setMap] = useState<Record<string, FoldOverride>>(() => {
    try {
      return JSON.parse(localStorage.getItem(FOLD_KEY) ?? "{}") as Record<string, FoldOverride>;
    } catch {
      return {};
    }
  });
  const set = useMemo(
    () => (id: string, fold: FoldOverride) =>
      setMap((old) => {
        const next = { ...old, [id]: fold };
        try {
          localStorage.setItem(FOLD_KEY, JSON.stringify(next));
        } catch {
          // 存不了就只在本次生效。
        }
        return next;
      }),
    [],
  );
  return [map, set];
}

/** 侧边栏宽度：拖右边缘调整，双击恢复默认，记在本机。 */
function useResizableWidth(collapsed?: boolean): [number, (e: React.MouseEvent | null) => void] {
  const DEFAULT = 272;
  const [width, setWidth] = useState(() => {
    try {
      const saved = Number(localStorage.getItem(WIDTH_KEY));
      return saved >= MIN_WIDTH && saved <= MAX_WIDTH ? saved : DEFAULT;
    } catch {
      return DEFAULT;
    }
  });
  const widthRef = useRef(width);
  widthRef.current = width;
  const stopDrag = useRef<(() => void) | null>(null);
  useEffect(() => () => stopDrag.current?.(), []);
  useEffect(() => {
    if (collapsed) stopDrag.current?.();
  }, [collapsed]);

  const save = (w: number) => {
    try {
      localStorage.setItem(WIDTH_KEY, String(w));
    } catch {
      // 存不了就只在本次生效。
    }
  };

  const start = (e: React.MouseEvent | null) => {
    if (!e) {
      stopDrag.current?.();
      setWidth(DEFAULT);
      save(DEFAULT);
      return;
    }
    const startWidth = widthRef.current;
    stopDrag.current?.();
    stopDrag.current = startEdgeResize(
      e,
      (dx) => setWidth(Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, startWidth + dx))),
      () => {
        stopDrag.current = null;
        save(widthRef.current);
      },
    );
  };
  return [width, start];
}

/** 收起的项目：里面有几个在等你、几个在干活，再加任务总数。 */
function FoldedCounts({ tasks }: { tasks: Task[] }) {
  const t = useT();
  const waiting = tasks.filter((task) => task.state === "needs_you").length;
  const running = tasks.filter((task) => task.state === "writing" || task.state === "reviewing").length;
  return (
    <span className="folded-counts">
      {waiting > 0 && (
        <span className="is-waiting" title={t("sidebar.waiting", { count: waiting })}>
          <span className="attention-dot" />
          {waiting}
        </span>
      )}
      {running > 0 && (
        <span title={t("sidebar.running", { count: running })}>
          <RunningIcon label={t("sidebar.running", { count: running })} />
          {running}
        </span>
      )}
      <span className="meta" title={t("sidebar.taskCount", { count: tasks.length })}>
        {tasks.length}
      </span>
    </span>
  );
}

type ProjectList = Snapshot["projects"];

/**
 * `holdProjects` / `holdTasks` 为真时，项目 / 任务保持上一次显示的顺序（新出现的排在最前面）；为假时照后端排的。
 * 正在看的任务（`current`）一直待在原来的位置，状态变了也不挪，换去看别的任务后再归位。
 */
function useSteadyOrder(
  projects: ProjectList,
  holdProjects: boolean,
  holdTasks: boolean,
  current: number | null,
): ProjectList {
  const last = useRef<{ projects: string[]; tasks: Map<string, number[]> } | null>(null);
  const before = last.current;
  const ordered = holdProjects && before ? keepOrder(projects, (p) => p.id, before.projects) : projects;
  const shown = ordered.map((project) => {
    const previous = before?.tasks.get(project.id) ?? [];
    const tasks = holdTasks ? keepOrder(project.tasks, (task) => task.id, previous) : [...project.tasks];
    const was = current === null ? -1 : previous.indexOf(current);
    const now = tasks.findIndex((task) => task.id === current);
    if (was >= 0 && now >= 0 && was !== now) {
      const [task] = tasks.splice(now, 1);
      tasks.splice(Math.min(was, tasks.length), 0, task);
    }
    return { ...project, tasks };
  });
  last.current = {
    projects: shown.map((p) => p.id),
    tasks: new Map(shown.map((p) => [p.id, p.tasks.map((task) => task.id)])),
  };
  return shown;
}

function keepOrder<T, K>(items: T[], key: (item: T) => K, order: K[]): T[] {
  const index = new Map(order.map((k, i) => [k, i]));
  const rank = (item: T) => index.get(key(item)) ?? -1;
  return [...items].sort((a, b) => rank(a) - rank(b));
}

/**
 * Where a remote project runs: its distro's name (a WSL host is `wsl:<distro>`) or its server's (`ssh:<server>`). In
 * red when the host can't be reached, opening Settings → Remote hosts for why; its tooltip says when the project is on a Windows drive, which is slow
 * from WSL.
 */
function HostBadge({ host, root, onOpen }: { host: string; root: string; onOpen(): void }) {
  const t = useT();
  const info = useHosts().find((h) => h.id === host);
  const name = host.replace(/^(wsl|ssh):/, "");
  const failed = info?.status.state === "failed";
  const mounted = onWindowsDrive(root, info?.driveMounts);
  const title = [failed ? t("host.unreachable", { name }) : t(isSsh(host) ? "host.badgeSsh" : "host.badge", { name })];
  if (mounted) title.push(t("wsl.onWindowsDrive"));
  return (
    <button
      className={`host-badge${failed ? " is-failed" : ""}`}
      title={title.join("\n")}
      aria-label={title[0]}
      onClick={(e) => {
        e.stopPropagation();
        onOpen();
      }}
    >
      {failed || mounted ? <TriangleAlert size={11} strokeWidth={1.75} /> : <Server size={11} strokeWidth={1.75} />}
      <span className="ellipsis">{name}</span>
    </button>
  );
}
