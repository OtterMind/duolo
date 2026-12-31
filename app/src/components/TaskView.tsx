import { useCallback, useEffect, useRef, useState } from "react";
import { Folder, GitBranch, GripVertical } from "lucide-react";

import { useT } from "../i18n";

import { api, type Task } from "../lib/api";
import { bindDocuments, type DocumentChoice } from "../lib/documentLinks";
import { useDiff } from "../lib/useDiff";
import type { AgentOption, EnvStatus } from "../lib/agents";
import { isLive, writerOf } from "../lib/format";
import { tildify } from "../lib/projects";
import * as terminals from "../lib/terminals";
import type { Voice, VoiceTarget } from "../lib/voice";
import {
  closeTab,
  closeFiles,
  dockTerminalToBottom,
  isShellTab,
  keepFile,
  loadSidePanelState,
  browse,
  openFileTab,
  openTab,
  pickFile,
  reconcileShellTabs,
  renameFiles,
  resolveTerminalTab,
  saveSidePanelState,
  shellAgentId,
  shellTabId,
  toggleExpand,
  togglePanel,
  toggleTab,
  undockTerminalToSide,
  useSidePanelOnScreen,
  useSidePanelRequests,
  type SidePanelState,
  type SideTabId,
} from "../lib/sidePanel";
import { usePluginActions } from "../lib/usePluginActions";
import { PAGES, TASK_VIEWS } from "../plugins/views";
import { ContextMenu } from "./ContextMenu";
import { documentEntries } from "./documentMenu";
import { ShellPanel, useShellPanel } from "./ShellPanel";
import { SidePanel } from "./SidePanel";
import { TaskContext, useTaskSources } from "./TaskContext";
import { TaskFooter } from "./TaskFooter";
import { ChatView } from "./ChatView";
import { StatusIcon } from "./StatusIcon";
import { AgentIcon } from "./AgentIcon";
import type { ConfirmSpec } from "./Confirm";
import { useBotStatus, type BotContext } from "./Bot";
import { BotPanel } from "./BotPanel";
import { noticeNew, showBotPanel, useBotPanel } from "../lib/botPanel";
import { pendingItems } from "../lib/pending";
import { DuoloMark } from "./DuoloMark";
import { VoiceBar } from "./VoiceBar";
import { beginPaneDrag } from "../lib/paneDrag";
import { openViewFor } from "../lib/viewRequests";
import { PaneDivider } from "./PaneDivider";
import { IssueActions } from "../plugins/views";
import { panelContext } from "../lib/pluginContext";
import { useNativePlugin } from "../lib/bundledPlugins";
import { TaskToolbar } from "./TaskToolbar";
import { AgentTerminal } from "./AgentTerminal";
import { AccountNoteBar } from "./AccountNoteBar";
import { ModelNoteBar } from "./ModelNoteBar";
import { QueuedMessagesBar } from "./QueuedMessagesBar";
import { PhoneWatchingBar } from "./PhoneWatchingBar";
import { FreshSessionBar } from "./FreshSessionBar";

interface Props {
  project: string;
  /** The project's folder. */
  root: string;
  task: Task;
  voice: Voice;
  /** 聊天模式下，语音文字插到对话的输入框里。 */
  setVoiceTarget(target: VoiceTarget | null): void;
  reviewOpen: boolean;
  /** 可以换成的 Agent。 */
  agents: AgentOption[];
  /** Whether `agents` is the environment check's answer yet. */
  envStatus: EnvStatus;
  onReviewOpenChange(open: boolean): void;
  /** Change writers here or continue in a new task. */
  onHandoff(): void;
  /** 没并排时：在旁边再开一个任务（⌘\\）。 */
  onSplit?(): void;
  /** 并排时：这一格的放大和关闭。 */
  pane?: { zoomed: boolean; onZoom(): void; onClose(): void };
  /** 三格以上并排，格子窄：顶栏只留要紧的。 */
  compact?: boolean;
  onConfirm(spec: ConfirmSpec): void;
  onClose(): void;
  onError(err: unknown): void;
  /** 这是 Duolo Bot：它拆出来的方案、你的任务，和打开它建的任务。 */
  bot?: BotContext;
}

/** Task page: topbar + main agent terminal on the left, unified multi-tab SidePanel on the right. */
export function TaskView(props: Props) {
  const writer = writerOf(props.task) ?? props.task.agents[0];
  return <TaskContext key={writer.id} task={props.task}><TaskBody {...props} /></TaskContext>;
}

function TaskBody(props: Props) {
  const { task, voice, reviewOpen, agents, onReviewOpenChange, onClose, onError } = props;
  const t = useT();
  const issuesPlugin = useNativePlugin("task_sources", "github_issues");
  const agent = writerOf(task) ?? task.agents[0];
  const chat = agent.surface === "chat";
  const useSide = props.bot == null;
  // Remote hosts do not provide the tool session required to resolve references.
  const localAgent = !task.host && !props.bot && agent.kind !== "shell";
  const ref = { task: task.id, agent: agent.id };
  const diff = useDiff(task.inPlace ? null : task.id);
  const initialLiveShell = task.agents.some(
    (a) => a.role === "shell" && (isLive(a.status) || (a.setupPending && a.status === "not_started")),
  );
  const [sideState, setSideState] = useState<SidePanelState>(() => loadSidePanelState(task.id, initialLiveShell));
  const [sideWidth, setSideWidth] = useState(0.42);
  const sideRef = useRef(sideState);
  sideRef.current = sideState;

  const updateSide = useCallback(
    (fn: (prev: SidePanelState) => SidePanelState) => {
      setSideState((prev) => {
        const next = fn(prev);
        saveSidePanelState(task.id, next);
        return next;
      });
    },
    [task.id],
  );

  // Reload per-task side panel state when switching tasks.
  useEffect(() => {
    setSideState(loadSidePanelState(task.id, initialLiveShell));
  }, [task.id]);

  // Keep App-owned `reviewOpen` (menu / ⌘⇧R) synchronized with the unified side panel's Review tab.
  const prevReviewOpen = useRef(reviewOpen);
  useEffect(() => {
    if (!useSide || task.inPlace) return;
    if (reviewOpen && !prevReviewOpen.current) {
      updateSide((s) => openTab(s, "review"));
    } else if (!reviewOpen && prevReviewOpen.current) {
      updateSide((s) => (s.open && s.active === "review" ? { ...s, open: false } : s));
    }
    prevReviewOpen.current = reviewOpen;
  }, [reviewOpen, useSide, task.inPlace, updateSide]);

  useEffect(() => {
    if (!useSide) return;
    const isReviewShown = sideState.open && sideState.active === "review";
    if (isReviewShown !== prevReviewOpen.current) {
      prevReviewOpen.current = isReviewShown;
      onReviewOpenChange(isReviewShown);
    }
  }, [sideState.open, sideState.active, useSide, onReviewOpenChange]);

  const sources = useTaskSources();
  const pluginActions = usePluginActions();
  const panelActions = pluginActions.filter((a) => {
    const p = a.panel;
    if (!p) return false;
    return !p.native || (TASK_VIEWS.has(p.native) && !PAGES.has(p.native) && !!sources[a.id]);
  });

  const root = useRef<HTMLDivElement>(null);
  const [choice, setChoice] = useState<DocumentChoice | null>(null);
  useEffect(() => {
    if (!root.current) return;
    // The whole page: the side panel has terminals and documents with links too.
    return bindDocuments(root.current, { worktree: task.worktree, host: task.host }, onError, setChoice,
      useSide ? (document, line) => updateSide((s) => openFileTab(s, document.path, line)) : undefined);
  }, [task.worktree, task.host, onError, useSide, updateSide]);

  // Re-selecting or docking the pending tab should reuse its shell. An explicit "+" still creates another one.
  const openingFirstShell = useRef(false);
  const openFirstShell = useCallback((spawn: () => Promise<number | undefined>) => {
    updateSide((s) => openTab(s, "terminal"));
    if (openingFirstShell.current) return;
    openingFirstShell.current = true;
    void spawn().then((id) => {
      openingFirstShell.current = false;
      updateSide((s) => resolveTerminalTab(s, id));
    });
  }, [updateSide]);

  const { shells, shellOpen, setShellOpen, shellHeight, setShellHeight, shellPicked, setShellPicked, newShell, openNewShell } =
    useShellPanel(task, onError, (what, currentShells, spawnShell) => {
      if (!useSide) return false;
      const cur = sideRef.current;
      // If the user explicitly docked Terminal to the bottom, keep bottom dock behavior.
      if (cur.terminalDocked) return false;
      if (typeof what === "object") {
        updateSide((s) => openTab(s, shellTabId(what.show)));
        return true;
      }
      if (what === "new") {
        void spawnShell().then((id) => {
          if (id != null) updateSide((s) => openTab(s, shellTabId(id)));
        });
        return true;
      }
      // Toggle shell tab inside the right side panel; create a shell on first open if none exists.
      if (cur.open && isShellTab(cur.active)) {
        updateSide((s) => ({ ...s, open: false }));
        return true;
      }
      const target = currentShells.find((s) => s.id === shellPicked) ?? currentShells[currentShells.length - 1];
      if (target) {
        updateSide((s) => openTab(s, shellTabId(target.id)));
      } else {
        openFirstShell(spawnShell);
      }
      return true;
    });

  const shellIdsKey = shells.map((s) => s.id).join(",");
  useEffect(() => {
    if (!useSide) return;
    const ids = shellIdsKey ? shellIdsKey.split(",").map(Number) : [];
    const opening = openingFirstShell.current;
    updateSide((s) => reconcileShellTabs(s, ids, opening));
  }, [shellIdsKey, useSide, updateSide]);

  const openNewShellTab = useCallback(() => {
    void openNewShell().then((id) => {
      if (id != null) updateSide((s) => openTab(s, shellTabId(id)));
    });
  }, [openNewShell, updateSide]);

  const openSideTab = useCallback(
    (tab: SideTabId) => {
      if (tab === "terminal") {
        const existing = shells.find((s) => s.id === shellPicked) ?? shells[shells.length - 1];
        if (existing) {
          updateSide((s) => openTab(s, shellTabId(existing.id)));
        } else {
          openFirstShell(openNewShell);
        }
        return;
      }
      const id = shellAgentId(tab);
      if (id !== null) setShellPicked(id);
      updateSide((s) => openTab(s, tab));
    },
    [shells, shellPicked, openFirstShell, openNewShell, setShellPicked, updateSide],
  );

  useSidePanelOnScreen(task.id, useSide);
  useSidePanelRequests(task.id, (req) => {
    if (!useSide) return;
    if (req.type === "browse") return updateSide((s) => browse(s, req.url));
    if (req.type === "toggle-panel") {
      updateSide(togglePanel);
    } else if (req.type === "close") {
      updateSide((s) => (s.open ? { ...s, open: false } : s));
    } else if (req.type === "open") {
      if (req.tab === "changes" && task.inPlace) return;
      if (req.tab === "review" && task.inPlace) return;
      openSideTab(req.tab);
    } else if (req.type === "toggle") {
      if (req.tab === "changes" && task.inPlace) return;
      if (req.tab === "review" && task.inPlace) return;
      if (req.tab === "terminal") {
        const cur = sideRef.current;
        if (cur.open && isShellTab(cur.active)) updateSide((s) => ({ ...s, open: false }));
        else openSideTab("terminal");
        return;
      }
      updateSide((s) => toggleTab(s, req.tab));
    }
  });

  const focusTerminal = () => {
    if (!chat) terminals.terminalFor(ref)?.term.focus();
  };
  const panel = useBotPanel();
  // Something new waits for you: the bot's panel opens on it by itself (closing it again is remembered per item).
  const pendingKeys = props.bot ? pendingItems(props.bot.plans, props.bot.tasks, props.bot.ask, props.bot.lan ?? null).map((p) => p.key).join(" ") : "";
  useEffect(() => {
    if (pendingKeys && noticeNew(pendingKeys.split(" "))) showBotPanel("pending");
  }, [pendingKeys]);

  const showBottomShell = useSide ? sideState.terminalDocked && shellOpen : shellOpen;
  const effectiveWidth = `${(sideState.expanded ? Math.max(sideWidth, 0.62) : sideWidth) * 100}%`;

  return (
    <div className={`task ${useSide ? "has-side-panel" : ""}`} ref={root}>
      {choice && (
        <ContextMenu
          className="document-choices"
          at={choice.at}
          entries={choice.menu ? documentEntries(t, choice.menu) : choice.paths.map((path) => ({ label: path, run: () => choice.open(path) }))}
          onDismiss={() => setChoice(null)}
        />
      )}
      <div className="task-col">
      <header className={`topbar ${props.compact ? "is-compact" : ""}`} data-part="toolbar" data-tauri-drag-region>
        {props.pane && (
          <span
            className="pane-grip"
            title={t("pane.move")}
            onPointerDown={(e) => beginPaneDrag(e, task.id, task.untitled ? t("task.untitled") : task.title)}
          >
            <GripVertical size={14} strokeWidth={1.75} />
          </span>
        )}
        {/* Who does it; handing it to another agent is in the footer. */}
        <span className="topbar-agent" title={agent.name}>
          <AgentIcon kind={agent.kind} />
        </span>
        {props.bot ? (
          <span className="topbar-title bot-title ellipsis" data-tauri-drag-region>
            <DuoloMark size={18} />
            {t("bot.name")}
          </span>
        ) : (
          <span
            className={`topbar-title ellipsis ${task.untitled ? "untitled" : ""}`}
            title={props.compact ? `${task.prompt}\n${task.branch}` : task.prompt}
            data-tauri-drag-region
          >
            {task.untitled ? t("task.untitled") : task.title}
          </span>
        )}
        {/* A chat refused until the user signs in needs them; it did not crash (the task's state says the same). */}
        <StatusIcon status={agent.logins?.length ? "needs_input" : agent.status} />
        {props.bot ? (
          <BotMeta bot={props.bot} />
        ) : task.inPlace ? (
          // 没有用 git：没有分支，也算不出改了多少。
          <span className="topbar-meta" data-tauri-drag-region title={task.worktree}>
            <Folder size={12} strokeWidth={1.75} />
            {/* A conversation moved over or imported may be in another checkout, such as a worktree from Orca. */}
            <span className="ellipsis">{task.worktree === props.root ? t("task.inFolder") : tildify(task.worktree)}</span>
          </span>
        ) : (
          <span
            className="topbar-meta"
            data-tauri-drag-region
            title={
              task.checkouts?.length
                ? task.checkouts.map((c) => t("task.checkoutBasedOn", { repo: c.name, branch: c.branch, base: c.base })).join("\n")
                : t("task.basedOn", { base: task.base })
            }
          >
            <GitBranch size={12} strokeWidth={1.75} />
            {task.checkouts?.length ? `${task.checkouts[0].name} · ` : task.repo && `${task.repo} · `}
            {task.branch}
            {task.checkouts && task.checkouts.length > 1 && <span className="dim"> +{task.checkouts.length - 1}</span>}
            {diff && diff.files > 0 && (
              <>
                {"  "}
                <span className="ins">+{diff.insertions}</span> <span className="del">−{diff.deletions}</span>
              </>
            )}
          </span>
        )}
        {task.issue && (
          <IssueActions
            // Another computer's task: its checkout isn't here for gh or glab to run in.
            ctx={issuesPlugin && !task.host ? panelContext(issuesPlugin) : null}
            repo={task.checkouts?.length ? `${task.worktree}/${task.checkouts[0].name}` : task.worktree}
            issue={task.issue}
            onOpen={() => void api.openUrl(task.issue!.url).catch(onError)}
          />
        )}
        <span className="grow" data-tauri-drag-region />
        <TaskToolbar
          task={task}
          agent={agent}
          reviewOpen={useSide ? sideState.open && sideState.active === "review" : reviewOpen}
          onReviewToggle={() => (useSide ? updateSide((s) => toggleTab(s, "review")) : onReviewOpenChange(!reviewOpen))}
          changesOpen={useSide ? sideState.open && sideState.active === "changes" : false}
          onChangesToggle={() => updateSide((s) => toggleTab(s, "changes"))}
          shellOpen={useSide ? (sideState.open && isShellTab(sideState.active)) || showBottomShell : shellOpen}
          sidePanel={
            useSide
              ? {
                  open: sideState.open,
                  onToggle: () => updateSide(togglePanel),
                }
              : undefined
          }
          onSplit={props.onSplit}
          pane={props.pane}
          compact={props.compact}
          bot={props.bot}
          onClose={onClose}
          onError={onError}
        />
      </header>

      <div className="task-body">
        <div className="task-main">
          <div className="task-top" style={{ flex: `${showBottomShell ? 1 - shellHeight : 1} 1 0` }}>
          <FreshSessionBar task={task} onError={onError} />
          <AccountNoteBar task={task} onError={onError} />
          <ModelNoteBar task={task} />
          {/* The chat shows them itself, one by one. */}
          {!(chat && agent.waiting?.length) && <QueuedMessagesBar task={task.id} agent={agent} onError={onError} />}
          <PhoneWatchingBar agent={agent} />
          {chat ? (
            <ChatView
              key={`${task.id}:${agent.id}`}
              task={task}
              agent={agent}
              voice={voice}
              setVoiceTarget={props.setVoiceTarget}
              bot={props.bot}
              onHandoff={props.onHandoff}
              onError={onError}
            />
          ) : (
            <>
              <AgentTerminal
                key={`${task.id}:${agent.id}`}
                task={task}
                agent={agent}
                onHandoff={props.onHandoff}
                onError={onError}
              />
              {voice.enabled && <VoiceBar agent={ref} voice={voice} onError={onError} />}
            </>
          )}
          </div>
          {showBottomShell && (
            <>
              <PaneDivider
                vertical={false}
                onDrag={(d) => setShellHeight((h) => Math.min(0.85, Math.max(0.15, h - d)))}
                onEven={() => setShellHeight(0.5)}
              />
              <ShellPanel
                task={task}
                shells={shells}
                picked={shellPicked}
                height={shellHeight}
                onPick={setShellPicked}
                onNew={newShell}
                onHide={() => {
                  setShellOpen(false);
                  if (useSide) updateSide((s) => ({ ...s, terminalDocked: false }));
                }}
                onUndock={
                  useSide
                    ? () => {
                        setShellOpen(false);
                        updateSide((s) =>
                          undockTerminalToSide(
                            s,
                            shells.map((sh) => sh.id),
                            shellPicked,
                          ),
                        );
                      }
                    : undefined
                }
                onError={onError}
              />
            </>
          )}
          <TaskFooter
            task={task}
            agent={agent}
            context={localAgent}
            bot={props.bot != null}
            onHandoff={props.onHandoff}
            onConfirm={props.onConfirm}
            onCloseTask={onClose}
            onError={onError}
          />
        </div>
        {props.bot && panel.open && (
          <BotPanel bot={props.bot} botTask={task.id} chat={chat} tab={panel.tab} onError={onError} />
        )}
      </div>
      </div>
      {useSide && sideState.open && (
        <PaneDivider
          vertical
          onDrag={(d) =>
            setSideWidth((w) => {
              const base = sideState.expanded ? Math.max(w, 0.62) : w;
              return Math.min(0.82, Math.max(0.24, base - d));
            })
          }
          onEven={() => {
            setSideWidth(0.5);
            if (sideState.expanded) updateSide(toggleExpand);
          }}
        />
      )}
      {useSide && (
        <SidePanel
          task={task}
          project={props.project}
          agents={agents}
          envStatus={props.envStatus}
          diff={diff}
          localAgent={localAgent}
          panelActions={panelActions}
          state={sideState}
          width={effectiveWidth}
          shells={shells}
          onSelectTab={(tab) => openSideTab(tab)}
          onOpenTab={(tab) => openSideTab(tab)}
          onNewShellTab={openNewShellTab}
          onCloseTab={(tab) => {
            const id = shellAgentId(tab);
            if (id !== null) void terminals.closeShell(task.id, id).catch(onError);
            updateSide((s) => closeTab(s, tab));
          }}
          onToggleExpand={() => updateSide(toggleExpand)}
          onCollapse={() => {
            updateSide((s) => ({ ...s, open: false }));
            focusTerminal();
          }}
          onDockTerminal={() => {
            const activeId = shellAgentId(sideRef.current.active);
            if (activeId !== null) setShellPicked(activeId);
            setShellOpen(true);
            if (shells.length === 0 && !openingFirstShell.current) void openNewShell();
            updateSide(dockTerminalToBottom);
          }}
          onPickFile={(path) => updateSide((s) => pickFile(s, path))}
          onVisited={(visited) => updateSide((s) => ({ ...s, visited }))}
          onKeepFile={(path) => updateSide((s) => keepFile(s, path))}
          onCloseFiles={(path) => updateSide((s) => closeFiles(s, path))}
          onRenameFiles={(from, to) => updateSide((s) => renameFiles(s, from, to))}
          onConfirm={props.onConfirm}
          onCloseTask={onClose}
          onSent={focusTerminal}
          onNative={(view, keep) => openViewFor(view, task.id, keep)}
          onError={onError}
        />
      )}
    </div>
  );
}

/** Duolo Bot 的副标题：等你拍板的、在跑的，或者管着几个项目。 */
function BotMeta({ bot }: { bot: BotContext }) {
  const status = useBotStatus(bot);
  return (
    <span className="topbar-meta ellipsis" data-tauri-drag-region>
      {status}
    </span>
  );
}
