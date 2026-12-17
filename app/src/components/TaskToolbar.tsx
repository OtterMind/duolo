import { TASK_VIEWS } from "../plugins/views";
import { useTaskSources } from "./TaskContext";
// The buttons above a task's terminal, as a slot (docs/plugin-p0.md, "Task toolbar"). Which buttons show and in
// which order is decided by lib/toolbar.ts from registered entries; this file draws them. Right-click the
// toolbar to hide buttons or move them; Duolo's layout buttons and the "More" menu always stay.

import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";

import { useNow } from "../lib/time";
import { createPortal } from "react-dom";
import {
  Archive,
  ChevronLeft,
  ChevronRight,
  Columns2,
  Ellipsis,
  FileDiff,
  FileSearch,
  Forward,
  Maximize2,
  MessagesSquare,
  Minimize2,
  PanelRight,
  SquarePen,
  SquareTerminal,
  X,
} from "lucide-react";

import { errorMessage, useT } from "../i18n";
import { api, type Agent, type Permission, type Surface, type Task, type TaskAction } from "../lib/api";
import { canRevealLocally } from "../lib/hosts";
import { elapsed, isLive } from "../lib/format";
import { composing, isMac, kbd, matches } from "../lib/platform";
import { pluginShortcutAllowed } from "../lib/shortcuts";
import { requestShell } from "../lib/shellPanel";
import { actionId, clickable, statusOf, type ActionStatus } from "../lib/pluginActions";
import { pluginIcon } from "../lib/pluginIcons";
import {
  adjustable,
  isPluginEntry,
  move,
  NO_PREFS,
  overflowIds,
  pluginMenu,
  registered,
  toggleHidden,
  visible,
  type AnyToolbarEntry,
  type ToolbarPrefs,
} from "../lib/toolbar";
import { runPluginAction, useActionStatuses, usePluginActions } from "../lib/usePluginActions";
import type { WhenContext } from "../lib/when";
import { decideCount, type BotContext } from "./Bot";
import { toggleBotPanel, useBotPanel } from "../lib/botPanel";
import type { ConfirmSpec } from "./Confirm";
import { PermissionMenu, useLaunchSettings } from "./PermissionMenu";
import { ReviewIcon, RunningIcon } from "./StatusIcon";

interface Props {
  task: Task;
  /** The agent the task page shows (the writer, or the first agent). */
  agent: Agent;
  reviewOpen: boolean;
  onReviewToggle(): void;
  onHandoff(): void;
  changesOpen: boolean;
  onChangesToggle(): void;
  shellOpen: boolean;
  /** Not split: open another task beside this one (⌘\). */
  onSplit?(): void;
  /** Split: zoom and close this pane. */
  pane?: { zoomed: boolean; onZoom(): void; onClose(): void };
  /** Three or more panes side by side: keep only what matters. */
  compact?: boolean;
  /** This task is Duolo Bot. */
  bot?: BotContext;
  onConfirm(spec: ConfirmSpec): void;
  onClose(): void;
  onError(err: unknown): void;
}

export function TaskToolbar(props: Props) {
  const { task, agent, onError } = props;
  const t = useT();
  const [prefs, savePrefs] = useToolbarPrefs(onError);
  // The registered entries: the built-ins and the buttons of the plugins that are on.
  const sources = useTaskSources();
  const actions = usePluginActions().filter(a => !a.panel?.native || !TASK_VIEWS.has(a.panel.native) || !!sources[a.id]);
  const statuses = useActionStatuses();
  const entries = registered(actions);
  const runAction = (action: TaskAction) => void runPluginAction(task.id, agent.id, action, (err) => errorMessage(t, err), onError);
  const [menu, setMenu] = useState(false);
  const [customize, setCustomize] = useState<{ x: number; y: number } | null>(null);
  const context: WhenContext = {
    "task.inPlace": task.inPlace,
    "task.isBot": props.bot != null,
    "task.state": task.state,
    "agent.kind": agent.kind,
    "agent.surface": agent.surface,
    "agent.role": agent.role,
    "agent.chat": agent.chat,
    "agent.isShell": agent.kind === "shell",
    "view.inPane": props.pane != null,
    "view.canSplit": props.onSplit != null,
  };

  const toolbar = useRef<HTMLDivElement>(null);
  const shown = visible(entries, context, prefs, task.grants);
  const signature = JSON.stringify(shown.map((entry) => entry.id));
  const [overflow, setOverflow] = useState<string[]>([]);
  useLayoutEffect(() => {
    const node = toolbar.current;
    if (!node) return;
    const header = node.parentElement!;
    const buttons = Array.from(node.querySelectorAll<HTMLElement>(":scope > [data-entry]"));
    const more = node.querySelector<HTMLElement>(":scope > .more")!;
    const measure = () => {
      // Measure the original flex layout first, including actions currently in More.
      node.removeAttribute("data-constrained");
      const right = header.getBoundingClientRect().right - parseFloat(getComputedStyle(header).paddingRight);
      const crowded = more.getBoundingClientRect().right > right + 1;
      node.toggleAttribute("data-constrained", crowded);
      const items = buttons.map((el) => ({
        id: el.dataset.entry!, fixed: el.hasAttribute("data-fixed"), width: el.getBoundingClientRect().width,
      }));
      const ids = crowded
        ? overflowIds(items, node.clientWidth - more.offsetWidth, parseFloat(getComputedStyle(header).columnGap) || 0)
        : [];
      setOverflow((old) => old.length === ids.length && old.every((id, i) => id === ids[i]) ? old : ids);
    };
    const observer = new ResizeObserver(measure);
    [header, more, ...buttons.flatMap((el) => Array.from(el.children))].forEach((el) => observer.observe(el));
    measure();
    return () => observer.disconnect();
  }, [signature]);

  useEffect(() => {
    const key = (event: Event) => {
      const e = (event as CustomEvent<KeyboardEvent>).detail;
      const pane = toolbar.current?.closest(".pane");
      if (pane?.closest(".panes.is-split") && !pane.classList.contains("is-active")) return;
      if (e.defaultPrevented || composing(e) || e.repeat || document.querySelector('[aria-modal="true"], .scrim, .context-menu')) return;
      const eligible = [...shown.filter(isPluginEntry).map((entry) => entry.action), ...pluginMenu(actions, context, task.grants)];
      const action = eligible.find((a) => pluginShortcutAllowed(a.shortcut) && matches(e, a.shortcut));
      if (!action || !clickable(statusOf(statuses, task.id, action.id))) return;
      e.preventDefault();
      runAction(action);
    };
    window.addEventListener("duolo:task-shortcut", key);
    return () => window.removeEventListener("duolo:task-shortcut", key);
  });

  const render = (id: string) => {
    switch (id) {
      case "bot.home":
        return props.bot && <BotPanelButton bot={props.bot} />;
      case "bot.new":
        return (
          <button className="btn small" title={t("bot.newConversationTitle")} onClick={() => void api.newBotConversation().catch(onError)}>
            <SquarePen size={13} strokeWidth={1.75} />
            {!props.compact && t("bot.newConversation")}
          </button>
        );
      case "bot.archive":
        return (
          <button
            className="btn small"
            title={t("bot.archiveTitle")}
            onClick={() => void api.execute({ type: "send_message", task: task.id, text: t("bot.askArchive") }).catch(onError)}
          >
            <Archive size={13} strokeWidth={1.75} />
            {!props.compact && t("bot.archive")}
          </button>
        );
      case "agent.permission":
        return <TerminalPermission task={task} agent={agent} onConfirm={props.onConfirm} onError={onError} />;
      case "agent.surface":
        return <SurfaceSwitch task={task} agent={agent} onConfirm={props.onConfirm} onError={onError} />;
      case "handoff":
        return (
          <button className="icon-btn" onClick={props.onHandoff} title={t("handoff.title")} aria-label={t("handoff.button")}>
            <Forward size={15} strokeWidth={1.75} aria-hidden="true" />
          </button>
        );
      case "review":
        return <ReviewButton task={task} open={props.reviewOpen} onToggle={props.onReviewToggle} />;
      case "changes":
        return (
          <button className={`icon-btn ${props.changesOpen ? "is-on" : ""}`} title={t("changes.toggle")} onClick={props.onChangesToggle}>
            <FileDiff size={15} strokeWidth={1.75} />
          </button>
        );
      case "layout.split":
        return (
          <button className="icon-btn" title={`${t("task.split")} (${kbd("⌘\\")})`} onClick={props.onSplit}>
            <Columns2 size={15} strokeWidth={1.75} />
          </button>
        );
      case "shell":
        return (
          <button
            className={`icon-btn ${props.shellOpen ? "is-on" : ""}`}
            title={`${t("shell.toggle")} (${kbd("⌃`")})`}
            onClick={() => requestShell(task.id, "toggle")}
          >
            <SquareTerminal size={15} strokeWidth={1.75} />
          </button>
        );
      case "layout.zoom":
        return (
          props.pane && (
            <button
              className="icon-btn"
              title={`${t(props.pane.zoomed ? "pane.unzoom" : "pane.zoom")} (${kbd("⌘⇧↵")})`}
              onClick={props.pane.onZoom}
            >
              {props.pane.zoomed ? <Minimize2 size={14} strokeWidth={1.75} /> : <Maximize2 size={14} strokeWidth={1.75} />}
            </button>
          )
        );
      case "layout.unsplit":
        return (
          props.pane && (
            <button className="icon-btn" title={t("task.unsplit")} onClick={props.pane.onClose}>
              <X size={15} strokeWidth={1.75} />
            </button>
          )
        );
      // Plugin entries: an icon button that runs the plugin's command.
      default: {
        const entry = entries.find((e) => e.id === id);
        if (!entry || !isPluginEntry(entry)) return null;
        return <PluginButton action={entry.action} status={statusOf(statuses, task.id, id)} onRun={runAction} />;
      }
    }
  };
  const pluginItems = pluginMenu(actions, context, task.grants).map((action) => ({ label: action.title, kbd: action.shortcut ?? undefined, disabled: !clickable(statusOf(statuses, task.id, action.id)), run: () => runAction(action) }));

  return (
    <div
      ref={toolbar}
      className="task-toolbar"
      onContextMenu={(e) => {
        e.preventDefault();
        setCustomize({ x: e.clientX, y: e.clientY });
      }}
    >
      {shown.map((entry) => (
        <div key={entry.id} className="toolbar-entry" data-entry={entry.id}
          data-fixed={entry.fixed || undefined} data-overflow={overflow.includes(entry.id) || undefined}>
          {render(entry.id)}
        </div>
      ))}
      <div className="more" onMouseDown={(e) => e.stopPropagation()}>
        <button className="icon-btn" title={t("common.more")} onClick={() => setMenu((m) => !m)}>
          <Ellipsis size={15} strokeWidth={1.75} />
        </button>
        {menu && (
          <MoreMenu
            onDismiss={() => setMenu(false)}
            overflow={shown.filter((entry) => overflow.includes(entry.id)).map((entry) => (
              <div key={entry.id} className="toolbar-overflow-row">
                <span>{isPluginEntry(entry) ? entry.action.title : t(entry.label)}</span>
                {render(entry.id)}
              </div>
            ))}
            items={[
              ...(canRevealLocally(task.host)
                ? [{ label: t(isMac ? "task.reveal" : "task.openFolder"), kbd: "⌘⇧F", run: () => void api.reveal(task.worktree, task.host) }]
                : []),
              ...(entries.some((e) => e.id === "shell") ? [{ label: t("shell.openHere"), kbd: "⌃`", run: () => requestShell(task.id, "new") }] : []),
              ...(canRevealLocally(task.host)
                ? [{ label: t("task.openTerminal"), run: () => void api.openTerminal(task.worktree, task.host) }]
                : []),
              { label: t("task.copyPath"), run: () => void navigator.clipboard.writeText(task.worktree) },
              ...(pluginItems.length ? [{ sep: true as const }, ...pluginItems] : []),
              { sep: true },
              ...(props.pane ? [{ label: t("task.unsplit"), run: props.pane.onClose }] : []),
              { label: t("task.close"), kbd: "⌘⇧W", run: props.onClose, danger: true },
            ]}
          />
        )}
      </div>
      {customize && <Customize at={customize} entries={entries} prefs={prefs} onChange={savePrefs} onDismiss={() => setCustomize(null)} />}
    </div>
  );
}

/** The right-click menu: show or hide each movable button, move it left or right, or restore the default. */
function Customize({
  at,
  entries: registeredEntries,
  prefs,
  onChange,
  onDismiss,
}: {
  at: { x: number; y: number };
  entries: AnyToolbarEntry[];
  prefs: ToolbarPrefs;
  onChange(prefs: ToolbarPrefs): void;
  onDismiss(): void;
}) {
  const t = useT();
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState(at);
  const entries = adjustable(registeredEntries, prefs);

  // Stay inside the window, like the other context menus.
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const { width, height } = el.getBoundingClientRect();
    setPos({
      x: Math.min(at.x, window.innerWidth - width - 8),
      y: at.y + height > window.innerHeight - 8 ? Math.max(8, at.y - height) : at.y,
    });
  }, [at.x, at.y]);

  useEffect(() => {
    const close = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && onDismiss();
    const key = (e: KeyboardEvent) => e.key === "Escape" && onDismiss();
    window.addEventListener("mousedown", close, true);
    window.addEventListener("keydown", key, true);
    window.addEventListener("blur", onDismiss);
    return () => {
      window.removeEventListener("mousedown", close, true);
      window.removeEventListener("keydown", key, true);
      window.removeEventListener("blur", onDismiss);
    };
  }, [onDismiss]);

  return createPortal(
    <div
      ref={ref}
      className="menu context-menu toolbar-customize"
      role="menu"
      aria-label={t("toolbar.title")}
      style={{ left: pos.x, top: pos.y }}
      onContextMenu={(e) => e.preventDefault()}
    >
      <div className="menu-title">{t("toolbar.title")}</div>
      {entries.map((entry, i) => {
        const label = isPluginEntry(entry)
          ? entry.action.panel?.native ? entry.action.title : t("toolbar.pluginEntry", { title: entry.action.title, plugin: entry.action.pluginName })
          : t(entry.label);
        return (
          <div key={entry.id} className="toolbar-customize-row">
            <label className="grow">
              <input
                type="checkbox"
                checked={!prefs.hidden.includes(entry.id)}
                onChange={() => onChange(toggleHidden(prefs, entry.id))}
              />
              <span className="ellipsis">{label}</span>
            </label>
            <button
              className="icon-btn"
              title={t("toolbar.moveLeft")}
              aria-label={`${t("toolbar.moveLeft")}: ${label}`}
              disabled={i === 0}
              onClick={() => onChange(move(registeredEntries, prefs, entry.id, -1))}
            >
              <ChevronLeft size={14} strokeWidth={1.75} />
            </button>
            <button
              className="icon-btn"
              title={t("toolbar.moveRight")}
              aria-label={`${t("toolbar.moveRight")}: ${label}`}
              disabled={i === entries.length - 1}
              onClick={() => onChange(move(registeredEntries, prefs, entry.id, 1))}
            >
              <ChevronRight size={14} strokeWidth={1.75} />
            </button>
          </div>
        );
      })}
      <div className="menu-sep" />
      <button
        className="menu-item"
        role="menuitem"
        disabled={prefs.hidden.length === 0 && prefs.order.length === 0}
        onClick={() => {
          onChange(NO_PREFS);
          onDismiss();
        }}
      >
        <span className="grow">{t("toolbar.restore")}</span>
      </button>
    </div>,
    document.body,
  );
}

// One copy of the preferences for every pane: changing them in one updates the others.
let shared: ToolbarPrefs | null = null;
let loading: Promise<void> | null = null;
const listeners = new Set<(prefs: ToolbarPrefs) => void>();

function publish(prefs: ToolbarPrefs) {
  shared = prefs;
  listeners.forEach((listener) => listener(prefs));
}

function useToolbarPrefs(onError: (err: unknown) => void): [ToolbarPrefs, (prefs: ToolbarPrefs) => void] {
  const [prefs, setPrefs] = useState<ToolbarPrefs>(shared ?? NO_PREFS);
  useEffect(() => {
    listeners.add(setPrefs);
    // Unreadable preferences just mean the default toolbar; no need to bother the user.
    loading ??= api.taskToolbar().then(publish, () => publish(NO_PREFS));
    if (shared) setPrefs(shared);
    return () => void listeners.delete(setPrefs);
  }, []);
  const save = (next: ToolbarPrefs) => {
    publish(next);
    api.setTaskToolbar(next).catch(onError);
  };
  return [prefs, save];
}

function TerminalPermission({
  task,
  agent,
  onConfirm,
  onError,
}: {
  task: Task;
  agent: Agent;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const settings = useLaunchSettings();
  if (!settings) return null;
  const pick = async (permission: Permission | null) => {
    try {
      await api.setTaskPermission(task.id, permission);
    } catch (err) {
      return onError(err);
    }
    if (!isLive(agent.status)) return;
    onConfirm({
      title: t("permission.restartTitle", { agent: agent.name }),
      body: t("permission.restartBody", { agent: agent.name }),
      action: t("permission.restart"),
      run: () => api.setTaskPermission(task.id, permission, true),
    });
  };
  return (
    <PermissionMenu agent={agent.kind} surface="terminal" chosen={task.permission} settings={settings} onPick={(p) => void pick(p)} />
  );
}

/** Switch between terminal and chat: restart the other way and continue the same session. Asks first while
 *  the agent is working (that turn gets interrupted). */
function SurfaceSwitch({
  task,
  agent,
  onConfirm,
  onError,
}: {
  task: Task;
  agent: Agent;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const pick = (surface: Surface) => {
    if (surface === agent.surface) return;
    const busy = agent.status === "running" || agent.status === "needs_input";
    if (!busy) return void api.setSurface(task.id, surface).catch(onError);
    onConfirm({
      title: t(surface === "chat" ? "task.surfaceChatTitle" : "task.surfaceTerminalTitle"),
      body: t("task.surfaceBusyBody", { agent: agent.name }),
      action: t("task.switchWriterAction"),
      run: async () => {
        await api.setSurface(task.id, surface);
      },
    });
  };
  return (
    <div className="segmented" role="group">
      <button
        className={`icon-btn ${agent.surface === "terminal" ? "is-on" : ""}`}
        title={t("task.surfaceTerminal", { agent: agent.name })}
        onClick={() => pick("terminal")}
      >
        <SquareTerminal size={14} strokeWidth={1.75} />
      </button>
      <button
        className={`icon-btn ${agent.surface === "chat" ? "is-on" : ""}`}
        title={t("task.surfaceChat", { agent: agent.name })}
        onClick={() => pick("chat")}
      >
        <MessagesSquare size={14} strokeWidth={1.75} />
      </button>
    </div>
  );
}

/** The review panel remains available before, during and after a review. */
function ReviewButton({ task, open, onToggle }: { task: Task; open: boolean; onToggle(): void }) {
  const t = useT();
  const now = useNow(task.reviewingSince != null);
  if (task.reviewingSince != null) {
    return (
      <button className={`review-btn is-running ${open ? "is-open" : ""}`} onClick={onToggle} aria-expanded={open} title={t("review.runningTitle", { agent: task.reviewer.name })}>
        <RunningIcon reviewing label={t("state.reviewing")} />
        {t("review.running", { time: elapsed(task.reviewingSince, now) })}
      </button>
    );
  }
  if (task.review) {
    return (
      <button
        className={`review-btn has-result ${task.review.ok ? "" : "is-failed"} ${open ? "is-open" : ""}`}
        onClick={onToggle}
        aria-expanded={open}
        title={t("review.resultTitle")}
      >
        <ReviewIcon review={task.review} />
        <span className="ellipsis">
          {task.review.staleBase != null ? t("review.metaStale") : task.review.ok ? task.review.summary : t("review.failed")}
        </span>
      </button>
    );
  }
  return (
    <button
      className={`icon-btn ${open ? "is-on" : ""}`}
      onClick={onToggle}
      title={`${t("menu.review")} (${kbd("⌘⇧R")})`}
      aria-label={t("menu.review")}
      aria-expanded={open}
    >
      <FileSearch size={15} strokeWidth={1.75} aria-hidden="true" />
    </button>
  );
}

/** A plugin's toolbar button: its icon, a badge the plugin set, disabled while its command runs or the plugin
 *  says it is busy, marked after a failed run (the tooltip says what went wrong; the toast already did). */
function PluginButton({ action, status, onRun }: { action: TaskAction; status: ActionStatus; onRun(action: TaskAction): void }) {
  const t = useT();
  const working = status.running || status.busy;
  const title = status.error
    ? t("toolbar.pluginFailed", { title: action.title, error: status.error })
    : working
      ? t("toolbar.pluginRunning", { title: action.title })
      : action.title;
  const Icon = pluginIcon(action.icon);
  // An SVG from the plugin folder is a mask, not inserted into the page: it follows the text color and its
  // scripts never run.
  const mask = action.iconSvg && `url("data:image/svg+xml,${encodeURIComponent(action.iconSvg)}") center / contain no-repeat`;
  return (
    <button
      className={`icon-btn plugin-action ${working ? "is-busy" : ""} ${status.error ? "is-error" : ""}`}
      title={action.shortcut ? `${title} (${kbd(action.shortcut)})` : title}
      aria-label={title}
      aria-busy={working}
      disabled={!clickable(status)}
      data-action={actionId(action.plugin, action.action)}
      onClick={() => onRun(action)}
    >
      {mask ? (
        <span className="plugin-action-mask" style={{ mask, WebkitMask: mask }} />
      ) : (
        <Icon size={15} strokeWidth={1.75} />
      )}
      {status.badge && <span className="plugin-action-badge">{status.badge}</span>}
    </button>
  );
}

type MenuItem = { label: string; kbd?: string; run(): void; danger?: boolean; disabled?: boolean } | { sep: true };

function MoreMenu({ items, overflow, onDismiss }: { items: MenuItem[]; overflow: ReactNode[]; onDismiss(): void }) {
  useEffect(() => {
    // Esc closes the menu and goes no further: the terminal, often focused meanwhile, would pass it to the agent.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      onDismiss();
    };
    window.addEventListener("mousedown", onDismiss);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("mousedown", onDismiss);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [onDismiss]);
  return (
    <div className="menu more-menu">
      {overflow}
      {overflow.length > 0 && <div className="menu-sep" />}
      {items.map((item, i) =>
        "sep" in item ? (
          <div key={i} className="menu-sep" />
        ) : (
          <button
            key={i}
            disabled={item.disabled}
            className={`menu-item ${item.danger ? "danger" : ""}`}
            onClick={() => {
              onDismiss();
              item.run();
            }}
          >
            <span className="grow">{item.label}</span>
            {item.kbd && <kbd>{kbd(item.kbd)}</kbd>}
          </button>
        ),
      )}
    </div>
  );
}

/** The current time in seconds, refreshed every second while `active`. */
export { useNow };

/** A plan was picked in the request history: scroll to its card in the conversation and flash it. */
/** Opens or closes the bot's side panel; the number is what waits for you. */
function BotPanelButton({ bot }: { bot: BotContext }) {
  const t = useT();
  const panel = useBotPanel();
  const waiting = decideCount(bot.plans, bot.tasks, bot.ask);
  return (
    <button className={`btn small ${panel.open ? "is-open" : ""}`} title={`${t("bot.panel")} (${kbd("⌘⇧Y")})`} aria-label={t("bot.panel")} onClick={toggleBotPanel}>
      <PanelRight size={13} strokeWidth={1.75} />
      {waiting > 0 && <span className="bot-panel-count">{waiting}</span>}
    </button>
  );
}
