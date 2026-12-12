import { useBundledPlugins } from "./lib/bundledPlugins";
import { agentPackages } from "./lib/plugins";
import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";

import { errorMessage, useT } from "./i18n";
import {
  api,
  type AgentRef,
  type AppUpdate,
  type NewTaskOptions,
  type PluginInfo,
  type Snapshot,
  type Task,
} from "./lib/api";
import { followHosts, merge as mergeHosts } from "./lib/hosts";
import { allTasks, findTask, isLive, reviewState, userProjects, writerOf } from "./lib/format";
import * as firstPrompt from "./lib/firstPrompt";
import { dropImages } from "./lib/images";
import { rememberPluginNames } from "./lib/pluginNames";
import { disposeTask, setInputListener, setLinkHint } from "./lib/terminals";
import { useVoice, type VoiceTarget } from "./lib/voice";
import { useProjectAdder } from "./lib/projects";
import { AddProjectDialog } from "./components/AddProject";
import { agentOptions, type AgentChoice } from "./lib/agents";
import { useEnvironment } from "./lib/useEnvironment";
import { Sidebar, type SearchCommand } from "./components/Sidebar";
import { Empty } from "./components/Empty";
import { Onboarding } from "./components/Onboarding";
import { TaskView } from "./components/TaskView";
import { Confirm, type ConfirmSpec } from "./components/Confirm";
import { DesktopPrompts } from "./components/DesktopPrompts";
import { QuitDialog } from "./components/QuitDialog";
import { HandoffDialog, type Handoff } from "./components/HandoffDialog";
import { AutomationsPage } from "./components/AutomationsPage";
import { Notice } from "./components/Notice";
import { NewTaskPanel } from "./components/NewTaskPanel";
import { PaneGrid } from "./components/PaneGrid";
import { PaneDragGhost } from "./components/PaneDragGhost";
import { SetupDialog } from "./components/SetupDialog";
import { SettingsDialog } from "./components/SettingsDialog";
import { onSetupRequest, type SetupRequest } from "./lib/setup";
import { onAskBot, requestBotHome } from "./lib/botHome";
import { showBotPanel, toggleBotPanel } from "./lib/botPanel";
import { loadLayout, MAX_PANES, saveLayout, type PaneSizes } from "./lib/layout";
import { setDropHandler, type DropZone } from "./lib/paneDrag";
import { requestShell } from "./lib/shellPanel";
import { isMac, matches } from "./lib/platform";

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

/** 菜单里不列的快捷键：⌘1…⌘9 跳到第 n 个任务，⌘K 搜索任务，⌥↓ 跳到下一个等你确认的任务，⌘\ 开关分屏，⌘, 设置。 */
const EXTRA_SHORTCUTS: [string, string][] = [
  ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((n): [string, string] => [`task-${n}`, `⌘${n}`]),
  ["search", "⌘K"],
  ["next-waiting", "⌥↓"],
  ["split", "⌘\\"],
  ["zoom-pane", "⌘⇧↵"],
  ["prev-pane", "⌘⌥←"],
  ["next-pane", "⌘⌥→"],
  ["settings", "⌘,"],
  ["bot-panel", "⌘⇧Y"],
];

export type View =
  | { kind: "empty" }
  | { kind: "task"; task: number }
  /** 定时任务页面：`project` 只看这个项目的；`near` 是打开前在看的任务所在的项目（新建时默认用它）。 */
  | { kind: "automations"; project: string | null; near: string | null };

/** The ready update is offered at most this often when the window is opened again and again. */
const UPDATE_OFFER_EVERY_MS = 60 * 60 * 1000;

export function App() {
  const t = useT();
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const { env, status: envStatus, check: checkEnv } = useEnvironment();
  /** Checks the environment again, e.g. after the user installed Claude or Codex. Returns nothing: it is also run as an effect. */
  const refreshEnv = useCallback(() => void checkEnv(), [checkEnv]);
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
  const [confirm, setConfirm] = useState<ConfirmSpec | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  /** 启动时发现的问题，看过就清空。 */
  const [notices, setNotices] = useState<unknown[]>([]);
  const clearNotices = useCallback(() => setNotices([]), []);
  const enabledBuiltins = useBundledPlugins();
  const adapterPackages = agentPackages().filter((id) => enabledBuiltins.has(id)).sort().join(",");
  const [reviewOpen, setReviewOpen] = useState<number | null>(null);
  /** 打开了「交给另一个 Agent」的任务。 */
  const [handoff, setHandoff] = useState<number | null>(null);
  /** 新建任务面板（⌘N）和它预选的项目。 */
  const [panel, setPanel] = useState<{ project: string | null } | null>(null);
  /** 正在把文件夹拖进窗口。 */
  const [dragging, setDragging] = useState(false);
  /** ⌘K：每次加一，侧边栏把焦点放到搜索框。 */
  const [focusSearch, setFocusSearch] = useState(0);
  const snapRef = useRef(snap);
  snapRef.current = snap;

  const flash = useCallback((text: string) => {
    setToast(text);
    // 长的提示（例如为什么没能关闭任务、怎么处理）多留一会儿，来得及看完。
    const stay = Math.max(4000, text.length * 60);
    window.setTimeout(() => setToast((t) => (t === text ? null : t)), stay);
  }, []);
  const fail = useCallback((err: unknown) => flash(errorMessage(t, err)), [flash, t]);

  const refresh = useCallback(async () => {
    const fresh = await api.snapshot();
    // 立刻更新，不等重新渲染：紧接着的 openTask 等要用到最新的任务列表。
    snapRef.current = fresh;
    setSnap(fresh);
    return fresh;
  }, []);

  const current = view.kind === "task" ? findTask(snap, view.task) : null;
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

  const openTask = useCallback((task: number) => {
    if (!findTask(snapRef.current, task)) return;
    const [v, g] = [viewRef.current, gridRef.current];
    if (v.kind === "task" && v.task !== task) lastTask.current = v.task;
    // 并排时打开不在格子里的任务：换掉正在操作的那一格，其他格不动。
    if (g.length >= 2 && !g.includes(task) && v.kind === "task") setGrid(g.map((id) => (id === v.task ? task : id)));
    if (g.includes(task)) setZoom((z) => (z != null && z !== task ? task : z));
    setView({ kind: "task", task });
  }, []);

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

  /**
   * 新建任务并打开它的命令行。没写需求、也没换基准分支和分支名时，同一个仓库里已有的空白任务直接复用。
   * 写了需求时，Agent 启动后直接开始做。
   */
  const createTask = useCallback(
    async (project: string, prompt: string, opts: NewTaskOptions = {}) => {
      const p = snapRef.current?.projects.find((x) => x.id === project);
      // Windows 上 git 给的路径用 /，其他的用 \\，统一了再比。
      const norm = (path?: string) => path?.replace(/\\/g, "/");
      const sameRepo = (repo: string) => !opts.repo || norm(opts.repo) === norm(repo ? `${p?.root}/${repo}` : p?.root);
      const blank = p?.tasks.find(
        (t) =>
          t.untitled &&
          sameRepo(t.repo) &&
          (!opts.writer || writerOf(t)?.kind === opts.writer) &&
          (!opts.surface || writerOf(t)?.surface === opts.surface),
      );
      setPanel(null);
      if (!prompt && !opts.images?.length && !opts.base && !opts.branch && blank) return openTask(blank.id);
      setCreating(true);
      try {
        const id = await api.createTask(project, prompt, opts);
        await refresh();
        setView({ kind: "task", task: id });
      } catch (err) {
        fail(err);
      } finally {
        setCreating(false);
      }
    },
    [openTask, refresh, fail],
  );

  /** ⌘N：打开新建任务面板。 */
  const newTask = useCallback(
    (project?: string) => {
      if (!userProjects(snapRef.current).length) return;
      setPanel({ project: project ?? currentProject() });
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

  /**
   * 添加了项目（`known` 是添加之前已有的项目）：
   * 本来就有这个项目时打开它最近的任务；这是第一个项目时直接进它的命令行；否则在新建任务面板里选中它。
   */
  const projectAdded = useCallback(
    (id: string, known: string[]) => {
      if (onboardingRef.current) return;
      const tasks = snapRef.current?.projects.find((p) => p.id === id)?.tasks ?? [];
      const latest = [...tasks].sort((a, b) => b.createdAt - a.createdAt)[0];
      if (known.includes(id) && latest) openTask(latest.id);
      else if (known.length === 0 || known.includes(id)) void createTask(id, "");
      else setPanel({ project: id });
    },
    [createTask, openTask],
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
  /** "添加项目"弹窗（侧边栏顶部的按钮、⌘O）。打开时记下已有的项目，添加后据此决定下一步。 */
  const [addingProject, setAddingProject] = useState<string[] | null>(null);
  const openAddProject = useCallback(() => setAddingProject(knownProjects()), []);

  // ---- 启动 ----

  useEffect(() => {
    // This computer's snapshot, with the remote hosts' projects merged in (none: it is used as it comes).
    let local: Snapshot | null = null;
    const unlisten = listen<Snapshot>("snapshot", (e) => {
      local = e.payload;
      setSnap(mergeHosts(local));
    });
    const unfollow = followHosts(() => (local ? setSnap(mergeHosts(local)) : void refresh().catch(() => {})));
    void api.startupNotices().then((list) => list.length > 0 && setNotices(list), () => {});
    return () => {
      void unlisten.then((f) => f());
      void unfollow.then((f) => f());
    };
  }, [refresh]);

  useEffect(() => {
    let current = true;
    refreshEnv();
    void api.agentDefaults().then((defaults) => { if (current) setAgentDefaults(defaults); }, () => {});
    return () => { current = false; };
  }, [adapterPackages, refreshEnv]);

  /** 正在一键安装或登录的 Agent（和账号）。 */
  const [setup, setSetup] = useState<SetupRequest | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  useEffect(() => onSetupRequest(setSetup), []);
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
  /** Agents a restart would stop now, this computer's and the hosts'. */
  const liveAgents = () =>
    allTasks(snapRef.current)
      .flatMap((task) => task.agents)
      .filter((a) => isLive(a.status)).length;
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
  const setupOption = setup ? agentOptions(env).find((a) => a.id === setup.agent) : undefined;

  // 打开应用直接进入命令行：有任务就打开最近的那个，没有就新建一个。
  const booted = useRef(false);
  useEffect(() => {
    if (booted.current) return;
    booted.current = true;
    void (async () => {
      const s = await refresh();
      const requested = await api.takeOpenRequest();
      if (requested) return addProject(requested);
      // 还原上次看的任务和分屏；任务不在了就打开最近的。
      const last = saved.current;
      const latest = allTasks(s).sort((a, b) => b.createdAt - a.createdAt)[0];
      const first = last.task !== null && findTask(s, last.task) ? last.task : latest?.id;
      if (first !== undefined) {
        openTask(first);
        const restored = last.grid.filter((id) => findTask(s, id));
        if (restored.length >= 2 && restored.includes(first)) setGrid(restored);
      } else if (userProjects(s).length > 0) await createTask(userProjects(s)[0].id, "");
      else setOnboarding(true);
    })();
  }, [refresh, addProject, openTask, createTask]);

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

  // 终端里链接的悬停提示跟着界面语言。
  useEffect(() => setLinkHint(t("terminal.openLink")), [t]);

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
  // Another page asked for the bot (`askBot`): close settings and open it; its chat takes the text.
  useEffect(
    () =>
      onAskBot(() => {
        setSettingsOpen(false);
        void openBot();
      }),
    [openBot],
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
        firstPrompt.forget(task);
        if (savedTo) flash(t("task.savedTo", { branch: savedTo }));
        else if (leftAt) flash(t("task.leftAt", { path: leftAt }));
        await refresh();
      };
      // 还没输入过的新任务直接关掉，不用确认。
      if (found.task.untitled) return void close().catch(fail);
      setConfirm({
        title: t("confirm.closeTitle", { title: found.task.title }),
        body: t("confirm.closeBody", { branch: found.task.branch }),
        action: t("confirm.closeAction"),
        danger: true,
        run: close,
      });
    },
    [refresh, openTask, fail, flash, t],
  );

  /** 从 Duolo 移除项目（确认后）：它的任务先关掉，磁盘上的文件夹不动。 */
  const requestRemoveProject = useCallback(
    (projectId: string) => {
      const project = snapRef.current?.projects.find((p) => p.id === projectId);
      if (!project) return;
      const count = project.tasks.length;
      setConfirm({
        title: t("project.removeTitle", { project: project.name }),
        body: count > 0 ? t("project.removeBodyTasks", { count, root: project.root }) : t("project.removeBody", { root: project.root }),
        action: t("project.removeAction"),
        danger: true,
        run: async () => {
          const closed = await api.removeProject(projectId).finally(() => void refresh());
          project.tasks.forEach((task) => {
            disposeTask(task.id);
            firstPrompt.forget(task.id);
          });
          const saved = closed.filter((c) => c.savedTo).length;
          flash(saved > 0 ? t("project.removedSaved", { project: project.name, count: saved }) : t("project.removed", { project: project.name }));
        },
      });
    },
    [refresh, flash, t],
  );

  /** Quitting while something would stop with it asks whether to keep running in the background. */
  const [quitAsk, setQuitAsk] = useState<number | null>(null);
  const requestQuit = useCallback(() => {
    // Acknowledge before reading the options so the native fallback stays closed.
    void api.quitSeen();
    void api.quitOptions(true).then(
      (options) => {
        const live = options.live;
        if (options.remembered === true) return void api.goBackground().catch(fail);
        if (options.remembered === false || (live === 0 && options.phones === 0 && options.automations === 0)) {
          return void api.requestFullQuit().catch(fail);
        }
        setQuitAsk(live);
      },
      (err) => {
        // Without the options, quitting still has to work.
        fail(err);
        const live = allTasks(snapRef.current)
          .flatMap((t) => t.agents)
          .filter((a) => isLive(a.status)).length;
        setQuitAsk(live);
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
    "add-project": openAddProject,
    review: () => view.kind === "task" && toggleReview(view.task),
    "prev-task": () => cycleTask(-1),
    "next-task": () => cycleTask(1),
    reveal: () => current && void api.reveal(current.task.worktree, current.task.host),
    "close-task": () => view.kind === "task" && requestClose(view.task),
    voice: voice.toggle,
  };
  allTasks(snap)
    .slice(0, 9)
    .forEach((t, i) => (handlers.current[`task-${i + 1}`] = () => openTask(t.id)));

  handlers.current["search"] = () => setFocusSearch((n) => n + 1);
  handlers.current["next-waiting"] = jumpToWaiting;
  handlers.current["split"] = toggleSplit;
  handlers.current["zoom-pane"] = toggleZoom;
  handlers.current["prev-pane"] = () => cyclePane(-1);
  handlers.current["next-pane"] = () => cyclePane(1);
  handlers.current["settings"] = () => setSettingsOpen(true);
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

  /** ⌘K 搜索框里能搜到的命令，和菜单、快捷键做的事一样。 */
  const run = (id: string) => () => handlers.current[id]?.();
  const searchCommands: SearchCommand[] = [
    { id: "new-task", label: t("menu.newTask"), keys: "⌘N", run: run("new-task") },
    { id: "add-project", label: t("menu.addProject"), keys: "⌘O", run: run("add-project") },
    { id: "next-waiting", label: t("command.nextWaiting"), keys: "⌥↓", run: run("next-waiting") },
    { id: "prev-task", label: t("menu.prevTask"), keys: "⌘⌥↑", run: run("prev-task") },
    { id: "settings", label: t("settings.title"), keys: "⌘,", run: run("settings") },
    { id: "next-task", label: t("menu.nextTask"), keys: "⌘⌥↓", run: run("next-task") },
    ...(snap?.dispatch ? [{ id: "bot-panel", label: t("bot.panelPending"), keys: "⌘⇧Y", run: run("bot-panel") }] : []),
    { id: "automations", label: t("command.automations"), run: () => openAutomations(null) },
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
          ...(!current.task.inPlace ? [{ id: "review", label: t("menu.review"), keys: "⌘⇧R", run: run("review") }] : []),
          { id: "handoff", label: t("command.handoff"), run: () => setHandoff(current.task.id) },
          { id: "shell", label: t("shell.toggle"), keys: "⌃`", run: () => requestShell(current.task.id, "toggle") },
          { id: "reveal", label: t(isMac ? "task.reveal" : "task.openFolder"), keys: "⌘⇧F", run: run("reveal") },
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
    // macOS 上菜单里的快捷键由原生菜单处理；Windows / Linux 没有原生菜单，全部在这里处理。
    const shortcuts = isMac ? EXTRA_SHORTCUTS : [...MENU_SHORTCUTS, ...EXTRA_SHORTCUTS];
    const onKey = (e: KeyboardEvent) => {
      // ⌃`：开关当前任务下方的终端（各个系统都是 Ctrl，和 VS Code 一样）。
      if (e.ctrlKey && !e.metaKey && !e.altKey && e.code === "Backquote") {
        e.preventDefault();
        e.stopPropagation();
        const v = viewRef.current;
        if (v.kind === "task") requestShell(v.task, "toggle");
        return;
      }
      const hit = shortcuts.find(([, keys]) => matches(e, keys));
      if (hit) {
        if (handlers.current[hit[0]]) {
          e.preventDefault();
          e.stopPropagation();
          handlers.current[hit[0]]?.();
        }
        return;
      }
      if (isMac && MENU_SHORTCUTS.some(([, keys]) => matches(e, keys))) return;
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

  // `duolo <目录>` 打开的项目，以及拖进窗口的文件夹：交给最新的 addProject 处理。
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
        if (!dropImages(payload.paths, at) && payload.paths[0]) void addProjectRef.current(payload.paths[0]);
      }
    });
    return () => {
      void unlisten.then((f) => f());
      void unlistenDrop.then((f) => f());
    };
  }, []);

  const addDialogProjects = addingProject ?? (adder.wslOffer ? knownProjects() : null);
  return (
    <div className="app">
      <Sidebar
        snap={snap}
        onConfirm={setConfirm}
        onOpenSettings={() => setSettingsOpen(true)}
        appUpdate={appUpdate}
        updating={updating}
        onInstallUpdate={installUpdate}
        view={view}
        focusSearch={focusSearch}
        onNewTask={newTask}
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
        commands={searchCommands}
        onError={fail}
      />
      <main className="main">
        {view.kind === "task" && current ? (
          <PaneGrid
            tasks={panes.map((p) => p.task.id)}
            active={current.task.id}
            sizes={sizes}
            onSizes={setSizes}
            onActivate={openTask}
            render={(id) => {
              const task = panes.find((p) => p.task.id === id)!.task;
              const active = id === current.task.id;
              return (
                <TaskView
                  task={task}
                  bot={
                    snap && task.id === snap.bot
                      ? {
                          plans: snap.plans,
                          ask: snap.botAsk,
                          tasks: userProjects(snap).flatMap((p) => p.tasks),
                          projects: userProjects(snap).length,
                          onOpenTask: openTask,
                        }
                      : undefined
                  }
                  voice={voice}
                  setVoiceTarget={active ? setChatTarget : noVoiceTarget}
                  reviewOpen={reviewOpen === task.id}
                  agents={agentOptions(env)}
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
              );
            }}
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
        )}
      </main>
      {settingsOpen && (
        <SettingsDialog
          env={env}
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
          checkEnv={checkEnv}
          onClose={() => {
            setSetup(null);
            refreshEnv();
          }}
        />
      )}
      {panel && snap && (
        <NewTaskPanel
          snap={snap}
          project={panel.project}
          voice={voice}
          setVoiceTarget={setPanelTarget}
          env={env}
          defaults={agentDefaults}
          onRefreshEnv={refreshEnv}
          onCreate={createTask}
          onAddProject={openAddProject}
          onError={fail}
          onClose={() => setPanel(null)}
        />
      )}
      {addDialogProjects && (
        <AddProjectDialog
          adder={adder}
          onAdded={(id) => {
            setAddingProject(null);
            projectAdded(id, addDialogProjects);
          }}
          onClose={() => {
            adder.dismissWslOffer();
            setAddingProject(null);
          }}
        />
      )}
      <PaneDragGhost />
      {handoffTask && (
        <HandoffDialog
          task={handoffTask}
          agents={agentOptions(env)}
          onRun={(h) => runHandoff(handoffTask.id, h)}
          onDone={() => setHandoff(null)}
          onError={fail}
        />
      )}
      {confirm && <Confirm spec={confirm} onDone={() => setConfirm(null)} onError={fail} />}
      <DesktopPrompts blocked={confirm !== null || quitAsk !== null} onError={fail} />
      {quitAsk !== null && (
        <QuitDialog
          live={quitAsk}
          onBackground={(remember) => api.goBackground(remember)}
          onQuit={(remember) => api.quit(remember)}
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
