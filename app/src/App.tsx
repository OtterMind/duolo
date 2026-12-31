import { useBundledPlugins } from "./lib/bundledPlugins";
import { agentPackages, allPlugins, checksOn, pluginOf, usePluginsRevision } from "./lib/plugins";
import { useCallback, useEffect, useRef, useState } from "react";
import { PanelLeft } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";

import { errorMessage, useT } from "./i18n";
import {
  api,
  type AgentRef,
  type AppUpdate,
  type NewTaskOptions,
  type PluginInfo,
  type Snapshot,
  type Task, type QuitOptions } from "./lib/api";
import {
  followHosts, hosts, knownHosts, mayAppear, merge as mergeHosts, onHostConnected, syncHost, taskOn, useHosts,
} from "./lib/hosts";
import { folderEntry } from "./lib/folderMenu";
import { endingWithDuolo } from "./lib/remoteLinks";
import { allTasks, findTask, folderName, isLive, reviewState, userProjects, writerOf } from "./lib/format";
import { draftOf, setDraft } from "./lib/drafts";
import * as firstPrompt from "./lib/firstPrompt";
import { dropImages } from "./lib/images";
import { rememberPluginNames } from "./lib/pluginNames";
import { filesOpenAside } from "./lib/openFiles";
import { disposeTask, reattachHost, setDocumentHint, setInputListener, setLinkHint } from "./lib/terminals";
import { useVoice, type VoiceTarget } from "./lib/voice";
import { cloneOverall, useProjectAdder } from "./lib/projects";
import { AddProject } from "./components/AddProject";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { agentOptions, noAgentInstalled, type AgentChoice, type AgentOption } from "./lib/agents";
import { useEnvironment } from "./lib/useEnvironment";
import { Sidebar, type PreparingTask, type SearchCommand } from "./components/Sidebar";
import { Empty } from "./components/Empty";
import { Onboarding } from "./components/Onboarding";
import { TaskView } from "./components/TaskView";
import { Confirm, type ConfirmSpec } from "./components/Confirm";
import { MoveTasks } from "./components/MoveTasks";
import { AccessDialog, remindForTask } from "./components/SystemAccess";
import { enqueueAccess, hasSeenAccess, receivedFirstPrompt, type AccessPrompt } from "./lib/systemAccess";
import { DesktopPrompts } from "./components/DesktopPrompts";
import { QuitDialog } from "./components/QuitDialog";
import { HandoffDialog, type Handoff } from "./components/HandoffDialog";
import { AutomationsPage } from "./components/AutomationsPage";
import { NotesPage } from "./components/NotesPage";
import { PeersView } from "./components/PeersView";
import { TokenPage } from "./components/TokenPage";
import { useLan } from "./lib/lan";
import { useAccountPlugins } from "./lib/accountPlugins";
import { Notice } from "./components/Notice";
import { SessionHistoryDialog } from "./components/SessionHistoryDialog";
import { openTaskPanel, reusableTask, selectAddedProject, type TaskPanelState } from "./lib/newTaskDraft";
import { NewTaskPanel } from "./components/NewTaskPanel";
import { PaneGrid } from "./components/PaneGrid";
import { PaneDivider } from "./components/PaneDivider";
import { PluginPage, usePluginPage } from "./components/PluginPage";
import { HostQuestions } from "./components/HostQuestion";
import { PaneDragGhost } from "./components/PaneDragGhost";
import { SetupDialog } from "./components/SetupDialog";
import { SettingsDialog } from "./components/SettingsDialog";
import { Dock } from "./components/Dock";
import { onSetupReady, onSetupRequest, type SetupRequest } from "./lib/setup";
import { endAgentUpdate, useAgentUpdates } from "./lib/agentUpdates";
import { onAskBot, peekBotAsk, requestBotHome, takeBotDraft } from "./lib/botHome";
import { showBotPanel, toggleBotPanel } from "./lib/botPanel";
import { loadLayout, MAX_PANES, saveLayout, type PaneSizes } from "./lib/layout";
import { setDropHandler, type DropZone } from "./lib/paneDrag";
import { requestShell } from "./lib/shellPanel";
import { forgetSidePanelState, requestSidePanel } from "./lib/sidePanel";
import { isMac, kbd, matches } from "./lib/platform";
import { QUICK, projectFor } from "./lib/quick";
import type { PageAsk } from "./ui";
import { referenceBytes, withReferences } from "./components/TaskContext";
import { requestNotes } from "./lib/notes";
import { useLaterInput } from "./lib/useLaterInput";
import { dropAllUnsaved, unsavedIn } from "./lib/unsaved";

const SIDEBAR_COLLAPSED_KEY = "duolo.sidebarCollapsed";

/** 右侧显示什么：某个任务的某个 Agent，或者没有任务时的空状态。 */
/** 和原生菜单（crates/duolo-app/src/main.rs 的 build_menu）里一样的快捷键。 */
const MENU_SHORTCUTS: [string, string][] = [
  ["quit", "⌘Q"],
  ["new-task", "⌘N"],
  ["add-project", "⌘O"],
  ["review", "⌘⇧R"],
  ["prev-task", "⌘⌥↑"],
  ["next-task", "⌘⌥↓"],
  ["reveal", "⌘⇧F"],
  ["close-task", "⌘⇧W"],
];

/** Shortcuts outside the native menu: ⌘1–⌘9 switch tasks, ⌘K searches, ⌘B toggles the sidebar, ⌥↓ jumps to the next waiting task, ⌘\ toggles split view, ⌘, opens settings. */
const EXTRA_SHORTCUTS: [string, string][] = [
  ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((n): [string, string] => [`task-${n}`, `⌘${n}`]),
  ["search", "⌘K"],
  ["toggle-sidebar", "⌘B"],
  ["toggle-right-panel", "⌘⌥B"],
  ["changes", "⌘D"],
  ["files", "⌘⇧E"],
  ["quick-task", "⌘⌥N"],
  ["next-waiting", "⌥↓"],
  ["split", "⌘\\"],
  ["zoom-pane", "⌘⇧↵"],
  ["prev-pane", "⌘⌥←"],
  ["next-pane", "⌘⌥→"],
  ["settings", "⌘,"],
  ["bot-panel", "⌘⇧Y"],
  ["notes", "⌘⇧M"],
];

/** What these do is only in the desktop app. */
const NOT_IN_BROWSER = new Set(["quit", "reveal", "bot-panel", "bot-home", "notes", "new-note", "open-file"]);

/**
 * While the keyboard is in the text editor these are its own: select the next match, move a line, find. On Windows and
 * Linux the app's ⌘D takes Shift too, so it doesn't clash.
 */
const EDITOR_KEYS = isMac ? ["⌘D", "⌥↓", "⌘F"] : ["⌥↓", "⌘F"];
/** In a plugin's page these are the page's, not the task's beside it: run a statement that writes, move between rows, find. */
const PAGE_KEYS = ["⌘⇧↵", "⌥↓", "⌘F"];
const inPage = (e: KeyboardEvent) => e.target instanceof Element && !!e.target.closest(".plugin-page");
const inEditor = (e: KeyboardEvent) => e.target instanceof Element && !!e.target.closest(".cm-editor");

export type View =
  | { kind: "empty" }
  | { kind: "task"; task: number }
  /** 定时任务页面：`project` 只看这个项目的；`near` 是打开前在看的任务所在的项目（新建时默认用它）。 */
  | { kind: "automations"; project: string | null; near: string | null }
  /** The tokens the agents used (plugin `duolo.token-usage`). */
  | { kind: "tokens" }
  /** The user's notes and other files opened to edit. */
  | { kind: "notes" }
  | { kind: "peers" };

/** With no agent installed, the environment is checked again on focus at most this often at first… */
const FOCUS_CHECK_MIN_MS = 15 * 1000;
/** …and the gap grows to at most this, however long none has been found. */
const FOCUS_CHECK_MAX_MS = 4 * 60 * 1000;
/** The ready update is offered at most this often when the window is opened again and again. */
const UPDATE_OFFER_EVERY_MS = 60 * 60 * 1000;

export function App() {
  const t = useT();
  const accountPlugins = useAccountPlugins();
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const { lan, loading: lanLoading, error: lanError, refresh: refreshLan } = useLan();
  const { env, status: envStatus, check: checkEnv } = useEnvironment();
  /** Checks the environment again, e.g. after the user installed Claude or Codex. Returns nothing: it is also run as an effect. */
  const refreshEnv = useCallback(() => void checkEnv(), [checkEnv]);
  // With no agent installed yet, the user may be installing one elsewhere (a terminal, their AI's steps): check again
  // when they come back to the window. A check starts about 20 processes: not more often than every
  // FOCUS_CHECK_MIN_MS, twice as long after each that still found none.
  const none = noAgentInstalled(env);
  useEffect(() => {
    if (!none) return;
    let gap = FOCUS_CHECK_MIN_MS;
    let last = Date.now();
    const onFocus = () => {
      if (Date.now() - last < gap) return;
      last = Date.now();
      gap = Math.min(gap * 2, FOCUS_CHECK_MAX_MS);
      refreshEnv();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [none, refreshEnv]);
  /** 配置里默认的写代码和审阅 Agent。 */
  const [agentDefaults, setAgentDefaults] = useState<AgentChoice | null>(null);
  const [view, setView] = useState<View>({ kind: "empty" });
  /**
   * 并排看的任务，按排列顺序；少于两个时不并排，只看 `view.task`。并排时正在操作的是 `view.task`（它总在里面），
   * 点哪一格就换成操作它，格子的位置不变。
   */
  const [grid, setGrid] = useState<number[]>([]);
  /** 并排时放大占满右侧的那一格，其他格照常在后台运行。 */
  const [zoom, setZoom] = useState<number | null>(null);
  /** 上次关掉应用时的样子，启动时还原。 */
  const saved = useRef(loadLayout());
  /** 格子的大小（拖格子之间的线调整）。 */
  const [sizes, setSizes] = useState<PaneSizes | null>(saved.current.sizes);
  const viewRef = useRef(view);
  viewRef.current = view;
  const gridRef = useRef(grid);
  gridRef.current = grid;
  /** 上一个操作过的任务：⌘\ 分屏时放在旁边。 */
  const lastTask = useRef<number | null>(null);
  const [creating, setCreating] = useState(false);
  // Tasks being made, shown in the sidebar until they are (the new-task panel closes at once).
  const [preparing, setPreparing] = useState<PreparingTask[]>([]);
  const preparingKey = useRef(0);
  const [confirm, setConfirm] = useState<ConfirmSpec | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  /** 启动时发现的问题，看过就清空。 */
  const [notices, setNotices] = useState<unknown[]>([]);
  const clearNotices = useCallback(() => setNotices([]), []);
  const enabledBuiltins = useBundledPlugins();
  usePluginsRevision();
  // Agents of the user's own added or removed here in Settings: check which are installed again.
  const localAgents = allPlugins().map((p) => p.id).join(",");
  const adapterPackages = agentPackages().filter((id) => enabledBuiltins.has(id)).sort().join(",");
  const [reviewOpen, setReviewOpen] = useState<number | null>(null);
  /** 打开了「交给另一个 Agent」的任务。 */
  const [handoff, setHandoff] = useState<number | null>(null);
  const [history, setHistory] = useState<{ project: string | null } | null>(null);
  // Keep the composer mounted between visits. Only a successful submission consumes its draft.
  const nextPanelKey = useRef(0);
  const [panel, setPanel] = useState<TaskPanelState | null>(null);
  /** 正在把文件夹拖进窗口。 */
  const [dragging, setDragging] = useState(false);
  /** Incremented on ⌘K so the sidebar opens and focuses its search box. */
  const [focusSearch, setFocusSearch] = useState(0);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(() => {
    try {
      return localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === "1";
    } catch {
      return false;
    }
  });
  const setSidebar = useCallback((next: boolean | ((prev: boolean) => boolean)) => {
    setSidebarCollapsed((prev) => {
      const collapsed = typeof next === "function" ? next(prev) : next;
      try {
        localStorage.setItem(SIDEBAR_COLLAPSED_KEY, collapsed ? "1" : "0");
      } catch {
        // Persistence is best-effort when storage is unavailable.
      }
      return collapsed;
    });
  }, []);
  const toggleSidebar = useCallback(() => setSidebar((collapsed) => !collapsed), [setSidebar]);
  const snapRef = useRef(snap);
  snapRef.current = snap;

  const flash = useCallback((text: string) => {
    setToast(text);
    // 长的提示（例如为什么没能关闭任务、怎么处理）多留一会儿，来得及看完。
    const stay = Math.max(4000, text.length * 60);
    window.setTimeout(() => setToast((t) => (t === text ? null : t)), stay);
  }, []);
  const [accessQueue, setAccessQueue] = useState<AccessPrompt[]>([]);
  const access = accessQueue[0];
  const setAccess = useCallback((next: AccessPrompt) => setAccessQueue((queue) => enqueueAccess(queue, next)), []);
  const fail = useCallback((err: unknown) => {
    const code = (err as { code?: string } | null)?.code;
    if (code === "voicePermission") setAccess("microphone");
    else if (code === "projectAccessDenied" && isMac) {
      const path = (err as { params?: { path?: string } }).params?.path;
      setAccess({ folderError: errorMessage(t, err), path });
    }
    else flash(errorMessage(t, err));
  }, [flash, t]);

  const refresh = useCallback(async (host?: string) => {
    if (host) await syncHost(host).catch(() => {});
    const fresh = await api.snapshot();
    // Update synchronously so an immediate openTask sees the latest task list.
    snapRef.current = fresh;
    setSnap(fresh);
    return fresh;
  }, []);

  const current = view.kind === "task" ? findTask(snap, view.task) : null;
  const page = usePluginPage(view, current?.task.id ?? null);
  const blankTask = useRef<number | null>(null);
  useEffect(() => {
    const task = current?.task;
    if (receivedFirstPrompt(blankTask.current, task)) void remindForTask(setAccess);
    blankTask.current = task?.untitled ? task.id : null;
  }, [current?.task.id, current?.task.untitled, current?.task.prompt]);

  /** 右侧的格子：并排时是 `grid` 里还在的任务（放大时只有那一格），否则只有当前任务。 */
  const split = current != null && grid.length >= 2;
  const panes = !current
    ? []
    : !split
      ? [current]
      : zoom != null && grid.includes(zoom)
        ? [findTask(snap, zoom)].filter((p) => p != null)
        : grid.map((id) => findTask(snap, id)).filter((p) => p != null);
  const handoffTask = handoff != null ? (findTask(snap, handoff)?.task ?? null) : null;
  const openAutomations = (project: string | null) => {
    const v = viewRef.current;
    const near = v.kind === "task" ? (findTask(snapRef.current, v.task)?.project.id ?? null) : v.kind === "automations" ? v.near : null;
    setView({ kind: "automations", project, near });
  };
  /** 并排时关掉一格（任务不关）：关的是正在操作的那格，就换成操作旁边一格；只剩一格时不再并排。 */
  const closePane = (task: number) => {
    const g = gridRef.current;
    const at = g.indexOf(task);
    if (at < 0) return;
    const rest = g.filter((id) => id !== task);
    const v = viewRef.current;
    if (v.kind === "task" && v.task === task && rest.length > 0) setView({ kind: "task", task: rest[Math.min(at, rest.length - 1)] });
    setGrid(rest.length >= 2 ? rest : []);
    setZoom(null);
  };

  // ---- 打开和新建任务 ----

  const pendingOpen = useRef<number | null>(null);
  const openTask = useCallback((task: number) => {
    if (!findTask(snapRef.current, task)) return;
    pendingOpen.current = null;
    const [v, g] = [viewRef.current, gridRef.current];
    if (v.kind === "task" && v.task !== task) lastTask.current = v.task;
    // 并排时打开不在格子里的任务：换掉正在操作的那一格，其他格不动。
    if (g.length >= 2 && v.kind === "task") {
      if (!g.includes(task)) setGrid(g.map((id) => (id === v.task ? task : id)));
      setZoom((z) => (z === null ? null : task));
    }
    setView({ kind: "task", task });
  }, []);

  useEffect(() => {
    const task = pendingOpen.current;
    if (task != null && findTask(snap, task)) openTask(task);
  }, [snap, openTask]);

  /**
   * 把任务放进右侧并排看（⌘ 点侧边栏的任务、右键菜单、拖进来）。`target` 是落在哪一格上：落在边上插到它前面或后面，
   * 落在中间换掉它（拖的是已经在格子里的任务时两格对调）；不给时放在正在操作的那一格后面。
   */
  const addPane = useCallback(
    (task: number, target: number | null = null, zone: DropZone = "right") => {
      const v = viewRef.current;
      if (!findTask(snapRef.current, task)) return;
      if (v.kind !== "task") return openTask(task);
      const g = gridRef.current.length >= 2 ? [...gridRef.current] : [v.task];
      const from = g.indexOf(task);
      const to = target != null && g.includes(target) ? target : v.task;
      if (to === task) return openTask(task);
      if (zone === "center" && target != null) {
        if (from >= 0) [g[from], g[g.indexOf(to)]] = [to, task];
        else g[g.indexOf(to)] = task;
      } else {
        if (from >= 0) g.splice(from, 1);
        else if (g.length >= MAX_PANES) return flash(t("pane.full", { count: MAX_PANES }));
        const before = target != null && (zone === "left" || zone === "top");
        g.splice(g.indexOf(to) + (before ? 0 : 1), 0, task);
      }
      setGrid(g.length >= 2 ? g : []);
      setZoom(null);
      if (v.task !== task) lastTask.current = v.task;
      setView({ kind: "task", task });
    },
    [openTask, flash, t],
  );

  /** ⌘\：并排着就只留正在操作的那一格，否则把上一个任务（没有就下一个任务）放在旁边。 */
  const toggleSplit = useCallback(() => {
    if (gridRef.current.length >= 2) {
      setGrid([]);
      setZoom(null);
      return;
    }
    const v = viewRef.current;
    if (v.kind !== "task") return;
    const others = allTasks(snapRef.current).filter((t) => t.id !== v.task);
    const pick = others.find((t) => t.id === lastTask.current) ?? others[0];
    if (pick) addPane(pick.id);
  }, [addPane]);

  /** 并排看一个项目的全部任务：等你处理的在前，然后是在运行的，最多放 `MAX_PANES` 个。 */
  const showProject = useCallback(
    (projectId: string) => {
      const project = snapRef.current?.projects.find((p) => p.id === projectId);
      if (!project || project.tasks.length === 0) return;
      const rank = (task: Task) =>
        task.state === "needs_you" ? 0 : isLive(writerOf(task)?.status ?? "not_started") ? 1 : 2;
      const ordered = [...project.tasks].sort((a, b) => rank(a) - rank(b));
      const shown = ordered.slice(0, MAX_PANES).map((task) => task.id);
      const v = viewRef.current;
      setGrid(shown.length >= 2 ? shown : []);
      setZoom(null);
      setView({ kind: "task", task: v.kind === "task" && shown.includes(v.task) ? v.task : shown[0] });
      if (ordered.length > shown.length) {
        flash(t("pane.someLeft", { shown: shown.length, more: ordered.length - shown.length }));
      }
    },
    [flash, t],
  );

  /** 并排时换到前一格或后一格（⌘⌥← / ⌘⌥→）。 */
  const cyclePane = useCallback((delta: number) => {
    const [v, g] = [viewRef.current, gridRef.current];
    if (v.kind !== "task" || g.length < 2) return;
    const at = g.indexOf(v.task);
    setZoom((z) => (z != null ? g[(at + delta + g.length) % g.length] : z));
    setView({ kind: "task", task: g[(at + delta + g.length) % g.length] });
  }, []);

  /** 并排时放大正在操作的那一格，再按一次回到并排（⌘⇧↵）。 */
  const toggleZoom = useCallback(() => {
    const v = viewRef.current;
    if (v.kind !== "task" || gridRef.current.length < 2) return;
    setZoom((z) => (z === v.task ? null : v.task));
  }, []);

  // 拖到右侧松开：放进格子；没有任务（空白页）时直接打开它。
  useEffect(() => {
    setDropHandler((drop) => addPane(drop.task, drop.target, drop.zone));
    return () => setDropHandler(null);
  }, [addPane]);

  /** 当前任务所在的项目，没有时是第一个项目。 */
  const currentProject = useCallback(() => {
    const s = snapRef.current;
    const here = view.kind === "task" ? findTask(s, view.task)?.project.id : undefined;
    return (here !== s?.botProject ? here : undefined) ?? userProjects(s)[0]?.id ?? null;
  }, [view]);

  /** Reuse a blank task only when there is no request or launch override to apply. */
  const createTask = useCallback(
    async (project: string, prompt: string, opts: NewTaskOptions = {}, prepare?: (task: number) => Promise<void>): Promise<boolean> => {
      const p = snapRef.current?.projects.find((x) => x.id === project);
      // Whether new tasks get a git worktree of their own, asked each time: Settings may have changed it since.
      const worktree = opts.repo && !prompt ? await api.worktreeForNewTasks().catch(() => null) : null;
      const blank = reusableTask(p, prompt, opts, worktree);
      if (blank) {
        openTask(blank.id);
        return true;
      }
      setCreating(true);
      const key = ++preparingKey.current;
      const repos = [opts.repo, ...(opts.repos ?? [])].filter((r): r is string => !!r).map(folderName);
      setPreparing((had) => [...had, { key, project, title: prompt.split("\n")[0].trim(), repos: repos.length > 1 ? repos : [] }]);
      let created = false;
      try {
        const id = await api.createTask(project, prompt, opts);
        created = true;
        if (prompt || opts.images?.length) void remindForTask(setAccess);
        // A task made on a host is in its next snapshot only: without it, the view would find no such task.
        const on = taskOn(id);
        if (on) await syncHost(on.host).catch(() => {});
        await refresh();
        // Before the task is in view: that starts its agent. Failing, the agent still gets the message and asks.
        await prepare?.(id).catch(fail);
        setView({ kind: "task", task: id });
      } catch (err) {
        fail(err);
      } finally {
        setCreating(false);
        setPreparing((had) => had.filter((p) => p.key !== key));
      }
      return created;
    },
    [openTask, refresh, fail],
  );

  /** A message from a plugin's page: to a task there is, or as the request of a new one. */
  const askFromPage = useCallback(
    async ({ text, refs, to, prepare }: PageAsk): Promise<boolean> => {
      try {
        if (!("task" in to)) {
          const project = await projectFor(to.project ?? QUICK);
          const defaults = await api.agentDefaults();
          // What a plugin shows in the conversation needs the chat.
          const surface = pluginOf(defaults.writer)?.chat === true ? "chat" : undefined;
          return await createTask(project, withReferences(text, refs, t("context.heading")), { surface }, prepare && ((task) => prepare(project, task)));
        }
        const found = findTask(snapRef.current, to.task);
        const writer = found && writerOf(found.task);
        if (!found || !writer) return false;
        await prepare?.(found.project.id, to.task);
        if (writer.surface === "chat" && isLive(writer.status) && !found.task.host && referenceBytes(refs) > 2048) {
          await api.sendChatContext({ task: to.task, agent: writer.id }, text, refs, []);
        } else {
          const sent = await api.execute({ type: "send_message", task: to.task, text: withReferences(text, refs, t("context.heading")) });
          if (!sent.ok) throw { code: sent.error ?? "internal" };
        }
        openTask(to.task);
        return true;
      } catch (err) {
        fail(err);
        return false;
      }
    },
    [createTask, openTask, fail, t],
  );

  /** ⌘N：打开新建任务面板。 */
  const newTask = useCallback(
    (project?: string, text?: string) => {
      const projects = userProjects(snapRef.current);
      const fallback = currentProject();
      const key = ++nextPanelKey.current;
      setPanel((previous) => {
        const next = openTaskPanel(previous, projects, project, fallback, key);
        return next && text ? { ...next, seed: { text, n: key } } : next;
      });
    },
    [currentProject],
  );

  const adder = useProjectAdder(refresh, fail);
  /** The first-run guide is open (no projects at startup); projects added meanwhile open when it ends. */
  const [onboarding, setOnboarding] = useState(false);
  const onboardingRef = useRef(onboarding);
  onboardingRef.current = onboarding;
  // Leaving it from the sidebar (a task, the bot, automations) ends it: projects added later open as usual, and it
  // doesn't come back once the tasks are closed.
  useEffect(() => {
    if (view.kind !== "empty") setOnboarding(false);
  }, [view.kind]);
  /** Whether the guide is needed is known. */
  const [started, setStarted] = useState(false);
  useEffect(() => {
    if (!__WEB__ && started) api.setFirstRunOver(!onboarding).catch(fail);
  }, [started, onboarding, fail]);

  /**
   * A project was added (`known`: the projects before): one already there opens its latest task; a new one, or one
   * without tasks, opens the new task panel on it, for its first task.
   */
  const projectAdded = useCallback(
    (id: string, known: string[]) => {
      if (onboardingRef.current) return;
      const tasks = snapRef.current?.projects.find((p) => p.id === id)?.tasks ?? [];
      const latest = [...tasks].sort((a, b) => b.createdAt - a.createdAt)[0];
      if (known.includes(id) && latest) openTask(latest.id);
      else newTask(id);
    },
    [openTask, newTask],
  );
  const knownProjects = () => snapRef.current?.projects.map((p) => p.id) ?? [];

  /** 添加 `path` 指向的文件夹为项目（`duolo <目录>`、拖进窗口）。 */
  const addProject = useCallback(
    async (path: string) => {
      const known = knownProjects();
      const id = await adder.add(path, null);
      if (id) projectAdded(id, known);
    },
    [adder, projectAdded],
  );
  // Remember which draft opened Add Project. A late clone must never replace a newer draft.
  const [addingProject, setAddingProject] = useState<{ known: string[]; draft?: number } | null>(null);
  const panelRef = useRef(panel);
  panelRef.current = panel;
  const openAddProject = useCallback(() => {
    const opening = { known: knownProjects(), draft: panel?.visible ? panel.key : undefined };
    setAddingProject((current) => current ?? opening);
  }, [panel]);
  // A folder dropped on the window: Add Project opens on checking it, its repositories listed.
  const [dropped, setDropped] = useState<{ path: string; n: number } | undefined>(undefined);
  const openAddProjectRef = useRef(openAddProject);
  openAddProjectRef.current = openAddProject;

  // ---- 启动 ----

  useEffect(() => {
    // This computer's snapshot, with the remote hosts' projects merged in (none: it is used as it comes).
    let local: Snapshot | null = null;
    const unlisten = listen<Snapshot>("snapshot", (e) => {
      local = e.payload;
      setSnap(mergeHosts(local));
    });
    const offConnected = onHostConnected(reattachHost);
    const caughtUp = () => void refresh().catch(() => {});
    if (__WEB__) window.addEventListener("duolo:reconnected", caughtUp);
    // The network is back, or the user is: servers waiting to be connected again don't wait on.
    const tryNow = () => hosts().some((h) => h.status.state === "failed") && void api.hostsTryNow().catch(() => {});
    window.addEventListener("online", tryNow);
    window.addEventListener("focus", tryNow);
    const unfollow = followHosts(() => (local ? setSnap(mergeHosts(local)) : void refresh().catch(() => {})));
    void api.startupNotices().then((list) => list.length > 0 && setNotices(list), () => {});
    return () => {
      void unlisten.then((f) => f());
      void unfollow.then((f) => f());
      offConnected();
      if (__WEB__) window.removeEventListener("duolo:reconnected", caughtUp);
      window.removeEventListener("online", tryNow);
      window.removeEventListener("focus", tryNow);
    };
  }, [refresh]);

  useEffect(() => {
    let current = true;
    refreshEnv();
    void api.agentDefaults().then((defaults) => { if (current) setAgentDefaults(defaults); }, () => {});
    return () => { current = false; };
  }, [adapterPackages, localAgents, refreshEnv]);

  /** 正在一键安装或登录的 Agent（和账号）。 */
  const [setup, setSetup] = useState<SetupRequest | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  // A browser can't run an agent's installer or sign-in: the page says what to do instead (web/Layer.tsx).
  useEffect(() => (__WEB__ ? undefined : onSetupRequest(setSetup)), []);
  useEffect(() => (__WEB__ ? onSetupReady(refreshEnv) : undefined), [refreshEnv]);
  /** Commands of the plugins that are on, for ⌘K; read again after Settings closes (plugins may change there)
   *  and whenever the plugins change (`plugins-changed`, e.g. from `duolo plugin enable`). */
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  useEffect(() => {
    if (settingsOpen) return;
    let current = true;
    let request = 0;
    const load = () => {
      const mine = ++request;
      void api.plugins().then((v) => {
        if (!current || mine !== request) return;
        setPlugins(v.plugins);
        rememberPluginNames(v.plugins);
      }, () => {});
    };
    load();
    const unlisten = listen("plugins-changed", load);
    return () => {
      current = false;
      void unlisten.then((f) => f());
    };
  }, [settingsOpen]);

  // ---- Duolo 自己的更新 ----

  /** 后台查到的、能直接安装的新版本：侧边栏底部显示一个小图标。 */
  const [appUpdate, setAppUpdate] = useState<AppUpdate | null>(null);
  const [updating, setUpdating] = useState(false);
  useEffect(() => {
    const unlisten = listen<AppUpdate>("app-update", (e) => setAppUpdate(e.payload));
    void api.pendingUpdate().then((u) => u && setAppUpdate(u), () => {});
    return () => void unlisten.then((f) => f());
  }, []);
  /** Installed agents with a newer release, counted on the same button at the foot of the sidebar. */
  const { updates: agentUpdates, dismiss: dismissAgentUpdate } = useAgentUpdates(env, (check, latest) =>
    flash(t("update.agentUnreachable", { agent: check.name, version: check.version, latest })),
  );
  /** Agents a restart would stop now, this computer's and the hosts'; those on a server go on. */
  const liveAgents = () => endingWithDuolo(snapRef.current);
  /** 更新并重启：和退出一样，有 Agent 在运行时先确认。 */
  const installUpdate = useCallback(() => {
    const run = async () => {
      setUpdating(true);
      try {
        // 成功时程序直接重启，不会回到这里。
        await api.installUpdate();
      } catch (err) {
        console.error("update failed", err);
        flash(t("update.failed"));
      }
      setUpdating(false);
    };
    if (liveAgents() === 0) return void run();
    const body = () => t("update.confirmBody", { count: liveAgents() });
    setConfirm({
      title: t("update.confirmTitle"),
      body: body(),
      liveBody: body,
      action: t("update.install"),
      run,
    });
  }, [flash, t]);
  // A downloaded new version is offered when the window is opened (from the background, the Dock or the tray),
  // never in the middle of work; "Later" waits for the next time. Not more than once an hour.
  const appUpdateRef = useRef(appUpdate);
  appUpdateRef.current = appUpdate;
  const offeredAt = useRef(0);
  const offerUpdate = useCallback(() => {
    const update = appUpdateRef.current;
    if (!update?.ready || Date.now() - offeredAt.current < UPDATE_OFFER_EVERY_MS) return;
    offeredAt.current = Date.now();
    // Counted as the dialog draws: a host's tasks may arrive just after the window opens.
    const body = () => {
      const live = liveAgents();
      return live > 0 ? t("update.readyBodyWorking", { count: live }) : t("update.readyBody");
    };
    setConfirm({
      title: t("update.readyTitle", { version: update.version }),
      body: body(),
      liveBody: body,
      action: t("update.restartNow"),
      cancel: t("update.later"),
      run: async () => {
        setUpdating(true);
        try {
          // 成功时程序直接重启，不会回到这里。
          await api.installUpdate();
        } catch (err) {
          console.error("update failed", err);
          flash(t("update.failed"));
        }
        setUpdating(false);
      },
    });
  }, [flash, t]);
  useEffect(() => {
    const unlisten = listen("window-shown", offerUpdate);
    return () => void unlisten.then((f) => f());
  }, [offerUpdate]);
  const setupOption = setup
    ? (agentOptions(env).find((a) => a.id === setup.agent) ?? (setup.chat ? chatLoginOption(setup.agent) : undefined))
    : undefined;

  // Straight into the command line: the latest task, or a new one where there is none.
  const booted = useRef(false);
  /** The task last looked at is on a server still being connected to: opened when it is there, unless the user went on. */
  const [awaited, setAwaited] = useState<number | null>(null);
  const servers = useHosts();
  useEffect(() => {
    if (booted.current) return;
    booted.current = true;
    void (async () => {
      const s = await refresh();
      const requested = await api.takeOpenRequest();
      const unfinished = await api.firstRunUnfinished().catch(() => false);
      // New users see permissions inside onboarding, just before choosing a folder.
      if (!__WEB__ && !hasSeenAccess("intro") && (requested || userProjects(s).length || allTasks(s).length)) setAccess("intro");
      if (requested) return addProject(requested);
      // The task and panes last looked at; the latest task when that one is gone.
      const last = saved.current;
      const remote = await knownHosts();
      if (last.task !== null && !findTask(s, last.task) && taskOn(last.task)) {
        setAwaited(last.task);
        return;
      }
      const latest = allTasks(s).sort((a, b) => b.createdAt - a.createdAt)[0];
      const first = last.task !== null && findTask(s, last.task) ? last.task : latest?.id;
      if (first !== undefined) {
        openTask(first);
        const restored = last.grid.filter((id) => findTask(s, id));
        if (restored.length >= 2 && restored.includes(first)) setGrid(restored);
      // With remote hosts it isn't the first run: their projects come once they are connected.
      } else if (remote.length === 0 && (unfinished || userProjects(s).length === 0)) setOnboarding(true);
      else if (userProjects(s).length > 0) await createTask(userProjects(s)[0].id, "");
    })().then(() => setStarted(true));
  }, [refresh, addProject, openTask, createTask]);
  useEffect(() => {
    const task = awaited;
    if (task === null || !snap) return;
    if (view.kind !== "empty") setAwaited(null);
    else if (findTask(snap, task)) {
      setAwaited(null);
      openTask(task);
      const restored = saved.current.grid.filter((id) => findTask(snap, id));
      if (restored.length >= 2 && restored.includes(task)) setGrid(restored);
    } else if (!mayAppear(task)) {
      // Its server can't be reached, or it was closed there: the latest task, as for one gone from this computer.
      const latest = allTasks(snap).sort((a, b) => b.createdAt - a.createdAt)[0];
      if (latest) openTask(latest.id);
    }
  }, [snap, awaited, servers, view.kind, openTask]);

  useEffect(() => {
    if (view.kind === "task") saveLayout({ task: view.task, grid, ratio: 0.5, sizes });
  }, [view, grid, sizes]);

  // 格子里的任务关掉了：去掉那一格，只剩一格时不再并排。
  useEffect(() => {
    if (grid.length === 0 || !snap) return;
    const alive = grid.filter((id) => findTask(snap, id));
    if (view.kind !== "task" || alive.length < 2) setGrid([]);
    else if (alive.length !== grid.length) setGrid(alive);
  }, [snap, view, grid]);

  // 当前任务被关闭后，打开同项目里最近的任务。
  useEffect(() => {
    if (!snap || view.kind !== "task" || current) return;
    const next = allTasks(snap).sort((a, b) => b.createdAt - a.createdAt)[0];
    if (next) openTask(next.id);
    else setView({ kind: "empty" });
  }, [snap, view, current, openTask]);

  // 新任务的第一次输入作为它的需求，补上标题和分支名。
  const nameIfUntitled = useCallback(
    (ref: AgentRef, text: string) => {
      const found = findTask(snapRef.current, ref.task);
      if (!found || !found.task.untitled) return;
      // 先补上标题；AI 起好分支名后再换掉自动起的分支名（起名要一两秒，不让标题等它）。
      void (async () => {
        await api.nameTask(ref.task, text);
        await refresh();
        const branch = await api.suggestBranch(text);
        if (branch) {
          await api.renameBranch(ref.task, branch);
          await refresh();
        }
      })().catch(fail);
    },
    [refresh, fail],
  );
  useEffect(() => {
    setInputListener((ref, data) => {
      const found = findTask(snapRef.current, ref.task);
      if (!found || !found.task.untitled || writerOf(found.task)?.id !== ref.agent) return;
      const line = firstPrompt.feed(ref.task, data);
      if (line) nameIfUntitled(ref, line);
    });
    return () => setInputListener(null);
  }, [nameIfUntitled]);

  // The hints shown over links in terminals follow the UI language.
  useEffect(() => {
    setLinkHint(t("terminal.openLink"));
    setDocumentHint((aside) => aside ? t(filesOpenAside() ? "terminal.openFileAside" : "terminal.openFileOutside") : "");
  }, [t]);

  // ---- 其他操作 ----

  /** Quick first pass, then toggle the progress or results. */
  const toggleReview = useCallback(
    (task: number) => {
      const found = findTask(snapRef.current, task);
      if (!found || found.task.inPlace) return;
      if (found.task.review || found.task.reviewingSince != null) {
        setReviewOpen((open) => (open === task ? null : task));
        return;
      }
      const writer = writerOf(found.task);
      if (writer && found.task.canSelfReview) {
        setReviewOpen(task);
        api.startSelfReview(task, writer.id).catch(fail);
      } else if (writer?.kind === found.task.reviewer.kind) {
        setReviewOpen((open) => (open === task ? null : task));
      } else {
        setReviewOpen(task);
        api.startReview(task).catch(fail);
      }
    },
    [fail],
  );

  // 打开的任务正在审阅、或者审阅还有要处理的，右边自动显示审阅。每次审阅只自动打开一次：你关了就不再弹。
  const autoOpened = useRef(new Map<number, string>());
  const shown = view.kind === "task" ? findTask(snap, view.task)?.task : undefined;
  const shownReview = shown ? reviewState(shown) : null;
  const reviewKey = shown ? `${shown.reviewingSince ?? ""}|${shown.review?.finishedAt ?? ""}` : "";
  const reviewNeedsLook = !!shownReview && ["review", "wait", "bad"].includes(shownReview.tone);
  useEffect(() => {
    if (!shown || !reviewNeedsLook || autoOpened.current.get(shown.id) === reviewKey) return;
    autoOpened.current.set(shown.id, reviewKey);
    setReviewOpen(shown.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shown?.id, reviewKey, reviewNeedsLook]);

  /** 打开调度 bot：第一次打开时新建，等快照里有了它再打开。 */
  const openBot = useCallback(async () => {
    try {
      const known = snapRef.current?.bot;
      const id = known ?? (await api.openBot());
      if (known == null) await refresh();
      openTask(id);
    } catch (err) {
      fail(err);
    }
  }, [refresh, openTask, fail]);
  // Another page asked for the bot (`askBot`): close settings and open it; its chat takes the text. A bot in its
  // terminal has no input to fill: the text is sent, as its side panel does.
  useEffect(
    () =>
      onAskBot(() => {
        setSettingsOpen(false);
        void openBot().then(() => {
          const s = snapRef.current;
          const bot = findTask(s, s?.bot ?? null)?.task;
          if (!bot) return;
          const writer = writerOf(bot);
          if (writer?.surface === "chat") return;
          const pending = peekBotAsk();
          if (pending?.prefillOnly) {
            if (writer?.chat) void api.setSurface(bot.id, "chat").catch(fail);
            return;
          }
          const text = takeBotDraft();
          if (text) api.execute({ type: "send_message", task: bot.id, text }).catch(fail);
        });
      }),
    [openBot, fail],
  );

  const runHandoff = useCallback(
    async (task: number, h: Handoff) => {
      if (h.kind === "relay") {
        await api.switchWriter(task, h.agent, h.request);
      } else {
        const id = await api.forkTask(task, h.agent, h.request);
        await refresh();
        openTask(id);
      }
    },
    [refresh, openTask],
  );

  const requestClose = useCallback(
    (task: number) => {
      const found = findTask(snapRef.current, task);
      if (!found) return;
      const close = async () => {
        // 正在关闭的任务会先从列表里消失；没关成时再打开它，让用户看到原因和任务都在。
        const { savedTo, leftAt } = await api.closeTask(task).catch(async (err) => {
          await refresh();
          openTask(task);
          throw err;
        });
        disposeTask(task);
        setDraft(task, "");
        firstPrompt.forget(task);
        forgetSidePanelState(task);
        if (!found.task.inPlace) dropAllUnsaved(found.task);
        if (savedTo) flash(t("task.savedTo", { branch: savedTo }));
        else if (leftAt) flash(t("task.leftAt", { path: leftAt }));
        await refresh();
      };
      // Its folder goes with it, and what was typed in the editor isn't in there yet.
      const unsaved = found.task.inPlace ? 0 : unsavedIn(found.task).length;
      // A new task nothing was asked of yet closes without asking.
      if (found.task.untitled && unsaved === 0) return void close().catch(fail);
      const lost = unsaved > 0 ? ` ${t("editor.lostOnClose", { count: unsaved })}` : "";
      setConfirm({
        title: t("confirm.closeTitle", { title: found.task.title }),
        // A task run right in a folder has no worktree or branch: closing leaves the folder as it is.
        body: found.task.inPlace
          ? t("confirm.closeBodyInPlace", { path: found.task.worktree })
          : t("confirm.closeBody", { branch: found.task.branch }) + lost,
        action: t("confirm.closeAction"),
        danger: true,
        run: close,
      });
    },
    [refresh, openTask, fail, flash, t],
  );

  const laterInput = useLaterInput(snap, fail);
  /** Puts `text` in the task's input, unsent, and shows the task. */
  const sendToTask = useCallback(
    (task: Task, text: string) => {
      const writer = writerOf(task) ?? task.agents[0];
      if (!writer) return openTask(task.id);
      if (writer.surface === "chat") {
        const draft = draftOf(task.id);
        setDraft(task.id, draft && !/\s$/.test(draft) ? `${draft} ${text}` : draft + text);
        return openTask(task.id);
      }
      // Opening the task starts its agent when it isn't running.
      void laterInput({ task: task.id, agent: writer.id }, text).then(() => openTask(task.id), fail);
    },
    [openTask, laterInput, fail],
  );

  /** 从 Duolo 移除项目（确认后）：它的任务先关掉，磁盘上的文件夹不动。 */
  const requestRemoveProject = useCallback(
    (projectId: string) => {
      const project = snapRef.current?.projects.find((p) => p.id === projectId);
      if (!project) return;
      const count = project.tasks.length;
      const unsaved = project.tasks.reduce((sum, task) => sum + (task.inPlace ? 0 : unsavedIn(task).length), 0);
      const lost = unsaved > 0 ? ` ${t("editor.lostOnClose", { count: unsaved })}` : "";
      setConfirm({
        title: t("project.removeTitle", { project: project.name }),
        body:
          count > 0
            ? t("project.removeBodyTasks", { count, root: project.root }) + lost
            : t("project.removeBody", { root: project.root }),
        action: t("project.removeAction"),
        danger: true,
        run: async () => {
          const closed = await api.removeProject(projectId).finally(() => void refresh());
          project.tasks.forEach((task) => {
            disposeTask(task.id);
            setDraft(task.id, "");
            firstPrompt.forget(task.id);
            forgetSidePanelState(task.id);
            if (!task.inPlace) dropAllUnsaved(task);
          });
          const saved = closed.filter((c) => c.savedTo).length;
          flash(saved > 0 ? t("project.removedSaved", { project: project.name, count: saved }) : t("project.removed", { project: project.name }));
        },
      });
    },
    [refresh, flash, t],
  );

  /** Quitting while something would stop with it asks whether to keep running in the background. */
  const [quitAsk, setQuitAsk] = useState<Pick<QuitOptions, "live" | "kept" | "keeps"> | null>(null);
  const requestQuit = useCallback(() => {
    // Acknowledge before reading the options so the native fallback stays closed.
    void api.quitSeen();
    void api.quitOptions(true).then(
      (options) => {
        const live = options.live;
        if (options.remembered === "background") return void api.goBackground().catch(fail);
        if (options.remembered !== null || (live === 0 && options.phones === 0 && options.automations === 0)) {
          return void api.requestFullQuit().catch(fail);
        }
        setQuitAsk(options);
      },
      (err) => {
        // Without the options, quitting still has to work.
        fail(err);
        setQuitAsk({ live: endingWithDuolo(snapRef.current), kept: 0, keeps: false });
      },
    );
  }, [fail]);

  const cycleTask = useCallback(
    (delta: number) => {
      const tasks = allTasks(snapRef.current);
      if (tasks.length === 0) return;
      const index = view.kind === "task" ? tasks.findIndex((t) => t.id === view.task) : -1;
      openTask(tasks[(index + delta + tasks.length) % tasks.length].id);
    },
    [view, openTask],
  );

  /** 跳到下一个等你确认的任务（⌥↓）。 */
  const jumpToWaiting = useCallback(() => {
    const waiting = allTasks(snapRef.current).filter((task) => writerOf(task)?.status === "needs_input");
    if (waiting.length === 0) return;
    const index = view.kind === "task" ? waiting.findIndex((task) => task.id === view.task) : -1;
    openTask(waiting[(index + 1) % waiting.length].id);
  }, [view, openTask]);

  // ---- 语音 ----

  /** 新建任务面板打开时，语音文字插到面板里。 */
  const panelTarget = useRef<VoiceTarget | null>(null);
  const setPanelTarget = useCallback((target: VoiceTarget | null) => (panelTarget.current = target), []);
  /** 任务在聊天模式下时，语音文字插到对话的输入框里。 */
  const chatTarget = useRef<VoiceTarget | null>(null);
  const setChatTarget = useCallback((target: VoiceTarget | null) => (chatTarget.current = target), []);
  /** 分屏时没在操作的那一格：语音不插到它那里。 */
  const noVoiceTarget = useCallback(() => {}, []);
  const currentRef = useRef(current);
  currentRef.current = current;
  const voice = useVoice({
    ready: env?.find((c) => c.kind === "voice")?.ok ?? false,
    target: () => {
      if (panelTarget.current) return panelTarget.current;
      if (chatTarget.current) return chatTarget.current;
      const cur = currentRef.current;
      const writer = cur && writerOf(cur.task);
      return cur && writer ? { kind: "agent", ref: { task: cur.task.id, agent: writer.id } } : null;
    },
    context: { project: current?.project.name, task: current && !current.task.untitled ? current.task.title : undefined },
    // 语音文字填进了输入框但还没发送：记进首次输入，用户按 ↵ 时一起作为需求。
    onInserted: (ref, text) => void firstPrompt.feed(ref.task, text),
    onError: fail,
    onNoTarget: () => flash(t("voice.needTask")),
  });

  // ---- 菜单和快捷键 ----

  const handlers = useRef<Record<string, () => void>>({});
  handlers.current = {
    quit: requestQuit,
    "new-task": () => void newTask(),
    "quick-task": () => void newTask(QUICK),
    "add-project": openAddProject,
    review: () => view.kind === "task" && toggleReview(view.task),
    "prev-task": () => cycleTask(-1),
    "next-task": () => cycleTask(1),
    reveal: () => current && folderEntry(t, current.task.worktree, current.task.host, fail).run(),
    "close-task": () => view.kind === "task" && requestClose(view.task),
    voice: voice.toggle,
  };
  allTasks(snap)
    .slice(0, 9)
    .forEach((t, i) => (handlers.current[`task-${i + 1}`] = () => openTask(t.id)));

  handlers.current["search"] = () => {
    setSidebar(false);
    setFocusSearch((n) => n + 1);
  };
  handlers.current["toggle-sidebar"] = toggleSidebar;
  handlers.current["toggle-right-panel"] = () => {
    const v = viewRef.current;
    // A plugin's page on the right is what the key folds away and brings back.
    if (page.shown && !page.shown.full) page.fold(!page.shown.folded);
    else if (v.kind === "task") requestSidePanel(v.task, { type: "toggle-panel" });
  };
  handlers.current["changes"] = () => {
    const v = viewRef.current;
    if (v.kind === "task") requestSidePanel(v.task, { type: "toggle", tab: "changes" });
  };
  handlers.current["files"] = () => {
    const v = viewRef.current;
    if (v.kind === "task") requestSidePanel(v.task, { type: "toggle", tab: "files" });
  };
  handlers.current["next-waiting"] = jumpToWaiting;
  handlers.current["split"] = toggleSplit;
  handlers.current["zoom-pane"] = toggleZoom;
  handlers.current["prev-pane"] = () => cyclePane(-1);
  handlers.current["next-pane"] = () => cyclePane(1);
  handlers.current["settings"] = () => setSettingsOpen(true);
  handlers.current["notes"] = () => setView({ kind: "notes" });
  // ⌘⇧Y: Duolo Bot's panel on "Waiting for you"; on the bot it opens or closes it.
  handlers.current["bot-panel"] = () => {
    if (!snap?.dispatch) return;
    const onBot = viewRef.current.kind === "task" && viewRef.current.task === snap.bot;
    if (onBot) toggleBotPanel();
    else {
      showBotPanel("pending");
      void openBot();
    }
  };

  /** Any file on this computer, on the notes page. */
  const openAnyFile = async () => {
    const path = await openDialog({ multiple: false, directory: false }).catch(fail);
    if (typeof path !== "string") return;
    requestNotes({ do: "open", path });
    setView({ kind: "notes" });
  };

  /** ⌘K 搜索框里能搜到的命令，和菜单、快捷键做的事一样。 */
  const run = (id: string) => () => handlers.current[id]?.();
  const searchCommands: SearchCommand[] = [
    { id: "new-task", label: t("menu.newTask"), keys: "⌘N", run: run("new-task") },
    { id: "quick-task", label: t("quick.newTask"), keys: "⌘⌥N", run: run("quick-task") },
    ...(snap ? [{ id: "session-history", label: t("history.title"), run: () => setHistory({ project: currentProject() }) }] : []),
    { id: "add-project", label: t("menu.addProject"), keys: "⌘O", run: run("add-project") },
    { id: "toggle-sidebar", label: t(sidebarCollapsed ? "sidebar.show" : "sidebar.hide"), keys: "⌘B", run: run("toggle-sidebar") },
    { id: "next-waiting", label: t("command.nextWaiting"), keys: "⌥↓", run: run("next-waiting") },
    { id: "prev-task", label: t("menu.prevTask"), keys: "⌘⌥↑", run: run("prev-task") },
    { id: "settings", label: t("settings.title"), keys: "⌘,", run: run("settings") },
    { id: "next-task", label: t("menu.nextTask"), keys: "⌘⌥↓", run: run("next-task") },
    ...(snap?.dispatch ? [{ id: "bot-panel", label: t("bot.panelPending"), keys: "⌘⇧Y", run: run("bot-panel") }] : []),
    { id: "notes", label: t("notes.title"), keys: "⌘⇧M", run: run("notes") },
    {
      id: "new-note",
      label: t("notes.new"),
      run: () => {
        requestNotes({ do: "new" });
        run("notes")();
      },
    },
    { id: "open-file", label: t("notes.openFile"), run: () => void openAnyFile() },
    { id: "automations", label: t("command.automations"), run: () => openAutomations(null) },
    { id: "peers", label: t("peers.title"), run: () => setView({ kind: "peers" }) },
    ...(accountPlugins.tokens ? [{ id: "tokens", label: t("tokens.title"), run: () => setView({ kind: "tokens" }) }] : []),
    ...(snap?.dispatch
      ? [
          {
            id: "bot-home",
            label: t("home.title"),
            run: () => {
              requestBotHome();
              void openBot();
            },
          },
        ]
      : []),
    ...(current
      ? [
          {
            id: "split",
            label: t(split ? "command.unsplit" : "command.split"),
            keys: "⌘\\",
            run: run("split"),
          },
          {
            id: "remove-project",
            label: t("command.removeProject", { project: current.project.name }),
            run: () => requestRemoveProject(current.project.id),
          },
          {
            id: "show-project",
            label: t("command.showProject", { project: current.project.name }),
            run: () => showProject(current.project.id),
          },
          ...(split
            ? [
                { id: "zoom-pane", label: t(zoom != null ? "command.unzoomPane" : "command.zoomPane"), keys: "⌘⇧↵", run: run("zoom-pane") },
                { id: "next-pane", label: t("command.nextPane"), keys: "⌘⌥→", run: run("next-pane") },
                { id: "close-pane", label: t("task.unsplit"), run: () => closePane(current.task.id) },
                { id: "prev-pane", label: t("command.prevPane"), keys: "⌘⌥←", run: run("prev-pane") },
              ]
            : []),
          { id: "toggle-right-panel", label: t("sidePanel.toggle"), keys: "⌘⌥B", run: run("toggle-right-panel") },
          ...(!current.task.inPlace ? [{ id: "changes", label: t("changes.title"), keys: "⌘D", run: run("changes") }] : []),
          { id: "files", label: t("files.title"), keys: "⌘⇧E", run: run("files") },
          ...(!current.task.inPlace ? [{ id: "review", label: t("menu.review"), keys: "⌘⇧R", run: run("review") }] : []),
          { id: "handoff", label: t("command.handoff"), run: () => setHandoff(current.task.id) },
          { id: "shell", label: t("shell.toggle"), keys: "⌃`", run: () => requestShell(current.task.id, "toggle") },
          { id: "reveal", label: folderEntry(t, current.task.worktree, current.task.host, fail).label, keys: "⌘⇧F", run: run("reveal") },
          { id: "close-task", label: t("menu.closeTask"), keys: "⌘⇧W", run: run("close-task") },
        ]
      : []),
    ...plugins
      .filter((p) => p.enabled)
      .flatMap((p) =>
        p.commands.map((c) => ({
          id: `plugin:${p.id}:${c.id}`,
          label: t("plugin.commandLabel", { plugin: p.name, command: c.title }),
          run: () => void api.pluginRun(p.id, c.id, current?.task.id ?? null, current && (writerOf(current.task) ?? current.task.agents[0])?.id).catch(fail),
        })),
      ),
  ];

  useEffect(() => {
    const unlistenMenu = listen<string>("menu", (e) => handlers.current[e.payload]?.());
    // On macOS the native menu handles its own shortcuts; Windows, Linux and a browser have no native menu.
    const all = isMac && !__WEB__ ? EXTRA_SHORTCUTS : [...MENU_SHORTCUTS, ...EXTRA_SHORTCUTS];
    const shortcuts = __WEB__ ? all.filter(([id]) => !NOT_IN_BROWSER.has(id)) : all;
    const onKey = (e: KeyboardEvent) => {
      // ⌃`：开关当前任务下方的终端（各个系统都是 Ctrl，和 VS Code 一样）。
      if (e.ctrlKey && !e.metaKey && !e.altKey && e.code === "Backquote") {
        e.preventDefault();
        e.stopPropagation();
        const v = viewRef.current;
        if (v.kind === "task") requestShell(v.task, "toggle");
        return;
      }
      if (inPage(e) && PAGE_KEYS.some((keys) => matches(e, keys))) return;
      if (inEditor(e) && EDITOR_KEYS.some((keys) => matches(e, keys))) return;
      const hit = shortcuts.find(([, keys]) => matches(e, keys));
      if (hit) {
        if (handlers.current[hit[0]]) {
          e.preventDefault();
          e.stopPropagation();
          handlers.current[hit[0]]?.();
        }
        return;
      }
      if (isMac && !__WEB__ && MENU_SHORTCUTS.some(([, keys]) => matches(e, keys))) return;
      // Let the active toolbar claim its shortcuts before the terminal handles the key.
      window.dispatchEvent(new CustomEvent("duolo:task-shortcut", { detail: e }));
      if (e.defaultPrevented) e.stopPropagation();
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      void unlistenMenu.then((f) => f());
      window.removeEventListener("keydown", onKey, true);
    };
  }, []);

  useEffect(() => {
    const off = listen<[number, number]>("plugin-terminal-opened", ({ payload: [task, shell] }) => {
      requestShell(task, { show: shell });
    });
    return () => { void off.then((remove) => remove()); };
  }, []);

  // 系统通知：正在看的任务不发；点了通知切到那个任务。
  const viewing = panes.map((p) => p.task.id).join(",");
  useEffect(() => {
    void api.setViewing(viewing ? viewing.split(",").map(Number) : []).catch(() => {});
  }, [viewing]);
  const openTaskRef = useRef(openTask);
  openTaskRef.current = openTask;
  useEffect(() => {
    const unlisten = listen<number>("open-task", (e) => openTaskRef.current(e.payload));
    return () => void unlisten.then((f) => f());
  }, []);

  // A project opened with `duolo <folder>` is added at once; a folder dropped on the window is checked first.
  const addProjectRef = useRef(addProject);
  addProjectRef.current = addProject;
  useEffect(() => {
    const unlisten = listen<string>("open-project", (e) => void addProjectRef.current(e.payload));
    const unlistenDrop = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type === "enter" || payload.type === "over") setDragging(true);
      else if (payload.type === "leave") setDragging(false);
      else if (payload.type === "drop") {
        setDragging(false);
        // Images go with the message being written; anything else is a project to add.
        const at = { x: payload.position.x / window.devicePixelRatio, y: payload.position.y / window.devicePixelRatio };
        const path = payload.paths[0];
        if (!dropImages(payload.paths, at) && path) {
          setDropped((had) => ({ path, n: (had?.n ?? 0) + 1 }));
          openAddProjectRef.current();
        }
      }
    });
    return () => {
      void unlisten.then((f) => f());
      void unlistenDrop.then((f) => f());
    };
  }, []);

  const waitingCount = userProjects(snap)
    .flatMap((p) => p.tasks)
    .filter((task) => writerOf(task)?.status === "needs_input").length;
  const sidebarToggleLabel = t(sidebarCollapsed ? "sidebar.show" : "sidebar.hide");
  const addDialogProjects = addingProject?.known ?? (adder.wslOffer ? knownProjects() : null);
  return (
    <div className={`app ${sidebarCollapsed ? "is-sidebar-collapsed" : ""}`}>
      <Sidebar
        collapsed={sidebarCollapsed}
        onToggleCollapse={toggleSidebar}
        snap={snap}
        lan={lan}
        preparing={preparing}
        cloning={adder.cloning && adder.cloneName ? { name: adder.cloneName, percent: cloneOverall(adder.cloning) } : null}
        onConfirm={setConfirm}
        onOpenSettings={() => setSettingsOpen(true)}
        appUpdate={appUpdate}
        updating={updating}
        onInstallUpdate={installUpdate}
        agentUpdates={agentUpdates}
        onDismissAgentUpdate={dismissAgentUpdate}
        onRefreshEnv={refreshEnv}
        view={view}
        focusSearch={focusSearch}
        onNewTask={newTask}
        onNewTaskWith={(text, quick) => newTask(quick ? QUICK : undefined, text)}
        onHistory={(project) => setHistory({ project })}
        onOpenTask={openTask}
        onOpenBot={openBot}
        onOpenReview={(task) => {
          openTask(task);
          setReviewOpen(task);
        }}
        onHandoff={(task) => {
          openTask(task);
          setHandoff(task);
        }}
        panes={split ? grid : []}
        onOpenBeside={(task) => addPane(task)}
        onShowProject={showProject}
        onRemoveProject={requestRemoveProject}
        onAutomations={openAutomations}
        onTokens={() => setView({ kind: "tokens" })}
        onNotes={() => setView({ kind: "notes" })}
        onPeers={() => setView({ kind: "peers" })}
        page={page.shown?.full && !page.shown.project ? page.shown.view : null}
        onPage={page.open}
        onClosePane={closePane}
        onOpenShell={(task) => {
          openTask(task);
          requestShell(task, "new");
        }}
        onOpenShellTab={(task, agent) => {
          openTask(task);
          requestShell(task, { show: agent });
        }}
        onCloseTask={requestClose}
        onAddProject={openAddProject}
        onJumpToWaiting={jumpToWaiting}
        commands={__WEB__ ? searchCommands.filter(({ id }) => !NOT_IN_BROWSER.has(id)) : searchCommands}
        onError={fail}
      />
      <main className="main">
        {sidebarCollapsed && (
          <button
            className="icon-btn sidebar-toggle"
            title={`${sidebarToggleLabel} (${kbd("⌘B")})`}
            aria-label={sidebarToggleLabel}
            aria-expanded={false}
            onMouseDown={(e) => e.preventDefault()}
            onClick={toggleSidebar}
          >
            <PanelLeft size={15} strokeWidth={1.75} />
            {waitingCount > 0 && <span className="sidebar-toggle-dot" aria-hidden="true" />}
          </button>
        )}
        <div className={`main-split${page.shown ? " has-page" : ""}`}>
        {!page.shown?.full && <div className="main-view">{view.kind === "task" && current ? (
          <PaneGrid
            tasks={panes.map((p) => p.task.id)}
            active={current.task.id}
            sizes={sizes}
            onSizes={setSizes}
            onActivate={openTask}
            render={(id) => {
              const { task, project } = panes.find((p) => p.task.id === id)!;
              const active = id === current.task.id;
              // One task failing to render leaves the sidebar and the other panes working.
              return (
                <ErrorBoundary key={task.id} scope="pane">
                  <TaskView
                    project={project.id}
                    root={project.root}
                    task={task}
                    bot={
                      snap && task.id === snap.bot
                        ? {
                            plans: snap.plans,
                            ask: snap.botAsk,
                            tasks: userProjects(snap).flatMap((p) => p.tasks),
                            projects: userProjects(snap).length,
                            lan,
                            onOpenTask: openTask,
                          }
                        : undefined
                    }
                    voice={voice}
                    setVoiceTarget={active ? setChatTarget : noVoiceTarget}
                    reviewOpen={reviewOpen === task.id}
                    agents={agentOptions(checksOn(task.host, env))}
                    envStatus={envStatus}
                    compact={panes.length >= 3}
                    pane={
                      split
                        ? {
                            zoomed: zoom === task.id,
                            onZoom: () => {
                              openTask(task.id);
                              setZoom((z) => (z === task.id ? null : task.id));
                            },
                            onClose: () => closePane(task.id),
                          }
                        : undefined
                    }
                    onReviewOpenChange={(open) => setReviewOpen(open ? task.id : null)}
                    onHandoff={() => setHandoff(task.id)}
                    onSplit={split ? undefined : toggleSplit}
                    onConfirm={setConfirm}
                    onClose={() => requestClose(task.id)}
                    onError={fail}
                  />
                </ErrorBoundary>
              );
            }}
          />
        ) : view.kind === "tokens" && accountPlugins.tokens ? (
          <TokenPage onError={fail} />
        ) : view.kind === "notes" && snap ? (
          <NotesPage
            // Another host's agents can't read this computer's files by their paths.
            tasks={allTasks(snap)
              .filter((task) => !task.host)
              .sort((a, b) => Number(b.id === lastTask.current) - Number(a.id === lastTask.current))
              .slice(0, 12)}
            onSendTo={sendToTask}
            onNewTask={(text) => newTask(undefined, text)}
            onConfirm={setConfirm}
            onError={fail}
          />
        ) : view.kind === "peers" ? (
          <PeersView
            snap={snap}
            lan={lan}
            loading={lanLoading}
            error={lanError}
            onRefresh={refreshLan}
            onConfirm={setConfirm}
            onError={fail}
          />
        ) : view.kind === "automations" && snap ? (
          <AutomationsPage
            snap={snap}
            filter={view.project}
            currentProject={view.near}
            agents={agentOptions(env)}
            onFilter={(project) => setView({ ...view, project })}
            onOpenTask={openTask}
            onError={fail}
          />
        ) : onboarding && snap ? (
          <Onboarding
            snap={snap}
            env={env}
            dragging={dragging}
            adder={adder}
            onDone={(project) => {
              setOnboarding(false);
              onboardingRef.current = false;
              if (project) projectAdded(project, []);
            }}
            onError={fail}
          />
        ) : (
          <Empty
            snap={snap}
            env={env}
            creating={creating}
            dragging={dragging}
            adder={adder}
            onNewTask={() => newTask()}
            onProjectAdded={(id) => projectAdded(id, [])}
          />
        )}</div>}
        {page.shown && !page.shown.full && !page.shown.folded && (
          <PaneDivider vertical onStart={page.grab} onDrag={page.drag} onEven={page.even} />
        )}
        {page.shown && (
          <PluginPage
            page={page}
            projects={userProjects(snap)}
            current={current && current.task.id !== snap?.bot ? { task: current.task, project: current.project.id } : null}
            onOpenTask={openTask}
            onAsk={askFromPage}
          />
        )}
        </div>
      </main>
      <Dock />
      {settingsOpen && (
        <SettingsDialog
          accessPath={current?.task.worktree ?? userProjects(snap)[0]?.root}
          env={env}
          onRefreshEnv={refreshEnv}
          appUpdate={appUpdate}
          updating={updating}
          onInstallUpdate={installUpdate}
          onClose={() => {
            setSettingsOpen(false);
            void api.agentDefaults().then(setAgentDefaults, () => {});
          }}
          onError={fail}
        />
      )}
      {setupOption && (
        <SetupDialog
          agent={setupOption}
          account={setup?.account}
          step={setup?.step}
          chat={setup?.chat}
          checkEnv={checkEnv}
          onClose={() => {
            if (setup) endAgentUpdate(setup.agent);
            setSetup(null);
            refreshEnv();
          }}
        />
      )}
      {panel && snap && (
        <NewTaskPanel
          key={panel.key}
          visible={panel.visible}
          seed={panel.seed}
          onProjectChange={(project, root) => setPanel({ ...panel, project, root })}
          snap={snap}
          project={panel.project}
          voice={voice}
          setVoiceTarget={setPanelTarget}
          env={env}
          defaults={agentDefaults}
          onRefreshEnv={refreshEnv}
          onCreate={async (project, prompt, opts) => {
            const created = await createTask(project, prompt, opts);
            if (created) setPanel((current) => current?.key === panel.key ? null : current);
            return created;
          }}
          onAddProject={openAddProject}
          onError={fail}
          onClose={() => setPanel({ ...panel, visible: false })}
        />
      )}
      {history && snap && (
        <SessionHistoryDialog
          project={history.project}
          projects={userProjects(snap)}
          onClose={() => setHistory(null)}
          onImported={async (task) => {
            const fresh = await refresh(taskOn(task)?.host);
            setHistory(null);
            if (findTask(fresh, task)) openTask(task);
            else pendingOpen.current = task;
          }}
        />
      )}
      <AddProject
        adder={adder}
        start={dropped}
        visible={addDialogProjects !== null}
        onAdded={(id) => {
          // A background clone has refreshed the list. Do not redirect a user who moved on while it was hidden.
          if (viewRef.current !== view || panelRef.current !== panel) return;
          setAddingProject(null);
          const draft = addingProject?.draft;
          if (draft != null) {
            const next = userProjects(snapRef.current).find((p) => p.id === id);
            if (next) setPanel((current) => selectAddedProject(current, draft, next));
          } else if (addDialogProjects) {
            projectAdded(id, addDialogProjects);
          }
        }}
        onClose={() => {
          adder.dismissWslOffer();
          setAddingProject(null);
        }}
      />
      <PaneDragGhost />
      {handoffTask && (
        <HandoffDialog
          task={handoffTask}
          agents={agentOptions(checksOn(handoffTask.host, env))}
          onRun={(h) => runHandoff(handoffTask.id, h)}
          onDone={() => setHandoff(null)}
          onError={fail}
        />
      )}
      <HostQuestions onError={fail} />
      <MoveTasks snap={snap} onError={fail} />
      {confirm && <Confirm spec={confirm} onDone={() => setConfirm(null)} onError={fail} />}
      {access && snap && !notices.length && !confirm && !quitAsk && (
        <AccessDialog key={typeof access === "string" ? access : access.folderError} prompt={access}
          onClose={() => setAccessQueue((queue) => queue.slice(1))} onError={fail} />
      )}
      <DesktopPrompts blocked={!!access || confirm !== null || quitAsk !== null} onError={fail} />
      {quitAsk !== null && (
        <QuitDialog
          {...quitAsk}
          onBackground={(remember) => api.goBackground(remember)}
          onQuit={(stop, remember) => api.quit(stop, remember)}
          onDone={() => setQuitAsk(null)}
          onError={fail}
        />
      )}
      {notices.length > 0 && <Notice problems={notices} onClose={clearNotices} />}
      {toast && (
        <div className="toast" onClick={() => setToast(null)}>
          {toast}
        </div>
      )}
    </div>
  );
}

/** Signing in the way a chat-mode agent offered, for one the environment check doesn't list (added in Settings). */
function chatLoginOption(id: string): AgentOption {
  const name = pluginOf(id)?.name ?? id;
  return {
    id,
    name,
    installed: true,
    command: "",
    reviews: false,
    install: "",
    tooOld: null,
    app: "",
    appOpens: false,
    signedIn: null,
    canInstall: false,
    canUpdate: false,
    canSignIn: false,
  };
}
